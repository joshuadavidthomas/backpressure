use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::IsTerminal;
use std::io::Write;
use std::num::NonZeroUsize;

use camino::Utf8Component;
use camino::Utf8Path;
use num_bigint::BigUint;
use rustc_hash::FxHashMap;
use serde::Serialize;
use tabwriter::TabWriter;
use termcolor::Buffer;
use termcolor::Color;
use termcolor::ColorSpec;
use termcolor::WriteColor;

use crate::churn::FileHotspot;
use crate::churn::HOTSPOT_SCORE_FORMULA;
use crate::churn::HotspotSort;
use crate::churn::HotspotsReport;
use crate::diff::DiffRange;
use crate::diff::DiffReport;
use crate::diff::FunctionChange;
use crate::diff::FunctionDiff;
use crate::diff::MetricSnapshot;
use crate::dupes::DuplicateCluster;
use crate::dupes::DuplicateSort;
use crate::dupes::FirstLine;
use crate::error::Error;
use crate::explain::Contributor;
use crate::explain::FileExplanation;
use crate::explain::FunctionExplanation;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::metrics::FileMetrics;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::MetricSummary;
use crate::metrics::RepoReport;
use crate::metrics::UninstalledPackHint;
use crate::metrics::nearest_rank;
use crate::pack::Catalog;
use crate::pack::PackEntryStatus;
use crate::query::count_merged_rows;

/// Default directory component depth for `bp report --dirs`.
pub const DEFAULT_DIR_DEPTH: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1);

const DEFAULT_METRIC_TOP: usize = 20;

/// Which report view to render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Overview,
    Files,
    Functions,
    Dirs,
    Duplicates,
    Metric(MetricKind),
}

/// Minimum-threshold filters applied to `--functions`, `--files`, and `--metric` views.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetricFilters {
    cognitive: Option<u64>,
    cyclomatic: Option<u64>,
    nesting: Option<u64>,
    exits: Option<u64>,
    lines: Option<usize>,
}

impl MetricFilters {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            cognitive: None,
            cyclomatic: None,
            nesting: None,
            exits: None,
            lines: None,
        }
    }

    #[must_use]
    pub const fn with_min_cognitive(mut self, min: u64) -> Self {
        self.cognitive = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_cyclomatic(mut self, min: u64) -> Self {
        self.cyclomatic = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_nesting(mut self, min: u64) -> Self {
        self.nesting = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_exits(mut self, min: u64) -> Self {
        self.exits = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_lines(mut self, min: usize) -> Self {
        self.lines = Some(min);
        self
    }

    /// True when no threshold filter is active.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.cognitive.is_none()
            && self.cyclomatic.is_none()
            && self.nesting.is_none()
            && self.exits.is_none()
            && self.lines.is_none()
    }

    /// True when `func` satisfies every configured minimum threshold (inclusive `>=`).
    #[must_use]
    pub const fn matches_function(&self, func: &FunctionMetrics) -> bool {
        if let Some(min) = self.cognitive
            && func.cognitive() < min
        {
            return false;
        }
        if let Some(min) = self.cyclomatic
            && func.cyclomatic() < min
        {
            return false;
        }
        if let Some(min) = self.nesting
            && func.nesting() < min
        {
            return false;
        }
        if let Some(min) = self.exits
            && func.exits() < min
        {
            return false;
        }
        if let Some(min) = self.lines
            && func.lines() < min
        {
            return false;
        }
        true
    }

    /// True when `file` matches these filters in `--files` view.
    ///
    /// When only `--min-lines` is set, compares against the file's total line count.
    /// When any complexity threshold is set, keeps files containing at least one function
    /// matching all configured thresholds.
    #[must_use]
    pub fn matches_file(&self, file: &FileMetrics) -> bool {
        if self.is_empty() {
            return true;
        }
        let has_complexity_filter = self.cognitive.is_some()
            || self.cyclomatic.is_some()
            || self.nesting.is_some()
            || self.exits.is_some();
        if !has_complexity_filter {
            return self.lines.is_none_or(|min| file.lines() >= min);
        }
        file.functions()
            .iter()
            .any(|func| self.matches_function(func))
    }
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

/// Whether duplicate cluster listings include a lazily read code preview snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnippetMode {
    Hidden,
    Preview,
}

/// Layout for `bp report --duplicates` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateLayout {
    Clusters,
    ByFile,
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
    dir_depth: NonZeroUsize,
    filters: MetricFilters,
    snippet: SnippetMode,
    duplicate_sort: DuplicateSort,
    duplicate_layout: DuplicateLayout,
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
            dir_depth: DEFAULT_DIR_DEPTH,
            filters: MetricFilters::new(),
            snippet: SnippetMode::Hidden,
            duplicate_sort: DuplicateSort::Impact,
            duplicate_layout: DuplicateLayout::Clusters,
        }
    }

    #[must_use]
    pub const fn with_color(mut self, color: ColorPreference) -> Self {
        self.color = color;
        self
    }

    #[must_use]
    pub const fn with_dir_depth(mut self, depth: NonZeroUsize) -> Self {
        self.dir_depth = depth;
        self
    }

    #[must_use]
    pub const fn with_filters(mut self, filters: MetricFilters) -> Self {
        self.filters = filters;
        self
    }

    #[must_use]
    pub const fn with_snippet(mut self, snippet: SnippetMode) -> Self {
        self.snippet = snippet;
        self
    }

    #[must_use]
    pub const fn with_duplicate_sort(mut self, duplicate_sort: DuplicateSort) -> Self {
        self.duplicate_sort = duplicate_sort;
        self
    }

    #[must_use]
    pub const fn with_duplicate_layout(mut self, duplicate_layout: DuplicateLayout) -> Self {
        self.duplicate_layout = duplicate_layout;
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
                ViewMode::Dirs => render_dirs(report, options, color, writer),
                ViewMode::Duplicates => render_duplicates(report, options, color, writer),
                ViewMode::Metric(metric) => render_metric(report, metric, options, color, writer),
            }
        }
    }
}

