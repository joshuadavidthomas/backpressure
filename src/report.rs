use std::cmp::Ordering;
use std::fmt;
use std::io::IsTerminal;
use std::io::Write;

use camino::Utf8Path;
use num_bigint::BigUint;
use serde::Serialize;
use tabwriter::TabWriter;
use termcolor::Buffer;
use termcolor::Color;
use termcolor::ColorSpec;
use termcolor::WriteColor;

use crate::diff::DiffReport;
use crate::diff::FunctionChange;
use crate::diff::FunctionDiff;
use crate::diff::MetricSnapshot;
use crate::dupes::DuplicateCluster;
use crate::error::Error;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::metrics::FileMetrics;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::MetricSummary;
use crate::metrics::RepoReport;
use crate::metrics::UninstalledPackHint;
use crate::pack::Catalog;
use crate::pack::PackEntryStatus;

/// Which report view to render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Overview,
    Files,
    Functions,
    Duplicates,
}

/// Output encoding format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
}

/// ANSI color output preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPreference {
    Auto,
    Always,
    Never,
}

/// Resolved color state after inspecting TTY and `NO_COLOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolvedColor {
    Ansi,
    Plain,
}

impl ColorPreference {
    fn resolve(self) -> ResolvedColor {
        match self {
            Self::Always => ResolvedColor::Ansi,
            Self::Never => ResolvedColor::Plain,
            Self::Auto => {
                let no_color = std::env::var_os("NO_COLOR").is_some_and(|val| !val.is_empty());
                let dumb_term = std::env::var_os("TERM").is_some_and(|val| val == "dumb");
                if !no_color && !dumb_term && std::io::stdout().is_terminal() {
                    ResolvedColor::Ansi
                } else {
                    ResolvedColor::Plain
                }
            }
        }
    }
}

/// Rendering options passed to the formatter.
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    view: ViewMode,
    format: OutputFormat,
    sort: MetricKind,
    top: Option<usize>,
    color: ColorPreference,
}

impl RenderOptions {
    #[must_use]
    pub const fn new(
        view: ViewMode,
        format: OutputFormat,
        sort: MetricKind,
        top: Option<usize>,
    ) -> Self {
        Self {
            view,
            format,
            sort,
            top,
            color: ColorPreference::Never,
        }
    }

    #[must_use]
    pub const fn with_color(mut self, color: ColorPreference) -> Self {
        self.color = color;
        self
    }
}

/// Render `report` into `writer` according to `options`.
pub fn render<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_json(report, options, writer),
        OutputFormat::Text => {
            let color = options.color.resolve();
            match options.view {
                ViewMode::Overview => render_overview(report, color, writer),
                ViewMode::Files => render_files(report, options, color, writer),
                ViewMode::Functions => render_functions(report, options, color, writer),
                ViewMode::Duplicates => render_duplicates(report, options, color, writer),
            }
        }
    }
}

/// Render a `bp diff` report into `writer` as compact text or structured JSON.
pub fn render_diff<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_diff_json(report, options, writer),
        OutputFormat::Text => render_diff_text(report, options, options.color.resolve(), writer),
    }
}

/// Which packs to display in `bp lang list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackListScope {
    Installed,
    Available,
}

