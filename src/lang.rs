pub mod builtin;
pub mod dynamic;

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::Arc;

use camino::Utf8Path;
use globset::Glob;
use globset::GlobSet;
use globset::GlobSetBuilder;
use libloading::Library;
use tree_sitter::Language;
use tree_sitter::Parser;
use tree_sitter::Query;

use crate::error::Error;
use crate::query::CaptureKind;

/// Whether a language came from the built-in bundle or an external plugin config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageOrigin {
    Builtin,
    Plugin,
}

/// Whether a file is classified as production code or a test file based on its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRole {
    Production,
    Test,
}

/// Complete specification for a single language (built-in or dynamically loaded).
pub struct LanguageSpec {
    slug: Arc<str>,
    display_name: Arc<str>,
    origin: LanguageOrigin,
    extensions: Vec<String>,
    aliases: Vec<String>,
    test_globs: GlobSet,
    // Keep `query` and `ts_language` declared before `library`: Rust drops fields
    // in declaration order, ensuring Tree-sitter structures drop before dlclose.
    query: Query,
    capture_kinds: Vec<CaptureKind>,
    ts_language: Language,
    library: Option<Arc<Library>>,
}

impl std::fmt::Debug for LanguageSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanguageSpec")
            .field("slug", &self.slug)
            .field("display_name", &self.display_name)
            .field("origin", &self.origin)
            .field("extensions", &self.extensions)
            .finish_non_exhaustive()
    }
}

/// Builder input for registering a language with [`LanguageRegistry`].
pub struct LanguageDefinition {
    slug: String,
    display_name: String,
    origin: LanguageOrigin,
    extensions: Vec<String>,
    aliases: Vec<String>,
    test_patterns: Vec<String>,
    ts_language: Language,
    query_source: String,
    library: Option<Arc<Library>>,
}

impl LanguageDefinition {
    #[must_use]
    pub fn new(
        slug: String,
        display_name: String,
        origin: LanguageOrigin,
        ts_language: Language,
        query_source: String,
    ) -> Self {
        Self {
            slug,
            display_name,
            origin,
            extensions: Vec::new(),
            aliases: Vec::new(),
            test_patterns: Vec::new(),
            ts_language,
            query_source,
            library: None,
        }
    }

    #[must_use]
    pub fn with_extensions(mut self, extensions: Vec<String>) -> Self {
        self.extensions = extensions;
        self
    }

    #[must_use]
    pub fn with_aliases(mut self, aliases: Vec<String>) -> Self {
        self.aliases = aliases;
        self
    }

    #[must_use]
    pub fn with_test_patterns(mut self, test_patterns: Vec<String>) -> Self {
        self.test_patterns = test_patterns;
        self
    }

    #[must_use]
    pub fn with_library(mut self, library: Option<Arc<Library>>) -> Self {
        self.library = library;
        self
    }
}

impl LanguageSpec {
    /// Validate grammar ABI compatibility, compile the `.scm` query, and build a spec.
    pub fn from_definition(def: LanguageDefinition) -> Result<Self, Error> {
        let mut parser = Parser::new();
        parser
            .set_language(&def.ts_language)
            .map_err(|err| Error::LanguageSetup {
                language: def.display_name.clone(),
                source: err,
            })?;

        let query =
            Query::new(&def.ts_language, &def.query_source).map_err(|err| Error::InvalidQuery {
                language: def.display_name.clone(),
                source: err,
            })?;
        let capture_kinds = CaptureKind::table_for_query(&query);

        let test_globs = compile_globs(&def.display_name, &def.test_patterns)?;

        let extensions = def
            .extensions
            .into_iter()
            .map(|ext| ext.trim_start_matches('.').to_ascii_lowercase())
            .collect();
        let aliases = def
            .aliases
            .into_iter()
            .map(|alias| alias.to_ascii_lowercase())
            .collect();

        Ok(Self {
            slug: Arc::from(def.slug.to_ascii_lowercase()),
            display_name: Arc::from(def.display_name),
            origin: def.origin,
            extensions,
            aliases,
            test_globs,
            query,
            capture_kinds,
            ts_language: def.ts_language,
            library: def.library,
        })
    }

    #[must_use]
    pub fn slug(&self) -> &str {
        &self.slug
    }

