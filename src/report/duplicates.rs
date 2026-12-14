use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;

use camino::Utf8Path;
use rustc_hash::FxHashMap;
use serde::Serialize;
use termcolor::Buffer;

use crate::dupes::DuplicateCluster;
use crate::dupes::FirstLine;
use crate::error::Error;
use crate::metrics::RepoReport;
use crate::query::count_merged_rows;

use super::DuplicateLayout;
use super::RenderOptions;
use super::ResolvedColor;
use super::SnippetMode;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_commas_usize;
use super::format::write_cyan;
use super::format::write_dim;

#[derive(Serialize)]
pub(super) struct DuplicateFileRow<'a> {
    path: &'a Utf8Path,
    duplicated_lines: usize,
    lines: usize,
    duplication_pct: f64,
    clusters: usize,
}

pub(super) fn render_duplicates<W: Write>(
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

pub(super) fn build_duplicate_file_rows(
    report: &RepoReport,
    top: Option<usize>,
) -> Vec<DuplicateFileRow<'_>> {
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

pub(super) fn render_duplicate_clusters<W: Write>(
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