/// Render the `bp lang list --active` table using elastic tab alignment and optional colors.
pub fn render_languages<W: Write>(
    registry: &LanguageRegistry,
    color_pref: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    let specs: Vec<_> = registry.iter().collect();
    if specs.is_empty() {
        writeln!(
            writer,
            "No languages installed. Run `bp lang list --available` or `bp lang add <name>`."
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    let color = color_pref.resolve();
    let mut table = new_buffer(color);
    write_dim(&mut table, "  language\torigin\tdisplay\textensions\n")?;

    for spec in specs {
        let origin = match spec.origin() {
            LanguageOrigin::Pack => "pack",
            LanguageOrigin::Config => "config",
        };

        write!(table, "  ").map_err(Error::Write)?;
        write_cyan(&mut table, spec.slug().as_str())?;
        write!(table, "\t{origin}\t{}\t", spec.display_name()).map_err(Error::Write)?;
        for (idx, ext) in spec.extensions().iter().enumerate() {
            if idx > 0 {
                write!(table, ", ").map_err(Error::Write)?;
            }
            write!(table, ".{ext}").map_err(Error::Write)?;
        }
        writeln!(table).map_err(Error::Write)?;
    }

    flush_aligned_table(&table, writer)
}

/// Render installed or catalog-available language packs for `bp lang list`.
pub fn render_pack_list<W: Write>(
    entries: &[PackEntryStatus],
    scope: PackListScope,
    color_pref: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    let color = color_pref.resolve();
    match scope {
        PackListScope::Installed => render_installed_pack_table(entries, color, writer),
        PackListScope::Available => render_available_pack_table(entries, color, writer),
    }
}

fn render_installed_pack_table<W: Write>(
    entries: &[PackEntryStatus],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if entries.is_empty() {
        writeln!(
            writer,
            "No language packs installed. Run `bp lang list --available` or `bp lang add <name>`."
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    let mut table = new_buffer(color);
    write_dim(&mut table, "  pack\tversion\textensions\tsource\n")?;
    let mut corrupt_entries = Vec::new();

    for entry in entries {
        match entry {
            PackEntryStatus::Healthy(pack) => {
                write!(table, "  ").map_err(Error::Write)?;
                write_cyan(&mut table, pack.name().as_str())?;
                write!(table, "\t{}\t", pack.version()).map_err(Error::Write)?;
                write_extensions(&mut table, pack.extensions())?;
                match pack.source() {
                    Some(source) => writeln!(table, "\t{source}"),
                    None => writeln!(table, "\tlocal"),
                }
                .map_err(Error::Write)?;
            }
            PackEntryStatus::Corrupt(corrupt) => {
                write!(table, "  ").map_err(Error::Write)?;
                write_cyan(&mut table, corrupt.name())?;
                writeln!(table, "\tcorrupt\t-\t{}", corrupt.path()).map_err(Error::Write)?;
                corrupt_entries.push(corrupt);
            }
        }
    }
    flush_aligned_table(&table, writer)?;

    for corrupt in corrupt_entries {
        writeln!(
            writer,
            "warning: pack `{}` is broken ({}); run `bp lang add --reinstall {}` or `bp lang remove {}`",
            corrupt.name(),
            corrupt.reason(),
            corrupt.name(),
            corrupt.name()
        )
        .map_err(Error::Write)?;
    }
    Ok(())
}

fn render_available_pack_table<W: Write>(
    entries: &[PackEntryStatus],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut table = new_buffer(color);
    write_dim(&mut table, "  pack\tstatus\textensions\tdescription\n")?;
    for pack in Catalog::embedded().packs() {
        let status = match entries.iter().find(|entry| match entry {
            PackEntryStatus::Healthy(summary) => summary.name().as_str() == pack.name(),
            PackEntryStatus::Corrupt(corrupt) => corrupt.name() == pack.name(),
        }) {
            Some(PackEntryStatus::Healthy(_)) => "installed",
            Some(PackEntryStatus::Corrupt(_)) => "corrupt",
            None => "available",
        };
        write!(table, "  ").map_err(Error::Write)?;
        write_cyan(&mut table, pack.name())?;
        write!(table, "\t{status}\t").map_err(Error::Write)?;
        write_extensions(&mut table, pack.extensions())?;
        writeln!(table, "\t{}", pack.description()).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
}

fn write_extensions(buf: &mut Buffer, extensions: &[String]) -> Result<(), Error> {
    for (idx, ext) in extensions.iter().enumerate() {
        if idx > 0 {
            write!(buf, ", ").map_err(Error::Write)?;
        }
        write!(buf, ".{ext}").map_err(Error::Write)?;
    }
    Ok(())
}

#[derive(Serialize)]
struct JsonEnvelope<'a> {
    schema_version: u32,
    overview: JsonOverview<'a>,
    complexity: JsonComplexity<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Vec<FileRow<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    functions: Option<Vec<&'a FunctionMetrics>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicates: Option<Vec<&'a DuplicateCluster>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    uninstalled_packs: &'a [UninstalledPackHint],
}

#[derive(Serialize)]
struct JsonOverview<'a> {
    functions: usize,
    files: usize,
    lines: usize,
    duplication: JsonDuplication,
    languages: &'a [crate::metrics::LanguageSummary],
}

#[derive(Serialize)]
struct JsonDuplication {
    clusters: usize,
    duplicated_lines: usize,
    duplication_pct: f64,
}

#[derive(Serialize)]
struct JsonComplexity<'a> {
    cognitive: &'a MetricSummary,
    cyclomatic: &'a MetricSummary,
    nesting: &'a MetricSummary,
    npath: &'a MetricSummary,
    exits: &'a MetricSummary,
}

#[derive(Serialize)]
struct FileRow<'a> {
    path: &'a Utf8Path,
    language: &'a str,
    functions: usize,
    lines: usize,
    code_lines: usize,
    comment_lines: usize,
    blank_lines: usize,
    total_cognitive: u64,
    max_cognitive: u64,
    max_cyclomatic: u64,
    max_nesting: u64,
    max_npath: String,
    max_exits: u64,
}

fn render_json<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let files = match options.view {
        ViewMode::Files => Some(build_file_rows(report, options)),
        ViewMode::Overview | ViewMode::Functions | ViewMode::Duplicates => None,
    };

    let functions = match options.view {
        ViewMode::Functions => {
            let mut list = report.sorted_functions(options.sort);
            if let Some(limit) = options.top {
                list.truncate(limit);
            }
            Some(list)
        }
        ViewMode::Overview | ViewMode::Files | ViewMode::Duplicates => None,
    };

    let duplicates = match options.view {
        ViewMode::Duplicates => {
            let mut list: Vec<&DuplicateCluster> = report.duplication().clusters().iter().collect();
            if let Some(limit) = options.top {
                list.truncate(limit);
            }
            Some(list)
        }
        ViewMode::Overview | ViewMode::Files | ViewMode::Functions => None,
    };

    let dup = report.duplication();
    let envelope = JsonEnvelope {
        schema_version: 2,
        overview: JsonOverview {
            functions: report.functions(),
            files: report.files(),
            lines: report.lines(),
            duplication: JsonDuplication {
                clusters: dup.clusters_count(),
                duplicated_lines: dup.duplicated_lines(),
                duplication_pct: dup.duplication_pct(),
            },
            languages: report.languages(),
        },
        complexity: JsonComplexity {
            cognitive: report.cognitive(),
            cyclomatic: report.cyclomatic(),
            nesting: report.nesting(),
            npath: report.npath(),
            exits: report.exits(),
        },
        files,
        functions,
        duplicates,
        uninstalled_packs: report.uninstalled_packs(),
    };

    serde_json::to_writer_pretty(&mut *writer, &envelope)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}

