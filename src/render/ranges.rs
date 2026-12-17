//! How many functions fall in each range of each metric, for `bp report --by range`.

use std::io::Write;

use serde::Serialize;
use serde::Serializer;

use super::RenderOptions;
use super::ResolvedColor;
use super::format::Commas;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::pct_of;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_heading_fmt;
use crate::error::Error;
use crate::metrics::FileMetrics;
use crate::metrics::FunctionMetrics;
use crate::metrics::Metrics;
use crate::metrics::RepoReport;

/// A metric's name, how to read it, and the lowest value in each of its ranges.
struct MetricRangeSpec {
    name: &'static str,
    value: fn(&Metrics) -> u64,
    starts: [u64; 5],
}

const SPECS: [MetricRangeSpec; 6] = [
    MetricRangeSpec {
        name: "cognitive",
        value: Metrics::cognitive,
        starts: [0, 1, 6, 16, 31],
    },
    MetricRangeSpec {
        name: "cyclomatic",
        value: Metrics::cyclomatic,
        starts: [1, 2, 6, 11, 21],
    },
    MetricRangeSpec {
        name: "nesting",
        value: Metrics::nesting,
        starts: [0, 1, 2, 3, 4],
    },
    MetricRangeSpec {
        name: "npath",
        // Values too big for `u64` belong in the last range, which has no upper end.
        value: |metrics| u64::try_from(metrics.npath()).unwrap_or(u64::MAX),
        starts: [1, 2, 11, 101, 1_001],
    },
    MetricRangeSpec {
        name: "exits",
        value: Metrics::exits,
        starts: [1, 2, 3, 6, 11],
    },
    MetricRangeSpec {
        name: "lines",
        value: |metrics| u64::try_from(metrics.lines()).unwrap_or(u64::MAX),
        starts: [1, 11, 31, 61, 101],
    },
];

/// The functions whose value for one metric is between `min` and `max`, both included.
#[derive(Serialize)]
struct Range {
    min: u64,
    /// `None` for the last range, which has no upper end.
    max: Option<u64>,
    functions: usize,
    functions_pct: f64,
}

/// Every metric's ranges, over the functions that meet the thresholds.
pub(super) struct MetricRanges {
    functions: usize,
    metrics: Vec<(&'static str, Vec<Range>)>,
}

// JSON is an object keyed by metric name, as `complexity` is.
impl Serialize for MetricRanges {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.metrics.iter().map(|(name, ranges)| (name, ranges)))
    }
}

pub(super) fn build_metric_ranges(report: &RepoReport, options: RenderOptions) -> MetricRanges {
    let funcs: Vec<&FunctionMetrics> = report
        .file_metrics()
        .iter()
        .flat_map(FileMetrics::functions)
        .filter(|func| options.filters.matches_function(func))
        .collect();
    MetricRanges {
        functions: funcs.len(),
        metrics: SPECS
            .iter()
            .map(|spec| (spec.name, count_ranges(&funcs, spec)))
            .collect(),
    }
}

fn count_ranges(funcs: &[&FunctionMetrics], spec: &MetricRangeSpec) -> Vec<Range> {
    let mut counts = [0usize; 5];
    for func in funcs {
        let value = (spec.value)(func.metrics());
        let range = spec.starts.iter().rposition(|start| value >= *start);
        counts[range.unwrap_or(0)] += 1;
    }
    let ends = spec.starts.iter().skip(1).map(|next| Some(next - 1));
    spec.starts
        .iter()
        .zip(ends.chain([None]))
        .zip(counts)
        .map(|((min, max), functions)| Range {
            min: *min,
            max,
            functions,
            functions_pct: pct_of(functions, funcs.len()),
        })
        .collect()
}

pub(super) fn render_ranges<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let ranges = build_metric_ranges(report, options);
    if ranges.functions == 0 {
        return writeln!(writer, "No matching functions.").map_err(Error::Write);
    }

    let mut title = new_buffer(color);
    let shown = Commas::usize(ranges.functions);
    if ranges.functions == report.functions() {
        write_heading_fmt(&mut title, format_args!("Functions by range ({shown})\n"))?;
    } else {
        let total = Commas::usize(report.functions());
        write_heading_fmt(
            &mut title,
            format_args!("Functions by range ({shown} of {total})\n"),
        )?;
    }
    writer.write_all(title.as_slice()).map_err(Error::Write)?;

    for (name, rows) in &ranges.metrics {
        writeln!(writer, "\n{name}").map_err(Error::Write)?;
        let mut table = new_buffer(color);
        for row in rows {
            write!(table, "  ").map_err(Error::Write)?;
            write_commas_u64(&mut table, row.min)?;
            match row.max {
                None => write!(table, "+").map_err(Error::Write)?,
                Some(max) if max == row.min => {}
                Some(max) => {
                    write!(table, "-").map_err(Error::Write)?;
                    write_commas_u64(&mut table, max)?;
                }
            }
            write!(table, "\t").map_err(Error::Write)?;
            write_commas_usize(&mut table, row.functions)?;
            writeln!(table, "\t{:.1}%", row.functions_pct).map_err(Error::Write)?;
        }
        flush_aligned_table(&table, writer)?;
    }
    Ok(())
}
