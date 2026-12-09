pub mod install;

use std::collections::BTreeMap;
use std::sync::LazyLock;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde::Serialize;

use crate::error::Error;
use crate::lang::LanguageDefinition;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::lang::dynamic::load_grammar;

/// Pack manifest file name inside every language pack directory.
pub const PACK_MANIFEST_FILE: &str = "pack.toml";

/// Install metadata file written alongside `pack.toml` when `bp lang add` installs a pack.
pub const INSTALL_META_FILE: &str = "installed.toml";

/// Environment variable overriding the default installed-languages directory.
pub const PACKS_DIR_ENV: &str = "BP_LANGS_DIR";

/// Environment variable overriding the official pack registry URL or local directory.
pub const PACK_REGISTRY_ENV: &str = "BP_LANG_REGISTRY";

const EMBEDDED_CATALOG_TOML: &str = include_str!("../langs/catalog.toml");

/// Metadata describing an official language pack in the embedded catalog.
#[derive(Debug, Clone, Deserialize)]
pub struct CatalogPack {
    name: String,
    display: String,
    description: String,
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default)]
    aliases: Vec<String>,
}

impl CatalogPack {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn display(&self) -> &str {
        &self.display
    }

    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    #[must_use]
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    #[must_use]
    pub fn aliases(&self) -> &[String] {
        &self.aliases
    }
}

#[derive(Debug, Deserialize)]
struct CatalogRegistry {
    repo: String,
    subdir: String,
}

#[derive(Debug, Deserialize)]
struct CatalogFile {
    registry: CatalogRegistry,
    #[serde(default)]
    packs: Vec<CatalogPack>,
}

/// Embedded catalog of official language packs used for `bp lang add` and scan-and-suggest.
#[derive(Debug)]
pub struct Catalog {
    registry_repo: String,
    registry_subdir: String,
    packs: Vec<CatalogPack>,
    by_extension: FxHashMap<String, usize>,
    by_alias: FxHashMap<String, usize>,
}

static EMBEDDED_CATALOG: LazyLock<Catalog> = LazyLock::new(Catalog::parse_embedded);

impl Catalog {
    /// Return the embedded official pack catalog.
    #[must_use]
    pub fn embedded() -> &'static Self {
        &EMBEDDED_CATALOG
    }

    fn parse_embedded() -> Self {
        let Ok(file) = toml::from_str::<CatalogFile>(EMBEDDED_CATALOG_TOML) else {
            return Self {
                registry_repo: String::new(),
                registry_subdir: String::new(),
                packs: Vec::new(),
                by_extension: FxHashMap::default(),
                by_alias: FxHashMap::default(),
            };
        };

        let mut by_extension = FxHashMap::default();
        let mut by_alias = FxHashMap::default();
        for (idx, pack) in file.packs.iter().enumerate() {
            by_alias.insert(pack.name.to_ascii_lowercase(), idx);
            for alias in &pack.aliases {
                by_alias.insert(alias.to_ascii_lowercase(), idx);
            }
            for ext in &pack.extensions {
                by_extension.insert(ext.to_ascii_lowercase(), idx);
            }
        }

        Self {
            registry_repo: file.registry.repo,
            registry_subdir: file.registry.subdir,
            packs: file.packs,
            by_extension,
            by_alias,
        }
    }

    #[must_use]
    pub fn registry_repo(&self) -> &str {
        &self.registry_repo
    }

    #[must_use]
    pub fn registry_subdir(&self) -> &str {
        &self.registry_subdir
    }

    #[must_use]
    pub fn packs(&self) -> &[CatalogPack] {
        &self.packs
    }

    /// Find an official catalog pack by canonical name or alias.
    #[must_use]
    pub fn find(&self, name_or_alias: &str) -> Option<&CatalogPack> {
        let key = name_or_alias.to_ascii_lowercase();
        let idx = *self.by_alias.get(&key)?;
        self.packs.get(idx)
    }

    /// Look up the official catalog pack that handles `extension` (without leading dot).
    #[must_use]
    pub fn pack_for_extension(&self, extension: &str) -> Option<&CatalogPack> {
        let key = extension.to_ascii_lowercase();
        let idx = *self.by_extension.get(&key)?;
        self.packs.get(idx)
    }
}