fn render_overview<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if report.files() == 0 && !report.uninstalled_packs().is_empty() {
        return render_no_packs_suggestion(report.uninstalled_packs(), color, writer);
    }

    render_overview_counts(report, color, writer)?;
    render_language_breakdown(report, color, writer)?;
    render_complexity_table(report, color, writer)?;

    writeln!(writer).map_err(Error::Write)?;
    let mut hint = new_buffer(color);
    write_dim(
        &mut hint,
        "More detail: --files, --functions, --duplicates [PATHS...], --json, or bp diff [REF]\n",
    )?;
    writer.write_all(hint.as_slice()).map_err(Error::Write)?;

    if !report.uninstalled_packs().is_empty() {
        render_skipped_packs_hint(report.uninstalled_packs(), color, writer)?;
    }
    Ok(())
}

fn render_no_packs_suggestion<W: Write>(
    hints: &[UninstalledPackHint],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    writeln!(
        writer,
        "No language packs installed for files found in this directory:"
    )
    .map_err(Error::Write)?;

    let mut table = new_buffer(color);
    for hint in hints {
        let noun = if hint.files() == 1 { "file" } else { "files" };
        write!(table, "  ").map_err(Error::Write)?;
        write_cyan(&mut table, hint.pack())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, hint.files())?;
        write!(table, " {noun}\t(").map_err(Error::Write)?;
        write_extensions(&mut table, hint.extensions())?;
        writeln!(table, ")").map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)?;

    let install_args = hints
        .iter()
        .map(UninstalledPackHint::pack)
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(writer, "\nInstall with:\n  bp lang add {install_args}").map_err(Error::Write)?;
    Ok(())
}

