//! What every command says when files it would have analyzed have no language pack installed.

use std::io::Write;

use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_commas_usize;
use super::format::write_cyan;
use super::format::write_dim;
use super::format::write_extensions;
use crate::error::Error;
use crate::metrics::UninstalledPackHint;

/// How many of the files a command looked at had a language pack installed.
#[derive(Debug, Clone, Copy)]
pub(super) enum PackCoverage<'a> {
    /// No file was skipped for want of a pack.
    Full,
    /// Some files were analyzed and others skipped.
    Partial(&'a [UninstalledPackHint]),
    /// Every file was skipped, so the command has nothing to show.
    Missing(&'a [UninstalledPackHint]),
}

impl<'a> PackCoverage<'a> {
    pub(super) const fn new(analyzed_files: usize, skipped: &'a [UninstalledPackHint]) -> Self {
        match (analyzed_files, skipped) {
            (_, []) => Self::Full,
            (0, _) => Self::Missing(skipped),
            (_, _) => Self::Partial(skipped),
        }
    }
}

/// Render a command's text output with `body`, adding how to install missing packs after it, or
/// in its place when no file could be analyzed. `files` names the files the command looked at.
pub(super) fn render_with_pack_hints<W: Write>(
    coverage: PackCoverage<'_>,
    files: &str,
    color: ResolvedColor,
    writer: &mut W,
    body: impl FnOnce(&mut W) -> Result<(), Error>,
) -> Result<(), Error> {
    match coverage {
        PackCoverage::Full => body(writer),
        PackCoverage::Partial(hints) => {
            body(writer)?;
            render_skipped_packs_hint(hints, color, writer)
        }
        PackCoverage::Missing(hints) => render_no_packs_suggestion(hints, files, color, writer),
    }
}

/// Say that no file could be analyzed and how to install the missing packs. `files` names the
/// files the command looked at.
fn render_no_packs_suggestion<W: Write>(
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
/// packs.
fn render_skipped_packs_hint<W: Write>(
    hints: &[UninstalledPackHint],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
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
