use std::collections::BTreeMap;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use ignore::gitignore::Gitignore;
use ignore::gitignore::GitignoreBuilder;
use serde::Deserialize;

use crate::dupes::DuplicationConfig;
use crate::dupes::TokenNormalization;
use crate::error::Error;
use crate::fs::parse_xdg_dir;
use crate::lang::LanguageDefinition;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSlug;
use crate::lang::LanguageSpec;
use crate::lang::load_grammar;
use crate::pack::load_installed_packs;
use crate::pack::packs_dir;

/// Default project-local config file name.
pub const PROJECT_CONFIG_FILE: &str = ".bp.toml";

#[derive(Debug, Deserialize)]
struct ConfigFile {
    /// Gitignore-style patterns, relative to the config file's directory, that analysis skips.
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    duplicates: DuplicatesConfigEntry,
    #[serde(default)]
    languages: BTreeMap<LanguageSlug, LanguageConfigEntry>,
}

#[derive(Debug, Default, Deserialize)]
struct DuplicatesConfigEntry {
    min_tokens: Option<usize>,
    min_lines: Option<usize>,
    #[serde(default, deserialize_with = "deserialize_optional_normalization")]
    normalized: Option<TokenNormalization>,
}

fn deserialize_optional_normalization<'de, D>(
    deserializer: D,
) -> Result<Option<TokenNormalization>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<bool>::deserialize(deserializer)?;
    Ok(raw.map(|enabled| {
        if enabled {
            TokenNormalization::Normalized
        } else {
            TokenNormalization::Exact
        }
    }))
}

#[derive(Debug, Deserialize)]
struct LanguageConfigEntry {
    name: Option<String>,
    extensions: Option<Vec<String>>,
    aliases: Option<Vec<String>>,
    grammar: Option<String>,
    symbol: Option<String>,
    query: Option<String>,
}

/// Languages, excludes, and duplication thresholds merged from installed packs and config files.
#[derive(Debug)]
pub struct Config {
    registry: LanguageRegistry,
    excludes: Vec<Gitignore>,
    duplication: DuplicationConfig,
}

impl Config {
    /// Active languages.
    #[must_use]
    pub const fn registry(&self) -> &LanguageRegistry {
        &self.registry
    }

    /// One matcher per config file with an `exclude` list, rooted at that file's directory.
    #[must_use]
    pub fn excludes(&self) -> &[Gitignore] {
        &self.excludes
    }

    /// Resolved duplication detection thresholds from layered config files.
    #[must_use]
    pub const fn duplication(&self) -> DuplicationConfig {
        self.duplication
    }

    fn apply_file(&mut self, config_path: &Utf8Path) -> Result<(), Error> {
        let parsed = read_config_file(config_path)?;
        register_config_languages(&mut self.registry, config_path, parsed.languages)?;
        if !parsed.exclude.is_empty() {
            self.excludes
                .push(build_excludes(config_path, &parsed.exclude)?);
        }
        if let Some(min_tokens) = parsed.duplicates.min_tokens {
            self.duplication = self.duplication.with_min_tokens(min_tokens);
        }
        if let Some(min_lines) = parsed.duplicates.min_lines {
            self.duplication = self.duplication.with_min_lines(min_lines);
        }
        if let Some(normalization) = parsed.duplicates.normalized {
            self.duplication = self.duplication.with_normalization(normalization);
        }
        Ok(())
    }
}

/// Load active languages and excludes from installed packs and configured overrides.
///
/// Layers are loaded in ascending precedence:
/// 1. Installed language packs (`BP_LANGS_DIR` or `$XDG_DATA_HOME/backpressure/langs`)
/// 2. User config (`$XDG_CONFIG_HOME/backpressure/config.toml` or `~/.config/backpressure/config.toml`)
/// 3. Nearest `.bp.toml` walking upward from `search_start`
/// 4. Explicit `--config <path>` file (if provided)
///
/// Every layer's `exclude` patterns apply.
pub fn load_config(
    search_start: &Utf8Path,
    explicit_config: Option<&Utf8Path>,
) -> Result<Config, Error> {
    let mut config = Config {
        registry: LanguageRegistry::new(),
        excludes: Vec::new(),
        duplication: DuplicationConfig::default(),
    };

    if let Ok(packs_root) = packs_dir() {
        load_installed_packs(&mut config.registry, &packs_root)?;
    }

    if let Some(user_cfg) = discover_user_config() {
        config.apply_file(&user_cfg)?;
    }

    if let Some(project_cfg) = discover_project_config(search_start)
        && explicit_config != Some(project_cfg.as_path())
    {
        config.apply_file(&project_cfg)?;
    }

    if let Some(explicit) = explicit_config {
        config.apply_file(explicit)?;
    }

    Ok(config)
}

/// Apply the languages from a single TOML configuration file onto an existing registry.
pub fn apply_config_file(
    registry: &mut LanguageRegistry,
    config_path: &Utf8Path,
) -> Result<(), Error> {
    let parsed = read_config_file(config_path)?;
    register_config_languages(registry, config_path, parsed.languages)
}

