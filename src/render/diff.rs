use std::io::Write;

use serde::Serialize;
use termcolor::Buffer;

use super::RenderOptions;
use super::ResolvedColor;
use super::duplicates::render_duplicate_clusters;
use super::format::Commas;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_big_npath;
use super::format::write_cyan;
use super::format::write_delta_fmt;
use super::format::write_dim;
use super::format::write_dim_location;
use super::format::write_heading;
use super::format::write_heading_fmt;
use super::format::write_json;
use super::overview::render_no_packs_suggestion;
use super::overview::render_skipped_packs_hint;
use crate::diff::DiffRange;
use crate::diff::DiffReport;
use crate::diff::FunctionChange;
use crate::diff::FunctionDiff;
use crate::dupes::DuplicateCluster;
use crate::error::Error;
use crate::metrics::Metrics;
use crate::metrics::UninstalledPackHint;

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
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    uninstalled_packs: &'a [UninstalledPackHint],
}

pub(super) fn render_diff_json<W: Write>(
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
        uninstalled_packs: report.uninstalled_packs(),
    };
    write_json(writer, &envelope)
}

pub(super) fn render_diff_text<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let summary = report.summary();
    let total_fns = summary.added() + summary.changed() + summary.removed();
    let dupes = report.duplicates();
    let target_label = report.target_label();
    let hints = report.uninstalled_packs();
    if report.files_compared() == 0 && !hints.is_empty() {
        return render_no_packs_suggestion(hints, "changed files", color, writer);
    }
    if total_fns == 0 && dupes.is_empty() {
        writeln!(
            writer,
            "Diff {target_label}: no complexity or duplication changes."
        )
        .map_err(Error::Write)?;
        return render_skipped_packs_hint(hints, color, writer);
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

    if !hints.is_empty() {
        writeln!(writer).map_err(Error::Write)?;
    }
    render_skipped_packs_hint(hints, color, writer)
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

fn write_diff_row(table: &mut Buffer, diff: &FunctionDiff) -> Result<(), Error> {
    let change = diff.change();
    write!(table, "  {}\t", change.label()).map_err(Error::Write)?;
    write_u64_diff_cell(table, change, Metrics::cognitive, diff.cognitive_delta())?;
    write!(table, "\t").map_err(Error::Write)?;
    write_u64_diff_cell(table, change, Metrics::cyclomatic, diff.cyclomatic_delta())?;
    write!(table, "\t").map_err(Error::Write)?;
    write_u64_diff_cell(table, change, Metrics::nesting, diff.nesting_delta())?;
    write!(table, "\t").map_err(Error::Write)?;
    write_plain_diff_cell(table, change, Metrics::npath, write_big_npath)?;
    write!(table, "\t").map_err(Error::Write)?;
    write_plain_diff_cell(table, change, Metrics::lines, |buf, lines| {
        write!(buf, "{lines}").map_err(Error::Write)
    })?;
    write!(table, "\t").map_err(Error::Write)?;
    write_cyan(table, diff.name())?;
    write!(table, "\t").map_err(Error::Write)?;
    write_dim_location(table, diff.file(), diff.display_line())?;
    Ok(())
}

fn write_signed_delta(buf: &mut Buffer, delta: i128) -> Result<(), Error> {
    let sign = if delta > 0 { "+" } else { "" };
    write_delta_fmt(buf, delta, format_args!("{sign}{delta}"))
}

fn write_u64_diff_cell(
    buf: &mut Buffer,
    change: &FunctionChange,
    metric: fn(&Metrics) -> u64,
    delta: i128,
) -> Result<(), Error> {
    match change {
        FunctionChange::Added { after } => {
            write_delta_fmt(buf, delta, format_args!("+{}", metric(after.metrics())))
        }
        FunctionChange::Removed { before } => {
            write_delta_fmt(buf, delta, format_args!("-{}", metric(before.metrics())))
        }
        FunctionChange::Changed { before, after } => {
            let (b, a) = (metric(before.metrics()), metric(after.metrics()));
            if b == a {
                write!(buf, "{a}").map_err(Error::Write)
            } else {
                let sign = if delta > 0 { "+" } else { "" };
                write_delta_fmt(buf, delta, format_args!("{b}->{a} ({sign}{delta})"))
            }
        }
    }
}

/// Write an uncoloured `+after`, `-before`, `value`, or `before->after` cell.
fn write_plain_diff_cell<'a, T: PartialEq>(
    buf: &mut Buffer,
    change: &'a FunctionChange,
    metric: impl Fn(&'a Metrics) -> T,
    write_value: impl Fn(&mut Buffer, T) -> Result<(), Error>,
) -> Result<(), Error> {
    match change {
        FunctionChange::Added { after } => {
            write!(buf, "+").map_err(Error::Write)?;
            write_value(buf, metric(after.metrics()))
        }
        FunctionChange::Removed { before } => {
            write!(buf, "-").map_err(Error::Write)?;
            write_value(buf, metric(before.metrics()))
        }
        FunctionChange::Changed { before, after } => {
            let (b, a) = (metric(before.metrics()), metric(after.metrics()));
            if b == a {
                write_value(buf, a)
            } else {
                write_value(buf, b)?;
                write!(buf, "->").map_err(Error::Write)?;
                write_value(buf, a)
            }
        }
    }
}
