use std::io::Write;

use super::RenderOptions;
use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_big_npath;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_cyan;
use super::format::write_dim;
use super::format::write_dim_location;
use super::rows::RankedRows;
use crate::error::Error;
use crate::metrics::FunctionMetrics;
use crate::metrics::RepoReport;

pub(super) fn render_functions<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let funcs = build_function_rows(report, options);
    if funcs.shown().is_empty() {
        return writeln!(writer, "No matching functions.").map_err(Error::Write);
    }
    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  cog\tcyc\tnest\tnpath\texits\tlines\tfunction\tlocation\n",
    )?;

    for func in funcs.shown() {
        let metrics = func.metrics();
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, metrics.cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, metrics.cyclomatic())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, metrics.nesting())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_big_npath(&mut table, metrics.npath())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, metrics.exits())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, metrics.lines())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_cyan(&mut table, func.name())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_dim_location(&mut table, func.file(), func.line())?;
    }

    flush_aligned_table(&table, writer)?;
    funcs.write_cut("functions", color, writer)
}

pub(super) fn build_function_rows(
    report: &RepoReport,
    options: RenderOptions,
) -> RankedRows<&FunctionMetrics> {
    let funcs = report
        .sorted_functions(options.sort)
        .into_iter()
        .filter(|func| options.filters.matches_function(func))
        .collect();
    RankedRows::new(funcs, options.top)
}
