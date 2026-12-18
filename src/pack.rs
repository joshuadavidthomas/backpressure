pub mod git;
pub mod install;
#[cfg(test)]
mod pack_ref;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde::Serialize;

use crate::error::Error;
use crate::error::InvalidPackNameReason;
use crate::fs::parse_xdg_dir;
use crate::fs::resolve_path;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSlug;
use crate::lang::LanguageSpec;
use crate::lang::LazyLanguageDefinition;

/// Pack manifest file name inside every language pack directory.
pub const PACK_MANIFEST_FILE: &str = "pack.toml";

/// Install receipt file written last when `bp lang add` installs a pack.
pub const INSTALL_META_FILE: &str = "installed.toml";

/// Current receipt schema version written to `installed.toml`.
pub const CURRENT_RECEIPT_SCHEMA: u32 = 1;

/// Newest `format` in a manifest's `[pack]` table that this version of bp understands.
///
/// The format covers the manifest layout and the query capture vocabulary
/// ([`crate::query::CaptureKind`]). Raise it only for a change an older bp would misread.
pub const SUPPORTED_PACK_FORMAT: u32 = 2;

/// Environment variable overriding the default installed-languages directory.
pub const PACKS_DIR_ENV: &str = "BP_LANGS_DIR";

/// Environment variable overriding the cache directory (`git-v0`, etc.).
pub const CACHE_DIR_ENV: &str = "BP_CACHE_DIR";

/// Environment variable overriding the official pack registry URL or local directory.
pub const PACK_REGISTRY_ENV: &str = "BP_LANG_REGISTRY";

/// Git repository that hosts the official language packs.
const OFFICIAL_REGISTRY_REPO: &str = "https://github.com/joshuadavidthomas/backpressure";

/// Directory inside [`OFFICIAL_REGISTRY_REPO`] holding one subdirectory per official pack.
const OFFICIAL_REGISTRY_SUBDIR: &str = "langs";

/// Git ref of [`OFFICIAL_REGISTRY_REPO`] that official packs are fetched from: the commit or
/// release tag this bp was built from, chosen by `build.rs`, so the packs match this build.
pub const OFFICIAL_PACK_REF: &str = env!("BP_PACK_REF");

/// `(name, pack.toml contents)` for every official pack under `langs/`, embedded by `build.rs`.
const OFFICIAL_PACK_MANIFESTS: &[(&str, &str)] =
    include!(concat!(env!("OUT_DIR"), "/official_packs.rs"));

/// Host OS + architecture key for in-process `dlopen` compatibility.
#[must_use]
pub fn host_target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Metadata describing an official language pack in the embedded catalog.
#[derive(Debug, Clone)]
pub struct CatalogPack {
    name: String,
    display: String,
    description: String,
    extensions: Vec<String>,
    aliases: Vec<String>,
    requires: Vec<String>,
}

impl CatalogPack {
    /// Summarize a pack manifest: the primary language (the one whose slug matches the pack
    /// name) comes first, and every other language's slug is an alias for the pack.
    fn from_manifest(manifest: &PackManifest) -> Self {
        let name = manifest.metadata().name().as_str().to_owned();
        let mut languages: Vec<_> = manifest.languages().iter().collect();
        languages.sort_by_key(|(slug, _)| slug.as_str() != name);

        let display = manifest.metadata().display().map_or_else(
            || {
                languages
                    .first()
                    .filter(|(slug, _)| slug.as_str() == name)
                    .map_or_else(|| name.clone(), |(slug, lang)| lang.display_name(slug))
            },
            str::to_owned,
        );

        let mut extensions = Vec::new();
        let mut aliases = Vec::new();
        for (slug, lang) in languages {
            if slug.as_str() != name {
                push_unique(&mut aliases, slug.as_str());
            }
            for alias in lang.aliases() {
                push_unique(&mut aliases, alias);
            }
            for ext in lang.extensions() {
                push_unique(&mut extensions, ext);
            }
        }

        let requires = manifest
            .metadata()
            .requires()
            .iter()
            .map(|pack| pack.as_str().to_owned())
            .collect();

        Self {
            name,
            display,
            description: manifest.metadata().description().to_owned(),
            extensions,
            aliases,
            requires,
        }
    }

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

    #[must_use]
    pub fn requires(&self) -> &[String] {
        &self.requires
    }
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|existing| existing == value) {
        values.push(value.to_owned());
    }
}