/// Rendering options for `bp hotspots`.
#[derive(Debug, Clone, Copy)]
pub struct HotspotsRenderOptions {
    format: OutputFormat,
    sort: HotspotSort,
    top: Option<usize>,
    color: ColorPreference,
}

impl HotspotsRenderOptions {
    #[must_use]
    pub const fn new(format: OutputFormat, sort: HotspotSort, top: Option<usize>) -> Self {
        Self {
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

/// Render a `bp explain` attribution report into `writer` as aligned text or structured JSON.
pub fn render_explain<W: Write>(
    explanation: &FileExplanation,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_explain_json(explanation, options, writer),
        OutputFormat::Text => {
            render_explain_text(explanation, options, options.color.resolve(), writer)
        }
    }
}

/// Render a `bp hotspots` report into `writer` as an aligned table or structured JSON.
pub fn render_hotspots<W: Write>(
    report: &HotspotsReport,
    options: HotspotsRenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_hotspots_json(report, options, writer),
        OutputFormat::Text => {
            render_hotspots_text(report, options, options.color.resolve(), writer)
        }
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
    dirs: Option<Vec<DirRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicates: Option<Vec<&'a DuplicateCluster>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metric: Option<JsonMetricView<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicate_files: Option<Vec<DuplicateFileRow<'a>>>,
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

#[derive(Serialize)]
struct DirRow {
    dir: String,
    files: usize,
    functions: usize,
    lines: usize,
    total_cognitive: u64,
    max_cognitive: u64,
    total_cyclomatic: u64,
    max_cyclomatic: u64,
    max_nesting: u64,
    duplicated_lines: usize,
    duplication_pct: f64,
}

#[derive(Serialize)]
struct MetricBand {
    label: &'static str,
    count: usize,
    pct: f64,
}

#[derive(Serialize)]
struct JsonMetricView<'a> {
    metric: &'static str,
    count: usize,
    p50: Option<String>,
    p75: Option<String>,
    p90: Option<String>,
    p95: Option<String>,
    p99: Option<String>,
    max: Option<String>,
    bands: Vec<MetricBand>,
    functions: Vec<&'a FunctionMetrics>,
}

#[derive(Serialize)]
struct DuplicateFileRow<'a> {
    path: &'a Utf8Path,
    duplicated_lines: usize,
    lines: usize,
    duplication_pct: f64,
    clusters: usize,
}

fn render_json<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let files = match options.view {
        ViewMode::Files => Some(build_file_rows(report, options)),
        ViewMode::Overview
        | ViewMode::Functions
        | ViewMode::Dirs
        | ViewMode::Duplicates
        | ViewMode::Metric(_) => None,
    };

    let functions = match options.view {
        ViewMode::Functions => Some(filtered_sorted_functions(report, options.sort, options)),
        ViewMode::Overview
        | ViewMode::Files
        | ViewMode::Dirs
        | ViewMode::Duplicates
        | ViewMode::Metric(_) => None,
    };

    let dirs = match options.view {
        ViewMode::Dirs => Some(build_dir_rows(report, options)),
        ViewMode::Overview
        | ViewMode::Files
        | ViewMode::Functions
        | ViewMode::Duplicates
        | ViewMode::Metric(_) => None,
    };

    let (duplicates, duplicate_files) = match (options.view, options.duplicate_layout) {
        (ViewMode::Duplicates, DuplicateLayout::Clusters) => {
            let mut list = report.duplication().sorted_clusters(options.duplicate_sort);
            if let Some(limit) = options.top {
                list.truncate(limit);
            }
            (Some(list), None)
        }
        (ViewMode::Duplicates, DuplicateLayout::ByFile) => {
            (None, Some(build_duplicate_file_rows(report, options.top)))
        }
        (
            ViewMode::Overview
            | ViewMode::Files
            | ViewMode::Functions
            | ViewMode::Dirs
            | ViewMode::Metric(_),
            DuplicateLayout::Clusters | DuplicateLayout::ByFile,
        ) => (None, None),
    };

    let metric = match options.view {
        ViewMode::Metric(kind) => Some(build_metric_view(report, kind, options)),
        ViewMode::Overview
        | ViewMode::Files
        | ViewMode::Functions
        | ViewMode::Dirs
        | ViewMode::Duplicates => None,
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
        dirs,
        duplicates,
        metric,
        duplicate_files,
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
        "More detail: --dirs, --files, --functions, --metric <METRIC>, --duplicates [PATHS...], --json, or bp diff [REF]\n",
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
    write_dim(
        &mut table,
        "  language\tfiles\tfns\tlines\tavg cog\tmax cog\tdup%\n",
    )?;
    for lang in report.languages() {
        write!(table, "  {}\t", lang.display_name()).map_err(Error::Write)?;
        write_commas_usize(&mut table, lang.files())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, lang.functions())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, lang.lines())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_avg(&mut table, lang.avg_cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, lang.max_cognitive())?;
        writeln!(table, "\t{:.1}%", lang.duplication_pct()).map_err(Error::Write)?;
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
    write_dim(&mut table, "  \ttotal\tavg\tp50\tp95\tmax\tworst\t\n")?;

