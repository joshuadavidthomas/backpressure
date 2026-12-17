use std::io::Write;

use camino::Utf8Path;
use num_bigint::BigUint;
use serde::Serialize;

use super::RenderOptions;
use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_big_decimal;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_dim;
use super::rows::RankedRows;
use crate::error::Error;
use crate::metrics::FileMetrics;
use crate::metrics::MetricKind;
use crate::metrics::RepoReport;

#[derive(Serialize)]
pub(super) struct FileRow<'a> {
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

pub(super) fn render_files<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let rows = build_file_rows(report, options);
    if rows.shown().is_empty() {
        return writeln!(writer, "No matching files.").map_err(Error::Write);
    }
    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tcyc\tnest\tnpath\texits\tfns\tlines\tfile\n",
    )?;

    for row in rows.shown() {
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

    flush_aligned_table(&table, writer)?;
    rows.write_cut("files", color, writer)
}

pub(super) fn build_file_rows(
    report: &RepoReport,
    options: RenderOptions,
) -> RankedRows<FileRow<'_>> {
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

    RankedRows::new(rows.into_iter().map(|(row, _)| row).collect(), options.top)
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
        let metrics = func.metrics();
        total_cog = total_cog.saturating_add(metrics.cognitive());
        max_cog = max_cog.max(metrics.cognitive());
        max_cyc = max_cyc.max(metrics.cyclomatic());
        max_nest = max_nest.max(metrics.nesting());
        if metrics.npath() > &max_npath {
            max_npath.clone_from(metrics.npath());
        }
        max_exits = max_exits.max(metrics.exits());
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