/// Catalog of official language packs, built from the `pack.toml` of every pack under `langs/`
/// embedded at compile time, used for `bp lang add` and scan-and-suggest.
#[derive(Debug)]
pub struct Catalog {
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

    /// Parse every embedded official manifest. A manifest that fails to parse is left out;
    /// the test suite asserts that every pack under `langs/` makes it into the catalog.
    fn parse_embedded() -> Self {
        let packs: Vec<CatalogPack> = OFFICIAL_PACK_MANIFESTS
            .iter()
            .filter_map(|(name, raw)| {
                let path = Utf8PathBuf::from(format!(
                    "{OFFICIAL_REGISTRY_SUBDIR}/{name}/{PACK_MANIFEST_FILE}"
                ));
                PackManifest::parse(raw, &path).ok()
            })
            .map(|manifest| CatalogPack::from_manifest(&manifest))
            .collect();

        let mut by_extension = FxHashMap::default();
        let mut by_alias = FxHashMap::default();
        for (idx, pack) in packs.iter().enumerate() {
            by_alias.insert(pack.name.to_ascii_lowercase(), idx);
            for alias in &pack.aliases {
                by_alias.insert(alias.to_ascii_lowercase(), idx);
            }
            for ext in &pack.extensions {
                by_extension.insert(ext.to_ascii_lowercase(), idx);
            }
        }

        Self {
            packs,
            by_extension,
            by_alias,
        }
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

#[derive(Deserialize)]
struct PackManifestWire {
    pack: PackMetadata,
    #[serde(default)]
    languages: BTreeMap<LanguageSlug, PackLanguageEntry>,
}

impl PackManifestWire {
    fn into_manifest(self, path: &Utf8Path) -> Result<PackManifest, Error> {
        if self.pack.format == 0 {
            return Err(Error::InvalidPackManifest {
                pack: self.pack.name.to_string(),
                path: path.to_owned(),
                detail: String::from("`format` must be 1 or higher"),
            });
        }
        if self.pack.format > SUPPORTED_PACK_FORMAT {
            return Err(Error::UnsupportedPackFormat {
                pack: self.pack.name,
                path: path.to_owned(),
                found: self.pack.format,
                supported: SUPPORTED_PACK_FORMAT,
            });
        }
        if self.languages.is_empty() {
            return Err(Error::InvalidPackManifest {
                pack: self.pack.name.to_string(),
                path: path.to_owned(),
                detail: String::from("pack must declare at least one [languages.<slug>] entry"),
            });
        }
        for (slug, lang) in &self.languages {
            if lang.extensions.is_empty() {
                return Err(Error::MissingExtensions {
                    language: slug.to_string(),
                    config: path.to_owned(),
                });
            }
        }
        Ok(PackManifest {
            pack: self.pack,
            languages: self.languages,
        })
    }
}

/// Top-level `pack.toml` manifest inside a language pack directory.
#[derive(Debug, Clone, Serialize)]
pub struct PackManifest {
    pack: PackMetadata,
    languages: BTreeMap<LanguageSlug, PackLanguageEntry>,
}

impl PackManifest {
    /// Load and parse a `pack.toml` file from disk into a validated manifest.
    pub fn load(path: &Utf8Path) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path).map_err(|err| Error::ReadFile {
            path: path.to_owned(),
            source: err,
        })?;
        Self::parse(&raw, path)
    }

    /// Parse and validate `pack.toml` contents; `path` names the manifest in errors.
    fn parse(raw: &str, path: &Utf8Path) -> Result<Self, Error> {
        let wire: PackManifestWire = toml::from_str(raw).map_err(|err| Error::ParseConfig {
            path: path.to_owned(),
            source: err,
        })?;
        wire.into_manifest(path)
    }

    #[must_use]
    pub const fn metadata(&self) -> &PackMetadata {
        &self.pack
    }

    #[must_use]
    pub const fn languages(&self) -> &BTreeMap<LanguageSlug, PackLanguageEntry> {
        &self.languages
    }
}

/// `[pack]` header table inside `pack.toml`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PackMetadata {
    name: PackName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display: Option<String>,
    version: String,
    /// Pack format the manifest and its queries are written for; see [`SUPPORTED_PACK_FORMAT`].
    format: u32,
    #[serde(default)]
    description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    requires: Vec<PackName>,
}

impl PackMetadata {
    #[must_use]
    pub const fn name(&self) -> &PackName {
        &self.name
    }