/// Top-level `pack.toml` manifest inside a language pack directory.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PackManifest {
    pack: PackMetadata,
    #[serde(default)]
    languages: BTreeMap<String, PackLanguageEntry>,
}

impl PackManifest {
    /// Load and validate a `pack.toml` file from disk.
    pub fn load(path: &Utf8Path) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path).map_err(|err| Error::ReadFile {
            path: path.to_owned(),
            source: err,
        })?;
        let manifest: Self = toml::from_str(&raw).map_err(|err| Error::ParseConfig {
            path: path.to_owned(),
            source: err,
        })?;
        manifest.validate(path)?;
        Ok(manifest)
    }

    fn validate(&self, path: &Utf8Path) -> Result<(), Error> {
        validate_pack_name(&self.pack.name)?;
        if self.languages.is_empty() {
            return Err(Error::InvalidPackManifest {
                pack: self.pack.name.clone(),
                path: path.to_owned(),
                detail: String::from("pack must declare at least one [languages.<slug>] entry"),
            });
        }
        for (slug, lang) in &self.languages {
            if lang.extensions.is_empty() {
                return Err(Error::MissingExtensions {
                    language: slug.clone(),
                    config: path.to_owned(),
                });
            }
        }
        Ok(())
    }

    #[must_use]
    pub const fn metadata(&self) -> &PackMetadata {
        &self.pack
    }

    #[must_use]
    pub const fn languages(&self) -> &BTreeMap<String, PackLanguageEntry> {
        &self.languages
    }
}

/// `[pack]` header table inside `pack.toml`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PackMetadata {
    name: String,
    version: String,
    #[serde(default)]
    description: String,
}

impl PackMetadata {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }
}

/// Language definition inside a pack's `[languages.<slug>]` table.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PackLanguageEntry {
    name: Option<String>,
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    test_files: Vec<String>,
    query: String,
    symbol: Option<String>,
    grammar: PackGrammarSource,
}

impl PackLanguageEntry {
    #[must_use]
    pub fn display_name(&self, slug: &str) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| capitalize_slug(&slug.to_ascii_lowercase()))
    }

    #[must_use]
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    #[must_use]
    pub fn aliases(&self) -> &[String] {
        &self.aliases
    }

    #[must_use]
    pub fn test_files(&self) -> &[String] {
        &self.test_files
    }

    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    #[must_use]
    pub fn symbol(&self, slug: &str) -> String {
        self.symbol.clone().unwrap_or_else(|| {
            format!(
                "tree_sitter_{}",
                slug.to_ascii_lowercase().replace('-', "_")
            )
        })
    }

    #[must_use]
    pub const fn grammar(&self) -> &PackGrammarSource {
        &self.grammar
    }
}

/// How a language pack supplies its Tree-sitter shared library.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum PackGrammarSource {
    /// Relative or absolute path to an already-built shared library (`.dylib`/`.so`/`.dll`).
    Prebuilt(String),
    /// Git repository + pinned revision to compile with the host C compiler on install.
    Build(GrammarBuildSpec),
}

/// Source specification for compiling a Tree-sitter grammar on install.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GrammarBuildSpec {
    repo: String,
    rev: String,
    #[serde(default = "default_grammar_src_path")]
    path: String,
}

impl GrammarBuildSpec {
    #[must_use]
    pub fn repo(&self) -> &str {
        &self.repo
    }

