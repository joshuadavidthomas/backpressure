//! Embeds every official pack manifest (`langs/<name>/pack.toml`) into the binary so the
//! catalog is derived from the packs themselves instead of a hand-kept index.

use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let langs = manifest_dir.join("langs");
    println!("cargo::rerun-if-changed={}", langs.display());

    let mut packs = Vec::new();
    for entry in std::fs::read_dir(&langs)? {
        let dir = entry?.path();
        let manifest = dir.join("pack.toml");
        if !manifest.is_file() {
            continue;
        }
        let name = dir
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("pack directory {} is not valid UTF-8", dir.display()))?
            .to_owned();
        packs.push((name, manifest));
    }
    packs.sort();

    let mut out = String::from("&[\n");
    for (name, manifest) in &packs {
        writeln!(
            out,
            "    ({name:?}, include_str!({:?})),",
            manifest.display()
        )?;
    }
    out.push_str("]\n");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    std::fs::write(out_dir.join("official_packs.rs"), out)?;
    Ok(())
}