    /// Display name shown for the pack; when unset, the catalog uses the name of the language
    /// whose slug matches the pack name, or the pack name itself.
    #[must_use]
    pub fn display(&self) -> Option<&str> {
        self.display.as_deref()
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    #[must_use]
    pub const fn format(&self) -> u32 {
        self.format
    }

    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Official pack names that this pack injects into and benefits from installing alongside it.
    #[must_use]
    pub fn requires(&self) -> &[PackName] {
        &self.requires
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
    query: String,
    symbol: Option<String>,
    grammar: PackGrammarSource,
}

impl PackLanguageEntry {
    #[must_use]
    pub fn display_name(&self, slug: &LanguageSlug) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| slug.default_display_name())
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
    pub fn query(&self) -> &str {
        &self.query
    }

    #[must_use]
    pub fn symbol(&self, slug: &LanguageSlug) -> String {
        self.symbol.clone().unwrap_or_else(|| slug.default_symbol())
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

/// Per-language receipt entry recorded in `installed.toml` (v1).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct InstalledLanguageRecord {
    library: String,
    #[serde(default)]
    grammar_repo: String,
    #[serde(default)]
    grammar_rev: String,
    #[serde(default)]
    query_sha256: String,
    #[serde(default)]
    abi_version: usize,
}

impl InstalledLanguageRecord {
    #[must_use]
    pub const fn new(
        library: String,
        grammar_repo: String,
        grammar_rev: String,
        query_sha256: String,
        abi_version: usize,
    ) -> Self {
        Self {
            library,
            grammar_repo,
            grammar_rev,
            query_sha256,
            abi_version,
        }
    }

    #[must_use]
    pub fn library(&self) -> &str {
        &self.library
    }

    #[must_use]
    pub fn grammar_repo(&self) -> &str {
        &self.grammar_repo
    }

    #[must_use]
    pub fn grammar_rev(&self) -> &str {
        &self.grammar_rev
    }

    #[must_use]
    pub fn query_sha256(&self) -> &str {
        &self.query_sha256
    }

    #[must_use]
    pub const fn abi_version(&self) -> usize {
        self.abi_version
    }
}

/// Where an installed pack came from, so `bp lang update` reinstalls from the same place.
///
/// Receipts store it as `catalog:<name>`, `path:<dir>`, or `git:<url>`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum PackSource {
    Catalog(PackName),
    Path(Utf8PathBuf),
    Git(String),
}

impl fmt::Display for PackSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(name) => write!(f, "catalog:{name}"),
            Self::Path(dir) => write!(f, "path:{dir}"),
            Self::Git(url) => write!(f, "git:{url}"),
        }
    }
}

impl TryFrom<String> for PackSource {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        if let Some(name) = value.strip_prefix("catalog:") {
            Ok(Self::Catalog(PackName::new(name)?))
        } else if let Some(dir) = value.strip_prefix("path:") {
            Ok(Self::Path(Utf8PathBuf::from(dir)))
        } else if let Some(url) = value.strip_prefix("git:") {
            Ok(Self::Git(url.to_owned()))
        } else {
            Err(Error::InvalidPackSource { value })
        }
    }
}

impl From<PackSource> for String {
    fn from(source: PackSource) -> Self {
        source.to_string()
    }
}

/// Wire format for `installed.toml`, supporting both v1 structured receipts and v0 legacy receipts.
#[derive(Debug, Deserialize, Serialize)]
struct ReceiptWire {
    #[serde(default)]
    schema_version: u32,
    source: PackSource,
    #[serde(default)]
    pack_version: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    abi_version: usize,
    /// The official registry ref a catalog pack was fetched at. Receipts written before it was
    /// recorded, and packs from anywhere else, have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_ref: Option<String>,
    #[serde(default)]
    languages: BTreeMap<LanguageSlug, InstalledLanguageRecord>,
    /// Legacy v0 field (`libraries = { rust = "lib/..." }`), migrated in-memory on load.
    #[serde(default, skip_serializing)]
    libraries: BTreeMap<LanguageSlug, String>,
}

/// Metadata written atomically to `installed.toml` inside an installed pack directory.
#[derive(Debug, Clone)]
pub struct InstallMetadata {
    schema_version: u32,
    source: PackSource,
    catalog_ref: Option<String>,
    pack_version: String,
    target: String,
    abi_version: usize,
    languages: BTreeMap<LanguageSlug, InstalledLanguageRecord>,
}