    #[must_use]
    pub fn rev(&self) -> &str {
        &self.rev
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

fn default_grammar_src_path() -> String {
    String::from("src")
}

/// Metadata written to `installed.toml` inside an installed pack directory.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InstallMetadata {
    source: String,
    #[serde(default)]
    libraries: BTreeMap<String, String>,
}

impl InstallMetadata {
    #[must_use]
    pub const fn new(source: String, libraries: BTreeMap<String, String>) -> Self {
        Self { source, libraries }
    }

    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    #[must_use]
    pub const fn libraries(&self) -> &BTreeMap<String, String> {
        &self.libraries
    }

    pub fn load(path: &Utf8Path) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path).map_err(|err| Error::ReadFile {
            path: path.to_owned(),
            source: err,
        })?;
        toml::from_str(&raw).map_err(|err| Error::ParseConfig {
            path: path.to_owned(),
            source: err,
        })
    }
}

/// Summary of an installed language pack for display in `bp lang list`.
#[derive(Debug, Clone)]
pub struct InstalledPackSummary {
    name: String,
    version: String,
    description: String,
    source: String,
    languages: Vec<String>,
    extensions: Vec<String>,
    path: Utf8PathBuf,
}

impl InstalledPackSummary {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    #[must_use]
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    #[must_use]
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    #[must_use]
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }
}

/// Resolve the active installed-languages directory.
///
/// Honors `BP_LANGS_DIR`, then `$XDG_DATA_HOME/backpressure/langs`, then the platform default
/// (`~/.local/share/backpressure/langs` on Unix, `%LOCALAPPDATA%\backpressure\langs` on Windows).
pub fn packs_dir() -> Result<Utf8PathBuf, Error> {
    if let Ok(explicit) = std::env::var(PACKS_DIR_ENV)
        && !explicit.is_empty()
    {
        return Ok(Utf8PathBuf::from(explicit));
    }

    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return Ok(Utf8PathBuf::from(xdg).join("backpressure").join("langs"));
    }

    #[cfg(windows)]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.is_empty()
    {
        return Ok(Utf8PathBuf::from(local_app_data)
            .join("backpressure")
            .join("langs"));
    }

    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return Ok(Utf8PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("backpressure")
            .join("langs"));
    }

    Err(Error::PackDirUnavailable)
}

/// Validate a pack directory name so installs and removals cannot escape the packs root.
pub fn validate_pack_name(name: &str) -> Result<(), Error> {
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !name.starts_with('-');
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidPackName {
            name: name.to_owned(),
        })
    }
}

/// Platform-appropriate shared library filename for `slug`.
#[must_use]
pub fn shared_lib_filename(slug: &str) -> String {
    let ident = slug.to_ascii_lowercase().replace('-', "_");
    #[cfg(target_os = "macos")]
    {
        format!("libtree_sitter_{ident}.dylib")
    }
    #[cfg(target_os = "windows")]
    {
        format!("tree_sitter_{ident}.dll")
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        format!("libtree_sitter_{ident}.so")
    }
}

/// Load all installed language packs under `packs_root` into `registry`.
pub fn load_installed_packs(
    registry: &mut LanguageRegistry,
    packs_root: &Utf8Path,
) -> Result<(), Error> {
    for pack_dir in installed_pack_dirs(packs_root)? {
        load_pack_dir(registry, &pack_dir)?;
    }
    Ok(())
}

