use std::io::Write;

use camino::Utf8Path;
use serde::Serialize;
use termcolor::Buffer;

use super::RenderOptions;
use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_big_npath;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_cyan;
use super::format::write_dim;
use super::format::write_dim_fmt;
use super::format::write_heading;
use super::format::write_json;
use super::format::write_peak_fmt;
use super::format::write_yellow_fmt;
use crate::error::Error;
use crate::explain::Contributor;
use crate::explain::FileExplanation;
use crate::explain::FunctionExplanation;

#[derive(Serialize)]
struct ExplainJsonEnvelope<'a> {
    schema_version: u32,
    path: &'a Utf8Path,
    language: &'a str,
    language_display: &'a str,
    functions: Vec<&'a FunctionExplanation>,
}

fn select_explained_functions(
    explanation: &FileExplanation,
    options: RenderOptions,
) -> Vec<&FunctionExplanation> {
    let mut funcs = explanation.sorted_functions(options.sort);
    if let Some(limit) = options.top {
        funcs.truncate(limit);
    }
    funcs
}

pub(super) fn render_explain_json<W: Write>(
    explanation: &FileExplanation,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let envelope = ExplainJsonEnvelope {
        schema_version: 1,
        path: explanation.path(),
        language: explanation.language(),
        language_display: explanation.language_display(),
        functions: select_explained_functions(explanation, options),
    };
    write_json(writer, &envelope)
}

pub(super) fn render_explain_text<W: Write>(
    explanation: &FileExplanation,
    options: RenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let funcs = select_explained_functions(explanation, options);

    if funcs.is_empty() {
        writeln!(writer, "No functions found in {}.", explanation.path()).map_err(Error::Write)?;
        return Ok(());
    }

    for (idx, func) in funcs.iter().enumerate() {
        if idx > 0 {
            writeln!(writer).map_err(Error::Write)?;
        }
        render_function_explanation(func, color, writer)?;
    }
    Ok(())
}

fn render_function_explanation<W: Write>(
    func: &FunctionExplanation,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let function = func.metrics();
    let metrics = function.metrics();
    let mut header = new_buffer(color);
    write_heading(&mut header, function.name())?;
    write!(header, "  ").map_err(Error::Write)?;
    write_dim_fmt(
        &mut header,
        format_args!(
            "{}:{}-{}\n",
            function.file(),
            function.line(),
            function.end_line()
        ),
    )?;

    write!(header, "  cog ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.cognitive())?;
    write!(header, " · cyc ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.cyclomatic())?;
    write!(header, " · nest ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.nesting())?;
    write!(header, " · npath ").map_err(Error::Write)?;
    write_big_npath(&mut header, metrics.npath())?;
    write!(header, " · exits ").map_err(Error::Write)?;
    write_commas_u64(&mut header, metrics.exits())?;
    write!(header, " · lines ").map_err(Error::Write)?;
    write_commas_usize(&mut header, metrics.lines())?;
    writeln!(header).map_err(Error::Write)?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let contributors = func.contributors();
    if contributors.is_empty() {
        let mut empty = new_buffer(color);
        write_dim(&mut empty, "  (no control-flow contributors)\n")?;
        writer.write_all(empty.as_slice()).map_err(Error::Write)?;
        return Ok(());
    }

    writeln!(writer).map_err(Error::Write)?;
    let peak_nesting = metrics.nesting();
    let mut table = new_buffer(color);
    write_dim(&mut table, "  line\tcog\tcyc\tdepth\trole\tsource\n")?;
    for contrib in contributors {
        write_contributor_row(&mut table, contrib, peak_nesting)?;
    }
    flush_aligned_table(&table, writer)
}

fn write_contributor_row(
    table: &mut Buffer,
    contrib: &Contributor,
    peak_nesting: u64,
) -> Result<(), Error> {
    write!(table, "  ").map_err(Error::Write)?;
    write_dim_fmt(table, format_args!("{}", contrib.line()))?;
    write!(table, "\t").map_err(Error::Write)?;

    match contrib.cognitive() {
        0 => write_dim(table, "-")?,
        1 => write!(table, "+1").map_err(Error::Write)?,
        cog => write_yellow_fmt(
            table,
            format_args!("+{cog} (1+{})", contrib.nesting_penalty()),
        )?,
    }
    write!(table, "\t").map_err(Error::Write)?;

    match contrib.cyclomatic() {
        0 => write_dim(table, "-")?,
        cyc => write!(table, "+{cyc}").map_err(Error::Write)?,
    }
    write!(table, "\t").map_err(Error::Write)?;

    if peak_nesting > 0 && contrib.depth() == peak_nesting && contrib.kind().establishes_nesting() {
        write_peak_fmt(table, format_args!("{} (peak)", contrib.depth()))?;
    } else {
        write!(table, "{}", contrib.depth()).map_err(Error::Write)?;
    }
    write!(table, "\t").map_err(Error::Write)?;

    write_cyan(table, contrib.label())?;
    writeln!(table, "\t{}", contrib.snippet()).map_err(Error::Write)?;
    Ok(())
}