fn read_config_file(config_path: &Utf8Path) -> Result<ConfigFile, Error> {
    let raw = std::fs::read_to_string(config_path).map_err(|err| Error::ReadFile {
        path: config_path.to_owned(),
        source: err,
    })?;
    toml::from_str(&raw).map_err(|err| Error::ParseConfig {
        path: config_path.to_owned(),
        source: err,
    })
}

fn register_config_languages(
    registry: &mut LanguageRegistry,
    config_path: &Utf8Path,
    languages: BTreeMap<LanguageSlug, LanguageConfigEntry>,
) -> Result<(), Error> {
    let base_dir = config_path.parent().unwrap_or_else(|| Utf8Path::new("."));
    for (slug, entry) in languages {
        register_config_language(registry, base_dir, config_path, slug, entry)?;
    }
    Ok(())
}

/// Compile `patterns` as gitignore lines rooted at the config file's canonical directory,
/// so they match the canonical absolute paths that file discovery and `bp diff` check.
fn build_excludes(config_path: &Utf8Path, patterns: &[String]) -> Result<Gitignore, Error> {
    let canonical = std::fs::canonicalize(config_path).map_err(|err| Error::ReadFile {
        path: config_path.to_owned(),
        source: err,
    })?;
    let root = canonical.parent().unwrap_or(&canonical);
    let mut builder = GitignoreBuilder::new(root);
    for pattern in patterns {
        builder
            .add_line(None, pattern)
            .map_err(|source| Error::InvalidExclude {
                pattern: pattern.clone(),
                config: config_path.to_owned(),
                source,
            })?;
    }
    builder.build().map_err(|source| Error::InvalidExclude {
        pattern: patterns.join(", "),
        config: config_path.to_owned(),
        source,
    })
}

fn register_config_language(
    registry: &mut LanguageRegistry,
    base_dir: &Utf8Path,
    config_path: &Utf8Path,
    slug: LanguageSlug,
    entry: LanguageConfigEntry,
) -> Result<(), Error> {
    let existing = registry.get(&slug);

    let display_name = entry
        .name
        .or_else(|| existing.map(|spec| spec.display_name().to_owned()))
        .unwrap_or_else(|| slug.default_display_name());

    let extensions = match entry.extensions {
        Some(exts) if !exts.is_empty() => exts,
        _ => existing
            .map(|spec| spec.extensions().to_vec())
            .filter(|exts| !exts.is_empty())
            .ok_or_else(|| Error::MissingExtensions {
                language: slug.to_string(),
                config: config_path.to_owned(),
            })?,
    };

    let aliases = entry
        .aliases
        .or_else(|| existing.map(|spec| spec.aliases().to_vec()))
        .unwrap_or_default();

    let grammar = match entry.grammar {
        Some(grammar_raw) => {
            let grammar_path = resolve_config_path(base_dir, &grammar_raw);
            let symbol = entry.symbol.unwrap_or_else(|| slug.default_symbol());
            load_grammar(&display_name, &grammar_path, &symbol)?
        }
        None => match existing {
            Some(spec) => spec.compiled()?.grammar().clone(),
            None => {
                return Err(Error::MissingGrammar {
                    language: slug.to_string(),
                    config: config_path.to_owned(),
                });
            }
        },
    };

    let query_source = match entry.query {
        Some(query_raw) => {
            let query_path = resolve_config_path(base_dir, &query_raw);
            std::fs::read_to_string(&query_path).map_err(|err| Error::ReadFile {
                path: query_path,
                source: err,
            })?
        }
        None => {
            return Err(Error::MissingQuery {
                language: slug.to_string(),
                config: config_path.to_owned(),
            });
        }
    };

    let def = LanguageDefinition::new(
        slug,
        display_name,
        LanguageOrigin::Config,
        grammar,
        query_source,
    )
    .with_extensions(extensions)
    .with_aliases(aliases);

    registry.register(LanguageSpec::from_definition(def)?);
    Ok(())
}

fn discover_user_config() -> Option<Utf8PathBuf> {
    let config_root = parse_xdg_dir("XDG_CONFIG_HOME").or_else(|| {
        std::env::var("HOME")
            .ok()
            .filter(|val| !val.is_empty())
            .map(|home| Utf8PathBuf::from(home).join(".config"))
    })?;
    let candidate = config_root.join("backpressure").join("config.toml");
    candidate.is_file().then_some(candidate)
}

fn discover_project_config(start: &Utf8Path) -> Option<Utf8PathBuf> {
    let abs_start = if start.is_absolute() {
        start.to_owned()
    } else {
        let cwd = std::env::current_dir().ok()?;
        let cwd_utf8 = Utf8PathBuf::from_path_buf(cwd).ok()?;
        cwd_utf8.join(start)
    };

    let mut current = if abs_start.is_file() {
        abs_start.parent()?
    } else {
        abs_start.as_path()
    };

    loop {
        let candidate = current.join(PROJECT_CONFIG_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
        current = current.parent()?;
    }
}

fn resolve_config_path(base_dir: &Utf8Path, raw: &str) -> Utf8PathBuf {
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
