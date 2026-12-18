use std::io::Write;

use super::ColorPreference;
use super::ResolvedColor;
use super::format::flush_aligned_table;
use super::format::new_buffer;
use super::format::write_cyan;
use super::format::write_dim;
use super::format::write_extensions;
use crate::error::Error;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::pack::Catalog;
use crate::pack::PackEntryStatus;

/// Render the `bp lang list --active` table using elastic tab alignment and optional colors.
pub fn render_languages<W: Write>(
    registry: &LanguageRegistry,
    color_pref: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    let specs: Vec<_> = registry.iter().collect();
    if specs.is_empty() {
        writeln!(
            writer,
            "No languages installed. Run `bp lang list --available` or `bp lang add <name>`."
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    let color = color_pref.resolve();
    let mut table = new_buffer(color);
    write_dim(&mut table, "  language\torigin\tdisplay\textensions\n")?;

    for spec in specs {
        let origin = match spec.origin() {
            LanguageOrigin::Pack => "pack",
            LanguageOrigin::Config => "config",
        };

        write!(table, "  ").map_err(Error::Write)?;
        write_cyan(&mut table, spec.slug().as_str())?;
        write!(table, "\t{origin}\t{}\t", spec.display_name()).map_err(Error::Write)?;
        for (idx, ext) in spec.extensions().iter().enumerate() {
            if idx > 0 {
                write!(table, ", ").map_err(Error::Write)?;
            }
            write!(table, ".{ext}").map_err(Error::Write)?;
        }
        writeln!(table).map_err(Error::Write)?;
    }

    flush_aligned_table(&table, writer)
}

pub(super) fn render_installed_pack_table<W: Write>(
    entries: &[PackEntryStatus],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    if entries.is_empty() {
        writeln!(
            writer,
            "No language packs installed. Run `bp lang list --available` or `bp lang add <name>`."
        )
        .map_err(Error::Write)?;
        return Ok(());
    }

    let mut table = new_buffer(color);
    write_dim(&mut table, "  pack\tversion\textensions\tsource\n")?;
    let mut corrupt_entries = Vec::new();

    for entry in entries {
        match entry {
            PackEntryStatus::Healthy(pack) => {
                write!(table, "  ").map_err(Error::Write)?;
                write_cyan(&mut table, pack.name().as_str())?;
                write!(table, "\t{}\t", pack.version()).map_err(Error::Write)?;
                write_extensions(&mut table, pack.extensions())?;
                match (pack.source(), pack.catalog_ref()) {
                    (Some(source), Some(catalog_ref)) => {
                        writeln!(table, "\t{source}@{catalog_ref}")
                    }
                    (Some(source), None) => writeln!(table, "\t{source}"),
                    (None, _) => writeln!(table, "\tlocal"),
                }
                .map_err(Error::Write)?;
            }
            PackEntryStatus::Corrupt(corrupt) => {
                write!(table, "  ").map_err(Error::Write)?;
                write_cyan(&mut table, corrupt.name())?;
                writeln!(table, "\tcorrupt\t-\t{}", corrupt.path()).map_err(Error::Write)?;
                corrupt_entries.push(corrupt);
            }
        }
    }
    flush_aligned_table(&table, writer)?;

    for corrupt in corrupt_entries {
        writeln!(
            writer,
            "warning: pack `{}` is broken ({}); run `bp lang add --reinstall {}` or `bp lang remove {}`",
            corrupt.name(),
            corrupt.reason(),
            corrupt.name(),
            corrupt.name()
        )
        .map_err(Error::Write)?;
    }
    Ok(())
}

pub(super) fn render_available_pack_table<W: Write>(
    entries: &[PackEntryStatus],
    color: ResolvedColor,
    writer: &mut W,
) -> Result<(), Error> {
    let mut table = new_buffer(color);
    write_dim(&mut table, "  pack\tstatus\textensions\tdescription\n")?;
    for pack in Catalog::embedded().packs() {
        let status = match entries.iter().find(|entry| match entry {
            PackEntryStatus::Healthy(summary) => summary.name().as_str() == pack.name(),
            PackEntryStatus::Corrupt(corrupt) => corrupt.name() == pack.name(),
        }) {
            Some(PackEntryStatus::Healthy(_)) => "installed",
            Some(PackEntryStatus::Corrupt(_)) => "corrupt",
            None => "available",
        };
        write!(table, "  ").map_err(Error::Write)?;
        write_cyan(&mut table, pack.name())?;
        write!(table, "\t{status}\t").map_err(Error::Write)?;
        write_extensions(&mut table, pack.extensions())?;
        writeln!(table, "\t{}", pack.description()).map_err(Error::Write)?;
    }
    flush_aligned_table(&table, writer)
}
