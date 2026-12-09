use std::collections::BTreeMap;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use serde::Deserialize;

use crate::error::Error;
use crate::fs::parse_xdg_dir;
use crate::lang::LanguageDefinition;
use crate::lang::LanguageOrigin;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::lang::dynamic::load_grammar;
use crate::pack::LangDownloads;
use crate::pack::load_installed_packs;
use crate::pack::packs_dir;

/// Default project-local config file name.
pub const PROJECT_CONFIG_FILE: &str = ".bp.toml";

#[derive(Debug, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    lang_downloads: Option<LangDownloads>,
    #[serde(default)]
    languages: BTreeMap<String, LanguageConfigEntry>,
}

#[derive(Debug, Deserialize)]
struct LanguageConfigEntry {
    name: Option<String>,
    extensions: Option<Vec<String>>,
    aliases: Option<Vec<String>>,
    test_files: Option<Vec<String>>,
    grammar: Option<String>,
    symbol: Option<String>,
    query: Option<String>,
}

/// Build a [`LanguageRegistry`] from installed language packs plus configured overrides.
///
/// Layers are loaded in ascending precedence:
/// 1. Installed language packs (`BP_LANGS_DIR` or `$XDG_DATA_HOME/backpressure/langs`)
/// 2. User config (`$XDG_CONFIG_HOME/backpressure/config.toml` or `~/.config/backpressure/config.toml`)
/// 3. Nearest `.bp.toml` walking upward from `search_start`
/// 4. Explicit `--config <path>` file (if provided)
pub fn load_registry(
    search_start: &Utf8Path,
    explicit_config: Option<&Utf8Path>,
) -> Result<LanguageRegistry, Error> {
    let mut registry = LanguageRegistry::new();

    if let Ok(packs_root) = packs_dir() {
        load_installed_packs(&mut registry, &packs_root)?;
    }

    if let Some(user_cfg) = discover_user_config() {
        apply_config_file(&mut registry, &user_cfg)?;
    }

    if let Some(project_cfg) = discover_project_config(search_start)
        && explicit_config != Some(project_cfg.as_path())
    {
        apply_config_file(&mut registry, &project_cfg)?;
    }

    if let Some(explicit) = explicit_config {
        apply_config_file(&mut registry, explicit)?;
    }

    Ok(registry)
}

/// Apply a single TOML configuration file onto an existing registry.
pub fn apply_config_file(
    registry: &mut LanguageRegistry,
    config_path: &Utf8Path,
) -> Result<(), Error> {
    let raw = std::fs::read_to_string(config_path).map_err(|err| Error::ReadFile {
        path: config_path.to_owned(),
        source: err,
    })?;
    let parsed: ConfigFile = toml::from_str(&raw).map_err(|err| Error::ParseConfig {
        path: config_path.to_owned(),
        source: err,
    })?;

    let base_dir = config_path.parent().unwrap_or_else(|| Utf8Path::new("."));

    for (slug, entry) in parsed.languages {
        register_config_language(registry, base_dir, config_path, &slug, entry)?;
    }

    Ok(())
}

fn register_config_language(
    registry: &mut LanguageRegistry,
    base_dir: &Utf8Path,
    config_path: &Utf8Path,
    slug: &str,
    entry: LanguageConfigEntry,
) -> Result<(), Error> {
    let normalized_slug = slug.to_ascii_lowercase();
    let existing = registry.get(&normalized_slug);

    let display_name = entry
        .name
        .or_else(|| existing.map(|spec| spec.display_name().to_owned()))
        .unwrap_or_else(|| capitalize_slug(&normalized_slug));

    let extensions = match entry.extensions {
        Some(exts) if !exts.is_empty() => exts,
        _ => existing
            .map(|spec| spec.extensions().to_vec())
            .filter(|exts| !exts.is_empty())
            .ok_or_else(|| Error::MissingExtensions {
                language: normalized_slug.clone(),
                config: config_path.to_owned(),
            })?,
    };

    let aliases = entry
        .aliases
        .or_else(|| existing.map(|spec| spec.aliases().to_vec()))
        .unwrap_or_default();

    let test_patterns = entry.test_files.unwrap_or_default();

    let (ts_language, library) = match entry.grammar {
        Some(grammar_raw) => {
            let grammar_path = resolve_config_path(base_dir, &grammar_raw);
            let symbol = entry
                .symbol
                .unwrap_or_else(|| format!("tree_sitter_{}", normalized_slug.replace('-', "_")));
            let (lang, lib) = load_grammar(&display_name, &grammar_path, &symbol)?;
            (lang, Some(lib))
        }
        None => match existing {
            Some(spec) => {
                let compiled = spec.compiled()?;
                (compiled.ts_language().clone(), compiled.library())
            }
            None => {
                return Err(Error::MissingGrammar {
                    language: normalized_slug,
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
                language: normalized_slug,
                config: config_path.to_owned(),
            });
        }
    };

    let def = LanguageDefinition::new(
        normalized_slug,
        display_name,
        LanguageOrigin::Config,
        ts_language,
        query_source,
    )
    .with_extensions(extensions)
    .with_aliases(aliases)
    .with_test_patterns(test_patterns)
    .with_library(library);

    registry.register(LanguageSpec::from_definition(def)?);
    Ok(())
}

/// Resolve the effective `lang_downloads` policy from `BP_LANG_DOWNLOADS` and layered configs.
#[must_use]
pub fn load_lang_downloads_policy(
    search_start: &Utf8Path,
    explicit_config: Option<&Utf8Path>,
) -> LangDownloads {
    if let Some(env_policy) = LangDownloads::from_env() {
        return env_policy;
    }

    let mut policy = LangDownloads::default();
    let candidates = [
        discover_user_config(),
        discover_project_config(search_start).filter(|cfg| explicit_config != Some(cfg.as_path())),
        explicit_config.map(Utf8Path::to_owned),
    ];

    for path in candidates.into_iter().flatten() {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(parsed) = toml::from_str::<ConfigFile>(&raw)
            && let Some(configured) = parsed.lang_downloads
        {
            policy = configured;
        }
    }

    policy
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

fn capitalize_slug(slug: &str) -> String {
    let mut chars = slug.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