    for (label, summary) in rows {
        write!(table, "  {label}\t").map_err(Error::Write)?;
        match summary.total() {
            Some(total) => write_commas_u64(&mut table, total)?,
            None => write!(table, "-").map_err(Error::Write)?,
        }
        write!(table, "\t").map_err(Error::Write)?;
        match summary.avg() {
            Some(avg) => write_avg(&mut table, avg)?,
            None => write!(table, "-").map_err(Error::Write)?,
        }
        write!(table, "\t").map_err(Error::Write)?;
        write_optional_big_decimal(&mut table, summary.p50())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_optional_big_decimal(&mut table, summary.p95())?;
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
    let funcs = filtered_sorted_functions(report, options.sort, options);
    render_function_table(&funcs, color, writer)
}

fn render_function_table<W: Write>(
    funcs: &[&FunctionMetrics],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tcyc\tnest\tnpath\texits\tlines\tfunction\tlocation\n",
    )?;

    for &func in funcs {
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

fn render_dirs<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let rows = build_dir_rows(report, options);
    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tmax cog\tcyc\tmax cyc\tnest\tdup\tdup%\tfiles\tfns\tlines\tdir\n",
    )?;

    for row in rows {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.total_cognitive)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cognitive)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.total_cyclomatic)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cyclomatic)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_nesting)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.duplicated_lines)?;
        write!(table, "\t{:.1}%\t", row.duplication_pct).map_err(Error::Write)?;
        write_commas_usize(&mut table, row.files)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.functions)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.lines)?;
        writeln!(table, "\t{}", row.dir).map_err(Error::Write)?;
    }

    flush_aligned_table(&table, writer)
}

fn render_metric<W: Write>(
    report: &RepoReport,
    metric: MetricKind,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let view = build_metric_view(report, metric, options);

    let mut header = new_buffer(color);
    let fn_noun = if view.count == 1 {
        "function"
    } else {
        "functions"
    };
    write_heading_fmt(
        &mut header,
        format_args!(
            "Metric: {} ({} {fn_noun})\n",
            view.metric,
            Commas::usize(view.count)
        ),
    )?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let mut dist = new_buffer(color);
    write_dim(&mut dist, "  p50\tp75\tp90\tp95\tp99\tmax\n")?;
    write!(dist, "  ").map_err(Error::Write)?;
    write_optional_big_decimal(&mut dist, view.p50.as_deref())?;
    write!(dist, "\t").map_err(Error::Write)?;
    write_optional_big_decimal(&mut dist, view.p75.as_deref())?;
    write!(dist, "\t").map_err(Error::Write)?;
    write_optional_big_decimal(&mut dist, view.p90.as_deref())?;
    write!(dist, "\t").map_err(Error::Write)?;
    write_optional_big_decimal(&mut dist, view.p95.as_deref())?;
    write!(dist, "\t").map_err(Error::Write)?;
    write_optional_big_decimal(&mut dist, view.p99.as_deref())?;
    write!(dist, "\t").map_err(Error::Write)?;
    write_optional_big_decimal(&mut dist, view.max.as_deref())?;
    writeln!(dist).map_err(Error::Write)?;
    flush_aligned_table(&dist, writer)?;

    writeln!(writer).map_err(Error::Write)?;
    let mut bands_heading = new_buffer(color);
    write_heading(&mut bands_heading, "Bands\n")?;
    writer
        .write_all(bands_heading.as_slice())
        .map_err(Error::Write)?;

    let mut bands_table = new_buffer(color);
    for band in &view.bands {
        write!(bands_table, "  {}\t", band.label).map_err(Error::Write)?;
        write_commas_usize(&mut bands_table, band.count)?;
        writeln!(bands_table, "\t{:.1}%", band.pct).map_err(Error::Write)?;
    }
    flush_aligned_table(&bands_table, writer)?;

    writeln!(writer).map_err(Error::Write)?;
    if view.functions.is_empty() {
        writeln!(writer, "No matching functions.").map_err(Error::Write)?;
        return Ok(());
    }

    let mut worst_heading = new_buffer(color);
    if view.functions.len() < view.count {
        write_heading_fmt(
            &mut worst_heading,
            format_args!("Worst (top {})\n", Commas::usize(view.functions.len())),
        )?;
    } else {
        write_heading_fmt(
            &mut worst_heading,
            format_args!("Worst ({})\n", Commas::usize(view.count)),
        )?;
    }
    writer
        .write_all(worst_heading.as_slice())
        .map_err(Error::Write)?;

    render_function_table(&view.functions, color, writer)
}

fn render_duplicates<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if report.duplication().clusters().is_empty() {
        writeln!(writer, "No duplicate blocks found.").map_err(Error::Write)?;
        return Ok(());
    }
    match options.duplicate_layout {
        DuplicateLayout::Clusters => {
            let mut clusters = report.duplication().sorted_clusters(options.duplicate_sort);
            if let Some(limit) = options.top {
                clusters.truncate(limit);
            }
            render_duplicate_clusters(&clusters, options.snippet, None, color, writer)
        }
        DuplicateLayout::ByFile => {
            let rows = build_duplicate_file_rows(report, options.top);
            render_duplicate_files_table(&rows, color, writer)
        }
    }
}

