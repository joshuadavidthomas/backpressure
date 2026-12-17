//! How many functions fall in each band of cognitive complexity, and how much of it each holds.

use std::io::Write;

use serde::Serialize;

use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::pct_of;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_dim;
use super::format::write_heading;
use crate::error::Error;
use crate::metrics::FileMetrics;
use crate::metrics::RepoReport;

/// Each band's label and the highest cognitive complexity in it.
const BANDS: [(&str, u64); 5] = [
    ("0", 0),
    ("1-5", 5),
    ("6-15", 15),
    ("16-30", 30),
    ("31+", u64::MAX),
];

/// The functions whose cognitive complexity falls in one range.
#[derive(Serialize)]
pub(super) struct CognitiveBand {
    range: &'static str,
    functions: usize,
    functions_pct: f64,
    cognitive: u64,
    cognitive_pct: f64,
}

pub(super) fn build_cognitive_bands(report: &RepoReport) -> Vec<CognitiveBand> {
    let mut counts = [(0usize, 0u64); BANDS.len()];
    for func in report
        .file_metrics()
        .iter()
        .flat_map(FileMetrics::functions)
    {
        let value = func.metrics().cognitive();
        for ((_, highest), (functions, cognitive)) in BANDS.iter().zip(&mut counts) {
            if value <= *highest {
                *functions += 1;
                *cognitive = cognitive.saturating_add(value);
                break;
            }
        }
    }

    let total = counts
        .iter()
        .fold(0u64, |sum, (_, cognitive)| sum.saturating_add(*cognitive));
    let as_count = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
    BANDS
        .iter()
        .zip(counts)
        .map(|((range, _), (functions, cognitive))| CognitiveBand {
            range,
            functions,
            functions_pct: pct_of(functions, report.functions()),
            cognitive,
            cognitive_pct: pct_of(as_count(cognitive), as_count(total)),
        })
        .collect()
}

pub(super) fn render_cognitive_bands<W: Write>(
    report: &RepoReport,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut table = new_buffer(color);
    write_heading(&mut table, "\nFunctions by cognitive complexity\n")?;
    writer.write_all(table.as_slice()).map_err(Error::Write)?;

    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cognitive\tfunctions\t% of functions\ttotal\t% of total\n",
    )?;
    for band in build_cognitive_bands(report) {
        write!(table, "  {}\t", band.range).map_err(Error::Write)?;
        write_commas_usize(&mut table, band.functions)?;
        write!(table, "\t{:.1}%\t", band.functions_pct).map_err(Error::Write)?;
        write_commas_u64(&mut table, band.cognitive)?;
        writeln!(table, "\t{:.1}%", band.cognitive_pct).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
}
