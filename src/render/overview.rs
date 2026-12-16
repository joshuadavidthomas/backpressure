use std::io::Write;

use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_avg;
use super::format::write_big_decimal;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_cyan;
use super::format::write_dim;
use super::format::write_dim_location;
use super::format::write_extensions;
use super::format::write_heading;
use super::format::write_optional_big_decimal;
use crate::error::Error;
use crate::metrics::RepoReport;
use crate::metrics::UninstalledPackHint;

pub(super) fn render_overview<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if report.files() == 0 && !report.uninstalled_packs().is_empty() {
        return render_no_packs_suggestion(
            report.uninstalled_packs(),
            "files found in this directory",
            color,
            writer,
        );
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

    render_skipped_packs_hint(report.uninstalled_packs(), color, writer)
}

/// Say that no file could be analyzed and how to install the missing packs. `files` names the
/// files the command looked at.
pub(super) fn render_no_packs_suggestion<W: Write>(
    hints: &[UninstalledPackHint],
    files: &str,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    writeln!(writer, "No language packs installed for {files}:").map_err(Error::Write)?;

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

/// Add a line naming the files left out of otherwise normal output and how to install their
/// packs. Writes nothing when `hints` is empty.
pub(super) fn render_skipped_packs_hint<W: Write>(
    hints: &[UninstalledPackHint],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if hints.is_empty() {
        return Ok(());
    }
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
