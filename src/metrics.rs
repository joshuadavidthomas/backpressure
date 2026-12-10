use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use bstr::ByteSlice;
use camino::Utf8Path;
use num_bigint::BigUint;
use serde::Serialize;
use serde::ser::SerializeStruct;
use tree_sitter::Node;
use tree_sitter::Parser;

use crate::error::Error;
use crate::lang::FileRole;
use crate::lang::LanguageSpec;
use crate::query::ControlRole;
use crate::query::LogicalOp;
use crate::query::QueryIndex;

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

/// Whether a function is production code or a test function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FunctionKind {
    Production,
    Test,
}

/// Whether complexity rollups include test functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestInclusion {
    Exclude,
    Include,
}

/// Sort key for `bp report --files`/`--functions` and `bp diff` tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Cognitive,
    Cyclomatic,
    Nesting,
    NPath,
    Exits,
    Lines,
}

/// Complexity and size metrics for a single function or method.
#[derive(Debug, Clone, Serialize)]
pub struct FunctionMetrics {
    name: String,
    file: Arc<Utf8Path>,
    language: Arc<str>,
    line: usize,
    end_line: usize,
    lines: usize,
    kind: FunctionKind,
    cognitive: u64,
    cyclomatic: u64,
    nesting: u64,
    #[serde(serialize_with = "serialize_npath")]
    npath: BigUint,
    exits: u64,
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
    pub const fn lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub const fn kind(&self) -> FunctionKind {
        self.kind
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

    /// Compare two functions descending by `metric`, breaking ties deterministically.
    #[must_use]
    pub fn cmp_by_desc(&self, other: &Self, metric: MetricKind) -> Ordering {
        let primary = match metric {
            MetricKind::Cognitive => other.cognitive.cmp(&self.cognitive),
            MetricKind::Cyclomatic => other.cyclomatic.cmp(&self.cyclomatic),
            MetricKind::Nesting => other.nesting.cmp(&self.nesting),
            MetricKind::NPath => other.npath.cmp(&self.npath),
            MetricKind::Exits => other.exits.cmp(&self.exits),
            MetricKind::Lines => other.lines.cmp(&self.lines),
        };
        primary
            .then_with(|| other.cognitive.cmp(&self.cognitive))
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
    test_count: usize,
    test_lines: usize,
    functions: Vec<FunctionMetrics>,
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
    pub const fn test_count(&self) -> usize {
        self.test_count
    }

    #[must_use]
    pub const fn test_lines(&self) -> usize {
        self.test_lines
    }

    #[must_use]
    pub fn functions(&self) -> &[FunctionMetrics] {
        &self.functions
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
    tests: usize,
    test_lines: usize,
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
    pub const fn tests(&self) -> usize {
        self.tests
    }

    #[must_use]
    pub const fn test_lines(&self) -> usize {
        self.test_lines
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
    avg: f64,
    max: String,
    worst: Option<WorstFunction>,
}

// JSON keeps flat `worst_function`, `worst_file`, and `worst_line` keys, all `null` when no
// function was analyzed.
impl Serialize for MetricSummary {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let worst = self.worst.as_ref();
        let mut state = serializer.serialize_struct("MetricSummary", 6)?;
        state.serialize_field("total", &self.total)?;
        state.serialize_field("avg", &self.avg)?;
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
    pub const fn avg(&self) -> f64 {
        self.avg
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
    tests: usize,
    test_lines: usize,
    languages: Vec<LanguageSummary>,
    cognitive: MetricSummary,
    cyclomatic: MetricSummary,
    nesting: MetricSummary,
    npath: MetricSummary,
    exits: MetricSummary,
    file_metrics: Vec<FileMetrics>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    uninstalled_packs: Vec<UninstalledPackHint>,
}

impl RepoReport {
    /// Aggregate per-file metrics into a repo-wide report.
    #[must_use]
    pub fn from_files(mut file_metrics: Vec<FileMetrics>, tests: TestInclusion) -> Self {
        file_metrics.sort_by(|a, b| a.path.cmp(&b.path));

        let mut by_lang: BTreeMap<Arc<str>, LanguageSummary> = BTreeMap::new();
        let mut total_lines = 0usize;
        let mut total_tests = 0usize;
        let mut total_test_lines = 0usize;
        let mut selected: Vec<&FunctionMetrics> = Vec::new();

        for file in &file_metrics {
            total_lines += file.lines;
            total_tests += file.test_count;
            total_test_lines += file.test_lines;

            let file_fn_count = file
                .functions
                .iter()
                .filter(|func| matches_inclusion(func.kind, tests))
                .count();

            let entry = by_lang
                .entry(Arc::clone(&file.language))
                .or_insert_with(|| LanguageSummary {
                    language: Arc::clone(&file.language),
                    display_name: Arc::clone(&file.language_display),
                    files: 0,
                    functions: 0,
                    lines: 0,
                    tests: 0,
                    test_lines: 0,
                });
            entry.files += 1;
            entry.functions += file_fn_count;
            entry.lines += file.lines;
            entry.tests += file.test_count;
            entry.test_lines += file.test_lines;

            for func in &file.functions {
                if matches_inclusion(func.kind, tests) {
                    selected.push(func);
                }
            }
        }

        let cognitive = summarize_u64(&selected, ShowTotal::Yes, FunctionMetrics::cognitive);
        let cyclomatic = summarize_u64(&selected, ShowTotal::Yes, FunctionMetrics::cyclomatic);
        let nesting = summarize_u64(&selected, ShowTotal::No, FunctionMetrics::nesting);
        let npath = summarize_npath(&selected);
        let exits = summarize_u64(&selected, ShowTotal::Yes, FunctionMetrics::exits);

        Self {
            files: file_metrics.len(),
            functions: selected.len(),
            lines: total_lines,
            tests: total_tests,
            test_lines: total_test_lines,
            languages: by_lang.into_values().collect(),
            cognitive,
            cyclomatic,
            nesting,
            npath,
            exits,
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
    pub const fn tests(&self) -> usize {
        self.tests
    }

    #[must_use]
    pub const fn test_lines(&self) -> usize {
        self.test_lines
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

    #[must_use]
    pub fn file_metrics(&self) -> &[FileMetrics] {
        &self.file_metrics
    }

    /// Collect all functions matching `tests` sorted descending by `metric`.
    #[must_use]
    pub fn sorted_functions(
        &self,
        tests: TestInclusion,
        metric: MetricKind,
    ) -> Vec<&FunctionMetrics> {
        let mut funcs: Vec<&FunctionMetrics> = self
            .file_metrics
            .iter()
            .flat_map(|file| file.functions.iter())
            .filter(|func| matches_inclusion(func.kind, tests))
            .collect();
        funcs.sort_by(|a, b| a.cmp_by_desc(b, metric));
        funcs
    }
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
    let compiled = spec.compiled()?;
    let tree = PARSER.with(|cell| {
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
        cached
            .parser
            .parse(source, None)
            .ok_or_else(|| Error::ParseFailed {
                path: path.to_owned(),
                language: spec.display_name().to_owned(),
            })
    })?;

    let index = QueryIndex::build(compiled, &tree, source);
    let line_stats = count_lines(source, index.comment_line_count());
    let file_role = spec.file_role(path);
    let shared_path: Arc<Utf8Path> = Arc::from(path);
    let shared_lang = spec.slug_arc();

    let mut collector = FileCollector {
        path: &shared_path,
        language_slug: &shared_lang,
        index: &index,
        functions: Vec::new(),
        test_count: 0,
        test_lines: 0,
    };
    collector.collect(tree.root_node(), file_role);
    let test_count = collector.test_count;
    let collector_test_lines = collector.test_lines;
    let functions = collector.functions;

    let test_lines = match file_role {
        FileRole::Test => line_stats.total,
        FileRole::Production => collector_test_lines,
    };

    Ok(FileMetrics {
        path: shared_path,
        language: shared_lang,
        language_display: spec.display_name_arc(),
        lines: line_stats.total,
        code_lines: line_stats.code,
        comment_lines: line_stats.comments,
        blank_lines: line_stats.blanks,
        test_count,
        test_lines,
        functions,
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

struct FileCollector<'a> {
    path: &'a Arc<Utf8Path>,
    language_slug: &'a Arc<str>,
    index: &'a QueryIndex,
    functions: Vec<FunctionMetrics>,
    test_count: usize,
    test_lines: usize,
}

impl FileCollector<'_> {
    fn collect(&mut self, node: Node<'_>, scope_role: FileRole) {
        if !self.index.has_decl_in(node.start_byte(), node.end_byte()) {
            return;
        }

        let next_role = if self.index.is_test_scope(node) {
            if scope_role == FileRole::Production {
                self.test_lines += node_line_span(node);
            }
            FileRole::Test
        } else {
            scope_role
        };

        let is_test_node = self.index.is_test_node(node);
        if is_test_node {
            self.test_count += 1;
            if next_role == FileRole::Production {
                self.test_lines += node_line_span(node);
            }
        }

        if let Some(name) = self.index.function_name(node) {
            let kind = if next_role == FileRole::Test || is_test_node {
                FunctionKind::Test
            } else {
                FunctionKind::Production
            };
            let metrics =
                measure_function(node, name, self.path, self.language_slug, kind, self.index);
            self.functions.push(metrics);
        }

        if node.named_child_count() == 0 {
            return;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.collect(child, next_role);
        }
    }
}

fn measure_function(
    fn_node: Node<'_>,
    name: &str,
    path: &Arc<Utf8Path>,
    language_slug: &Arc<str>,
    kind: FunctionKind,
    index: &QueryIndex,
) -> FunctionMetrics {
    let mut flow = FlowAccumulator {
        cognitive: 0,
        cyclomatic: 1,
        max_nesting: 0,
        explicit_exits: 0,
    };

    let mut cursor = fn_node.walk();
    for child in fn_node.named_children(&mut cursor) {
        walk_flow(child, fn_node.id(), index, 0, None, &mut flow);
    }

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
        lines,
        kind,
        cognitive: flow.cognitive,
        cyclomatic: flow.cyclomatic,
        nesting: flow.max_nesting,
        npath,
        exits,
    }
}

struct FlowAccumulator {
    cognitive: u64,
    cyclomatic: u64,
    max_nesting: u64,
    explicit_exits: u64,
}

fn walk_flow(
    node: Node<'_>,
    root_fn_id: usize,
    index: &QueryIndex,
    nesting: u64,
    parent_logical: Option<LogicalOp>,
    acc: &mut FlowAccumulator,
) {
    if !index.has_flow_in(node.start_byte(), node.end_byte()) {
        return;
    }

    // Nested named functions are reported independently; avoid double-counting them here.
    if node.id() != root_fn_id && index.is_function(node) {
        return;
    }

    match index.role(node) {
        Some(ControlRole::If) => {
            acc.cognitive += 1 + nesting;
            acc.cyclomatic += 1;
            acc.max_nesting = acc.max_nesting.max(nesting + 1);
            walk_branch_children(node, root_fn_id, index, nesting, acc);
        }
        Some(ControlRole::ElseIf) => {
            acc.cognitive += 1;
            acc.cyclomatic += 1;
            acc.max_nesting = acc.max_nesting.max(nesting + 1);
            walk_branch_children(node, root_fn_id, index, nesting, acc);
        }
        Some(ControlRole::Else) => {
            if wraps_elif(node, index) {
                walk_children(node, root_fn_id, index, nesting, None, acc);
            } else {
                acc.cognitive += 1;
                walk_children(node, root_fn_id, index, nesting + 1, None, acc);
            }
        }
        Some(
            ControlRole::Switch | ControlRole::Loop | ControlRole::Catch | ControlRole::Ternary,
        ) => {
            acc.cognitive += 1 + nesting;
            if !matches!(index.role(node), Some(ControlRole::Switch)) {
                acc.cyclomatic += 1;
            }
            acc.max_nesting = acc.max_nesting.max(nesting + 1);
            walk_children(node, root_fn_id, index, nesting + 1, None, acc);
        }
        Some(ControlRole::SwitchArm) => {
            acc.cyclomatic += 1;
            walk_children(node, root_fn_id, index, nesting, None, acc);
        }
        Some(ControlRole::SwitchDefaultArm) | None => {
            walk_children(node, root_fn_id, index, nesting, None, acc);
        }
        Some(ControlRole::Lambda) => {
            // Closures raise nesting for control flow inside them without adding +1 themselves.
            // Exits inside a closure belong to the closure, not the enclosing function.
            let saved_exits = acc.explicit_exits;
            walk_children(node, root_fn_id, index, nesting + 1, None, acc);
            acc.explicit_exits = saved_exits;
        }
        Some(ControlRole::Logical(op)) => {
            acc.cyclomatic += 1;
            if parent_logical != Some(op) {
                acc.cognitive += 1;
            }
            walk_children(node, root_fn_id, index, nesting, Some(op), acc);
        }
        Some(ControlRole::Exit) => {
            acc.explicit_exits += 1;
            walk_children(node, root_fn_id, index, nesting, None, acc);
        }
        Some(ControlRole::LabeledJump) => {
            acc.cognitive += 1;
            walk_children(node, root_fn_id, index, nesting, None, acc);
        }
    }
}

fn walk_branch_children(
    node: Node<'_>,
    root_fn_id: usize,
    index: &QueryIndex,
    nesting: u64,
    acc: &mut FlowAccumulator,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            index.role(child),
            Some(ControlRole::Else | ControlRole::ElseIf)
        ) {
            walk_flow(child, root_fn_id, index, nesting, None, acc);
        } else if index.role(child).is_none() && wraps_branch_continuation(child, index) {
            // Grammars like Elixir place `else_block` inside the `if`'s `do_block` wrapper.
            walk_branch_children(child, root_fn_id, index, nesting, acc);
        } else {
            walk_flow(child, root_fn_id, index, nesting + 1, None, acc);
        }
    }
}

fn walk_children(
    node: Node<'_>,
    root_fn_id: usize,
    index: &QueryIndex,
    nesting: u64,
    parent_logical: Option<LogicalOp>,
    acc: &mut FlowAccumulator,
) {
    if node.named_child_count() == 0 {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_flow(child, root_fn_id, index, nesting, parent_logical, acc);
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

fn wraps_branch_continuation(node: Node<'_>, index: &QueryIndex) -> bool {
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
        Some(ControlRole::If | ControlRole::ElseIf) => compute_if_npath(node, root_fn_id, index),
        Some(ControlRole::Else) => compute_else_npath(node, root_fn_id, index),
        Some(ControlRole::Switch) => compute_switch_npath(node, root_fn_id, index),
        Some(ControlRole::Loop | ControlRole::Ternary | ControlRole::Catch) => {
            let mut inner = multiply_children_npath(node, root_fn_id, index);
            inner.add_assign(NPathAcc::ONE);
            inner
        }
        Some(
            ControlRole::SwitchArm
            | ControlRole::SwitchDefaultArm
            | ControlRole::Lambda
            | ControlRole::Logical(_)
            | ControlRole::Exit
            | ControlRole::LabeledJump,
        )
        | None => multiply_children_npath(node, root_fn_id, index),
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
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if index.role(child) == Some(ControlRole::ElseIf) {
            return compute_if_chain_npath(child, root_fn_id, index);
        }
    }
    (
        multiply_children_npath(node, root_fn_id, index),
        BranchTermination::HasElse,
    )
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

fn last_named_child(node: Node<'_>) -> Option<Node<'_>> {
    let count = node.named_child_count();
    let last_idx = u32::try_from(count.checked_sub(1)?).ok()?;
    node.named_child(last_idx)
}

fn is_exit_statement(mut node: Node<'_>, index: &QueryIndex) -> bool {
    loop {
        if let Some(role) = index.role(node) {
            return role == ControlRole::Exit;
        }
        if node.named_child_count() == 1
            && let Some(only_child) = node.named_child(0)
        {
            node = only_child;
        } else {
            return false;
        }
    }
}

fn compute_exits(fn_node: Node<'_>, explicit_exits: u64, index: &QueryIndex) -> u64 {
    if explicit_exits == 0 {
        return 1;
    }

    let ends_with_exit = last_named_child(fn_node).is_some_and(|mut body| {
        if is_exit_statement(body, index) {
            return true;
        }
        // Unwrap single-child body wrappers (e.g. Kotlin `function_body -> block`)
        // without descending into control-flow nodes.
        while index.role(body).is_none()
            && body.named_child_count() == 1
            && let Some(only_child) = body.named_child(0)
            && index.role(only_child).is_none()
        {
            body = only_child;
        }
        last_named_child(body).is_some_and(|last| is_exit_statement(last, index))
    });

    if ends_with_exit {
        explicit_exits
    } else {
        explicit_exits + 1
    }
}

fn node_line_span(node: Node<'_>) -> usize {
    node.end_position()
        .row
        .saturating_sub(node.start_position().row)
        + 1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowTotal {
    Yes,
    No,
}

fn matches_inclusion(kind: FunctionKind, inclusion: TestInclusion) -> bool {
    match (kind, inclusion) {
        (FunctionKind::Production, _) | (FunctionKind::Test, TestInclusion::Include) => true,
        (FunctionKind::Test, TestInclusion::Exclude) => false,
    }
}

fn summarize_u64<F>(funcs: &[&FunctionMetrics], show_total: ShowTotal, extract: F) -> MetricSummary
where
    F: Fn(&FunctionMetrics) -> u64,
{
    if funcs.is_empty() {
        return MetricSummary {
            total: (show_total == ShowTotal::Yes).then_some(0),
            avg: 0.0,
            max: String::from("0"),
            worst: None,
        };
    }

    let mut total = 0u64;
    let mut worst: Option<(&FunctionMetrics, u64)> = None;

    for &func in funcs {
        let val = extract(func);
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

    #[expect(
        clippy::cast_precision_loss,
        reason = "Display averages only need approximate floating-point precision."
    )]
    let avg = total as f64 / funcs.len() as f64;

    MetricSummary {
        total: (show_total == ShowTotal::Yes).then_some(total),
        avg,
        max: worst.map_or_else(|| String::from("0"), |(_, val)| val.to_string()),
        worst: worst.map(|(func, _)| WorstFunction::of(func)),
    }
}

fn summarize_npath(funcs: &[&FunctionMetrics]) -> MetricSummary {
    if funcs.is_empty() {
        return MetricSummary {
            total: None,
            avg: 0.0,
            max: String::from("0"),
            worst: None,
        };
    }

    let mut total = BigUint::from(0u8);
    let mut worst: Option<&FunctionMetrics> = None;

    for &func in funcs {
        total += func.npath();
        let replace = match worst {
            None => true,
            Some(current) => {
                func.npath() > current.npath()
                    || (func.npath() == current.npath()
                        && (func.file(), func.line(), func.name())
                            < (current.file(), current.line(), current.name()))
            }
        };
        if replace {
            worst = Some(func);
        }
    }

    let avg = biguint_to_f64(&total) / usize_to_f64(funcs.len());
    MetricSummary {
        total: None,
        avg,
        max: worst.map_or_else(|| String::from("0"), |func| func.npath().to_string()),
        worst: worst.map(WorstFunction::of),
    }
}

fn biguint_to_f64(value: &BigUint) -> f64 {
    value.to_string().parse::<f64>().unwrap_or(f64::INFINITY)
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
