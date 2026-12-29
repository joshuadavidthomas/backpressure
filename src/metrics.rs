use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use bstr::ByteSlice;
use camino::Utf8Path;
use num_bigint::BigUint;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde::ser::SerializeStruct;
use tree_sitter::Node;
use tree_sitter::Parser;
use tree_sitter::Range;
use tree_sitter::Tree;

use crate::dupes::DuplicationConfig;
use crate::dupes::DuplicationMode;
use crate::dupes::DuplicationReport;
use crate::dupes::FileTokenInput;
use crate::dupes::SourceToken;
use crate::dupes::TokenNormalization;
use crate::dupes::TokenStream;
use crate::dupes::detect_duplicates;
use crate::dupes::extract_tokens;
use crate::dupes::extract_tokens_with_injections;
use crate::error::Error;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::query::ControlRole;
use crate::query::LogicalOp;
use crate::query::QueryIndex;
use crate::query::RoleLayer;
use crate::query::RoleMarker;
use crate::query::count_merged_rows;

/// Maximum nesting depth when re-parsing `@injection.content` regions into embedded languages.
pub(crate) const MAX_INJECTION_DEPTH: usize = 4;

struct CachedParser {
    language: Option<tree_sitter::Language>,
    parser: Parser,
}

thread_local! {
    static PARSER: RefCell<CachedParser> = RefCell::new(CachedParser {
        language: None,
        parser: Parser::new(),
    });
}

/// Whether single-file analysis also extracts leaf tokens for duplication detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenExtraction {
    Collect(TokenNormalization),
    Skip,
}

/// Metric that ranks the rows of `bp report --by`, `bp diff`, and `bp explain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Cognitive,
    Cyclomatic,
    Nesting,
    NPath,
    Exits,
    Lines,
}

/// Complexity and size values measured for one function, shared by every report that shows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Metrics {
    lines: usize,
    cognitive: u64,
    cyclomatic: u64,
    nesting: u64,
    #[serde(serialize_with = "serialize_npath")]
    npath: BigUint,
    exits: u64,
}

impl Metrics {
    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub const fn cognitive(&self) -> u64 {
        self.cognitive
    }

    #[must_use]
    pub const fn cyclomatic(&self) -> u64 {
        self.cyclomatic
    }

    #[must_use]
    pub const fn nesting(&self) -> u64 {
        self.nesting
    }

    #[must_use]
    pub const fn npath(&self) -> &BigUint {
        &self.npath
    }

    #[must_use]
    pub const fn exits(&self) -> u64 {
        self.exits
    }
}

/// Complexity and size metrics for a single function or method.
#[derive(Debug, Clone, Serialize)]
pub struct FunctionMetrics {
    name: String,
    file: Arc<Utf8Path>,
    language: Arc<str>,
    line: usize,
    end_line: usize,
    #[serde(flatten)]
    metrics: Metrics,
}

impl FunctionMetrics {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn file(&self) -> &Utf8Path {
        &self.file
    }

    #[must_use]
    pub fn file_arc(&self) -> Arc<Utf8Path> {
        Arc::clone(&self.file)
    }

    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    #[must_use]
    pub fn language_arc(&self) -> Arc<str> {
        Arc::clone(&self.language)
    }

    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    #[must_use]
    pub const fn end_line(&self) -> usize {
        self.end_line
    }

    #[must_use]
    pub const fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// Compare two functions descending by `metric`, breaking ties deterministically.
    #[must_use]
    pub fn cmp_by_desc(&self, other: &Self, metric: MetricKind) -> Ordering {
        let (ours, theirs) = (&self.metrics, &other.metrics);
        let primary = match metric {
            MetricKind::Cognitive => theirs.cognitive.cmp(&ours.cognitive),
            MetricKind::Cyclomatic => theirs.cyclomatic.cmp(&ours.cyclomatic),
            MetricKind::Nesting => theirs.nesting.cmp(&ours.nesting),
            MetricKind::NPath => theirs.npath.cmp(&ours.npath),
            MetricKind::Exits => theirs.exits.cmp(&ours.exits),
            MetricKind::Lines => theirs.lines.cmp(&ours.lines),
        };
        primary
            .then_with(|| theirs.cognitive.cmp(&ours.cognitive))
            .then_with(|| self.file.cmp(&other.file))
            .then_with(|| self.line.cmp(&other.line))
            .then_with(|| self.name.cmp(&other.name))
    }
}

/// Metrics aggregated for a single source file.
#[derive(Debug, Clone, Serialize)]
pub struct FileMetrics {
    path: Arc<Utf8Path>,
    language: Arc<str>,
    language_display: Arc<str>,
    lines: usize,
    code_lines: usize,
    comment_lines: usize,
    blank_lines: usize,
    functions: Vec<FunctionMetrics>,
    #[serde(skip)]
    tokens: TokenStream,
}

impl FileMetrics {
    #[must_use]
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }

    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    #[must_use]
    pub fn language_display(&self) -> &str {
        &self.language_display
    }

    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub const fn code_lines(&self) -> usize {
        self.code_lines
    }

    #[must_use]
    pub const fn comment_lines(&self) -> usize {
        self.comment_lines
    }

    #[must_use]
    pub const fn blank_lines(&self) -> usize {
        self.blank_lines
    }

    #[must_use]
    pub fn functions(&self) -> &[FunctionMetrics] {
        &self.functions
    }

    #[must_use]
    pub fn tokens(&self) -> &[SourceToken] {
        self.tokens.tokens()
    }

    #[must_use]
    pub fn token_input(&self) -> FileTokenInput<'_> {
        FileTokenInput::new(
            &self.path,
            &self.language,
            &self.language_display,
            &self.tokens,
        )
    }
}

/// Per-language rollup included in multi-language overviews.
#[derive(Debug, Clone, Serialize)]
pub struct LanguageSummary {
    language: Arc<str>,
    display_name: Arc<str>,
    files: usize,
    functions: usize,
    lines: usize,
    avg_cognitive: f64,
    max_cognitive: u64,
    duplication_pct: f64,
}

impl LanguageSummary {
    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    #[must_use]
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    #[must_use]
    pub const fn functions(&self) -> usize {
        self.functions
    }

    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub const fn avg_cognitive(&self) -> f64 {
        self.avg_cognitive
    }

    #[must_use]
    pub const fn max_cognitive(&self) -> u64 {
        self.max_cognitive
    }

    #[must_use]
    pub const fn duplication_pct(&self) -> f64 {
        self.duplication_pct
    }
}

/// Function with the highest value of a metric, named in that metric's summary row.
#[derive(Debug, Clone)]
pub struct WorstFunction {
    name: String,
    file: Arc<Utf8Path>,
    line: usize,
}

impl WorstFunction {
    fn of(func: &FunctionMetrics) -> Self {
        Self {
            name: func.name().to_owned(),
            file: func.file_arc(),
            line: func.line(),
        }
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn file(&self) -> &Utf8Path {
        &self.file
    }

    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }
}

/// Summary row for a single complexity metric across all analyzed functions.
#[derive(Debug, Clone)]
pub struct MetricSummary {
    total: Option<u64>,
    /// `None` for npath, whose values span orders of magnitude so one function sets the mean.
    avg: Option<f64>,
    p50: Option<String>,
    p95: Option<String>,
    max: String,
    worst: Option<WorstFunction>,
}

