use std::io::Write;

use num_bigint::BigUint;
use serde::Serialize;

use super::RenderOptions;
use super::ResolvedColor;
use super::format::Commas;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::pct_of;
use super::format::write_commas_usize;
use super::format::write_dim;
use super::format::write_heading;
use super::format::write_heading_fmt;
use super::format::write_optional_big_decimal;
use super::functions::render_function_table;
use crate::error::Error;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::RepoReport;
use crate::metrics::nearest_rank;

const DEFAULT_METRIC_TOP: usize = 20;
#[derive(Serialize)]
struct MetricBand {
    label: &'static str,
    count: usize,
    pct: f64,
}

#[derive(Serialize)]
pub(super) struct JsonMetricView<'a> {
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

pub(super) fn render_metric<W: Write>(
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

struct MetricDistribution {
    p50: Option<String>,
    p75: Option<String>,
    p90: Option<String>,
    p95: Option<String>,
    p99: Option<String>,
    max: Option<String>,
}

pub(super) fn build_metric_view(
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
        let mut values: Vec<&BigUint> = funcs.iter().map(|func| func.metrics().npath()).collect();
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
    let metrics = func.metrics();
    match metric {
        MetricKind::Cognitive => metrics.cognitive(),
        MetricKind::Cyclomatic => metrics.cyclomatic(),
        MetricKind::Nesting => metrics.nesting(),
        MetricKind::NPath => u64::try_from(metrics.npath()).unwrap_or(u64::MAX),
        MetricKind::Exits => metrics.exits(),
        MetricKind::Lines => u64::try_from(metrics.lines()).unwrap_or(u64::MAX),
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