    #[must_use]
    pub fn slug_arc(&self) -> Arc<str> {
        Arc::clone(&self.slug)
    }

    #[must_use]
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    #[must_use]
    pub fn display_name_arc(&self) -> Arc<str> {
        Arc::clone(&self.display_name)
    }

    #[must_use]
    pub const fn origin(&self) -> LanguageOrigin {
        self.origin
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
    pub const fn ts_language(&self) -> &Language {
        &self.ts_language
    }

    #[must_use]
    pub const fn query(&self) -> &Query {
        &self.query
    }

    #[must_use]
    pub fn capture_kinds(&self) -> &[CaptureKind] {
        &self.capture_kinds
    }

    #[must_use]
    pub fn library(&self) -> Option<Arc<Library>> {
        self.library.as_ref().map(Arc::clone)
    }

    /// Classify whether a file path represents a test file for this language.
    #[must_use]
    pub fn file_role(&self, path: &Utf8Path) -> FileRole {
        let file_name = path.file_name().unwrap_or("");
        if self.test_globs.is_match(path.as_str()) || self.test_globs.is_match(file_name) {
            FileRole::Test
        } else {
            FileRole::Production
        }
    }
}

/// Registry holding built-in and dynamically loaded language specifications.
#[derive(Debug, Default)]
pub struct LanguageRegistry {
    specs: BTreeMap<String, LanguageSpec>,
    extensions: HashMap<String, String>,
    aliases: HashMap<String, String>,
}

impl LanguageRegistry {
    /// Build a registry pre-populated with all built-in languages.
    pub fn with_builtins() -> Result<Self, Error> {
        let mut registry = Self::default();
        builtin::register_all(&mut registry)?;
        Ok(registry)
    }

    /// Register or override a language specification.
    pub fn register(&mut self, spec: LanguageSpec) {
        let slug = spec.slug().to_owned();

        // Remove stale extension/alias pointers if overriding an existing slug.
        self.extensions.retain(|_, target| target != &slug);
        self.aliases.retain(|_, target| target != &slug);

        for ext in &spec.extensions {
            self.extensions.insert(ext.clone(), slug.clone());
        }
        self.aliases.insert(slug.clone(), slug.clone());
        for alias in &spec.aliases {
            self.aliases.insert(alias.clone(), slug.clone());
        }

        self.specs.insert(slug, spec);
    }

    /// Look up a registered language by canonical slug.
    #[must_use]
    pub fn get(&self, slug: &str) -> Option<&LanguageSpec> {
        self.specs.get(&slug.to_ascii_lowercase())
    }

    /// Resolve a CLI `--lang` filter value (canonical slug or alias).
    #[must_use]
    pub fn resolve_cli_name(&self, name: &str) -> Option<&LanguageSpec> {
        let key = name.to_ascii_lowercase();
        let slug = self.aliases.get(&key)?;
        self.specs.get(slug)
    }

    /// Detect a registered language from a file path, skipping minified bundles and `.d.ts`.
    #[must_use]
    pub fn for_path(&self, path: &Utf8Path) -> Option<&LanguageSpec> {
        let file_name = path.file_name()?;
        if is_ignored_bundle(file_name) {
            return None;
        }
        let ext = path.extension()?.to_ascii_lowercase();
        let slug = self.extensions.get(&ext)?;
        self.specs.get(slug)
    }

    /// Iterate over all registered languages sorted by canonical slug.
    pub fn iter(&self) -> impl Iterator<Item = &LanguageSpec> {
        self.specs.values()
    }
}

fn is_ignored_bundle(file_name: &str) -> bool {
    file_name.ends_with(".min.js")
        || file_name.ends_with(".min.mjs")
        || file_name.ends_with(".min.cjs")
        || file_name.ends_with(".d.ts")
}

fn compile_globs(language: &str, patterns: &[String]) -> Result<GlobSet, Error> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).map_err(|err| Error::InvalidGlob {
            language: language.to_owned(),
            pattern: pattern.clone(),
            source: err,
        })?;
        builder.add(glob);
    }
    builder.build().map_err(|err| Error::InvalidGlob {
        language: language.to_owned(),
        pattern: patterns.join(", "),
        source: err,
    })
}