fn render_skipped_packs_hint<W: Write>(
    hints: &[UninstalledPackHint],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let summary = hints
        .iter()
        .map(|hint| format!("{} {}", hint.files(), hint.display()))
        .collect::<Vec<_>>()
        .join(", ");
    let install_args = hints
        .iter()
        .map(UninstalledPackHint::pack)
        .collect::<Vec<_>>()
        .join(" ");

    let total_files: usize = hints.iter().map(UninstalledPackHint::files).sum();
    let noun = if total_files == 1 { "file" } else { "files" };

    let mut buf = new_buffer(color);
    write_dim(
        &mut buf,
        &format!(
            "Skipped {summary} {noun} (no pack installed — run: bp lang add {install_args})\n"
        ),
    )?;
    writer.write_all(buf.as_slice()).map_err(Error::Write)?;
    Ok(())
}

fn render_overview_counts<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut header = new_buffer(color);
    write_heading(&mut header, "Overview\n")?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let mut table = new_buffer(color);
    let counts = [
        ("functions", report.functions()),
        ("files", report.files()),
        ("lines", report.lines()),
    ];
    for (label, value) in counts {
        write!(table, "  {label}\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, value)?;
        writeln!(table).map_err(Error::Write)?;
    }

    let dup = report.duplication();
    write!(table, "  duplicates\t").map_err(Error::Write)?;
    if dup.clusters_count() == 0 {
        writeln!(table, "0").map_err(Error::Write)?;
    } else {
        let cluster_noun = if dup.clusters_count() == 1 {
            "cluster"
        } else {
            "clusters"
        };
        let line_noun = if dup.duplicated_lines() == 1 {
            "line"
        } else {
            "lines"
        };
        write_commas_usize(&mut table, dup.clusters_count())?;
        write!(table, " {cluster_noun} (").map_err(Error::Write)?;
        write_commas_usize(&mut table, dup.duplicated_lines())?;
        writeln!(table, " {line_noun}, {:.1}%)", dup.duplication_pct()).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
}

fn render_language_breakdown<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if report.languages().len() <= 1 {
        return Ok(());
    }
    writeln!(writer).map_err(Error::Write)?;

    let mut table = new_buffer(color);
    write_dim(&mut table, "  language\tfiles\tfns\tlines\n")?;
    for lang in report.languages() {
        write!(table, "  {}\t", lang.display_name()).map_err(Error::Write)?;
        write_commas_usize(&mut table, lang.files())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, lang.functions())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, lang.lines())?;
        writeln!(table).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
}

fn render_complexity_table<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    writeln!(writer).map_err(Error::Write)?;
    let mut header = new_buffer(color);
    write_heading(&mut header, "Complexity\n")?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let rows = [
        ("cognitive", report.cognitive()),
        ("cyclomatic", report.cyclomatic()),
        ("nesting", report.nesting()),
        ("npath", report.npath()),
        ("exits", report.exits()),
    ];

    let mut table = new_buffer(color);
    write_dim(&mut table, "  \ttotal\tavg\tmax\tworst\t\n")?;

    for (label, summary) in rows {
        write!(table, "  {label}\t").map_err(Error::Write)?;
        match summary.total() {
            Some(total) => write_commas_u64(&mut table, total)?,
            None => write!(table, "-").map_err(Error::Write)?,
        }
        write!(table, "\t").map_err(Error::Write)?;
        write_avg(&mut table, summary.avg())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_big_decimal(&mut table, summary.max())?;
        write!(table, "\t").map_err(Error::Write)?;

        match summary.worst() {
            Some(worst) => {
                write_cyan(&mut table, worst.name())?;
                write!(table, "\t").map_err(Error::Write)?;
                write_dim_location(&mut table, worst.file(), worst.line())?;
            }
            None => {
                writeln!(table, "-\t").map_err(Error::Write)?;
            }
        }
    }

    flush_aligned_table(&table, writer)
}

fn render_files<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let rows = build_file_rows(report, options);
    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tcyc\tnest\tnpath\texits\tfns\tlines\tfile\n",
    )?;

    for row in rows {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cognitive)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cyclomatic)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_nesting)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_big_decimal(&mut table, &row.max_npath)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_exits)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.functions)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.lines)?;
        writeln!(table, "\t{}", row.path).map_err(Error::Write)?;
    }

    flush_aligned_table(&table, writer)
}