/// Load a single installed pack directory into `registry`.
pub fn load_pack_dir(registry: &mut LanguageRegistry, pack_dir: &Utf8Path) -> Result<(), Error> {
    let manifest_path = pack_dir.join(PACK_MANIFEST_FILE);
    let manifest = PackManifest::load(&manifest_path)?;

    let meta_path = pack_dir.join(INSTALL_META_FILE);
    let install_meta = if meta_path.is_file() {
        Some(InstallMetadata::load(&meta_path)?)
    } else {
        None
    };

    for (slug, entry) in manifest.languages() {
        let normalized_slug = slug.to_ascii_lowercase();
        let display_name = entry.display_name(&normalized_slug);
        let symbol = entry.symbol(&normalized_slug);

        let lib_path =
            resolve_pack_library_path(pack_dir, &normalized_slug, entry, install_meta.as_ref());
        let (ts_language, library) = load_grammar(&display_name, &lib_path, &symbol)?;

        let query_path = resolve_relative_path(pack_dir, entry.query());
        let query_source = std::fs::read_to_string(&query_path).map_err(|err| Error::ReadFile {
            path: query_path,
            source: err,
        })?;

        let def = LanguageDefinition::new(
            normalized_slug,
            display_name,
            LanguageOrigin::Pack,
            ts_language,
            query_source,
        )
        .with_extensions(entry.extensions().to_vec())
        .with_aliases(entry.aliases().to_vec())
        .with_test_patterns(entry.test_files().to_vec())
        .with_library(Some(library));

        registry.register(LanguageSpec::from_definition(def)?);
    }

    Ok(())
}

/// List metadata for all installed language packs under `packs_root` without loading libraries.
pub fn list_installed_packs(packs_root: &Utf8Path) -> Result<Vec<InstalledPackSummary>, Error> {
    let mut summaries = Vec::new();
    for pack_dir in installed_pack_dirs(packs_root)? {
        let manifest_path = pack_dir.join(PACK_MANIFEST_FILE);
        let manifest = PackManifest::load(&manifest_path)?;
        let meta_path = pack_dir.join(INSTALL_META_FILE);
        let source = if meta_path.is_file() {
            InstallMetadata::load(&meta_path)
                .map_or_else(|_| String::from("local"), |meta| meta.source().to_owned())
        } else {
            String::from("local")
        };

        let mut languages = Vec::new();
        let mut extensions = Vec::new();
        for (slug, lang) in manifest.languages() {
            languages.push(slug.to_ascii_lowercase());
            for ext in lang.extensions() {
                if !extensions.contains(ext) {
                    extensions.push(ext.clone());
                }
            }
        }

        summaries.push(InstalledPackSummary {
            name: manifest.metadata().name().to_owned(),
            version: manifest.metadata().version().to_owned(),
            description: manifest.metadata().description().to_owned(),
            source,
            languages,
            extensions,
            path: pack_dir,
        });
    }
    summaries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(summaries)
}

fn installed_pack_dirs(packs_root: &Utf8Path) -> Result<Vec<Utf8PathBuf>, Error> {
    if !packs_root.is_dir() {
        return Ok(Vec::new());
    }
    let entries = std::fs::read_dir(packs_root).map_err(|err| Error::Fs {
        path: packs_root.to_owned(),
        source: err,
    })?;
    let mut dirs = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|err| Error::Fs {
            path: packs_root.to_owned(),
            source: err,
        })?;
        let Ok(path) = Utf8PathBuf::from_path_buf(entry.path()) else {
            continue;
        };
        if path.is_dir() && path.join(PACK_MANIFEST_FILE).is_file() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn resolve_pack_library_path(
    pack_dir: &Utf8Path,
    slug: &str,
    entry: &PackLanguageEntry,
    install_meta: Option<&InstallMetadata>,
) -> Utf8PathBuf {
    if let Some(meta) = install_meta
        && let Some(rel) = meta.libraries().get(slug)
    {
        return resolve_relative_path(pack_dir, rel);
    }
    match entry.grammar() {
        PackGrammarSource::Prebuilt(raw) => resolve_relative_path(pack_dir, raw),
        PackGrammarSource::Build(_) => pack_dir.join("lib").join(shared_lib_filename(slug)),
    }
}

fn resolve_relative_path(base_dir: &Utf8Path, raw: &str) -> Utf8PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return Utf8PathBuf::from(home).join(rest);
    }
    let path = Utf8Path::new(raw);
    if path.is_absolute() {
        path.to_owned()
    } else {
        base_dir.join(path)
    }
}

fn capitalize_slug(slug: &str) -> String {
    let mut chars = slug.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