fn render_duplicate_files_table<W: Write>(
    rows: &[DuplicateFileRow<'_>],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut table = new_buffer(color);
    write_dim(&mut table, "  duped lines\tlines\tdupe %\tclusters\tfile\n")?;
    for row in rows {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.duplicated_lines)?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.lines)?;
        write!(table, "\t{:.1}%\t", row.duplication_pct).map_err(Error::Write)?;
        write_commas_usize(&mut table, row.clusters)?;
        writeln!(table, "\t{}", row.path).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
}

#[derive(Default)]
struct FileDupeAccum {
    spans: Vec<(usize, usize)>,
    clusters: usize,
    last_cluster: Option<usize>,
}

fn build_duplicate_file_rows(report: &RepoReport, top: Option<usize>) -> Vec<DuplicateFileRow<'_>> {
    let mut by_file: FxHashMap<&Utf8Path, FileDupeAccum> = FxHashMap::default();
    for (cluster_idx, cluster) in report.duplication().clusters().iter().enumerate() {
        for occ in cluster.occurrences() {
            let entry = by_file.entry(occ.file()).or_default();
            entry.spans.push((occ.start_line(), occ.end_line()));
            if entry.last_cluster != Some(cluster_idx) {
                entry.clusters += 1;
                entry.last_cluster = Some(cluster_idx);
            }
        }
    }

    let file_metrics = report.file_metrics();
    let mut rows: Vec<DuplicateFileRow<'_>> = by_file
        .into_iter()
        .map(|(path, mut acc)| {
            let lines = file_metrics
                .binary_search_by(|file| file.path().cmp(path))
                .ok()
                .map_or(0, |idx| file_metrics[idx].lines());
            let raw_duped = count_merged_rows(&mut acc.spans);
            let duplicated_lines = if lines > 0 {
                raw_duped.min(lines)
            } else {
                raw_duped
            };
            let duplication_pct = if lines == 0 {
                0.0
            } else {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "Duplication percentage only needs approximate floating-point precision."
                )]
                {
                    (duplicated_lines as f64) * 100.0 / (lines as f64)
                }
            };
            DuplicateFileRow {
                path,
                duplicated_lines,
                lines,
                duplication_pct,
                clusters: acc.clusters,
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        b.duplicated_lines
            .cmp(&a.duplicated_lines)
            .then_with(|| b.clusters.cmp(&a.clusters))
            .then_with(|| a.path.cmp(b.path))
    });

    if let Some(limit) = top {
        rows.truncate(limit);
    }

    rows
}

const MAX_SNIPPET_LINES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnippetTruncation {
    Complete,
    Truncated,
}

struct SnippetPreview {
    lines: Vec<String>,
    truncation: SnippetTruncation,
}

fn read_snippet_preview(
    path: &Utf8Path,
    start_line: usize,
    end_line: usize,
) -> Option<SnippetPreview> {
    if start_line == 0 || end_line < start_line {
        return None;
    }
    let file = File::open(path.as_std_path()).ok()?;
    let mut reader = BufReader::new(file);
    let mut raw = Vec::new();
    let mut line_no = 0usize;
    let mut lines = Vec::with_capacity(MAX_SNIPPET_LINES);
    let mut truncation = SnippetTruncation::Complete;

    while line_no < end_line {
        raw.clear();
        let read = reader.read_until(b'\n', &mut raw).ok()?;
        if read == 0 {
            break;
        }
        line_no += 1;
        if line_no < start_line {
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        let line = text.trim_end();
        if line.is_empty() {
            continue;
        }
        if lines.len() < MAX_SNIPPET_LINES {
            lines.push(line.to_owned());
        } else {
            truncation = SnippetTruncation::Truncated;
            break;
        }
    }

    dedent(&mut lines);
    (!lines.is_empty()).then_some(SnippetPreview { lines, truncation })
}

/// Strip the indentation every line shares, keeping each line's indentation relative to the rest.
fn dedent(lines: &mut [String]) {
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let common = lines.iter().map(|line| indent_of(line)).min().unwrap_or(0);
    for line in lines {
        // Leading whitespace is ASCII here, so `common` falls on a char boundary of every line.
        line.drain(..common);
    }
}

fn render_duplicate_clusters<W: Write>(
    clusters: &[&DuplicateCluster],
    snippet: SnippetMode,
    base_dir: Option<&Utf8Path>,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut buf = new_buffer(color);
    for (idx, cluster) in clusters.iter().enumerate() {
        if idx > 0 {
            writeln!(buf).map_err(Error::Write)?;
        }
        write_cluster_header(&mut buf, cluster)?;
        if snippet == SnippetMode::Preview {
            write_cluster_snippet(&mut buf, cluster, base_dir)?;
        }
        for occ in cluster.occurrences() {
            write_cluster_occurrence(&mut buf, occ)?;
        }
    }
    writer.write_all(buf.as_slice()).map_err(Error::Write)
}

fn filtered_sorted_functions(
    report: &RepoReport,
    sort: MetricKind,
    options: RenderOptions,
) -> Vec<&FunctionMetrics> {
    let mut funcs: Vec<&FunctionMetrics> = report
        .sorted_functions(sort)
        .into_iter()
        .filter(|func| options.filters.matches_function(func))
        .collect();
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }
    funcs
}

fn write_cluster_header(buf: &mut Buffer, cluster: &DuplicateCluster) -> Result<(), Error> {
    let line_noun = if cluster.lines() == 1 {
        "line"
    } else {
        "lines"
    };
    write!(buf, "  ").map_err(Error::Write)?;
    write_cyan(buf, &format!("{}x", cluster.occurrences().len()))?;
    write!(buf, "  ").map_err(Error::Write)?;
    write_commas_usize(buf, cluster.tokens())?;
    write!(buf, " tokens  ").map_err(Error::Write)?;
    write_commas_usize(buf, cluster.lines())?;
    write!(buf, " {line_noun}  ").map_err(Error::Write)?;
    write_dim(buf, &format!("({})\n", cluster.language_display()))
}

