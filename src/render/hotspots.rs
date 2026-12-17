use std::io::Write;

use serde::Serialize;

use super::HotspotsRenderOptions;
use super::ResolvedColor;
use super::format::Commas;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_commas_u64;
use super::format::write_commas_usize;
use super::format::write_dim;
use super::format::write_heading_fmt;
use super::format::write_json;
use super::rows::RankedRows;
use crate::churn::FileHotspot;
use crate::churn::HOTSPOT_SCORE_FORMULA;
use crate::churn::HotspotsReport;
use crate::error::Error;
use crate::metrics::UninstalledPackHint;

#[derive(Serialize)]
struct HotspotsJsonEnvelope<'a> {
    schema_version: u32,
    since: &'a str,
    git_since: &'a str,
    score_formula: &'static str,
    files: usize,
    hotspots: Vec<&'a FileHotspot>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    uninstalled_packs: &'a [UninstalledPackHint],
}

pub(super) fn render_hotspots_json<W: Write>(
    report: &HotspotsReport,
    options: HotspotsRenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let rows = RankedRows::new(report.sorted_hotspots(options.sort), options.top);
    let envelope = HotspotsJsonEnvelope {
        schema_version: 1,
        since: report.since(),
        git_since: report.git_since(),
        score_formula: HOTSPOT_SCORE_FORMULA,
        files: report.files(),
        hotspots: rows.into_shown(),
        uninstalled_packs: report.uninstalled_packs(),
    };
    write_json(writer, &envelope)
}

pub(super) fn render_hotspots_text<W: Write>(
    report: &HotspotsReport,
    options: HotspotsRenderOptions,
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if report.files() == 0 {
        writeln!(writer, "No analyzed files found.").map_err(Error::Write)?;
        return Ok(());
    }
    let rows = RankedRows::new(report.sorted_hotspots(options.sort), options.top);

    let mut header = new_buffer(color);
    let file_noun = if report.files() == 1 { "file" } else { "files" };
    write_heading_fmt(
        &mut header,
        format_args!(
            "Hotspots (since {}, {} {file_noun}, score = {HOTSPOT_SCORE_FORMULA})\n",
            report.since(),
            Commas::usize(report.files()),
        ),
    )?;
    writer.write_all(header.as_slice()).map_err(Error::Write)?;

    let mut table = new_buffer(color);
    write_dim(
        &mut table,
        "  score\tcommits\tmax_cog\ttot_cog\tmax_nest\tlines\tfile\n",
    )?;
    for row in rows.shown() {
        write!(table, "  ").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.hotspot_score())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.commits())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.total_cognitive())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_u64(&mut table, row.max_nesting())?;
        write!(table, "\t").map_err(Error::Write)?;
        write_commas_usize(&mut table, row.lines())?;
        writeln!(table, "\t{}", row.path()).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)?;
    rows.write_cut("files", color, writer)
}
