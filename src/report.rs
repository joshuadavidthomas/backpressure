use std::io::Write;

use num_bigint::BigUint;
use serde::Serialize;

use crate::diff::{DiffReport, DiffStatus, FunctionDiff, MetricSnapshot};
use crate::error::Error;
use crate::metrics::{
    FileMetrics, FunctionKind, FunctionMetrics, MetricKind, MetricSummary, RepoReport,
    TestInclusion,
};

/// Which report view to render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Overview,
    Files,
    Functions,
}

/// Output encoding format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
}

/// Rendering options passed to the formatter.
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    view: ViewMode,
    format: OutputFormat,
    sort: MetricKind,
    top: Option<usize>,
    tests: TestInclusion,
}

impl RenderOptions {
    #[must_use]
    pub const fn new(
        view: ViewMode,
        format: OutputFormat,
        sort: MetricKind,
        top: Option<usize>,
        tests: TestInclusion,
    ) -> Self {
        Self {
            view,
            format,
            sort,
            top,
            tests,
        }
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
        OutputFormat::Text => match options.view {
            ViewMode::Overview => render_overview(report, writer),
            ViewMode::Files => render_files(report, options, writer),
            ViewMode::Functions => render_functions(report, options, writer),
        },
    }
}

#[derive(Serialize)]
struct JsonEnvelope<'a> {
    schema_version: u32,
    overview: JsonOverview<'a>,
    complexity: JsonComplexity<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Vec<FileRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    functions: Option<Vec<&'a FunctionMetrics>>,
}

#[derive(Serialize)]
struct JsonOverview<'a> {
    functions: usize,
    files: usize,
    lines: usize,
    tests: usize,
    test_lines: usize,
    languages: &'a [crate::metrics::LanguageSummary],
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
struct FileRow {
    path: String,
    language: String,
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
        ViewMode::Overview | ViewMode::Functions => None,
    };

    let functions = match options.view {
        ViewMode::Functions => {
            let mut list = report.sorted_functions(options.tests, options.sort);
            if let Some(limit) = options.top {
                list.truncate(limit);
            }
            Some(list)
        }
        ViewMode::Overview | ViewMode::Files => None,
    };

    let envelope = JsonEnvelope {
        schema_version: 1,
        overview: JsonOverview {
            functions: report.functions(),
            files: report.files(),
            lines: report.lines(),
            tests: report.tests(),
            test_lines: report.test_lines(),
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
    };

    serde_json::to_writer_pretty(&mut *writer, &envelope)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}

fn render_overview<W: Write>(report: &RepoReport, writer: &mut W) -> Result<(), Error> {
    render_overview_counts(report, writer)?;
    render_language_breakdown(report, writer)?;
    render_complexity_table(report, writer)?;

    writeln!(writer).map_err(Error::Write)?;
    writeln!(
        writer,
        "More detail: --files, --functions [PATHS...], --diff [REF], --json"
    )
    .map_err(Error::Write)?;
    Ok(())
}

fn render_overview_counts<W: Write>(report: &RepoReport, writer: &mut W) -> Result<(), Error> {
    writeln!(writer, "Overview").map_err(Error::Write)?;
    let counts = [
        ("functions", report.functions()),
        ("files", report.files()),
        ("lines", report.lines()),
        ("tests", report.tests()),
        ("test lines", report.test_lines()),
    ];
    for (label, value) in counts {
        writeln!(writer, "  {label:<12} {:>8}", format_commas_usize(value))
            .map_err(Error::Write)?;
    }
    Ok(())
}