fn write_cluster_snippet(
    buf: &mut Buffer,
    cluster: &DuplicateCluster,
    base_dir: Option<&Utf8Path>,
) -> Result<(), Error> {
    let Some(first) = cluster.occurrences().first() else {
        return Ok(());
    };
    let disk_path = match base_dir {
        Some(root) => root.join(first.file()),
        None => first.file().to_owned(),
    };
    // A partial first line starts with code that differs between the copies, so the preview
    // begins at the first line that lies entirely inside the duplicate.
    let start_line = match first.first_line() {
        FirstLine::Partial if first.start_line() < first.end_line() => first.start_line() + 1,
        FirstLine::Partial | FirstLine::Whole => first.start_line(),
    };
    let Some(preview) = read_snippet_preview(&disk_path, start_line, first.end_line()) else {
        return Ok(());
    };
    for line in &preview.lines {
        write!(buf, "      ").map_err(Error::Write)?;
        write_dim(buf, "| ")?;
        writeln!(buf, "{line}").map_err(Error::Write)?;
    }
    if preview.truncation == SnippetTruncation::Truncated {
        write!(buf, "      ").map_err(Error::Write)?;
        write_dim(buf, "| ...\n")?;
    }
    Ok(())
}

fn write_cluster_occurrence(
    buf: &mut Buffer,
    occ: &crate::dupes::DuplicateOccurrence,
) -> Result<(), Error> {
    write!(buf, "      ").map_err(Error::Write)?;
    write_dim(
        buf,
        &format!("{}:{}-{}", occ.file(), occ.start_line(), occ.end_line()),
    )?;
    if let Some(func) = occ.function() {
        write!(buf, "  ").map_err(Error::Write)?;
        write_cyan(buf, &format!("({func})"))?;
    }
    writeln!(buf).map_err(Error::Write)
}

fn build_file_rows(report: &RepoReport, options: RenderOptions) -> Vec<FileRow<'_>> {
    let mut rows: Vec<(FileRow<'_>, BigUint)> = report
        .file_metrics()
        .iter()
        .filter(|file| options.filters.matches_file(file))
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

struct DirAcc {
    files: usize,
    functions: usize,
    lines: usize,
    total_cognitive: u64,
    max_cognitive: u64,
    total_cyclomatic: u64,
    max_cyclomatic: u64,
    max_nesting: u64,
    max_npath: BigUint,
    total_exits: u64,
    duplicated_lines: usize,
}

impl DirAcc {
    fn new() -> Self {
        Self {
            files: 0,
            functions: 0,
            lines: 0,
            total_cognitive: 0,
            max_cognitive: 0,
            total_cyclomatic: 0,
            max_cyclomatic: 0,
            max_nesting: 0,
            max_npath: BigUint::from(0u8),
            total_exits: 0,
            duplicated_lines: 0,
        }
    }

    fn absorb(&mut self, file: &FileMetrics, file_duplicated_lines: usize) {
        self.files += 1;
        self.functions += file.functions().len();
        self.lines += file.lines();
        self.duplicated_lines += file_duplicated_lines.min(file.lines());
        for func in file.functions() {
            self.total_cognitive = self.total_cognitive.saturating_add(func.cognitive());
            self.max_cognitive = self.max_cognitive.max(func.cognitive());
            self.total_cyclomatic = self.total_cyclomatic.saturating_add(func.cyclomatic());
            self.max_cyclomatic = self.max_cyclomatic.max(func.cyclomatic());
            self.max_nesting = self.max_nesting.max(func.nesting());
            if func.npath() > &self.max_npath {
                self.max_npath.clone_from(func.npath());
            }
            self.total_exits = self.total_exits.saturating_add(func.exits());
        }
    }

    fn into_row(self, dir: String) -> (DirRow, BigUint, u64) {
        let duplicated_lines = self.duplicated_lines.min(self.lines);
        let duplication_pct = pct_of(duplicated_lines, self.lines);
        let row = DirRow {
            dir,
            files: self.files,
            functions: self.functions,
            lines: self.lines,
            total_cognitive: self.total_cognitive,
            max_cognitive: self.max_cognitive,
            total_cyclomatic: self.total_cyclomatic,
            max_cyclomatic: self.max_cyclomatic,
            max_nesting: self.max_nesting,
            duplicated_lines,
            duplication_pct,
        };
        (row, self.max_npath, self.total_exits)
    }
}

fn dir_bucket(path: &Utf8Path, depth: usize) -> String {
    let Some(parent) = path.parent() else {
        return String::from(".");
    };
    let mut out = String::new();
    let mut taken = 0usize;
    for comp in parent.components() {
        match comp {
            Utf8Component::CurDir => {}
            Utf8Component::Prefix(prefix) => out.push_str(prefix.as_str()),
            Utf8Component::RootDir => out.push('/'),
            Utf8Component::ParentDir | Utf8Component::Normal(_) => {
                if taken >= depth {
                    break;
                }
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(comp.as_str());
                taken += 1;
            }
        }
    }
    if out.is_empty() {
        String::from(".")
    } else {
        out
    }
}

fn build_dir_rows(report: &RepoReport, options: RenderOptions) -> Vec<DirRow> {
    let dup_by_file = report.duplication().duplicated_lines_by_file();
    let depth = options.dir_depth.get();
    let mut buckets: BTreeMap<String, DirAcc> = BTreeMap::new();

    for file in report.file_metrics() {
        let key = dir_bucket(file.path(), depth);
        let file_dup = dup_by_file.get(file.path()).copied().unwrap_or(0);
        buckets
            .entry(key)
            .or_insert_with(DirAcc::new)
            .absorb(file, file_dup);
    }

    let mut rows: Vec<(DirRow, BigUint, u64)> = buckets
        .into_iter()
        .map(|(dir, acc)| acc.into_row(dir))
        .collect();

    rows.sort_by(|(a, a_npath, a_exits), (b, b_npath, b_exits)| {
        let primary = match options.sort {
            MetricKind::Cognitive => b
                .total_cognitive
                .cmp(&a.total_cognitive)
                .then_with(|| b.max_cognitive.cmp(&a.max_cognitive)),
            MetricKind::Cyclomatic => b
                .total_cyclomatic
                .cmp(&a.total_cyclomatic)
                .then_with(|| b.max_cyclomatic.cmp(&a.max_cyclomatic)),
            MetricKind::Nesting => b.max_nesting.cmp(&a.max_nesting),
            MetricKind::NPath => b_npath.cmp(a_npath),
            MetricKind::Exits => b_exits.cmp(a_exits),
            MetricKind::Lines => b.lines.cmp(&a.lines),
        };
        primary
            .then_with(|| b.total_cognitive.cmp(&a.total_cognitive))
            .then_with(|| a.dir.cmp(&b.dir))
    });

    if let Some(limit) = options.top {
        rows.truncate(limit);
    }

    rows.into_iter().map(|(row, _, _)| row).collect()
}

struct MetricDistribution {
    p50: Option<String>,
    p75: Option<String>,
    p90: Option<String>,
    p95: Option<String>,
    p99: Option<String>,
    max: Option<String>,
}

fn build_metric_view(
    report: &RepoReport,
    metric: MetricKind,
    options: RenderOptions,
) -> JsonMetricView<'_> {
    let mut funcs: Vec<&FunctionMetrics> = report
        .sorted_functions(metric)
        .into_iter()
        .filter(|func| options.filters.matches_function(func))
        .collect();
    let count = funcs.len();
    let dist = compute_metric_distribution(&funcs, metric);
    let bands = compute_metric_bands(&funcs, metric);
    let limit = options.top.unwrap_or(DEFAULT_METRIC_TOP);
    funcs.truncate(limit);

    JsonMetricView {
        metric: metric.name(),
        count,
        p50: dist.p50,
        p75: dist.p75,
        p90: dist.p90,
        p95: dist.p95,
        p99: dist.p99,
        max: dist.max,
        bands,
        functions: funcs,
    }
}