fn render_functions<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut funcs = report.sorted_functions(options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }

    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tcyc\tnest\tnpath\texits\tlines\tfunction\tlocation\n",
    )?;

    for func in funcs {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, func.cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, func.cyclomatic())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, func.nesting())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_big_npath(&mut table, func.npath())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, func.exits())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, func.lines())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_cyan(&mut table, func.name())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_dim_location(&mut table, func.file(), func.line())?;
    }

    flush_aligned_table(&table, writer)
}

fn render_duplicates<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let clusters = report.duplication().clusters();
    if clusters.is_empty() {
        writeln!(writer, "No duplicate blocks found.").map_err(Error::Write)?;
        return Ok(());
    }
    let slice = match options.top {
        Some(limit) => &clusters[..limit.min(clusters.len())],
        None => clusters,
    };
    render_duplicate_clusters(slice, color, writer)
}

fn render_duplicate_clusters<W: Write>(
    clusters: &[DuplicateCluster],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut buf = new_buffer(color);
    for (idx, cluster) in clusters.iter().enumerate() {
        if idx > 0 {
            writeln!(buf).map_err(Error::Write)?;
        }
        let line_noun = if cluster.lines() == 1 {
            "line"
        } else {
            "lines"
        };
        write!(buf, "  ").map_err(Error::Write)?;
        write_cyan(&mut buf, &format!("{}x", cluster.occurrences().len()))?;
        write!(buf, "  ").map_err(Error::Write)?;
        write_commas_usize(&mut buf, cluster.tokens())?;
        write!(buf, " tokens  ").map_err(Error::Write)?;
        write_commas_usize(&mut buf, cluster.lines())?;
        write!(buf, " {line_noun}  ").map_err(Error::Write)?;
        write_dim(&mut buf, &format!("({})\n", cluster.language_display()))?;

        for occ in cluster.occurrences() {
            write!(buf, "      ").map_err(Error::Write)?;
            write_dim(
                &mut buf,
                &format!("{}:{}-{}\n", occ.file(), occ.start_line(), occ.end_line()),
            )?;
        }
    }
    writer.write_all(buf.as_slice()).map_err(Error::Write)
}

fn build_file_rows(report: &RepoReport, options: RenderOptions) -> Vec<FileRow<'_>> {
    let mut rows: Vec<(FileRow<'_>, BigUint)> = report
        .file_metrics()
        .iter()
        .map(summarize_file_row)
        .collect();

    rows.sort_by(|(a, a_npath), (b, b_npath)| {
        let primary = match options.sort {
            MetricKind::Cognitive => b.max_cognitive.cmp(&a.max_cognitive),
            MetricKind::Cyclomatic => b.max_cyclomatic.cmp(&a.max_cyclomatic),
            MetricKind::Nesting => b.max_nesting.cmp(&a.max_nesting),
            MetricKind::NPath => b_npath.cmp(a_npath),
            MetricKind::Exits => b.max_exits.cmp(&a.max_exits),
            MetricKind::Lines => b.lines.cmp(&a.lines),
        };
        primary
            .then_with(|| b.total_cognitive.cmp(&a.total_cognitive))
            .then_with(|| a.path.cmp(b.path))
    });

    if let Some(limit) = options.top {
        rows.truncate(limit);
    }

    rows.into_iter().map(|(row, _)| row).collect()
}

fn summarize_file_row(file: &FileMetrics) -> (FileRow<'_>, BigUint) {
    let mut fn_count = 0usize;
    let mut total_cog = 0u64;
    let mut max_cog = 0u64;
    let mut max_cyc = 0u64;
    let mut max_nest = 0u64;
    let mut max_npath = BigUint::from(0u8);
    let mut max_exits = 0u64;

    for func in file.functions() {
        fn_count += 1;
        total_cog = total_cog.saturating_add(func.cognitive());
        max_cog = max_cog.max(func.cognitive());
        max_cyc = max_cyc.max(func.cyclomatic());
        max_nest = max_nest.max(func.nesting());
        if func.npath() > &max_npath {
            max_npath.clone_from(func.npath());
        }
        max_exits = max_exits.max(func.exits());
    }

    let row = FileRow {
        path: file.path(),
        language: file.language(),
        functions: fn_count,
        lines: file.lines(),
        code_lines: file.code_lines(),
        comment_lines: file.comment_lines(),
        blank_lines: file.blank_lines(),
        total_cognitive: total_cog,
        max_cognitive: max_cog,
        max_cyclomatic: max_cyc,
        max_nesting: max_nest,
        max_npath: max_npath.to_string(),
        max_exits,
    };
    (row, max_npath)
}