// JSON keeps flat `worst_function`, `worst_file`, and `worst_line` keys, all `null` when no
// function was analyzed.
impl Serialize for MetricSummary {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let worst = self.worst.as_ref();
        let mut state = serializer.serialize_struct("MetricSummary", 8)?;
        state.serialize_field("total", &self.total)?;
        state.serialize_field("avg", &self.avg)?;
        state.serialize_field("p50", &self.p50)?;
        state.serialize_field("p95", &self.p95)?;
        state.serialize_field("max", &self.max)?;
        state.serialize_field("worst_function", &worst.map(WorstFunction::name))?;
        state.serialize_field("worst_file", &worst.map(WorstFunction::file))?;
        state.serialize_field("worst_line", &worst.map(WorstFunction::line))?;
        state.end()
    }
}

impl MetricSummary {
    #[must_use]
    pub const fn total(&self) -> Option<u64> {
        self.total
    }

    #[must_use]
    pub const fn avg(&self) -> Option<f64> {
        self.avg
    }

    #[must_use]
    pub fn p50(&self) -> Option<&str> {
        self.p50.as_deref()
    }

    #[must_use]
    pub fn p95(&self) -> Option<&str> {
        self.p95.as_deref()
    }

    #[must_use]
    pub fn max(&self) -> &str {
        &self.max
    }

    #[must_use]
    pub const fn worst(&self) -> Option<&WorstFunction> {
        self.worst.as_ref()
    }
}

/// Count of recognized files skipped because their official language pack is not installed.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UninstalledPackHint {
    pack: String,
    display: String,
    files: usize,
    extensions: Vec<String>,
}

impl UninstalledPackHint {
    #[must_use]
    pub const fn new(pack: String, display: String, files: usize, extensions: Vec<String>) -> Self {
        Self {
            pack,
            display,
            files,
            extensions,
        }
    }

    #[must_use]
    pub fn pack(&self) -> &str {
        &self.pack
    }

    #[must_use]
    pub fn display(&self) -> &str {
        &self.display
    }

    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    #[must_use]
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }
}

/// Full report produced for a set of analyzed files.
#[derive(Debug, Clone, Serialize)]
pub struct RepoReport {
    files: usize,
    functions: usize,
    lines: usize,
    languages: Vec<LanguageSummary>,
    cognitive: MetricSummary,
    cyclomatic: MetricSummary,
    nesting: MetricSummary,
    npath: MetricSummary,
    exits: MetricSummary,
    function_lines: MetricSummary,
    duplication: DuplicationReport,
    file_metrics: Vec<FileMetrics>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    uninstalled_packs: Vec<UninstalledPackHint>,
}

impl RepoReport {
    /// Aggregate per-file metrics into a repo-wide report using default duplication settings.
    #[must_use]
    pub fn from_files(file_metrics: Vec<FileMetrics>) -> Self {
        Self::from_files_with_duplication(file_metrics, DuplicationConfig::default())
    }

    /// Aggregate per-file metrics into a repo-wide report with custom duplication settings.
    #[must_use]
    pub fn from_files_with_duplication(
        file_metrics: Vec<FileMetrics>,
        duplication_config: DuplicationConfig,
    ) -> Self {
        Self::from_files_with_mode(file_metrics, DuplicationMode::Enabled(duplication_config))
    }

    /// Aggregate per-file metrics into a repo-wide report, optionally skipping duplication detection.
    #[must_use]
    pub fn from_files_with_mode(
        mut file_metrics: Vec<FileMetrics>,
        duplication_mode: DuplicationMode,
    ) -> Self {
        file_metrics.sort_by(|a, b| a.path.cmp(&b.path));

        let mut total_lines = 0usize;
        let mut selected: Vec<&FunctionMetrics> = Vec::new();
        for file in &file_metrics {
            total_lines += file.lines;
            selected.extend(file.functions.iter());
        }

        let duplication = match duplication_mode {
            DuplicationMode::Enabled(config) => {
                let token_inputs: Vec<FileTokenInput<'_>> =
                    file_metrics.iter().map(FileMetrics::token_input).collect();
                let mut report = detect_duplicates(&token_inputs, total_lines, config);
                report.attach_functions(|path, start_line| {
                    file_metrics
                        .binary_search_by(|file| file.path().cmp(path))
                        .ok()
                        .and_then(|idx| {
                            find_enclosing_function(file_metrics[idx].functions(), start_line)
                        })
                        .map(str::to_owned)
                });
                report
            }
            DuplicationMode::Disabled => DuplicationReport::default(),
        };

        let dup_by_file = duplication.duplicated_lines_by_file();
        let mut by_lang: BTreeMap<Arc<str>, LanguageAcc> = BTreeMap::new();
        for file in &file_metrics {
            let entry = by_lang
                .entry(Arc::clone(&file.language))
                .or_insert_with(|| LanguageAcc {
                    language: Arc::clone(&file.language),
                    display_name: Arc::clone(&file.language_display),
                    files: 0,
                    functions: 0,
                    lines: 0,
                    total_cognitive: 0,
                    max_cognitive: 0,
                    duplicated_lines: 0,
                });
            entry.files += 1;
            entry.functions += file.functions.len();
            entry.lines += file.lines;
            for func in &file.functions {
                entry.total_cognitive =
                    entry.total_cognitive.saturating_add(func.metrics.cognitive);
                entry.max_cognitive = entry.max_cognitive.max(func.metrics.cognitive);
            }
            let file_dup = dup_by_file
                .get(file.path.as_ref())
                .copied()
                .unwrap_or(0)
                .min(file.lines);
            entry.duplicated_lines += file_dup;
        }
        let languages = by_lang.into_values().map(LanguageAcc::finish).collect();

        let cognitive = summarize_u64(&selected, ShowTotal::Yes, Metrics::cognitive);
        let cyclomatic = summarize_u64(&selected, ShowTotal::Yes, Metrics::cyclomatic);
        let nesting = summarize_u64(&selected, ShowTotal::No, Metrics::nesting);
        let npath = summarize_npath(&selected);
        let exits = summarize_u64(&selected, ShowTotal::Yes, Metrics::exits);
        let function_lines = summarize_u64(&selected, ShowTotal::Yes, |metrics| {
            u64::try_from(metrics.lines()).unwrap_or(u64::MAX)
        });

        Self {
            files: file_metrics.len(),
            functions: selected.len(),
            lines: total_lines,
            languages,
            cognitive,
            cyclomatic,
            nesting,
            npath,
            exits,
            function_lines,
            duplication,
            file_metrics,
            uninstalled_packs: Vec::new(),
        }
    }

    /// Attach counts of recognized files skipped because their language packs are not installed.
    #[must_use]
    pub fn with_uninstalled_packs(mut self, packs: Vec<UninstalledPackHint>) -> Self {
        self.uninstalled_packs = packs;
        self
    }

    #[must_use]
    pub fn uninstalled_packs(&self) -> &[UninstalledPackHint] {
        &self.uninstalled_packs
    }

    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    #[must_use]
    pub const fn functions(&self) -> usize {
        self.functions
    }

    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub fn languages(&self) -> &[LanguageSummary] {
        &self.languages
    }

    #[must_use]
    pub const fn cognitive(&self) -> &MetricSummary {
        &self.cognitive
    }

    #[must_use]
    pub const fn cyclomatic(&self) -> &MetricSummary {
        &self.cyclomatic
    }

    #[must_use]
    pub const fn nesting(&self) -> &MetricSummary {
        &self.nesting
    }

    #[must_use]
    pub const fn npath(&self) -> &MetricSummary {
        &self.npath
    }