fn distribution_from_sorted<T: ToString>(sorted: &[T]) -> MetricDistribution {
    MetricDistribution {
        p50: nearest_rank(sorted, 50).map(ToString::to_string),
        p75: nearest_rank(sorted, 75).map(ToString::to_string),
        p90: nearest_rank(sorted, 90).map(ToString::to_string),
        p95: nearest_rank(sorted, 95).map(ToString::to_string),
        p99: nearest_rank(sorted, 99).map(ToString::to_string),
        max: sorted.last().map(ToString::to_string),
    }
}

fn compute_metric_distribution(
    funcs: &[&FunctionMetrics],
    metric: MetricKind,
) -> MetricDistribution {
    if metric == MetricKind::NPath {
        let mut values: Vec<&BigUint> = funcs.iter().map(|func| func.npath()).collect();
        values.sort_unstable();
        return distribution_from_sorted(&values);
    }

    let mut values: Vec<u64> = funcs
        .iter()
        .map(|func| extract_u64_metric(func, metric))
        .collect();
    values.sort_unstable();
    distribution_from_sorted(&values)
}

fn extract_u64_metric(func: &FunctionMetrics, metric: MetricKind) -> u64 {
    match metric {
        MetricKind::Cognitive => func.cognitive(),
        MetricKind::Cyclomatic => func.cyclomatic(),
        MetricKind::Nesting => func.nesting(),
        MetricKind::NPath => u64::try_from(func.npath()).unwrap_or(u64::MAX),
        MetricKind::Exits => func.exits(),
        MetricKind::Lines => u64::try_from(func.lines()).unwrap_or(u64::MAX),
    }
}