#[derive(Serialize)]
struct DiffJsonEnvelope<'a> {
    schema_version: u32,
    base_ref: &'a str,
    summary: &'a crate::diff::DiffSummary,
    functions: Vec<&'a FunctionDiff>,
    duplicates: Vec<&'a DuplicateCluster>,
}

fn render_diff_json<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let mut funcs = report.sorted_functions(options.sort);
    let mut duplicates: Vec<&DuplicateCluster> = report.duplicates().iter().collect();
    if let Some(limit) = options.top {
        funcs.truncate(limit);
        duplicates.truncate(limit);
    }
    let envelope = DiffJsonEnvelope {
        schema_version: 1,
        base_ref: report.base_ref(),
        summary: report.summary(),
        functions: funcs,
        duplicates,
    };
    serde_json::to_writer_pretty(&mut *writer, &envelope)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}

fn render_diff_text<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let summary = report.summary();
    let total_fns = summary.added() + summary.changed() + summary.removed();
    let dupes = report.duplicates();
    if total_fns == 0 && dupes.is_empty() {
        writeln!(
            writer,
            "Diff vs {}: no complexity or duplication changes.",
            report.base_ref()
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    if total_fns > 0 {
        render_diff_functions(report, total_fns, options, color, writer)?;
    }

    if !dupes.is_empty() {
        let position = if total_fns > 0 {
            DiffSectionPosition::AfterFunctions
        } else {
            DiffSectionPosition::Standalone
        };
        render_diff_duplicates(
            report.base_ref(),
            dupes,
            position,
            options.top,
            color,
            writer,
        )?;
    }

    Ok(())
}

fn render_diff_functions<W: Write>(
    report: &DiffReport,
    total_fns: usize,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let summary = report.summary();
    let mut header = new_buffer(color);
    write_heading_fmt(
        &mut header,
        format_args!(
            "Diff vs {} ({} files, {} functions)\n",
            report.base_ref(),
            summary.files_changed(),
            total_fns,
        ),
    )?;
    writeln!(
        header,
        "  added: {} · changed: {} · removed: {}",
        summary.added(),
        summary.changed(),
        summary.removed(),
    )
    .map_err(Error::Write)?;
    write!(
        header,
        "  cognitive: +{} / -{} (net ",
        summary.cognitive_added(),
        summary.cognitive_removed(),
    )
    .map_err(Error::Write)?;
    write_signed_delta(&mut header, summary.cognitive_net())?;
    write!(
        header,
        ")   cyclomatic: +{} / -{} (net ",
        summary.cyclomatic_added(),
        summary.cyclomatic_removed(),
    )
    .map_err(Error::Write)?;
    write_signed_delta(&mut header, summary.cyclomatic_net())?;
    writeln!(header, ")\n").map_err(Error::Write)?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let mut funcs = report.sorted_functions(options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }

    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  status\tcog\tcyc\tnest\tnpath\tlines\tfunction\tlocation\n",
    )?;
    for diff in funcs {
        write_diff_row(&mut table, diff)?;
    }
    flush_aligned_table(&table, writer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffSectionPosition {
    Standalone,
    AfterFunctions,
}

fn render_diff_duplicates<W: Write>(
    base_ref: &str,
    dupes: &[DuplicateCluster],
    position: DiffSectionPosition,
    top: Option<usize>,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut heading = new_buffer(color);
    match position {
        DiffSectionPosition::Standalone => {
            write_heading_fmt(
                &mut heading,
                format_args!("Diff vs {base_ref} — Duplicates introduced\n"),
            )?;
        }
        DiffSectionPosition::AfterFunctions => {
            writeln!(writer).map_err(Error::Write)?;
            write_heading(&mut heading, "Duplicates introduced\n")?;
        }
    }
    writer.write_all(heading.as_slice()).map_err(Error::Write)?;
    let slice = match top {
        Some(limit) => &dupes[..limit.min(dupes.len())],
        None => dupes,
    };
    render_duplicate_clusters(slice, color, writer)
}

fn write_diff_row(table: &mut Buffer, diff: &FunctionDiff) -> Result<(), Error> {
    let change = diff.change();
    write!(table, "  {}\t", change.label()).map_err(Error::Write)?;
    write_u64_diff_cell(
        table,
        change,
        MetricSnapshot::cognitive,
        diff.cognitive_delta(),
    )?;
    write!(table, "\t").map_err(Error::Write)?;
    write_u64_diff_cell(
        table,
        change,
        MetricSnapshot::cyclomatic,
        diff.cyclomatic_delta(),
    )?;
    write!(table, "\t").map_err(Error::Write)?;
    write_u64_diff_cell(table, change, MetricSnapshot::nesting, diff.nesting_delta())?;
    write!(table, "\t").map_err(Error::Write)?;
    write_npath_diff_cell(table, change)?;
    write!(table, "\t").map_err(Error::Write)?;
    write_lines_diff_cell(table, change)?;
    write!(table, "\t").map_err(Error::Write)?;
    write_cyan(table, diff.name())?;
    write!(table, "\t").map_err(Error::Write)?;
    write_dim_location(table, diff.file(), diff.display_line())?;
    Ok(())
}

fn new_buffer(color: ResolvedColor) -> Buffer {
    match color {
        ResolvedColor::Ansi => Buffer::ansi(),
        ResolvedColor::Plain => Buffer::no_color(),
    }
}

fn flush_aligned_table<W: Write>(buffer: &Buffer, writer: &mut W) -> Result<(), Error> {
    let raw = buffer.as_slice();
    let mut tw = TabWriter::new(Vec::with_capacity(raw.len() + raw.len() / 4))
        .padding(2)
        .ansi(true);
    tw.write_all(raw).map_err(Error::Write)?;
    tw.flush().map_err(Error::Write)?;
    let aligned = tw
        .into_inner()
        .map_err(|err| Error::Write(std::io::Error::new(err.error().kind(), err.to_string())))?;
    writer.write_all(&aligned).map_err(Error::Write)?;
    Ok(())
}

fn write_heading(buf: &mut Buffer, text: &str) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Magenta)).set_bold(true);
    write_styled(buf, &spec, text)
}