fn render_language_breakdown<W: Write>(report: &RepoReport, writer: &mut W) -> Result<(), Error> {
    if report.languages().len() <= 1 {
        return Ok(());
    }
    writeln!(writer).map_err(Error::Write)?;
    writeln!(
        writer,
        "  {:<12} {:>6} {:>7} {:>9} {:>6}",
        "language", "files", "fns", "lines", "tests"
    )
    .map_err(Error::Write)?;
    for lang in report.languages() {
        writeln!(
            writer,
            "  {:<12} {:>6} {:>7} {:>9} {:>6}",
            lang.display_name(),
            format_commas_usize(lang.files()),
            format_commas_usize(lang.functions()),
            format_commas_usize(lang.lines()),
            format_commas_usize(lang.tests()),
        )
        .map_err(Error::Write)?;
    }
    Ok(())
}

fn render_complexity_table<W: Write>(report: &RepoReport, writer: &mut W) -> Result<(), Error> {
    writeln!(writer).map_err(Error::Write)?;
    writeln!(writer, "Complexity").map_err(Error::Write)?;

    let rows = [
        ("cognitive", report.cognitive()),
        ("cyclomatic", report.cyclomatic()),
        ("nesting", report.nesting()),
        ("npath", report.npath()),
        ("exits", report.exits()),
    ];

    let max_fn_width = rows
        .iter()
        .filter_map(|(_, summary)| summary.worst_function().map(str::len))
        .max()
        .unwrap_or(5)
        .max(5);

    writeln!(
        writer,
        "  {:<12} {:>8} {:>7} {:>9}   {:<max_fn_width$}",
        "", "total", "avg", "max", "worst",
    )
    .map_err(Error::Write)?;

    for (label, summary) in rows {
        let total_str = summary
            .total()
            .map_or_else(|| String::from("-"), format_commas_u64);
        let avg_str = format_avg(summary.avg());
        let max_str = format_big_decimal(summary.max());

        match (
            summary.worst_function(),
            summary.worst_file(),
            summary.worst_line(),
        ) {
            (Some(func), Some(file), Some(line)) => {
                writeln!(
                    writer,
                    "  {label:<12} {total_str:>8} {avg_str:>7} {max_str:>9}   {func:<max_fn_width$}  {file}:{line}",
                )
                .map_err(Error::Write)?;
            }
            _ => {
                writeln!(
                    writer,
                    "  {label:<12} {total_str:>8} {avg_str:>7} {max_str:>9}   -",
                )
                .map_err(Error::Write)?;
            }
        }
    }
    Ok(())
}

fn render_files<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let rows = build_file_rows(report, options);

    writeln!(
        writer,
        "  {:>5} {:>5} {:>4} {:>9} {:>5} {:>6} {:>6}  file",
        "cog", "cyc", "nest", "npath", "exits", "fns", "lines"
    )
    .map_err(Error::Write)?;

    for row in rows {
        writeln!(
            writer,
            "  {:>5} {:>5} {:>4} {:>9} {:>5} {:>6} {:>6}  {}",
            format_commas_u64(row.max_cognitive),
            format_commas_u64(row.max_cyclomatic),
            format_commas_u64(row.max_nesting),
            format_big_decimal(&row.max_npath),
            format_commas_u64(row.max_exits),
            format_commas_usize(row.functions),
            format_commas_usize(row.lines),
            row.path,
        )
        .map_err(Error::Write)?;
    }
    Ok(())
}

fn render_functions<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let mut funcs = report.sorted_functions(options.tests, options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }

    let max_name_width = funcs
        .iter()
        .map(|func| func.name().len())
        .max()
        .unwrap_or(8)
        .clamp(8, 36);

    writeln!(
        writer,
        "  {:>5} {:>5} {:>4} {:>9} {:>5} {:>5}  {:<width$}  location",
        "cog",
        "cyc",
        "nest",
        "npath",
        "exits",
        "lines",
        "function",
        width = max_name_width,
    )
    .map_err(Error::Write)?;

    for func in funcs {
        writeln!(
            writer,
            "  {:>5} {:>5} {:>4} {:>9} {:>5} {:>5}  {:<width$}  {}:{}",
            format_commas_u64(func.cognitive()),
            format_commas_u64(func.cyclomatic()),
            format_commas_u64(func.nesting()),
            format_big_decimal(&func.npath().to_string()),
            format_commas_u64(func.exits()),
            format_commas_usize(func.lines()),
            func.name(),
            func.file(),
            func.line(),
            width = max_name_width,
        )
        .map_err(Error::Write)?;
    }
    Ok(())
}