impl InstallMetadata {
    #[must_use]
    pub const fn new(
        source: PackSource,
        catalog_ref: Option<String>,
        pack_version: String,
        target: String,
        abi_version: usize,
        languages: BTreeMap<LanguageSlug, InstalledLanguageRecord>,
    ) -> Self {
        Self {
            schema_version: CURRENT_RECEIPT_SCHEMA,
            source,
            catalog_ref,
            pack_version,
            target,
            abi_version,
            languages,
        }
    }

    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    #[must_use]
    pub const fn source(&self) -> &PackSource {
        &self.source
    }

    /// The official registry ref (a release tag or commit) this catalog pack was fetched at,
    /// when the receipt records one.
    #[must_use]
    pub fn catalog_ref(&self) -> Option<&str> {
        self.catalog_ref.as_deref()
    }

    #[must_use]
    pub fn pack_version(&self) -> &str {
        &self.pack_version
    }

    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    #[must_use]
    pub const fn abi_version(&self) -> usize {
        self.abi_version
    }

    #[must_use]
    pub const fn languages(&self) -> &BTreeMap<LanguageSlug, InstalledLanguageRecord> {
        &self.languages
    }

    #[must_use]
    pub fn library_for(&self, slug: &LanguageSlug) -> Option<&str> {
        self.languages
            .get(slug)
            .map(InstalledLanguageRecord::library)
    }

    /// Serialize this receipt as pretty TOML.
    pub fn to_toml(&self, path: &Utf8Path, pack_name: &str) -> Result<String, Error> {
        let wire = ReceiptWire {
            schema_version: self.schema_version,
            source: self.source.clone(),
            pack_version: self.pack_version.clone(),
            catalog_ref: self.catalog_ref.clone(),
            target: self.target.clone(),
            abi_version: self.abi_version,
            languages: self.languages.clone(),
            libraries: BTreeMap::new(),
        };
        toml::to_string_pretty(&wire).map_err(|err| Error::SerializeReceipt {
            pack: pack_name.to_owned(),
            path: path.to_owned(),
            source: err,
        })
    }

    /// Load and validate `installed.toml`, emitting a clear upgrade message if schema is newer.
    pub fn load(path: &Utf8Path) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path).map_err(|err| Error::ReadFile {
            path: path.to_owned(),
            source: err,
        })?;

        // Forward-compatibility check modeled on uv-python-managed: detect newer schema_version
        // even if new fields would otherwise cause a raw TOML parse error.
        if let Ok(table) = toml::from_str::<toml::Table>(&raw)
            && let Some(found) = table
                .get("schema_version")
                .and_then(toml::Value::as_integer)
            && let Ok(found_u32) = u32::try_from(found)
            && found_u32 > CURRENT_RECEIPT_SCHEMA
        {
            return Err(Error::UnsupportedReceiptSchema {
                path: path.to_owned(),
                found: found_u32,
                supported: CURRENT_RECEIPT_SCHEMA,
            });
        }

        let wire: ReceiptWire = toml::from_str(&raw).map_err(|err| Error::ParseConfig {
            path: path.to_owned(),
            source: err,
        })?;

        let mut languages = wire.languages;
        if languages.is_empty() && !wire.libraries.is_empty() {
            for (slug, lib_path) in wire.libraries {
                languages.insert(
                    slug,
                    InstalledLanguageRecord::new(
                        lib_path,
                        String::new(),
                        String::new(),
                        String::new(),
                        0,
                    ),
                );
            }
        }

        Ok(Self {
            schema_version: wire.schema_version,
            source: wire.source,
            catalog_ref: wire.catalog_ref,
            pack_version: wire.pack_version,
            target: wire.target,
            abi_version: wire.abi_version,
            languages,
        })
    }
}

/// Summary of a healthy installed language pack for display in `bp lang list`.
#[derive(Debug, Clone)]
pub struct InstalledPackSummary {
    name: PackName,
    version: String,
    description: String,
    source: Option<PackSource>,
    catalog_ref: Option<String>,
    languages: Vec<LanguageSlug>,
    extensions: Vec<String>,
    path: Utf8PathBuf,
}