const fn metric_band_spec(metric: MetricKind) -> ([&'static str; 5], [u64; 4]) {
    match metric {
        MetricKind::Cognitive => (["0", "1-5", "6-15", "16-30", "31+"], [0, 5, 15, 30]),
        MetricKind::Cyclomatic => (["1", "2-5", "6-10", "11-20", "21+"], [1, 5, 10, 20]),
        MetricKind::Nesting => (["0", "1", "2", "3", "4+"], [0, 1, 2, 3]),
        MetricKind::NPath => (
            ["1", "2-10", "11-100", "101-1,000", "1,001+"],
            [1, 10, 100, 1_000],
        ),
        MetricKind::Exits => (["1", "2", "3-5", "6-10", "11+"], [1, 2, 5, 10]),
        MetricKind::Lines => (
            ["1-10", "11-30", "31-60", "61-100", "101+"],
            [10, 30, 60, 100],
        ),
    }
}

fn compute_metric_bands(funcs: &[&FunctionMetrics], metric: MetricKind) -> Vec<MetricBand> {
    let (labels, cutoffs) = metric_band_spec(metric);
    let mut counts = [0usize; 5];
    for &func in funcs {
        let value = extract_u64_metric(func, metric);
        let bucket = cutoffs.iter().position(|&hi| value <= hi).unwrap_or(4);
        counts[bucket] += 1;
    }

    let total = funcs.len();
    labels
        .into_iter()
        .zip(counts)
        .map(|(label, count)| MetricBand {
            label,
            count,
            pct: pct_of(count, total),
        })
        .collect()
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Display percentages only need approximate floating-point precision."
)]
fn pct_of(part: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        (part as f64) * 100.0 / (total as f64)
    }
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
    range: DiffRange,
    base_ref: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_ref: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    merge_base: Option<&'a str>,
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
        range: report.range(),
        base_ref: report.base_ref(),
        head_ref: report.head_ref(),
        merge_base: report.merge_base(),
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
    let target_label = report.target_label();
    if total_fns == 0 && dupes.is_empty() {
        writeln!(
            writer,
            "Diff {target_label}: no complexity or duplication changes."
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    if total_fns > 0 {
        render_diff_functions(report, target_label, total_fns, options, color, writer)?;
    }

    if !dupes.is_empty() {
        let position = if total_fns > 0 {
            DiffSectionPosition::AfterFunctions
        } else {
            DiffSectionPosition::Standalone
        };
        render_diff_duplicates(
            report,
            target_label,
            dupes,
            position,
            options,
            color,
            writer,
        )?;
    }

    Ok(())
}

fn render_diff_functions<W: Write>(
    report: &DiffReport,
    target_label: &str,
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
            "Diff {target_label} ({} files, {} functions)\n",
            Commas::usize(summary.files_changed()),
            Commas::usize(total_fns),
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
    report: &DiffReport,
    target_label: &str,
    dupes: &[DuplicateCluster],
    position: DiffSectionPosition,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut heading = new_buffer(color);
    match position {
        DiffSectionPosition::Standalone => {
            write_heading_fmt(
                &mut heading,
                format_args!("Diff {target_label} — Duplicates introduced\n"),
            )?;
        }
        DiffSectionPosition::AfterFunctions => {
            writeln!(writer).map_err(Error::Write)?;
            write_heading(&mut heading, "Duplicates introduced\n")?;
        }
    }
    writer.write_all(heading.as_slice()).map_err(Error::Write)?;
    let slice = match options.top {
        Some(limit) => &dupes[..limit.min(dupes.len())],
        None => dupes,
    };
    let refs: Vec<&DuplicateCluster> = slice.iter().collect();
    render_duplicate_clusters(
        &refs,
        options.snippet,
        Some(report.repo_root()),
        color,
        writer,
    )
}

#[derive(Serialize)]
struct HotspotsJsonEnvelope<'a> {
    schema_version: u32,
    since: &'a str,
    git_since: &'a str,
    score_formula: &'static str,
    files: usize,
    hotspots: Vec<&'a FileHotspot>,
}

fn render_hotspots_json<W: Write>(
    report: &HotspotsReport,
    options: HotspotsRenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let mut rows = report.sorted_hotspots(options.sort);
    if let Some(limit) = options.top {
        rows.truncate(limit);
    }
    let envelope = HotspotsJsonEnvelope {
        schema_version: 1,
        since: report.since(),
        git_since: report.git_since(),
        score_formula: HOTSPOT_SCORE_FORMULA,
        files: report.files(),
        hotspots: rows,
    };
    serde_json::to_writer_pretty(&mut *writer, &envelope)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}

fn render_hotspots_text<W: Write>(
    report: &HotspotsReport,
    options: HotspotsRenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut rows = report.sorted_hotspots(options.sort);
    if rows.is_empty() {
        writeln!(writer, "No analyzed files found.").map_err(Error::Write)?;
        return Ok(());
    }
    if let Some(limit) = options.top {
        rows.truncate(limit);
    }

    let mut header = new_buffer(color);
    let file_noun = if report.files() == 1 { "file" } else { "files" };
    write_heading_fmt(
        &mut header,
        format_args!(
            "Hotspots (since {}, {} {file_noun}, score = {HOTSPOT_SCORE_FORMULA})\n",
            report.since(),
            Commas::usize(report.files()),
        ),
    )?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  score\tcommits\tmax_cog\ttot_cog\tmax_nest\tlines\tfile\n",
    )?;
    for row in rows {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.hotspot_score())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.commits())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.total_cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_nesting())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.lines())?;
        writeln!(table, "\t{}", row.path()).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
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

#[derive(Serialize)]
struct ExplainJsonEnvelope<'a> {
    schema_version: u32,
    path: &'a Utf8Path,
    language: &'a str,
    language_display: &'a str,
    functions: Vec<&'a FunctionExplanation>,
}

fn select_explained_functions(
    explanation: &FileExplanation,
    options: RenderOptions,
) -> Vec<&FunctionExplanation> {
    let mut funcs = explanation.sorted_functions(options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }
    funcs
}

fn render_explain_json<W: Write>(
    explanation: &FileExplanation,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let envelope = ExplainJsonEnvelope {
        schema_version: 1,
        path: explanation.path(),
        language: explanation.language(),
        language_display: explanation.language_display(),
        functions: select_explained_functions(explanation, options),
    };
    serde_json::to_writer_pretty(&mut *writer, &envelope)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}

fn render_explain_text<W: Write>(
    explanation: &FileExplanation,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let funcs = select_explained_functions(explanation, options);

    if funcs.is_empty() {
        writeln!(writer, "No functions found in {}.", explanation.path()).map_err(Error::Write)?;
        return Ok(());
    }

    for (idx, func) in funcs.iter().enumerate() {
        if idx > 0 {
            writeln!(writer).map_err(Error::Write)?;
        }
        render_function_explanation(func, color, writer)?;
    }
    Ok(())
}

