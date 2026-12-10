#![allow(
    dead_code,
    reason = "Shared test/bench helper module included via #[path]"
)]

use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
use backpressure::pack::Catalog;
use backpressure::pack::CatalogPack;
use backpressure::pack::PACKS_DIR_ENV;
use backpressure::pack::PackSource;
use backpressure::pack::install::ReinstallMode;
use backpressure::pack::install::install_packs_parallel;
use backpressure::pack::load_pack_dir;
use camino::Utf8PathBuf;

/// Directory where integration tests and benchmarks install/load compiled language packs.
///
/// Respects `BP_LANGS_DIR` when set (used by CI to point at cached packs), otherwise defaults
/// to `<repo>/target/test-langs` so local runs stay fast and self-contained.
pub fn test_packs_root() -> Utf8PathBuf {
    if let Ok(raw) = std::env::var(PACKS_DIR_ENV)
        && !raw.is_empty()
    {
        return Utf8PathBuf::from(raw);
    }
    Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-langs")
}

/// Ensure the named official packs from `langs/` are installed (idempotently) and load only
/// those packs into a [`LanguageRegistry`].
pub fn pack_registry(pack_names: &[&str]) -> Result<LanguageRegistry, Error> {
    let packs_root = test_packs_root();
    let repo_langs = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("langs");
    let sources: Vec<PackSource> = pack_names
        .iter()
        .map(|name| PackSource::Path(repo_langs.join(name)))
        .collect();

    let installed = install_packs_parallel(&packs_root, &sources, ReinstallMode::IfNeeded)?;

    let mut registry = LanguageRegistry::new();
    for pack in &installed {
        load_pack_dir(&mut registry, pack.dest())?;
    }
    Ok(registry)
}

/// Ensure every official pack in `langs/catalog.toml` is installed and loaded into a
/// [`LanguageRegistry`].
pub fn all_packs_registry() -> Result<LanguageRegistry, Error> {
    let names: Vec<&str> = Catalog::embedded()
        .packs()
        .iter()
        .map(CatalogPack::name)
        .collect();
    pack_registry(&names)
}