impl InstalledPackSummary {
    #[must_use]
    pub const fn name(&self) -> &PackName {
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

    /// Where the pack was installed from, or `None` when it has no install receipt.
    #[must_use]
    pub const fn source(&self) -> Option<&PackSource> {
        self.source.as_ref()
    }

    /// The official registry ref the pack was fetched at, when its receipt records one.
    #[must_use]
    pub fn catalog_ref(&self) -> Option<&str> {
        self.catalog_ref.as_deref()
    }

    #[must_use]
    pub fn languages(&self) -> &[LanguageSlug] {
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

/// Corrupt or partially-installed pack entry detected during resilient directory scanning.
#[derive(Debug, Clone)]
pub struct CorruptPackSummary {
    name: String,
    path: Utf8PathBuf,
    reason: String,
}

impl CorruptPackSummary {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }

    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// Outcome of scanning a single pack directory under `langs/`.
#[derive(Debug, Clone)]
pub enum PackEntryStatus {
    Healthy(InstalledPackSummary),
    Corrupt(CorruptPackSummary),
}

/// Resolve the active installed-languages directory.
///
/// Honors `BP_LANGS_DIR` (relative or absolute), then absolute `$XDG_DATA_HOME/backpressure/langs`,
/// then the platform default (`~/.local/share/backpressure/langs` on Unix,
/// `%LOCALAPPDATA%\backpressure\langs` on Windows).
pub fn packs_dir() -> Result<Utf8PathBuf, Error> {
    if let Ok(explicit) = std::env::var(PACKS_DIR_ENV)
        && !explicit.is_empty()
    {
        return Ok(Utf8PathBuf::from(explicit));
    }

    if let Some(xdg) = parse_xdg_dir("XDG_DATA_HOME") {
        return Ok(xdg.join("backpressure").join("langs"));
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

/// Resolve the active cache directory (`git-v0/`, etc.).
///
/// Honors `BP_CACHE_DIR` (relative or absolute), then absolute `$XDG_CACHE_HOME/backpressure`,
/// then `~/.cache/backpressure` on Unix or `%LOCALAPPDATA%\backpressure\cache` on Windows.
pub fn cache_dir() -> Result<Utf8PathBuf, Error> {
    if let Ok(explicit) = std::env::var(CACHE_DIR_ENV)
        && !explicit.is_empty()
    {
        return Ok(Utf8PathBuf::from(explicit));
    }

    if let Some(xdg) = parse_xdg_dir("XDG_CACHE_HOME") {
        return Ok(xdg.join("backpressure"));
    }

    #[cfg(windows)]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.is_empty()
    {
        return Ok(Utf8PathBuf::from(local_app_data)
            .join("backpressure")
            .join("cache"));
    }

    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return Ok(Utf8PathBuf::from(home).join(".cache").join("backpressure"));
    }

    Err(Error::CacheDirUnavailable)
}

/// Lowercase language pack name that is safe to use as its directory name under the packs root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct PackName(String);

impl PackName {
    /// Lowercase `name` and check it holds only ASCII letters, digits, `-`, or `_`, so installs
    /// and removals cannot escape the packs root.
    pub fn new(name: &str) -> Result<Self, Error> {
        let name = name.to_ascii_lowercase();
        if name.is_empty() {
            return Err(Error::InvalidPackName {
                name,
                reason: InvalidPackNameReason::Empty,
            });
        }
        if name.starts_with('-') {
            return Err(Error::InvalidPackName {
                name,
                reason: InvalidPackNameReason::LeadingHyphen,
            });
        }
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error::InvalidPackName {
                name,
                reason: InvalidPackNameReason::InvalidCharacter,
            });
        }
        Ok(Self(name))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for PackName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        Self::new(name)
    }
}

impl TryFrom<String> for PackName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        Self::new(&name)
    }
}

impl From<PackName> for String {
    fn from(name: PackName) -> Self {
        name.0
    }
}

/// Platform-appropriate shared library filename for `slug`.
#[must_use]
pub fn shared_lib_filename(slug: &LanguageSlug) -> String {
    let ident = slug.c_ident();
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

/// Load all healthy installed language packs under `packs_root` into `registry`.
///
/// Modeled on `uv-tool`/`uv-python-managed`: skips `.`-prefixed directories (`.locks`,
/// `.installing-*`, `.temp`) and warns instead of aborting if a single pack directory is corrupt.
pub fn load_installed_packs(
    registry: &mut LanguageRegistry,
    packs_root: &Utf8Path,
) -> Result<(), Error> {
    for pack_dir in candidate_pack_dirs(packs_root)? {
        if let Err(err) = load_pack_dir(registry, &pack_dir) {
            let name = pack_dir.file_name().unwrap_or(pack_dir.as_str());
            eprintln!(
                "warning: skipping broken language pack `{name}` ({err}); run `bp lang add --reinstall {name}` or `bp lang remove {name}`"
            );
        }
    }
    Ok(())
}

/// Load a single installed pack directory into `registry` lazily.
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
        let display_name = entry.display_name(slug);
        let symbol = entry.symbol(slug);

        let lib_path = resolve_pack_library_path(pack_dir, slug, entry, install_meta.as_ref());
        let query_path = resolve_path(pack_dir, entry.query());

        let def = LazyLanguageDefinition::new(
            slug.clone(),
            display_name,
            LanguageOrigin::Pack,
            lib_path,
            symbol,
            query_path,
        )
        .with_extensions(entry.extensions().to_vec())
        .with_aliases(entry.aliases().to_vec());

        registry.register(LanguageSpec::from_lazy(def));
    }

    Ok(())
}