    #[must_use]
    pub const fn exits(&self) -> &MetricSummary {
        &self.exits
    }

    /// Lengths of functions, unlike [`Self::lines`], which counts every line of every file.
    #[must_use]
    pub const fn function_lines(&self) -> &MetricSummary {
        &self.function_lines
    }

    #[must_use]
    pub const fn duplication(&self) -> &DuplicationReport {
        &self.duplication
    }

    #[must_use]
    pub fn file_metrics(&self) -> &[FileMetrics] {
        &self.file_metrics
    }

    /// Collect all functions sorted descending by `metric`.
    #[must_use]
    pub fn sorted_functions(&self, metric: MetricKind) -> Vec<&FunctionMetrics> {
        let mut funcs: Vec<&FunctionMetrics> = self
            .file_metrics
            .iter()
            .flat_map(|file| file.functions.iter())
            .collect();
        funcs.sort_by(|a, b| a.cmp_by_desc(b, metric));
        funcs
    }
}

/// Return the name of the innermost function in `functions` whose 1-indexed span covers `line`.
pub(crate) fn find_enclosing_function(functions: &[FunctionMetrics], line: usize) -> Option<&str> {
    let mut best: Option<&FunctionMetrics> = None;
    for func in functions {
        if func.line() <= line && line <= func.end_line() {
            let span = func.end_line().saturating_sub(func.line());
            let is_better = match best {
                None => true,
                Some(current) => {
                    let cur_span = current.end_line().saturating_sub(current.line());
                    span < cur_span || (span == cur_span && func.line() > current.line())
                }
            };
            if is_better {
                best = Some(func);
            }
        }
    }
    best.map(FunctionMetrics::name)
}

/// Analyze a UTF-8 source string for a known path and language specification.
pub fn analyze_source(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &str,
) -> Result<FileMetrics, Error> {
    analyze_bytes(path, spec, source.as_bytes())
}

/// Analyze raw source bytes for a known path and language specification.
///
/// Accepts arbitrary bytes without requiring valid UTF-8 so legacy files with non-UTF-8
/// comments or string literals still parse cleanly via Tree-sitter.
pub fn analyze_bytes(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &[u8],
) -> Result<FileMetrics, Error> {
    analyze_bytes_with_tokens(
        path,
        spec,
        source,
        TokenExtraction::Collect(TokenNormalization::Exact),
    )
}

/// Analyze a UTF-8 source string for a known path and language specification, resolving any
/// `@injection.content` regions against `registry`.
pub fn analyze_source_in_registry(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &str,
    registry: &LanguageRegistry,
) -> Result<FileMetrics, Error> {
    analyze_bytes_in_registry(
        path,
        spec,
        source.as_bytes(),
        TokenExtraction::Collect(TokenNormalization::Exact),
        Some(registry),
    )
}

/// Analyze raw source bytes, optionally skipping leaf-token extraction when duplication is disabled.
pub fn analyze_bytes_with_tokens(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &[u8],
    token_extraction: TokenExtraction,
) -> Result<FileMetrics, Error> {
    analyze_bytes_in_registry(path, spec, source, token_extraction, None)
}

/// Analyze raw source bytes, resolving any `@injection.content` regions against `registry`.
pub fn analyze_bytes_in_registry(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &[u8],
    token_extraction: TokenExtraction,
    registry: Option<&LanguageRegistry>,
) -> Result<FileMetrics, Error> {
    let compiled = spec.compiled()?;
    let tree = parse_with_cached_parser(path, spec, compiled, source)?;
    let index = QueryIndex::build(compiled, &tree, source);

    let shared_path: Arc<Utf8Path> = Arc::from(path);
    let shared_lang = spec.slug_arc();

    let Some(registry) =
        registry.filter(|_| compiled.has_injections() && !index.injections().is_empty())
    else {
        let line_stats = count_lines(source, index.comment_line_count());
        let tokens = match token_extraction {
            TokenExtraction::Collect(normalization) => {
                extract_tokens(&tree, source, &index, normalization)
            }
            TokenExtraction::Skip => TokenStream::default(),
        };
        let functions = collect_function_nodes(tree.root_node(), &index)
            .into_iter()
            .map(|(node, name)| measure_function(node, name, &shared_path, &shared_lang, &index))
            .collect();

        return Ok(FileMetrics {
            path: shared_path,
            language: shared_lang,
            language_display: spec.display_name_arc(),
            lines: line_stats.total,
            code_lines: line_stats.code,
            comment_lines: line_stats.comments,
            blank_lines: line_stats.blanks,
            functions,
            tokens,
        });
    };

    let mut ctx = InjectionAnalysisContext {
        path,
        shared_path: &shared_path,
        shared_lang: &shared_lang,
        source,
        token_extraction,
        registry,
        functions: Vec::new(),
        comment_spans: Vec::new(),
    };
    let tokens = collect_tree_with_injections(&tree, &index, 0, &mut ctx)?;
    let mut functions = ctx.functions;
    let mut comment_spans = ctx.comment_spans;
    functions.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.end_line.cmp(&b.end_line))
    });
    let line_stats = count_lines(source, count_merged_rows(&mut comment_spans));

    Ok(FileMetrics {
        path: shared_path,
        language: shared_lang,
        language_display: spec.display_name_arc(),
        lines: line_stats.total,
        code_lines: line_stats.code,
        comment_lines: line_stats.comments,
        blank_lines: line_stats.blanks,
        functions,
        tokens,
    })
}

struct InjectionAnalysisContext<'a> {
    path: &'a Utf8Path,
    shared_path: &'a Arc<Utf8Path>,
    shared_lang: &'a Arc<str>,
    source: &'a [u8],
    token_extraction: TokenExtraction,
    registry: &'a LanguageRegistry,
    functions: Vec<FunctionMetrics>,
    comment_spans: Vec<(usize, usize)>,
}