fn build_file_rows(report: &RepoReport, options: RenderOptions) -> Vec<FileRow> {
    let mut rows: Vec<(FileRow, BigUint)> = report
        .file_metrics()
        .iter()
        .map(|file| summarize_file_row(file, options.tests))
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
            .then_with(|| a.path.cmp(&b.path))
    });

    if let Some(limit) = options.top {
        rows.truncate(limit);
    }

    rows.into_iter().map(|(row, _)| row).collect()
}

fn summarize_file_row(file: &FileMetrics, tests: TestInclusion) -> (FileRow, BigUint) {
    let mut fn_count = 0usize;
    let mut total_cog = 0u64;
    let mut max_cog = 0u64;
    let mut max_cyc = 0u64;
    let mut max_nest = 0u64;
    let mut max_npath = BigUint::from(0u8);
    let mut max_exits = 0u64;

    for func in file.functions() {
        let include = match (func.kind(), tests) {
            (FunctionKind::Production, _) | (FunctionKind::Test, TestInclusion::Include) => true,
            (FunctionKind::Test, TestInclusion::Exclude) => false,
        };
        if !include {
            continue;
        }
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
        path: file.path().to_string(),
        language: file.language().to_owned(),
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

/// Render a `--diff` report into `writer` as compact text or structured JSON.
pub fn render_diff<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_diff_json(report, options, writer),
        OutputFormat::Text => render_diff_text(report, options, writer),
    }
}

#[derive(Serialize)]
struct DiffJsonEnvelope<'a> {
    schema_version: u32,
    base_ref: &'a str,
    summary: &'a crate::diff::DiffSummary,
    functions: Vec<&'a FunctionDiff>,
}

fn render_diff_json<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let mut funcs = report.sorted_functions(options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }
    let envelope = DiffJsonEnvelope {
        schema_version: 1,
        base_ref: report.base_ref(),
        summary: report.summary(),
        functions: funcs,
    };
    serde_json::to_writer_pretty(&mut *writer, &envelope)?;
    writeln!(writer).map_err(Error::Write)?;
    Ok(())
}