fn render_function_explanation<W: Write>(
    func: &FunctionExplanation,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let metrics = func.metrics();
    let mut header = new_buffer(color);
    write_heading(&mut header, metrics.name())?;
    write!(header, "  ").map_err(Error::Write)?;
    write_dim_fmt(
        &mut header,
        format_args!(
            "{}:{}-{}\n",
            metrics.file(),
            metrics.line(),
            metrics.end_line()
        ),
    )?;

    write!(header, "  cog ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.cognitive())?;
    write!(header, " · cyc ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.cyclomatic())?;
    write!(header, " · nest ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.nesting())?;
    write!(header, " · npath ").map_err(Error::Write)?;
    write_big_npath(&mut header, metrics.npath())?;
    write!(header, " · exits ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.exits())?;
    write!(header, " · lines ").map_err(Error::Write)?;
    write_commas_usize(&mut header, metrics.lines())?;
    writeln!(header).map_err(Error::Write)?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let contributors = func.contributors();
    if contributors.is_empty() {
        let mut empty = new_buffer(color);
        write_dim(&mut empty, "  (no control-flow contributors)\n")?;
        writer.write_all(empty.as_slice()).map_err(Error::Write)?;
        return Ok(());
    }

    writeln!(writer).map_err(Error::Write)?;
    let peak_nesting = metrics.nesting();
    let mut table = new_buffer(color);
    write_dim(&mut table, "  line\tcog\tcyc\tdepth\trole\tsource\n")?;
    for contrib in contributors {
        write_contributor_row(&mut table, contrib, peak_nesting)?;
    }
    flush_aligned_table(&table, writer)
}

fn write_contributor_row(
    table: &mut Buffer,
    contrib: &Contributor,
    peak_nesting: u64,
) -> Result<(), Error> {
    write!(table, "  ").map_err(Error::Write)?;
    write_dim_fmt(table, format_args!("{}", contrib.line()))?;
    write!(table, "\t").map_err(Error::Write)?;

    match contrib.cognitive() {
        0 => write_dim(table, "-")?,
        1 => write!(table, "+1").map_err(Error::Write)?,
        cog => write_yellow_fmt(
            table,
            format_args!("+{cog} (1+{})", contrib.nesting_penalty()),
        )?,
    }
    write!(table, "\t").map_err(Error::Write)?;

    match contrib.cyclomatic() {
        0 => write_dim(table, "-")?,
        cyc => write!(table, "+{cyc}").map_err(Error::Write)?,
    }
    write!(table, "\t").map_err(Error::Write)?;

    if peak_nesting > 0 && contrib.depth() == peak_nesting && contrib.kind().establishes_nesting() {
        write_peak_fmt(table, format_args!("{} (peak)", contrib.depth()))?;
    } else {
        write!(table, "{}", contrib.depth()).map_err(Error::Write)?;
    }
    write!(table, "\t").map_err(Error::Write)?;

    write_cyan(table, contrib.label())?;
    writeln!(table, "\t{}", contrib.snippet()).map_err(Error::Write)?;
    Ok(())
}

fn write_dim_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_dimmed(true);
    write_styled_fmt(buf, &spec, args)
}

fn write_yellow_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Yellow));
    write_styled_fmt(buf, &spec, args)
}

fn write_peak_fmt(buf: &mut Buffer, args: fmt::Arguments<'_>) -> Result<(), Error> {
    let mut spec = ColorSpec::new();
    spec.set_fg(Some(Color::Yellow)).set_bold(true);
    write_styled_fmt(buf, &spec, args)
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
    // Padding an empty last cell, such as the location half of the `worst` heading, would
    // otherwise leave trailing spaces.
    for line in aligned.split_inclusive(|&byte| byte == b'\n') {
        let (content, newline) = line
            .strip_suffix(b"\n")
            .map_or((line, &b""[..]), |content| (content, &b"\n"[..]));
        writer
            .write_all(content.trim_ascii_end())
            .map_err(Error::Write)?;
        writer.write_all(newline).map_err(Error::Write)?;
    }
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

/// A count displayed with thousands commas, such as `3,080`, using a stack buffer.
struct Commas(u64);

impl Commas {
    fn usize(value: usize) -> Self {
        Self(u64::try_from(value).unwrap_or(u64::MAX))
    }
}

impl fmt::Display for Commas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Max `u64` with commas is `18,446,744,073,709,551,615` (26 bytes).
        let mut scratch = [0u8; 26];
        let mut pos = scratch.len();
        let mut group = 0u8;
        let mut value = self.0;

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

        // Every byte written above is an ASCII digit or comma.
        f.write_str(std::str::from_utf8(&scratch[pos..]).unwrap_or_default())
    }
}

fn write_commas_u64(buf: &mut Buffer, value: u64) -> Result<(), Error> {
    write!(buf, "{}", Commas(value)).map_err(Error::Write)
}

fn write_commas_usize(buf: &mut Buffer, value: usize) -> Result<(), Error> {
    write!(buf, "{}", Commas::usize(value)).map_err(Error::Write)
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

fn write_optional_big_decimal(buf: &mut Buffer, digits: Option<&str>) -> Result<(), Error> {
    match digits {
        Some(value) => write_big_decimal(buf, value),
        None => write!(buf, "-").map_err(Error::Write),
    }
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