pub(crate) fn parse_injected_tree(
    path: &Utf8Path,
    injection: &crate::query::InjectionRange,
    source: &[u8],
    registry: &LanguageRegistry,
    comments_only: InjectionQueryMode,
) -> Result<Option<(Tree, QueryIndex)>, Error> {
    let Some(inj_spec) = registry.resolve_cli_name(injection.language()) else {
        return Ok(None);
    };
    let inj_compiled = inj_spec.compiled()?;
    let inj_tree = parse_range_with_cached_parser(
        path,
        inj_spec,
        inj_compiled,
        source,
        Some(injection.range()),
    )?;
    let inj_index = match comments_only {
        InjectionQueryMode::Full => QueryIndex::build(inj_compiled, &inj_tree, source),
        InjectionQueryMode::CommentsOnly => {
            QueryIndex::comments_only(inj_compiled, &inj_tree, source)
        }
    };
    Ok(Some((inj_tree, inj_index)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InjectionQueryMode {
    Full,
    CommentsOnly,
}

fn collect_tree_with_injections(
    tree: &Tree,
    index: &QueryIndex,
    depth: usize,
    ctx: &mut InjectionAnalysisContext<'_>,
) -> Result<TokenStream, Error> {
    ctx.comment_spans.extend_from_slice(index.comment_spans());
    for (node, name) in collect_function_nodes(tree.root_node(), index) {
        ctx.functions.push(measure_function(
            node,
            name,
            ctx.shared_path,
            ctx.shared_lang,
            index,
        ));
    }

    let mut injected_tokens: FxHashMap<usize, TokenStream> = FxHashMap::default();
    if depth < MAX_INJECTION_DEPTH {
        for injection in index.injections() {
            let Some((inj_tree, inj_index)) = parse_injected_tree(
                ctx.path,
                injection,
                ctx.source,
                ctx.registry,
                InjectionQueryMode::Full,
            )?
            else {
                continue;
            };
            let sub_tokens = collect_tree_with_injections(&inj_tree, &inj_index, depth + 1, ctx)?;
            if matches!(ctx.token_extraction, TokenExtraction::Collect(_)) {
                injected_tokens.insert(injection.node_id(), sub_tokens);
            }
        }
    }

    Ok(match ctx.token_extraction {
        TokenExtraction::Collect(normalization) => extract_tokens_with_injections(
            tree,
            ctx.source,
            index,
            normalization,
            &mut injected_tokens,
        ),
        TokenExtraction::Skip => TokenStream::default(),
    })
}

/// Parse `source` and extract only its non-comment leaf tokens (skipping complexity metrics).
///
/// Used when scanning untouched repository files during `bp diff` to detect clones against
/// existing code without paying for function/control-flow analysis.
pub fn extract_file_tokens(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &[u8],
    normalization: TokenNormalization,
) -> Result<TokenStream, Error> {
    extract_file_tokens_in_registry(path, spec, source, normalization, None)
}

/// Parse `source` and extract leaf tokens, resolving `@injection.content` regions when `registry`
/// is supplied.
pub fn extract_file_tokens_in_registry(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &[u8],
    normalization: TokenNormalization,
    registry: Option<&LanguageRegistry>,
) -> Result<TokenStream, Error> {
    let compiled = spec.compiled()?;
    let tree = parse_with_cached_parser(path, spec, compiled, source)?;
    let index = QueryIndex::comments_only(compiled, &tree, source);
    let Some(registry) =
        registry.filter(|_| compiled.has_injections() && !index.injections().is_empty())
    else {
        return Ok(extract_tokens(&tree, source, &index, normalization));
    };
    extract_tokens_recursive(path, &tree, &index, source, normalization, registry, 0)
}

fn extract_tokens_recursive(
    path: &Utf8Path,
    tree: &Tree,
    index: &QueryIndex,
    source: &[u8],
    normalization: TokenNormalization,
    registry: &LanguageRegistry,
    depth: usize,
) -> Result<TokenStream, Error> {
    let mut injected_tokens: FxHashMap<usize, TokenStream> = FxHashMap::default();
    if depth < MAX_INJECTION_DEPTH {
        for injection in index.injections() {
            let Some((inj_tree, inj_index)) = parse_injected_tree(
                path,
                injection,
                source,
                registry,
                InjectionQueryMode::CommentsOnly,
            )?
            else {
                continue;
            };
            let sub = extract_tokens_recursive(
                path,
                &inj_tree,
                &inj_index,
                source,
                normalization,
                registry,
                depth + 1,
            )?;
            injected_tokens.insert(injection.node_id(), sub);
        }
    }
    Ok(extract_tokens_with_injections(
        tree,
        source,
        index,
        normalization,
        &mut injected_tokens,
    ))
}

pub(crate) fn parse_with_cached_parser(
    path: &Utf8Path,
    spec: &LanguageSpec,
    compiled: &crate::lang::CompiledLanguage,
    source: &[u8],
) -> Result<tree_sitter::Tree, Error> {
    parse_range_with_cached_parser(path, spec, compiled, source, None)
}

pub(crate) fn parse_range_with_cached_parser(
    path: &Utf8Path,
    spec: &LanguageSpec,
    compiled: &crate::lang::CompiledLanguage,
    source: &[u8],
    range: Option<Range>,
) -> Result<tree_sitter::Tree, Error> {
    PARSER.with(|cell| {
        let mut cached = cell.borrow_mut();
        let target_lang = compiled.ts_language();
        if cached.language.as_ref() != Some(target_lang) {
            cached
                .parser
                .set_language(target_lang)
                .map_err(|err| Error::LanguageSetup {
                    language: spec.display_name().to_owned(),
                    source: err,
                })?;
            cached.language = Some(target_lang.clone());
        }
        let ranges = range.as_slice();
        cached
            .parser
            .set_included_ranges(ranges)
            .map_err(|source| Error::IncludedRange {
                path: path.to_owned(),
                language: spec.display_name().to_owned(),
                source,
            })?;
        let parsed = cached.parser.parse(source, None);
        if range.is_some() {
            cached
                .parser
                .set_included_ranges(&[])
                .map_err(|source| Error::IncludedRange {
                    path: path.to_owned(),
                    language: spec.display_name().to_owned(),
                    source,
                })?;
        }
        parsed.ok_or_else(|| Error::ParseFailed {
            path: path.to_owned(),
            language: spec.display_name().to_owned(),
        })
    })
}

#[derive(Debug, Clone, Copy)]
struct LineStats {
    total: usize,
    code: usize,
    comments: usize,
    blanks: usize,
}

fn count_lines(source: &[u8], comment_lines: usize) -> LineStats {
    if source.is_empty() {
        return LineStats {
            total: 0,
            code: 0,
            comments: 0,
            blanks: 0,
        };
    }

    let mut total = 0usize;
    let mut blanks = 0usize;
    for line in source.lines() {
        total += 1;
        if line.trim().is_empty() {
            blanks += 1;
        }
    }

    let comments = comment_lines.min(total.saturating_sub(blanks));
    let code = total.saturating_sub(blanks).saturating_sub(comments);

    LineStats {
        total,
        code,
        comments,
        blanks,
    }
}

/// Every named function in the tree, outermost first, in source order.
pub(crate) fn collect_function_nodes<'tree, 'idx>(
    root: Node<'tree>,
    index: &'idx QueryIndex,
) -> Vec<(Node<'tree>, &'idx str)> {
    let mut out = Vec::new();
    push_function_nodes(root, index, &mut out);
    out
}

fn push_function_nodes<'tree, 'idx>(
    node: Node<'tree>,
    index: &'idx QueryIndex,
    out: &mut Vec<(Node<'tree>, &'idx str)>,
) {
    if !index.has_decl_in(node.start_byte(), node.end_byte()) {
        return;
    }

    if let Some(name) = index.function_name(node) {
        out.push((node, name));
    }

    if node.named_child_count() == 0 {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        push_function_nodes(child, index, out);
    }
}

pub(crate) fn finish_function_metrics(
    fn_node: Node<'_>,
    name: &str,
    path: &Arc<Utf8Path>,
    language_slug: &Arc<str>,
    index: &QueryIndex,
    flow: FlowCounts,
) -> FunctionMetrics {
    let npath = compute_function_npath(fn_node, index);
    let exits = compute_exits(fn_node, flow.explicit_exits, index);

    let line = fn_node.start_position().row + 1;
    let end_line = fn_node.end_position().row + 1;
    let lines = end_line.saturating_sub(line) + 1;

    FunctionMetrics {
        name: name.to_owned(),
        file: Arc::clone(path),
        language: Arc::clone(language_slug),
        line,
        end_line,
        metrics: Metrics {
            lines,
            cognitive: flow.cognitive,
            cyclomatic: flow.cyclomatic,
            nesting: flow.max_nesting,
            npath,
            exits,
        },
    }
}

fn measure_function(
    fn_node: Node<'_>,
    name: &str,
    path: &Arc<Utf8Path>,
    language_slug: &Arc<str>,
    index: &QueryIndex,
) -> FunctionMetrics {
    let flow = walk_function_flow(fn_node, index, &mut ());
    finish_function_metrics(fn_node, name, path, language_slug, index, flow)
}

/// Raw control-flow totals accumulated by a single CST walk of a function body.
#[derive(Clone, Copy)]
pub(crate) struct FlowCounts {
    cognitive: u64,
    cyclomatic: u64,
    max_nesting: u64,
    explicit_exits: u64,
}

impl FlowCounts {
    const fn new() -> Self {
        Self {
            cognitive: 0,
            cyclomatic: 1,
            max_nesting: 0,
            explicit_exits: 0,
        }
    }

    pub(crate) const fn explicit_exits(self) -> u64 {
        self.explicit_exits
    }
}

/// One construct the flow walk scored, with the cognitive and cyclomatic increments it added.
#[derive(Clone, Copy)]
pub(crate) struct FlowScore {
    role: ControlRole,
    marker: Option<RoleMarker>,
    depth: u64,
    cognitive: u64,
    cyclomatic: u64,
}

impl FlowScore {
    /// A construct shown for context that adds nothing to the metrics, such as a closure.
    pub(crate) const fn unscored(role: ControlRole, depth: u64) -> Self {
        Self {
            role,
            marker: None,
            depth,
            cognitive: 0,
            cyclomatic: 0,
        }
    }

    pub(crate) const fn role(self) -> ControlRole {
        self.role
    }

    pub(crate) const fn marker(self) -> Option<RoleMarker> {
        self.marker
    }

    /// Control-flow depth the construct sits at, as `bp explain` displays it.
    pub(crate) const fn depth(self) -> u64 {
        self.depth
    }

    pub(crate) const fn cognitive(self) -> u64 {
        self.cognitive
    }

    pub(crate) const fn cyclomatic(self) -> u64 {
        self.cyclomatic
    }
}

/// Observes the flow walk. The walk alone does the scoring; a sink only sees what was scored,
/// so `bp explain` cannot disagree with `bp report` about a function's metrics.
pub(crate) trait FlowSink {
    fn scored(&mut self, node: Node<'_>, score: FlowScore);

    /// Entering a `@lambda` or `@block` that raises nesting for the control flow inside it.
    fn enter_closure(&mut self);

    /// `role` is the closure's `Lambda` or `Block` role; `depth` is the nesting level control
    /// flow inside it was scored at.
    fn exit_closure(&mut self, node: Node<'_>, role: ControlRole, depth: u64);
}

/// Sink for `bp report`, which only needs the totals.
impl FlowSink for () {
    fn scored(&mut self, _node: Node<'_>, _score: FlowScore) {}

    fn enter_closure(&mut self) {}

    fn exit_closure(&mut self, _node: Node<'_>, _role: ControlRole, _depth: u64) {}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LambdaContext {
    Direct,
    InsideLambda,
}

#[derive(Clone, Copy)]
enum BranchContext {
    Standalone,
    IfContinuation,
}

#[derive(Clone, Copy)]
struct FlowState {
    /// Nesting level that cognitive increments are penalized by (closures raise it).
    nesting: u64,
    /// Depth of the innermost enclosing construct, as `bp explain` displays it.
    depth: u64,
    parent_logical: Option<LogicalOp>,
    lambda: LambdaContext,
    branch: BranchContext,
}

impl FlowState {
    const ROOT: Self = Self {
        nesting: 0,
        depth: 0,
        parent_logical: None,
        lambda: LambdaContext::Direct,
        branch: BranchContext::Standalone,
    };

    /// State for a child that is not part of the current logical-operator sequence.
    const fn standalone(mut self) -> Self {
        self.parent_logical = None;
        self.branch = BranchContext::Standalone;
        self
    }

    const fn nested(self, nesting: u64, depth: u64) -> Self {
        let mut state = self.standalone();
        state.nesting = nesting;
        state.depth = depth;
        state
    }

    const fn if_continuation(self) -> Self {
        let mut state = self.standalone();
        state.branch = BranchContext::IfContinuation;
        state
    }

    const fn logical(self, op: LogicalOp) -> Self {
        let mut state = self.standalone();
        state.parent_logical = Some(op);
        state
    }

    const fn lambda(self) -> Self {
        let mut state = self.block();
        state.lambda = LambdaContext::InsideLambda;
        state
    }

    /// State inside a block: nested one level deeper, but exits still leave the enclosing
    /// function (or lambda).
    const fn block(self) -> Self {
        let mut state = self.standalone();
        state.nesting += 1;
        state
    }
}

/// Score a function body's control flow in one CST walk, reporting each scored construct to `sink`.
pub(crate) fn walk_function_flow<S: FlowSink>(
    fn_node: Node<'_>,
    index: &QueryIndex,
    sink: &mut S,
) -> FlowCounts {
    let mut walker = FlowWalker {
        index,
        root_fn_id: fn_node.id(),
        counts: FlowCounts::new(),
        sink,
    };
    walker.walk_children(fn_node, FlowState::ROOT);
    walker.counts
}

struct FlowWalker<'a, S> {
    index: &'a QueryIndex,
    root_fn_id: usize,
    counts: FlowCounts,
    sink: &'a mut S,
}

impl<S: FlowSink> FlowWalker<'_, S> {
    fn walk(&mut self, node: Node<'_>, state: FlowState) {
        if !self.index.has_flow_in(node.start_byte(), node.end_byte()) {
            return;
        }

        // Nested named functions are reported independently; avoid double-counting them here.
        if node.id() != self.root_fn_id && self.index.is_function(node) {
            return;
        }

        let Some(role) = self.index.role(node) else {
            // Any node between two logical operators ends the sequence: in
            // `(a or b).get(k) or c` the call separates two sequences.
            self.walk_children(node, state.standalone());
            return;
        };
        self.walk_role(node, role, state, RoleLayer::Outer);
    }

    fn walk_role(&mut self, node: Node<'_>, role: ControlRole, state: FlowState, layer: RoleLayer) {
        match role {
            ControlRole::If => self.branch(node, role, 1 + state.nesting, state, layer),
            ControlRole::ElseIf => self.branch(node, role, 1, state, layer),
            ControlRole::Else => self.walk_else(node, state, layer),
            ControlRole::Switch => self.nested_construct(node, role, 0, state, layer),
            ControlRole::Loop | ControlRole::Catch | ControlRole::Ternary => {
                self.nested_construct(node, role, 1, state, layer);
            }
            ControlRole::SwitchArm => {
                self.score(node, role, state.depth, 0, 1, layer);
                self.walk_children(node, state.standalone());
            }
            ControlRole::SwitchDefaultArm => self.walk_children(node, state.standalone()),
            ControlRole::Lambda | ControlRole::Block => {
                // Closures raise nesting for control flow inside them without adding +1 themselves.
                // Only a lambda owns the exits inside it; a block's exits leave the enclosing one.
                let inner = if role == ControlRole::Lambda {
                    state.lambda()
                } else {
                    state.block()
                };
                self.sink.enter_closure();
                self.walk_children(node, inner);
                self.sink.exit_closure(node, role, state.nesting + 1);
            }
            ControlRole::Logical(op) => {
                let cognitive = u64::from(state.parent_logical != Some(op));
                self.score(node, role, state.depth, cognitive, 1, layer);
                let next = state.logical(op);
                if layer == RoleLayer::Outer {
                    self.walk_wrapped(node, role, next);
                } else {
                    self.walk_children(node, next);
                }
            }
            ControlRole::Exit => {
                // Exits inside a closure belong to the closure, not the enclosing function.
                if state.lambda == LambdaContext::Direct {
                    self.counts.explicit_exits += 1;
                    self.score(node, role, state.depth, 0, 0, layer);
                }
                self.walk_children(node, state.standalone());
            }
            ControlRole::LabeledJump => {
                self.score(node, role, state.depth, 1, 0, layer);
                self.walk_children(node, state.standalone());
            }
        }
    }

    fn score(
        &mut self,
        node: Node<'_>,
        role: ControlRole,
        depth: u64,
        cognitive: u64,
        cyclomatic: u64,
        layer: RoleLayer,
    ) {
        self.counts.cognitive += cognitive;
        self.counts.cyclomatic += cyclomatic;
        let marker = self.index.role_marker(node, layer);
        self.sink.scored(
            node,
            FlowScore {
                role,
                marker,
                depth,
                cognitive,
                cyclomatic,
            },
        );
    }

    fn branch(
        &mut self,
        node: Node<'_>,
        role: ControlRole,
        cognitive: u64,
        state: FlowState,
        layer: RoleLayer,
    ) {
        let depth = state.nesting + 1;
        self.counts.max_nesting = self.counts.max_nesting.max(depth);
        self.score(node, role, depth, cognitive, 1, layer);
        if layer == RoleLayer::Outer
            && let Some(inner) = self.index.wrapped_role(node, role)
        {
            self.walk_role(node, inner, state.nested(depth, depth), RoleLayer::Core);
        } else {
            self.walk_branch_children(node, state);
        }
    }

    fn walk_branch_children(&mut self, node: Node<'_>, state: FlowState) {
        let body = state.nested(state.nesting + 1, state.nesting + 1);
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match self.index.role(child) {
                Some(ControlRole::Else | ControlRole::ElseIf) => {
                    self.walk(child, state.if_continuation());
                }
                // Grammars like Elixir place `else_block` inside the `if`'s `do_block` wrapper.
                None if wraps_branch_continuation(child, self.index) => {
                    self.walk_branch_children(child, state);
                }
                _ => self.walk(child, body),
            }
        }
    }

    fn walk_else(&mut self, node: Node<'_>, state: FlowState, layer: RoleLayer) {
        if wraps_elif(node, self.index) {
            self.walk_children(node, state.standalone());
            return;
        }
        let depth = match state.branch {
            BranchContext::IfContinuation => state.nesting + 1,
            BranchContext::Standalone => state.depth,
        };
        self.score(node, ControlRole::Else, depth, 1, 0, layer);
        let next = state.nested(state.nesting + 1, depth);
        if layer == RoleLayer::Outer {
            self.walk_wrapped(node, ControlRole::Else, next);
        } else {
            self.walk_children(node, next);
        }
    }

    fn nested_construct(
        &mut self,
        node: Node<'_>,
        role: ControlRole,
        cyclomatic: u64,
        state: FlowState,
        layer: RoleLayer,
    ) {
        let depth = state.nesting + 1;
        self.counts.max_nesting = self.counts.max_nesting.max(depth);
        self.score(node, role, depth, 1 + state.nesting, cyclomatic, layer);
        let next = state.nested(depth, depth);
        if layer == RoleLayer::Outer {
            self.walk_wrapped(node, role, next);
        } else {
            self.walk_children(node, next);
        }
    }

    /// Walk the body of a node scored as `wrapper`: the construct it also holds (the `return`
    /// in a braceless `else return x`), or else its children.
    fn walk_wrapped(&mut self, node: Node<'_>, wrapper: ControlRole, state: FlowState) {
        match self.index.wrapped_role(node, wrapper) {
            Some(inner) => self.walk_role(node, inner, state, RoleLayer::Core),
            None => self.walk_children(node, state),
        }
    }

    fn walk_children(&mut self, node: Node<'_>, state: FlowState) {
        if node.named_child_count() == 0 {
            return;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, state);
        }
    }
}

fn wraps_elif(node: Node<'_>, index: &QueryIndex) -> bool {
    if node.named_child_count() == 0 {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| index.role(child) == Some(ControlRole::ElseIf))
}

pub(crate) fn wraps_branch_continuation(node: Node<'_>, index: &QueryIndex) -> bool {
    if node.named_child_count() == 0 {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        matches!(
            index.role(child),
            Some(ControlRole::Else | ControlRole::ElseIf)
        )
    })
}

/// Stack-allocated `NPath` accumulator that only promotes to `BigUint` on `u64` overflow.
enum NPathAcc {
    Small(u64),
    Big(BigUint),
}

impl NPathAcc {
    const ZERO: Self = Self::Small(0);
    const ONE: Self = Self::Small(1);

    fn is_zero(&self) -> bool {
        matches!(self, Self::Small(0))
    }

    fn add_assign(&mut self, rhs: Self) {
        match (self, rhs) {
            (slot @ Self::Small(0), other) => *slot = other,
            (_, Self::Small(0)) => {}
            (slot @ Self::Small(_), Self::Small(b)) => {
                if let Self::Small(a) = *slot {
                    if let Some(sum) = a.checked_add(b) {
                        *slot = Self::Small(sum);
                    } else {
                        *slot = Self::Big(BigUint::from(a) + b);
                    }
                }
            }
            (Self::Big(a), Self::Small(b)) => *a += b,
            (Self::Big(a), Self::Big(b)) => *a += b,
            (slot @ Self::Small(_), Self::Big(b)) => {
                if let Self::Small(a) = *slot {
                    *slot = Self::Big(b + a);
                }
            }
        }
    }

    fn mul_assign(&mut self, rhs: Self) {
        match (self, rhs) {
            (_, Self::Small(1)) => {}
            (slot @ Self::Small(1), other) => *slot = other,
            (slot @ Self::Small(_), Self::Small(b)) => {
                if let Self::Small(a) = *slot {
                    if let Some(prod) = a.checked_mul(b) {
                        *slot = Self::Small(prod);
                    } else {
                        *slot = Self::Big(BigUint::from(a) * b);
                    }
                }
            }
            (Self::Big(a), Self::Small(b)) => *a *= b,
            (Self::Big(a), Self::Big(b)) => *a *= b,
            (slot @ Self::Small(_), Self::Big(b)) => {
                if let Self::Small(a) = *slot {
                    *slot = Self::Big(b * a);
                }
            }
        }
    }

    fn into_biguint(self) -> BigUint {
        match self {
            Self::Small(n) => BigUint::from(n),
            Self::Big(n) => n,
        }
    }
}

fn compute_function_npath(fn_node: Node<'_>, index: &QueryIndex) -> BigUint {
    multiply_children_npath(fn_node, fn_node.id(), index).into_biguint()
}

fn compute_node_npath(node: Node<'_>, root_fn_id: usize, index: &QueryIndex) -> NPathAcc {
    if !index.has_flow_in(node.start_byte(), node.end_byte()) {
        return NPathAcc::ONE;
    }

    if node.id() != root_fn_id && index.is_function(node) {
        return NPathAcc::ONE;
    }

    match index.role(node) {
        Some(role) => compute_role_npath(node, role, root_fn_id, index, RoleLayer::Outer),
        None => multiply_children_npath(node, root_fn_id, index),
    }
}

fn compute_role_npath(
    node: Node<'_>,
    role: ControlRole,
    root_fn_id: usize,
    index: &QueryIndex,
    layer: RoleLayer,
) -> NPathAcc {
    match role {
        ControlRole::If if layer == RoleLayer::Outer => {
            if let Some(inner) = index.wrapped_role(node, ControlRole::If) {
                let mut paths = compute_role_npath(node, inner, root_fn_id, index, RoleLayer::Core);
                paths.add_assign(NPathAcc::ONE);
                paths
            } else {
                compute_if_npath(node, root_fn_id, index)
            }
        }
        ControlRole::If | ControlRole::ElseIf => compute_if_npath(node, root_fn_id, index),
        ControlRole::Else => compute_else_npath(node, root_fn_id, index),
        ControlRole::Switch => compute_switch_npath(node, root_fn_id, index),
        ControlRole::Loop | ControlRole::Ternary | ControlRole::Catch => {
            let mut inner = if layer == RoleLayer::Outer {
                compute_wrapped_npath(node, role, root_fn_id, index)
            } else {
                multiply_children_npath(node, root_fn_id, index)
            };
            inner.add_assign(NPathAcc::ONE);
            inner
        }
        ControlRole::Logical(_) if layer == RoleLayer::Outer => {
            compute_wrapped_npath(node, role, root_fn_id, index)
        }
        ControlRole::SwitchArm
        | ControlRole::SwitchDefaultArm
        | ControlRole::Lambda
        | ControlRole::Block
        | ControlRole::Logical(_)
        | ControlRole::Exit
        | ControlRole::LabeledJump => multiply_children_npath(node, root_fn_id, index),
    }
}

/// Paths through the body of a node scored as `wrapper`: the construct it also holds (the
/// `if` in Zig's `catch if ...`), or else its children.
fn compute_wrapped_npath(
    node: Node<'_>,
    wrapper: ControlRole,
    root_fn_id: usize,
    index: &QueryIndex,
) -> NPathAcc {
    match index.wrapped_role(node, wrapper) {
        Some(inner) => compute_role_npath(node, inner, root_fn_id, index, RoleLayer::Core),
        None => multiply_children_npath(node, root_fn_id, index),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BranchTermination {
    HasElse,
    Open,
}

fn compute_if_npath(node: Node<'_>, root_fn_id: usize, index: &QueryIndex) -> NPathAcc {
    let (mut paths, termination) = compute_if_chain_npath(node, root_fn_id, index);
    match termination {
        BranchTermination::HasElse => paths,
        BranchTermination::Open => {
            paths.add_assign(NPathAcc::ONE);
            paths
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BranchSide {
    Then,
    ElseTail,
}

struct IfChainState {
    main_product: NPathAcc,
    else_tail_product: NPathAcc,
    alt_sum: NPathAcc,
    termination: BranchTermination,
    side: BranchSide,
}

impl IfChainState {
    const fn new() -> Self {
        Self {
            main_product: NPathAcc::ONE,
            else_tail_product: NPathAcc::ONE,
            alt_sum: NPathAcc::ZERO,
            termination: BranchTermination::Open,
            side: BranchSide::Then,
        }
    }

    fn absorb_child(&mut self, child: Node<'_>, root_fn_id: usize, index: &QueryIndex) {
        match index.role(child) {
            Some(ControlRole::ElseIf) => {
                let (paths, term) = compute_if_chain_npath(child, root_fn_id, index);
                self.alt_sum.add_assign(paths);
                self.merge_termination(term);
            }
            Some(ControlRole::Else) if child.named_child_count() == 0 => {
                // Grammars like Swift emit a bare `else` marker node before sibling statements.
                self.side = BranchSide::ElseTail;
                self.termination = BranchTermination::HasElse;
            }
            Some(ControlRole::Else) => {
                let (paths, term) = compute_else_chain_npath(child, root_fn_id, index);
                self.alt_sum.add_assign(paths);
                self.merge_termination(term);
            }
            None if wraps_branch_continuation(child, index) => {
                let mut cursor = child.walk();
                for grandchild in child.named_children(&mut cursor) {
                    self.absorb_child(grandchild, root_fn_id, index);
                }
            }
            Some(
                ControlRole::If
                | ControlRole::Switch
                | ControlRole::SwitchArm
                | ControlRole::SwitchDefaultArm
                | ControlRole::Ternary
                | ControlRole::Catch
                | ControlRole::Loop
                | ControlRole::Lambda
                | ControlRole::Block
                | ControlRole::Logical(_)
                | ControlRole::Exit
                | ControlRole::LabeledJump,
            )
            | None => {
                let child_np = compute_node_npath(child, root_fn_id, index);
                match self.side {
                    BranchSide::Then => self.main_product.mul_assign(child_np),
                    BranchSide::ElseTail => self.else_tail_product.mul_assign(child_np),
                }
            }
        }
    }

    fn merge_termination(&mut self, term: BranchTermination) {
        if term == BranchTermination::HasElse {
            self.termination = BranchTermination::HasElse;
        }
    }

    fn finish(mut self) -> (NPathAcc, BranchTermination) {
        if self.side == BranchSide::ElseTail {
            self.alt_sum.add_assign(self.else_tail_product);
        }
        self.main_product.add_assign(self.alt_sum);
        (self.main_product, self.termination)
    }
}

fn compute_if_chain_npath(
    node: Node<'_>,
    root_fn_id: usize,
    index: &QueryIndex,
) -> (NPathAcc, BranchTermination) {
    let mut state = IfChainState::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        state.absorb_child(child, root_fn_id, index);
    }
    state.finish()
}

fn compute_else_npath(node: Node<'_>, root_fn_id: usize, index: &QueryIndex) -> NPathAcc {
    let (paths, _) = compute_else_chain_npath(node, root_fn_id, index);
    paths
}

fn compute_else_chain_npath(
    node: Node<'_>,
    root_fn_id: usize,
    index: &QueryIndex,
) -> (NPathAcc, BranchTermination) {
    // A braceless `else` that is itself a construct (`else return x`) takes its paths.
    if index.wrapped_role(node, ControlRole::Else).is_some() {
        let paths = compute_wrapped_npath(node, ControlRole::Else, root_fn_id, index);
        return (paths, BranchTermination::HasElse);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if index.role(child) == Some(ControlRole::ElseIf) {
            return compute_if_chain_npath(child, root_fn_id, index);
        }
    }
    // An `else` made of match clauses, like Elixir's `with ... else`, takes one of them.
    let mut arm_sum = NPathAcc::ZERO;
    collect_switch_arm_npaths(node, root_fn_id, index, &mut arm_sum);
    let paths = if arm_sum.is_zero() {
        multiply_children_npath(node, root_fn_id, index)
    } else {
        arm_sum
    };
    (paths, BranchTermination::HasElse)
}

fn compute_switch_npath(node: Node<'_>, root_fn_id: usize, index: &QueryIndex) -> NPathAcc {
    let mut arm_sum = NPathAcc::ZERO;
    collect_switch_arm_npaths(node, root_fn_id, index, &mut arm_sum);
    if arm_sum.is_zero() {
        NPathAcc::ONE
    } else {
        arm_sum
    }
}

fn collect_switch_arm_npaths(
    node: Node<'_>,
    root_fn_id: usize,
    index: &QueryIndex,
    arm_sum: &mut NPathAcc,
) {
    if node.named_child_count() == 0 {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.id() != root_fn_id && index.is_function(child) {
            continue;
        }
        if matches!(
            index.role(child),
            Some(ControlRole::SwitchArm | ControlRole::SwitchDefaultArm)
        ) {
            arm_sum.add_assign(multiply_children_npath(child, root_fn_id, index));
        } else if index.role(child).is_none() {
            collect_switch_arm_npaths(child, root_fn_id, index, arm_sum);
        }
    }
}

fn multiply_children_npath(node: Node<'_>, root_fn_id: usize, index: &QueryIndex) -> NPathAcc {
    if node.named_child_count() == 0 {
        return NPathAcc::ONE;
    }
    let mut product = NPathAcc::ONE;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        product.mul_assign(compute_node_npath(child, root_fn_id, index));
    }
    product
}

/// Comments and other grammar `extra` nodes can sit anywhere in a tree, so they never decide
/// which statement ends a body or whether a node is a single-child wrapper.
fn is_insignificant(node: Node<'_>, index: &QueryIndex) -> bool {
    node.is_extra() || index.is_comment(node)
}

fn last_significant_child<'tree>(node: Node<'tree>, index: &QueryIndex) -> Option<Node<'tree>> {
    let last_idx = u32::try_from(node.named_child_count().checked_sub(1)?).ok()?;
    let mut child = node.named_child(last_idx)?;
    while is_insignificant(child, index) {
        child = child.prev_named_sibling()?;
    }
    Some(child)
}

fn only_significant_child<'tree>(node: Node<'tree>, index: &QueryIndex) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    let mut children = node
        .named_children(&mut cursor)
        .filter(|child| !is_insignificant(*child, index));
    let only = children.next()?;
    children.next().is_none().then_some(only)
}

fn is_exit_statement(mut node: Node<'_>, index: &QueryIndex) -> bool {
    loop {
        // An exit inside an `else`/`catch` wrapper on the same node runs on one path only,
        // so it never ends the function; the walk still counts it as an explicit exit.
        if let Some(role) = index.role(node) {
            return role == ControlRole::Exit;
        }
        let Some(only_child) = only_significant_child(node, index) else {
            return false;
        };
        node = only_child;
    }
}

fn compute_exits(fn_node: Node<'_>, explicit_exits: u64, index: &QueryIndex) -> u64 {
    if explicit_exits == 0 {
        return 1;
    }

    let ends_with_exit = last_significant_child(fn_node, index).is_some_and(|mut body| {
        if is_exit_statement(body, index) {
            return true;
        }
        // Do not descend into a control-flow expression body (e.g. `fn f(a: bool) = if a { return }`):
        // its final child is one conditional branch, not an unconditional tail of the function.
        if index.role(body).is_some() {
            return false;
        }
        // Unwrap single-child body wrappers (e.g. Kotlin `function_body -> block`)
        // without descending into control-flow nodes.
        while let Some(only_child) = only_significant_child(body, index)
            && index.role(only_child).is_none()
        {
            body = only_child;
        }
        last_significant_child(body, index).is_some_and(|last| is_exit_statement(last, index))
    });

    if ends_with_exit {
        explicit_exits
    } else {
        explicit_exits + 1
    }
}

struct LanguageAcc {
    language: Arc<str>,
    display_name: Arc<str>,
    files: usize,
    functions: usize,
    lines: usize,
    total_cognitive: u64,
    max_cognitive: u64,
    duplicated_lines: usize,
}

impl LanguageAcc {
    fn finish(self) -> LanguageSummary {
        let avg_cognitive = if self.functions == 0 {
            0.0
        } else {
            u64_to_f64(self.total_cognitive) / usize_to_f64(self.functions)
        };
        let duplication_pct = if self.lines == 0 {
            0.0
        } else {
            usize_to_f64(self.duplicated_lines.min(self.lines)) * 100.0 / usize_to_f64(self.lines)
        };
        LanguageSummary {
            language: self.language,
            display_name: self.display_name,
            files: self.files,
            functions: self.functions,
            lines: self.lines,
            avg_cognitive,
            max_cognitive: self.max_cognitive,
            duplication_pct,
        }
    }
}

/// Nearest-rank percentile element from an ascending sorted slice (`percentile` in `1..=100`).
pub(crate) fn nearest_rank<T>(sorted: &[T], percentile: usize) -> Option<&T> {
    if sorted.is_empty() {
        return None;
    }
    let rank = sorted.len().saturating_mul(percentile).div_ceil(100).max(1);
    sorted.get(rank.min(sorted.len()) - 1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowTotal {
    Yes,
    No,
}

fn summarize_u64<F>(funcs: &[&FunctionMetrics], show_total: ShowTotal, extract: F) -> MetricSummary
where
    F: Fn(&Metrics) -> u64,
{
    if funcs.is_empty() {
        return MetricSummary {
            total: (show_total == ShowTotal::Yes).then_some(0),
            avg: Some(0.0),
            p50: None,
            p95: None,
            max: String::from("0"),
            worst: None,
        };
    }

    let mut total = 0u64;
    let mut worst: Option<(&FunctionMetrics, u64)> = None;
    let mut values = Vec::with_capacity(funcs.len());

    for &func in funcs {
        let val = extract(&func.metrics);
        values.push(val);
        total = total.saturating_add(val);
        let replace = match worst {
            None => true,
            Some((current, current_val)) => {
                val > current_val
                    || (val == current_val
                        && (func.file(), func.line(), func.name())
                            < (current.file(), current.line(), current.name()))
            }
        };
        if replace {
            worst = Some((func, val));
        }
    }

    values.sort_unstable();
    let p50 = nearest_rank(&values, 50).map(ToString::to_string);
    let p95 = nearest_rank(&values, 95).map(ToString::to_string);
    let avg = u64_to_f64(total) / usize_to_f64(funcs.len());

    MetricSummary {
        total: (show_total == ShowTotal::Yes).then_some(total),
        avg: Some(avg),
        p50,
        p95,
        max: worst.map_or_else(|| String::from("0"), |(_, val)| val.to_string()),
        worst: worst.map(|(func, _)| WorstFunction::of(func)),
    }
}

fn summarize_npath(funcs: &[&FunctionMetrics]) -> MetricSummary {
    if funcs.is_empty() {
        return MetricSummary {
            total: None,
            avg: None,
            p50: None,
            p95: None,
            max: String::from("0"),
            worst: None,
        };
    }

    let mut worst: Option<&FunctionMetrics> = None;
    let mut values: Vec<&BigUint> = Vec::with_capacity(funcs.len());

    for &func in funcs {
        let np = func.metrics().npath();
        values.push(np);
        let replace = match worst {
            None => true,
            Some(current) => {
                np > current.metrics().npath()
                    || (np == current.metrics().npath()
                        && (func.file(), func.line(), func.name())
                            < (current.file(), current.line(), current.name()))
            }
        };
        if replace {
            worst = Some(func);
        }
    }

    values.sort_unstable();
    let p50 = nearest_rank(&values, 50).map(ToString::to_string);
    let p95 = nearest_rank(&values, 95).map(ToString::to_string);

    MetricSummary {
        total: None,
        avg: None,
        p50,
        p95,
        max: worst.map_or_else(
            || String::from("0"),
            |func| func.metrics().npath().to_string(),
        ),
        worst: worst.map(WorstFunction::of),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Display averages only need approximate floating-point precision."
)]
fn u64_to_f64(value: u64) -> f64 {
    value as f64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Display averages only need approximate floating-point precision."
)]
fn usize_to_f64(value: usize) -> f64 {
    value as f64
}

/// Serialize an npath count as a decimal string, since it can exceed what JSON numbers hold exactly.
pub(crate) fn serialize_npath<S>(value: &BigUint, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.collect_str(value)
}