fn write_heading_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Magenta)).set_bold(true);
    write_styled_fmt(buf, &spec, args)
}

fn write_cyan(buf: &mut Buffer, text: &str) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Cyan));
    write_styled(buf, &spec, text)
}

fn write_dim(buf: &mut Buffer, text: &str) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_dimmed(true);
    write_styled(buf, &spec, text)
}

fn write_dim_location(buf: &mut Buffer, file: &Utf8Path, line: usize) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_dimmed(true);
    write_styled_fmt(buf, &spec, format_args!("{file}:{line}\n"))
}

fn write_signed_delta(buf: &mut Buffer, delta: i128) -> Result<(), Error> {
    let sign = if delta > 0 { "+" } else { "" };
    write_delta_fmt(buf, delta, format_args!("{sign}{delta}"))
}

fn write_u64_diff_cell(
    buf: &mut Buffer,
    change: &FunctionChange,
    metric: fn(&MetricSnapshot) -> u64,
    delta: i128,
) -> Result<(), Error> {
    match change {
        FunctionChange::Added { after } => {
            write_delta_fmt(buf, delta, format_args!("+{}", metric(after)))
        }
        FunctionChange::Removed { before } => {
            write_delta_fmt(buf, delta, format_args!("-{}", metric(before)))
        }
        FunctionChange::Changed { before, after } => {
            let (b, a) = (metric(before), metric(after));
            if b == a {
                write!(buf, "{a}").map_err(Error::Write)
            } else {
                let sign = if delta > 0 { "+" } else { "" };
                write_delta_fmt(buf, delta, format_args!("{b}->{a} ({sign}{delta})"))
            }
        }
    }
}

fn write_npath_diff_cell(buf: &mut Buffer, change: &FunctionChange) -> Result<(), Error> {
    match change {
        FunctionChange::Added { after } => {
            write!(buf, "+").map_err(Error::Write)?;
            write_big_npath(buf, after.npath())
        }
        FunctionChange::Removed { before } => {
            write!(buf, "-").map_err(Error::Write)?;
            write_big_npath(buf, before.npath())
        }
        FunctionChange::Changed { before, after } if before.npath() == after.npath() => {
            write_big_npath(buf, after.npath())
        }
        FunctionChange::Changed { before, after } => {
            write_big_npath(buf, before.npath())?;
            write!(buf, "->").map_err(Error::Write)?;
            write_big_npath(buf, after.npath())
        }
    }
}