fn render_diff_text<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let summary = report.summary();
    let total_fns = summary.added() + summary.changed() + summary.removed();
    if total_fns == 0 {
        writeln!(
            writer,
            "Diff vs {}: no complexity changes.",
            report.base_ref()
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    writeln!(
        writer,
        "Diff vs {} ({} files, {} functions)",
        report.base_ref(),
        format_commas_usize(summary.files_changed()),
        format_commas_usize(total_fns),
    )
    .map_err(Error::Write)?;
    writeln!(
        writer,
        "  added: {} · changed: {} · removed: {}",
        summary.added(),
        summary.changed(),
        summary.removed(),
    )
    .map_err(Error::Write)?;
    writeln!(
        writer,
        "  cognitive: +{} / -{} (net {})   cyclomatic: +{} / -{} (net {})",
        summary.cognitive_added(),
        summary.cognitive_removed(),
        format_signed(summary.cognitive_net()),
        summary.cyclomatic_added(),
        summary.cyclomatic_removed(),
        format_signed(summary.cyclomatic_net()),
    )
    .map_err(Error::Write)?;
    writeln!(writer).map_err(Error::Write)?;

    let mut funcs = report.sorted_functions(options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }

    let max_name_width = funcs
        .iter()
        .map(|f| f.name().len())
        .max()
        .unwrap_or(8)
        .clamp(8, 36);

    writeln!(
        writer,
        "  {:<8} {:>12} {:>12} {:>9} {:>11} {:>8}  {:<max_name_width$}  location",
        "status", "cog", "cyc", "nest", "npath", "lines", "function",
    )
    .map_err(Error::Write)?;

    for diff in funcs {
        let status = match diff.status() {
            DiffStatus::Added => "added",
            DiffStatus::Changed => "changed",
            DiffStatus::Removed => "removed",
        };
        let cog = format_u64_cell(
            diff.before().map(MetricSnapshot::cognitive),
            diff.after().map(MetricSnapshot::cognitive),
            diff.cognitive_delta(),
        );
        let cyc = format_u64_cell(
            diff.before().map(MetricSnapshot::cyclomatic),
            diff.after().map(MetricSnapshot::cyclomatic),
            diff.cyclomatic_delta(),
        );
        let nest = format_u64_cell(
            diff.before().map(MetricSnapshot::nesting),
            diff.after().map(MetricSnapshot::nesting),
            diff.nesting_delta(),
        );
        let npath = format_npath_cell(
            diff.before().map(MetricSnapshot::npath),
            diff.after().map(MetricSnapshot::npath),
        );
        let lines = format_lines_cell(
            diff.before().map(MetricSnapshot::lines),
            diff.after().map(MetricSnapshot::lines),
        );
        writeln!(
            writer,
            "  {status:<8} {cog:>12} {cyc:>12} {nest:>9} {npath:>11} {lines:>8}  {:<max_name_width$}  {}:{}",
            diff.name(),
            diff.file(),
            diff.display_line(),
        )
        .map_err(Error::Write)?;
    }

    Ok(())
}

fn format_u64_cell(before: Option<u64>, after: Option<u64>, delta: i128) -> String {
    match (before, after) {
        (Some(b), Some(a)) if b == a => a.to_string(),
        (Some(b), Some(a)) => format!("{b}->{a} ({})", format_signed(delta)),
        (None, Some(a)) => format!("+{a}"),
        (Some(b), None) => format!("-{b}"),
        (None, None) => String::from("-"),
    }
}

fn format_npath_cell(before: Option<&str>, after: Option<&str>) -> String {
    match (before, after) {
        (Some(b), Some(a)) if b == a => format_big_decimal(a),
        (Some(b), Some(a)) => format!("{}->{}", format_big_decimal(b), format_big_decimal(a)),
        (None, Some(a)) => format!("+{}", format_big_decimal(a)),
        (Some(b), None) => format!("-{}", format_big_decimal(b)),
        (None, None) => String::from("-"),
    }
}

fn format_lines_cell(before: Option<usize>, after: Option<usize>) -> String {
    match (before, after) {
        (Some(b), Some(a)) if b == a => a.to_string(),
        (Some(b), Some(a)) => format!("{b}->{a}"),
        (None, Some(a)) => format!("+{a}"),
        (Some(b), None) => format!("-{b}"),
        (None, None) => String::from("-"),
    }
}

fn format_signed(value: i128) -> String {
    if value > 0 {
        format!("+{value}")
    } else {
        value.to_string()
    }
}

fn format_avg(value: f64) -> String {
    if !value.is_finite() {
        return String::from("inf");
    }
    if value >= 1_000_000.0 {
        format!("{value:.1e}")
    } else if value >= 100.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn format_commas_usize(value: usize) -> String {
    format_commas_str(&value.to_string())
}

fn format_commas_u64(value: u64) -> String {
    format_commas_str(&value.to_string())
}

fn format_big_decimal(digits: &str) -> String {
    if digits.len() > 9 {
        let first = digits.get(0..1).unwrap_or("0");
        let second = digits.get(1..2).unwrap_or("0");
        let exp = digits.len().saturating_sub(1);
        format!("{first}.{second}e{exp}")
    } else {
        format_commas_str(digits)
    }
}

fn format_commas_str(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
