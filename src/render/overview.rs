use std::io::Write;

use super::ResolvedColor;
use super::bands::render_cognitive_bands;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_avg;
use super::format::write_big_decimal;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_cyan;
use super::format::write_dim;
use super::format::write_dim_location;
use super::format::write_heading;
use super::format::write_optional_big_decimal;
use crate::error::Error;
use crate::metrics::RepoReport;

pub(super) fn render_overview<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    render_overview_counts(report, color, writer)?;
    render_language_breakdown(report, color, writer)?;
    render_complexity_table(report, color, writer)?;
    render_cognitive_bands(report, color, writer)?;

    writeln!(writer).map_err(Error::Write)?;
    let mut hint = new_buffer(color);
    write_dim(
        &mut hint,
        "More detail: --by dir, --by file, --by function, bp duplicates, or bp hotspots\n",
    )?;
    writer.write_all(hint.as_slice()).map_err(Error::Write)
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