/// List only healthy installed language packs under `packs_root` (convenience wrapper).
pub fn list_installed_packs(packs_root: &Utf8Path) -> Result<Vec<InstalledPackSummary>, Error> {
    let mut healthy = Vec::new();
    for entry in inspect_installed_packs(packs_root)? {
        if let PackEntryStatus::Healthy(summary) = entry {
            healthy.push(summary);
        }
    }
    Ok(healthy)
}

/// Inspect all candidate pack directories under `packs_root`, returning both healthy and
/// corrupt/partial entries so `bp lang list` can warn with recovery commands.
pub fn inspect_installed_packs(packs_root: &Utf8Path) -> Result<Vec<PackEntryStatus>, Error> {
    let mut entries = Vec::new();
    for pack_dir in candidate_pack_dirs(packs_root)? {
        let dir_name = pack_dir.file_name().unwrap_or(pack_dir.as_str()).to_owned();
        match inspect_single_pack(&pack_dir) {
            Ok(summary) => entries.push(PackEntryStatus::Healthy(summary)),
            Err(err) => entries.push(PackEntryStatus::Corrupt(CorruptPackSummary {
                name: dir_name,
                path: pack_dir,
                reason: err.to_string(),
            })),
        }
    }
    entries.sort_by(|a, b| pack_status_name(a).cmp(pack_status_name(b)));
    Ok(entries)
}

fn pack_status_name(status: &PackEntryStatus) -> &str {
    match status {
        PackEntryStatus::Healthy(summary) => summary.name().as_str(),
        PackEntryStatus::Corrupt(corrupt) => corrupt.name(),
    }
}

fn inspect_single_pack(pack_dir: &Utf8Path) -> Result<InstalledPackSummary, Error> {
    let manifest_path = pack_dir.join(PACK_MANIFEST_FILE);
    let manifest = PackManifest::load(&manifest_path)?;
    let meta_path = pack_dir.join(INSTALL_META_FILE);
    let (source, catalog_ref) = if meta_path.is_file() {
        let meta = InstallMetadata::load(&meta_path)?;
        (Some(meta.source), meta.catalog_ref)
    } else {
        (None, None)
    };

    let mut languages = Vec::new();
    let mut extensions = Vec::new();
    for (slug, lang) in manifest.languages() {
        languages.push(slug.clone());
        for ext in lang.extensions() {
            if !extensions.contains(ext) {
                extensions.push(ext.clone());
            }
        }
    }

    Ok(InstalledPackSummary {
        name: manifest.metadata().name().clone(),
        version: manifest.metadata().version().to_owned(),
        description: manifest.metadata().description().to_owned(),
        source,
        catalog_ref,
        languages,
        extensions,
        path: pack_dir.to_owned(),
    })
}

/// Enumerate non-hidden subdirectories under `packs_root`, ignoring `.`-prefixed internal dirs
/// (`.locks`, `.installing-*`, `.temp`, `.gitignore`).
fn candidate_pack_dirs(packs_root: &Utf8Path) -> Result<Vec<Utf8PathBuf>, Error> {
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
        let is_hidden = path.file_name().is_some_and(|name| name.starts_with('.'));
        if !is_hidden && path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn resolve_pack_library_path(
    pack_dir: &Utf8Path,
    slug: &LanguageSlug,
    entry: &PackLanguageEntry,
    install_meta: Option<&InstallMetadata>,
) -> Utf8PathBuf {
    if let Some(meta) = install_meta
        && let Some(rel) = meta.library_for(slug)
    {
        return resolve_path(pack_dir, rel);
    }
    match entry.grammar() {
        PackGrammarSource::Prebuilt(raw) => resolve_path(pack_dir, raw),
        PackGrammarSource::Build(_) => pack_dir.join("lib").join(shared_lib_filename(slug)),
    }
}
