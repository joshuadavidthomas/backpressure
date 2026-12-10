use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::OnceLock;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use globset::Glob;
use globset::GlobSet;
use globset::GlobSetBuilder;
use libloading::Library;
use serde::Deserialize;
use serde::Serialize;
use tree_sitter::Language;
use tree_sitter::Parser;
use tree_sitter::Query;
use tree_sitter_language::LanguageFn;

use crate::error::Error;
use crate::query::CaptureKind;

type RawLanguageFn = unsafe extern "C" fn() -> *const ();

/// Lowercase identifier of a language, such as `rust` or `typescript`.
///
/// Pack manifests, install receipts, and `.bp.toml` files key languages by slug, and
/// [`LanguageRegistry`] looks languages up by it. Slugs compare case-insensitively because
/// the constructor lowercases them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
pub struct LanguageSlug(Arc<str>);

impl LanguageSlug {
    #[must_use]
    pub fn new(slug: &str) -> Self {
        Self(Arc::from(slug.to_ascii_lowercase()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Display name used when a pack or config file names none: the slug, capitalized.
    #[must_use]
    pub fn default_display_name(&self) -> String {
        let mut chars = self.0.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    }

    /// The slug as a C identifier, as Tree-sitter grammars spell it: `-` becomes `_`.
    #[must_use]
    pub fn c_ident(&self) -> String {
        self.0.replace('-', "_")
    }

    /// Grammar symbol used when a pack or config file names none: `tree_sitter_<ident>`.
    #[must_use]
    pub fn default_symbol(&self) -> String {
        format!("tree_sitter_{}", self.c_ident())
    }
}

impl fmt::Display for LanguageSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Borrow<str> for LanguageSlug {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<String> for LanguageSlug {
    fn from(slug: String) -> Self {
        Self::new(&slug)
    }
}

impl From<LanguageSlug> for String {
    fn from(slug: LanguageSlug) -> Self {
        slug.0.to_string()
    }
}

/// Whether a language came from an installed language pack or a config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageOrigin {
    Pack,
    Config,
}

/// Whether a file is classified as production code or a test file based on its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRole {
    Production,
    Test,
}

/// Tree-sitter grammar loaded from a shared library, which stays loaded while this value lives.
#[derive(Clone)]
pub struct LoadedGrammar {
    // Keep `language` declared before `_library`: Rust drops fields in declaration order,
    // and `language` points into the library's code and data.
    language: Language,
    _library: Arc<Library>,
}

impl LoadedGrammar {
    #[must_use]
    pub const fn language(&self) -> &Language {
        &self.language
    }
}

/// Loaded Tree-sitter grammar, compiled `.scm` query, and pre-resolved capture table.
pub struct CompiledLanguage {
    // Keep `query` declared before `grammar`: Rust drops fields in declaration order,
    // ensuring the query drops before the grammar's library is closed.
    query: Query,
    capture_kinds: Vec<CaptureKind>,
    grammar: LoadedGrammar,
}

impl CompiledLanguage {
    #[must_use]
    pub const fn ts_language(&self) -> &Language {
        self.grammar.language()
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
    pub const fn grammar(&self) -> &LoadedGrammar {
        &self.grammar
    }

    fn build(
        display_name: &str,
        grammar: LoadedGrammar,
        query_source: &str,
    ) -> Result<Self, Error> {
        let mut parser = Parser::new();
        parser
            .set_language(grammar.language())
            .map_err(|err| Error::LanguageSetup {
                language: display_name.to_owned(),
                source: err,
            })?;

        let query =
            Query::new(grammar.language(), query_source).map_err(|err| Error::InvalidQuery {
                language: display_name.to_owned(),
                source: err,
            })?;
        let capture_kinds = CaptureKind::table_for_query(&query);

        Ok(Self {
            query,
            capture_kinds,
            grammar,
        })
    }
}

struct LazyGrammarSource {
    lib_path: Utf8PathBuf,
    symbol: String,
    query_path: Utf8PathBuf,
}

enum GrammarState {
    Eager(CompiledLanguage),
    Lazy {
        source: LazyGrammarSource,
        loaded: OnceLock<Result<CompiledLanguage, Arc<Error>>>,
    },
}

/// Complete specification for a single language (installed pack or config override).
pub struct LanguageSpec {
    slug: LanguageSlug,
    display_name: Arc<str>,
    origin: LanguageOrigin,
    extensions: Vec<String>,
    aliases: Vec<String>,
    test_globs: GlobSet,
    grammar: GrammarState,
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

/// Builder input for registering an eagerly loaded language with [`LanguageRegistry`].
pub struct LanguageDefinition {
    slug: LanguageSlug,
    display_name: String,
    origin: LanguageOrigin,
    extensions: Vec<String>,
    aliases: Vec<String>,
    test_patterns: Vec<String>,
    grammar: LoadedGrammar,
    query_source: String,
}

impl LanguageDefinition {
    #[must_use]
    pub fn new(
        slug: LanguageSlug,
        display_name: String,
        origin: LanguageOrigin,
        grammar: LoadedGrammar,
        query_source: String,
    ) -> Self {
        Self {
            slug,
            display_name,
            origin,
            extensions: Vec::new(),
            aliases: Vec::new(),
            test_patterns: Vec::new(),
            grammar,
            query_source,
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
}

/// Builder input for registering a lazily loaded pack language with [`LanguageRegistry`].
///
/// Defers `dlopen` and Tree-sitter `.scm` query compilation until a file with a matching
/// extension is actually encountered, keeping CLI startup fast even with many packs installed.
pub struct LazyLanguageDefinition {
    slug: LanguageSlug,
    display_name: String,
    origin: LanguageOrigin,
    extensions: Vec<String>,
    aliases: Vec<String>,
    test_patterns: Vec<String>,
    lib_path: Utf8PathBuf,
    symbol: String,
    query_path: Utf8PathBuf,
}

impl LazyLanguageDefinition {
    #[must_use]
    pub fn new(
        slug: LanguageSlug,
        display_name: String,
        origin: LanguageOrigin,
        lib_path: Utf8PathBuf,
        symbol: String,
        query_path: Utf8PathBuf,
    ) -> Self {
        Self {
            slug,
            display_name,
            origin,
            extensions: Vec::new(),
            aliases: Vec::new(),
            test_patterns: Vec::new(),
            lib_path,
            symbol,
            query_path,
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
}

impl LanguageSpec {
    /// Compile and validate a [`LanguageDefinition`] into an eagerly loaded [`LanguageSpec`].
    pub fn from_definition(def: LanguageDefinition) -> Result<Self, Error> {
        let compiled = CompiledLanguage::build(&def.display_name, def.grammar, &def.query_source)?;
        let test_globs = compile_globs(&def.display_name, &def.test_patterns)?;

        Ok(Self {
            slug: def.slug,
            display_name: Arc::from(def.display_name),
            origin: def.origin,
            extensions: normalize_extensions(def.extensions),
            aliases: normalize_aliases(def.aliases),
            test_globs,
            grammar: GrammarState::Eager(compiled),
        })
    }

    /// Build a [`LanguageSpec`] whose shared library and `.scm` query load on first use.
    pub fn from_lazy(def: LazyLanguageDefinition) -> Result<Self, Error> {
        let test_globs = compile_globs(&def.display_name, &def.test_patterns)?;

        Ok(Self {
            slug: def.slug,
            display_name: Arc::from(def.display_name),
            origin: def.origin,
            extensions: normalize_extensions(def.extensions),
            aliases: normalize_aliases(def.aliases),
            test_globs,
            grammar: GrammarState::Lazy {
                source: LazyGrammarSource {
                    lib_path: def.lib_path,
                    symbol: def.symbol,
                    query_path: def.query_path,
                },
                loaded: OnceLock::new(),
            },
        })
    }

    /// Return the loaded grammar + compiled query, initializing lazily on first access.
    pub fn compiled(&self) -> Result<&CompiledLanguage, Error> {
        match &self.grammar {
            GrammarState::Eager(compiled) => Ok(compiled),
            GrammarState::Lazy { source, loaded } => {
                let result = loaded.get_or_init(|| {
                    load_compiled_from_source(&self.display_name, source).map_err(Arc::new)
                });
                result.as_ref().map_err(|err| Error::LoadPackRuntime {
                    language: self.display_name.to_string(),
                    source: Arc::clone(err),
                })
            }
        }
    }

    #[must_use]
    pub const fn slug(&self) -> &LanguageSlug {
        &self.slug
    }

    #[must_use]
    pub fn slug_arc(&self) -> Arc<str> {
        Arc::clone(&self.slug.0)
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

fn load_compiled_from_source(
    display_name: &str,
    source: &LazyGrammarSource,
) -> Result<CompiledLanguage, Error> {
    let grammar = load_grammar(display_name, &source.lib_path, &source.symbol)?;
    let query_source =
        std::fs::read_to_string(&source.query_path).map_err(|err| Error::ReadFile {
            path: source.query_path.clone(),
            source: err,
        })?;
    CompiledLanguage::build(display_name, grammar, &query_source)
}

fn normalize_extensions(extensions: Vec<String>) -> Vec<String> {
    extensions
        .into_iter()
        .map(|ext| ext.trim_start_matches('.').to_ascii_lowercase())
        .collect()
}

fn normalize_aliases(aliases: Vec<String>) -> Vec<String> {
    aliases
        .into_iter()
        .map(|alias| alias.to_ascii_lowercase())
        .collect()
}

/// Registry holding installed language packs and configured language overrides.
#[derive(Debug, Default)]
pub struct LanguageRegistry {
    specs: BTreeMap<LanguageSlug, LanguageSpec>,
    extensions: HashMap<String, LanguageSlug>,
    aliases: HashMap<String, LanguageSlug>,
}

impl LanguageRegistry {
    /// Create an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or override a language specification.
    pub fn register(&mut self, spec: LanguageSpec) {
        let slug = spec.slug().clone();

        // Remove stale extension/alias pointers if overriding an existing slug.
        self.extensions.retain(|_, target| target != &slug);
        self.aliases.retain(|_, target| target != &slug);

        for ext in &spec.extensions {
            self.extensions.insert(ext.clone(), slug.clone());
        }
        self.aliases.insert(slug.to_string(), slug.clone());
        for alias in &spec.aliases {
            self.aliases.insert(alias.clone(), slug.clone());
        }

        self.specs.insert(slug, spec);
    }

    /// Look up a registered language by canonical slug.
    #[must_use]
    pub fn get(&self, slug: &LanguageSlug) -> Option<&LanguageSpec> {
        self.specs.get(slug)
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

pub(crate) fn is_ignored_bundle(file_name: &str) -> bool {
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

/// Dynamically load a Tree-sitter grammar shared library (`.dylib`, `.so`, `.dll`).
///
/// Validates that the grammar's ABI version falls within `tree-sitter`'s supported range.
/// Any `Query` built from the grammar must drop before the returned [`LoadedGrammar`].
pub(crate) fn load_grammar(
    language_name: &str,
    library_path: &Utf8Path,
    symbol_name: &str,
) -> Result<LoadedGrammar, Error> {
    // SAFETY: Loading a native shared library executes its platform initializers; the path
    // comes explicitly from an installed language pack or user `.bp.toml` config file.
    let library =
        unsafe { Library::new(library_path.as_std_path()) }.map_err(|err| Error::LoadLibrary {
            language: language_name.to_owned(),
            path: library_path.to_owned(),
            source: err,
        })?;

    let symbol_bytes = format!("{symbol_name}\0");
    // SAFETY: Standard Tree-sitter grammars export `const TSLanguage *tree_sitter_<name>(void)`,
    // which matches `RawLanguageFn`. The returned function pointer stays valid while `library`
    // remains loaded, which the returned `LoadedGrammar` guarantees by owning both.
    let raw_fn: RawLanguageFn = unsafe {
        let sym = library
            .get::<RawLanguageFn>(symbol_bytes.as_bytes())
            .map_err(|err| Error::LoadSymbol {
                language: language_name.to_owned(),
                symbol: symbol_name.to_owned(),
                path: library_path.to_owned(),
                source: err,
            })?;
        *sym
    };

    // SAFETY: `raw_fn` was resolved from a Tree-sitter grammar symbol with the standard C ABI.
    let lang_fn = unsafe { LanguageFn::from_raw(raw_fn) };
    let language = Language::from(lang_fn);

    let abi = language.abi_version();
    if !(tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION)
        .contains(&abi)
    {
        return Err(Error::UnsupportedAbi {
            language: language_name.to_owned(),
            path: library_path.to_owned(),
            found: abi,
            min: tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
            max: tree_sitter::LANGUAGE_VERSION,
        });
    }

    Ok(LoadedGrammar {
        language,
        _library: Arc::new(library),
    })
}
