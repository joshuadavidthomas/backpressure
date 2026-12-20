//! Embeds every official pack manifest (`langs/<name>/pack.toml`) into the binary so the
//! catalog is derived from the packs themselves instead of a hand-kept index, and embeds the
//! git ref official packs are fetched from (`BP_PACK_REF`) so they match this build.

use std::error::Error;
use std::fmt::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

#[path = "src/pack/pack_ref.rs"]
mod pack_ref;

fn main() -> Result<(), Box<dyn Error>> {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    embed_pack_ref(&manifest_dir)?;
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

/// Embed `BP_PACK_REF`, the `bp --version` line (`BP_LONG_VERSION`), and the release tag when this
/// build is a release (`BP_RELEASE_TAG`, empty otherwise).
fn embed_pack_ref(manifest_dir: &Path) -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-env-changed=BP_PACK_REF");
    let override_ref = std::env::var("BP_PACK_REF").ok();
    let vcs_info = std::fs::read_to_string(manifest_dir.join(".cargo_vcs_info.json")).ok();
    let git_head = git_head(manifest_dir);
    let version = std::env::var("CARGO_PKG_VERSION")?;

    let pack_ref = pack_ref::choose(
        override_ref.as_deref(),
        vcs_info.as_deref(),
        git_head.as_deref(),
        &version,
    );
    let release_tag = pack_ref::release_tag(override_ref.as_deref(), vcs_info.as_deref(), &version);
    println!("cargo::rustc-env=BP_PACK_REF={pack_ref}");
    println!(
        "cargo::rustc-env=BP_LONG_VERSION={}",
        pack_ref::long_version(&version, &pack_ref, release_tag.as_deref())
    );
    println!(
        "cargo::rustc-env=BP_RELEASE_TAG={}",
        release_tag.unwrap_or_default()
    );
    Ok(())
}

/// The commit checked out when `manifest_dir` is the top of a git checkout (not merely inside
/// some other repository), rebuilding whenever `HEAD` moves.
fn git_head(manifest_dir: &Path) -> Option<String> {
    let toplevel = git(manifest_dir, &["rev-parse", "--show-toplevel"])?;
    if std::fs::canonicalize(&toplevel).ok()? != std::fs::canonicalize(manifest_dir).ok()? {
        return None;
    }

    let mut watched = vec![String::from("HEAD"), String::from("packed-refs")];
    watched.extend(git(manifest_dir, &["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        if let Some(path) = git(manifest_dir, &["rev-parse", "--git-path", &name]) {
            let path = manifest_dir.join(path);
            // A missing path would rerun this script on every build.
            if path.exists() {
                println!("cargo::rerun-if-changed={}", path.display());
            }
        }
    }

    git(manifest_dir, &["rev-parse", "HEAD"])
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|out| !out.is_empty())
}