fn write_lines_diff_cell(buf: &mut Buffer, change: &FunctionChange) -> Result<(), Error> {
    match change {
        FunctionChange::Added { after } => write!(buf, "+{}", after.lines()),
        FunctionChange::Removed { before } => write!(buf, "-{}", before.lines()),
        FunctionChange::Changed { before, after } if before.lines() == after.lines() => {
            write!(buf, "{}", after.lines())
        }
        FunctionChange::Changed { before, after } => {
            write!(buf, "{}->{}", before.lines(), after.lines())
        }
    }
    .map_err(Error::Write)
}

fn write_delta_fmt(buf: &mut Buffer, delta: i128, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    match delta.cmp(&0) {
        Ordering::Greater => {
            spec.set_fg(Some(Color::Red));
            write_styled_fmt(buf, &spec, args)
        }
        Ordering::Less => {
            spec.set_fg(Some(Color::Green));
            write_styled_fmt(buf, &spec, args)
        }
        Ordering::Equal => buf.write_fmt(args).map_err(Error::Write),
    }
}

fn write_styled(buf: &mut Buffer, spec: &ColorSpec, text: &str) -> Result<(), Error> {
    buf.set_color(spec).map_err(Error::Write)?;
    buf.write_all(text.as_bytes()).map_err(Error::Write)?;
    buf.reset().map_err(Error::Write)?;
    Ok(())
}

fn write_styled_fmt(
    buf: &mut Buffer,
    spec: &ColorSpec,
    args: fmt::Arguments<'_>,
) -> Result<(), Error> {
    buf.set_color(spec).map_err(Error::Write)?;
    buf.write_fmt(args).map_err(Error::Write)?;
    buf.reset().map_err(Error::Write)?;
    Ok(())
}

fn write_avg(buf: &mut Buffer, value: f64) -> Result<(), Error> {
    if !value.is_finite() {
        buf.write_all(b"inf").map_err(Error::Write)?;
    } else if value >= 100.0 {
        // Round, then group digits the same way as the `max` column.
        write_big_decimal(buf, &format!("{value:.0}"))?;
    } else {
        write!(buf, "{value:.1}").map_err(Error::Write)?;
    }
    Ok(())
}

/// Format a `u64` with thousands commas using a stack buffer (zero heap allocations).
fn write_commas_u64(buf: &mut Buffer, mut value: u64) -> Result<(), Error> {
    // Max `u64` with commas is `18,446,744,073,709,551,615` (26 bytes).
    let mut scratch = [0u8; 26];
    let mut pos = scratch.len();
    let mut group = 0u8;

    loop {
        if group == 3 {
            pos -= 1;
            scratch[pos] = b',';
            group = 0;
        }
        pos -= 1;
        scratch[pos] = b'0' + u8::try_from(value % 10).unwrap_or(0);
        value /= 10;
        group += 1;
        if value == 0 {
            break;
        }
    }

    buf.write_all(&scratch[pos..]).map_err(Error::Write)?;
    Ok(())
}

fn write_commas_usize(buf: &mut Buffer, value: usize) -> Result<(), Error> {
    if let Ok(small) = u64::try_from(value) {
        write_commas_u64(buf, small)
    } else {
        write!(buf, "{value}").map_err(Error::Write)
    }
}

fn write_big_npath(buf: &mut Buffer, value: &BigUint) -> Result<(), Error> {
    if let Ok(small) = u64::try_from(value)
        && small <= 999_999_999
    {
        return write_commas_u64(buf, small);
    }
    let digits = value.to_string();
    write_big_decimal(buf, &digits)
}

fn write_big_decimal(buf: &mut Buffer, digits: &str) -> Result<(), Error> {
    if digits.len() > 9 {
        let first = digits.get(0..1).unwrap_or("0");
        let second = digits.get(1..2).unwrap_or("0");
        let exp = digits.len().saturating_sub(1);
        write!(buf, "{first}.{second}e{exp}").map_err(Error::Write)?;
        return Ok(());
    }

    let bytes = digits.as_bytes();
    let len = bytes.len();
    for (idx, &byte) in bytes.iter().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            buf.write_all(b",").map_err(Error::Write)?;
        }
        buf.write_all(&[byte]).map_err(Error::Write)?;
    }
    Ok(())
}
