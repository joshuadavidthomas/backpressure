use std::cmp::Ordering;
use std::cmp::Reverse;
use std::fmt;
use std::sync::Arc;

use bstr::ByteSlice;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use serde::Serialize;
use tree_sitter::Node;

use crate::error::Error;
use crate::error::InvalidExplainTargetReason;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::metrics::FlowCounts;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::finish_function_metrics;
use crate::metrics::parse_with_cached_parser;
use crate::metrics::wraps_branch_continuation;
use crate::metrics::wraps_elif;
use crate::pack::Catalog;
use crate::query::ControlRole;
use crate::query::LogicalOp;
use crate::query::QueryIndex;

const MAX_SNIPPET_CHARS: usize = 100;

/// Parsed target passed to `bp explain <TARGET>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplainTarget {
    /// Explain functions in a single source file.
    File { path: Utf8PathBuf },
    /// Explain the innermost function spanning a 1-indexed line in a source file.
    Line { path: Utf8PathBuf, line: usize },
}

impl ExplainTarget {
    /// Parse a `<FILE>` or `<FILE>:<LINE>` target specification.
    ///
    /// If `raw` names an existing file on disk verbatim (even if its filename contains `:`),
    /// it is treated as [`Self::File`]. Otherwise a trailing `:<DIGITS>` suffix selects a
    /// 1-indexed line number.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() {
            return Err(Error::InvalidExplainTarget {
                target: raw.to_owned(),
                reason: InvalidExplainTargetReason::Empty,
            });
        }

        let Some((prefix, suffix)) = raw.rsplit_once(':') else {
            return Ok(Self::File {
                path: Utf8PathBuf::from(raw),
            });
        };
        if prefix.is_empty() || Utf8Path::new(raw).is_file() {
            return Ok(Self::File {
                path: Utf8PathBuf::from(raw),
            });
        }
        if suffix.is_empty() {
            return Err(Error::InvalidExplainTarget {
                target: raw.to_owned(),
                reason: InvalidExplainTargetReason::MissingLineNumber,
            });
        }
        if !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            return Ok(Self::File {
                path: Utf8PathBuf::from(raw),
            });
        }

        let Ok(line) = suffix.parse::<usize>() else {
            return Err(Error::InvalidExplainTarget {
                target: raw.to_owned(),
                reason: InvalidExplainTargetReason::InvalidLineNumber,
            });
        };
        if line == 0 {
            return Err(Error::InvalidExplainTarget {
                target: raw.to_owned(),
                reason: InvalidExplainTargetReason::ZeroLineNumber,
            });
        }
        Ok(Self::Line {
            path: Utf8PathBuf::from(prefix),
            line,
        })
    }

    #[must_use]
    pub fn path(&self) -> &Utf8Path {
        match self {
            Self::File { path } | Self::Line { path, .. } => path,
        }
    }

    #[must_use]
    pub const fn line(&self) -> Option<usize> {
        match self {
            Self::File { .. } => None,
            Self::Line { line, .. } => Some(*line),
        }
    }
}

/// Language override and function-name filter options for `bp explain`.
#[derive(Debug, Clone, Default)]
pub struct ExplainOptions {
    language: Option<String>,
    functions: Vec<String>,
}

impl ExplainOptions {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            language: None,
            functions: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_language(mut self, language: Option<String>) -> Self {
        self.language = language;
        self
    }

    #[must_use]
    pub fn with_functions(mut self, functions: Vec<String>) -> Self {
        self.functions = functions;
        self
    }

    #[must_use]
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    #[must_use]
    pub fn functions(&self) -> &[String] {
        &self.functions
    }
}

/// Control-flow or exit role that contributed to a function's complexity metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContributorKind {
    Branch,
    ElseIf,
    Else,
    Switch,
    SwitchArm,
    Ternary,
    Catch,
    Loop,
    Lambda,
    LogicalSwitch,
    LogicalContinuation,
    Exit,
    LabeledJump,
}

impl ContributorKind {
    /// Whether this construct establishes a control-flow nesting level counted in `nesting`.
    #[must_use]
    pub const fn establishes_nesting(self) -> bool {
        match self {
            Self::Branch
            | Self::ElseIf
            | Self::Switch
            | Self::Ternary
            | Self::Catch
            | Self::Loop => true,
            Self::Else
            | Self::SwitchArm
            | Self::Lambda
            | Self::LogicalSwitch
            | Self::LogicalContinuation
            | Self::Exit
            | Self::LabeledJump => false,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::ElseIf => "else_if",
            Self::Else => "else",
            Self::Switch => "switch",
            Self::SwitchArm => "switch_arm",
            Self::Ternary => "ternary",
            Self::Catch => "catch",
            Self::Loop => "loop",
            Self::Lambda => "lambda",
            Self::LogicalSwitch => "logical_switch",
            Self::LogicalContinuation => "logical_continuation",
            Self::Exit => "exit",
            Self::LabeledJump => "labeled_jump",
        }
    }
}

impl fmt::Display for ContributorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A single control-flow or exit CST node contributing to a function's metrics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Contributor {
    line: usize,
    kind: ContributorKind,
    label: String,
    depth: u64,
    cognitive: u64,
    cyclomatic: u64,
    snippet: String,
}

impl Contributor {
    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    #[must_use]
    pub const fn kind(&self) -> ContributorKind {
        self.kind
    }

    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    #[must_use]
    pub const fn depth(&self) -> u64 {
        self.depth
    }

    #[must_use]
    pub const fn cognitive(&self) -> u64 {
        self.cognitive
    }

    /// Nesting penalty included in [`Self::cognitive`] (`cognitive - 1` when nested, `0` otherwise).
    #[must_use]
    pub const fn nesting_penalty(&self) -> u64 {
        self.cognitive.saturating_sub(1)
    }

    #[must_use]
    pub const fn cyclomatic(&self) -> u64 {
        self.cyclomatic
    }

    #[must_use]
    pub fn snippet(&self) -> &str {
        &self.snippet
    }
}

/// Per-function complexity attribution pairing exact metrics with line-by-line contributors.
#[derive(Debug, Clone, Serialize)]
pub struct FunctionExplanation {
    #[serde(flatten)]
    metrics: FunctionMetrics,
    explicit_exits: u64,
    contributors: Vec<Contributor>,
}

impl FunctionExplanation {
    #[must_use]
    pub const fn metrics(&self) -> &FunctionMetrics {
        &self.metrics
    }

    #[must_use]
    pub const fn explicit_exits(&self) -> u64 {
        self.explicit_exits
    }

    #[must_use]
    pub fn contributors(&self) -> &[Contributor] {
        &self.contributors
    }

    /// Compare two explained functions descending by `metric`, matching `bp report --functions`.
    #[must_use]
    pub fn cmp_by_desc(&self, other: &Self, metric: MetricKind) -> Ordering {
        self.metrics.cmp_by_desc(&other.metrics, metric)
    }
}

/// Complexity attribution for one or more functions in a single source file.
#[derive(Debug, Clone, Serialize)]
pub struct FileExplanation {
    path: Arc<Utf8Path>,
    language: Arc<str>,
    language_display: Arc<str>,
    functions: Vec<FunctionExplanation>,
}

impl FileExplanation {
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
    pub fn functions(&self) -> &[FunctionExplanation] {
        &self.functions
    }

    /// Return explained functions sorted descending by `metric`.
    #[must_use]
    pub fn sorted_functions(&self, metric: MetricKind) -> Vec<&FunctionExplanation> {
        let mut funcs: Vec<&FunctionExplanation> = self.functions.iter().collect();
        funcs.sort_by(|a, b| a.cmp_by_desc(b, metric));
        funcs
    }
}

/// Explain every function in a UTF-8 source string for a known path and language specification.
pub fn explain_source(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &str,
) -> Result<FileExplanation, Error> {
    explain_bytes(path, spec, source.as_bytes())
}

/// Explain every function in raw source bytes for a known path and language specification.
pub fn explain_bytes(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &[u8],
) -> Result<FileExplanation, Error> {
    let target = ExplainTarget::File {
        path: path.to_owned(),
    };
    explain_bytes_for_target(&target, spec, source, &[])
}

/// Read and explain `target` from disk using `registry` and `options`.
pub fn explain_target(
    target: &ExplainTarget,
    registry: &LanguageRegistry,
    options: &ExplainOptions,
) -> Result<FileExplanation, Error> {
    let path = target.path();
    let spec = resolve_language(path, registry, options.language())?;
    let source = std::fs::read(path).map_err(|source| Error::ReadFile {
        path: path.to_owned(),
        source,
    })?;
    explain_bytes_for_target(target, spec, &source, options.functions())
}

/// Explain raw source bytes for a parsed [`ExplainTarget`] and optional `--function` filter.
pub fn explain_bytes_for_target(
    target: &ExplainTarget,
    spec: &LanguageSpec,
    source: &[u8],
    function_filter: &[String],
) -> Result<FileExplanation, Error> {
    let path = target.path();
    let compiled = spec.compiled()?;
    let tree = parse_with_cached_parser(path, spec, compiled, source)?;
    let index = QueryIndex::build(compiled, &tree, source);
    let source_lines: Vec<&[u8]> = source.lines().collect();

    let shared_path: Arc<Utf8Path> = Arc::from(path);
    let shared_lang = spec.slug_arc();
    let env = ExplainEnv {
        path: &shared_path,
        language_slug: &shared_lang,
        index: &index,
        source,
        source_lines: &source_lines,
    };

    let mut nodes = Vec::new();
    collect_function_nodes(tree.root_node(), env.index, &mut nodes);

    let functions = match target {
        ExplainTarget::File { .. } => collect_file_explanations(nodes, &env, function_filter)?,
        ExplainTarget::Line { line, .. } => {
            collect_line_explanation(nodes, &env, *line, function_filter)?
        }
    };

    Ok(FileExplanation {
        path: shared_path,
        language: shared_lang,
        language_display: spec.display_name_arc(),
        functions,
    })
}

fn resolve_language<'a>(
    path: &Utf8Path,
    registry: &'a LanguageRegistry,
    explicit_lang: Option<&str>,
) -> Result<&'a LanguageSpec, Error> {
    if let Some(name) = explicit_lang {
        return registry
            .resolve_cli_name(name)
            .ok_or_else(|| Error::UnknownLanguage {
                name: name.to_owned(),
                installed: registry
                    .iter()
                    .map(|spec| spec.slug().to_string())
                    .collect(),
            });
    }

    registry.for_path(path).ok_or_else(|| {
        let pack_hint = path
            .extension()
            .and_then(|ext| Catalog::embedded().pack_for_extension(ext))
            .map(|pack| pack.name().to_owned());
        Error::UnsupportedExplainFile {
            path: path.to_owned(),
            pack_hint,
        }
    })
}

struct ExplainEnv<'a> {
    path: &'a Arc<Utf8Path>,
    language_slug: &'a Arc<str>,
    index: &'a QueryIndex,
    source: &'a [u8],
    source_lines: &'a [&'a [u8]],
}

fn collect_file_explanations(
    nodes: Vec<(Node<'_>, &str)>,
    env: &ExplainEnv<'_>,
    function_filter: &[String],
) -> Result<Vec<FunctionExplanation>, Error> {
    let mut explanations = Vec::new();
    for (node, name) in nodes {
        if function_filter.is_empty() || function_filter.iter().any(|wanted| wanted == name) {
            explanations.push(explain_function(node, name, env));
        }
    }

    if !function_filter.is_empty() && explanations.is_empty() {
        return Err(Error::FunctionNotFound {
            path: env.path.to_path_buf(),
            names: function_filter.to_vec(),
        });
    }

    Ok(explanations)
}

fn collect_line_explanation(
    nodes: Vec<(Node<'_>, &str)>,
    env: &ExplainEnv<'_>,
    target_line: usize,
    function_filter: &[String],
) -> Result<Vec<FunctionExplanation>, Error> {
    let innermost = nodes
        .into_iter()
        .filter(|(node, _)| {
            let start_line = node.start_position().row + 1;
            let end_line = node.end_position().row + 1;
            start_line <= target_line && target_line <= end_line
        })
        .min_by_key(|(node, _)| {
            (
                node.end_byte().saturating_sub(node.start_byte()),
                Reverse(node.start_byte()),
            )
        });

    let Some((node, name)) = innermost else {
        return Err(Error::NoFunctionAtLine {
            path: env.path.to_path_buf(),
            line: target_line,
        });
    };

    if !function_filter.is_empty() && !function_filter.iter().any(|wanted| wanted == name) {
        return Err(Error::FunctionNotFound {
            path: env.path.to_path_buf(),
            names: function_filter.to_vec(),
        });
    }

    Ok(vec![explain_function(node, name, env)])
}

fn collect_function_nodes<'tree, 'idx>(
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
        collect_function_nodes(child, index, out);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LambdaContext {
    Direct,
    InsideLambda,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BranchContext {
    Standalone,
    IfContinuation,
}

#[derive(Debug, Clone, Copy)]
struct WalkState {
    root_fn_id: usize,
    nesting: u64,
    current_depth: u64,
    parent_logical: Option<LogicalOp>,
    lambda: LambdaContext,
    branch: BranchContext,
}

impl WalkState {
    const fn new(root_fn_id: usize) -> Self {
        Self {
            root_fn_id,
            nesting: 0,
            current_depth: 0,
            parent_logical: None,
            lambda: LambdaContext::Direct,
            branch: BranchContext::Standalone,
        }
    }

    const fn with_nesting(mut self, nesting: u64, current_depth: u64) -> Self {
        self.nesting = nesting;
        self.current_depth = current_depth;
        self.parent_logical = None;
        self.branch = BranchContext::Standalone;
        self
    }

    const fn for_if_continuation(mut self) -> Self {
        self.parent_logical = None;
        self.branch = BranchContext::IfContinuation;
        self
    }

    const fn with_logical(mut self, op: Option<LogicalOp>) -> Self {
        self.parent_logical = op;
        self.branch = BranchContext::Standalone;
        self
    }

    const fn enter_lambda(mut self) -> Self {
        self.nesting += 1;
        self.parent_logical = None;
        self.lambda = LambdaContext::InsideLambda;
        self.branch = BranchContext::Standalone;
        self
    }
}

#[derive(Debug, Clone, Copy)]
struct ContributorDelta {
    kind: ContributorKind,
    depth: u64,
    cognitive: u64,
    cyclomatic: u64,
}

struct ExplainAccumulator {
    cognitive: u64,
    cyclomatic: u64,
    max_nesting: u64,
    explicit_exits: u64,
    contributors: Vec<Contributor>,
}

impl ExplainAccumulator {
    fn new() -> Self {
        Self {
            cognitive: 0,
            cyclomatic: 1,
            max_nesting: 0,
            explicit_exits: 0,
            contributors: Vec::new(),
        }
    }

    fn push_contributor(
        &mut self,
        env: &ExplainEnv<'_>,
        node: Node<'_>,
        role: ControlRole,
        delta: ContributorDelta,
    ) {
        self.contributors
            .push(build_contributor(env, node, role, delta));
    }
}

fn build_contributor(
    env: &ExplainEnv<'_>,
    node: Node<'_>,
    role: ControlRole,
    delta: ContributorDelta,
) -> Contributor {
    let line = contributor_line(role, node);
    Contributor {
        line,
        kind: delta.kind,
        label: contributor_label(role, node, env.source),
        depth: delta.depth,
        cognitive: delta.cognitive,
        cyclomatic: delta.cyclomatic,
        snippet: snippet_for_line(env.source_lines, line),
    }
}

fn explain_function(fn_node: Node<'_>, name: &str, env: &ExplainEnv<'_>) -> FunctionExplanation {
    let mut acc = ExplainAccumulator::new();
    let initial = WalkState::new(fn_node.id());

    let mut cursor = fn_node.walk();
    for child in fn_node.named_children(&mut cursor) {
        walk_explain(child, env, initial, &mut acc);
    }

    acc.contributors.sort_by_key(Contributor::line);

    let flow = FlowCounts::new(
        acc.cognitive,
        acc.cyclomatic,
        acc.max_nesting,
        acc.explicit_exits,
    );
    let metrics =
        finish_function_metrics(fn_node, name, env.path, env.language_slug, env.index, flow);

    FunctionExplanation {
        metrics,
        explicit_exits: acc.explicit_exits,
        contributors: acc.contributors,
    }
}

fn walk_explain(
    node: Node<'_>,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    if !env.index.has_flow_in(node.start_byte(), node.end_byte()) {
        return;
    }

    if node.id() != state.root_fn_id && env.index.is_function(node) {
        return;
    }

    match env.index.role(node) {
        Some(role @ ControlRole::If) => walk_if_like(
            node,
            role,
            ContributorKind::Branch,
            1 + state.nesting,
            env,
            state,
            acc,
        ),
        Some(role @ ControlRole::ElseIf) => {
            walk_if_like(node, role, ContributorKind::ElseIf, 1, env, state, acc);
        }
        Some(ControlRole::Else) => walk_else(node, env, state, acc),
        Some(role @ ControlRole::Switch) => {
            walk_nested_construct(node, role, ContributorKind::Switch, 0, env, state, acc);
        }
        Some(role @ ControlRole::Loop) => {
            walk_nested_construct(node, role, ContributorKind::Loop, 1, env, state, acc);
        }
        Some(role @ ControlRole::Catch) => {
            walk_nested_construct(node, role, ContributorKind::Catch, 1, env, state, acc);
        }
        Some(role @ ControlRole::Ternary) => {
            walk_nested_construct(node, role, ContributorKind::Ternary, 1, env, state, acc);
        }
        Some(role @ ControlRole::SwitchArm) => {
            acc.cyclomatic += 1;
            acc.push_contributor(
                env,
                node,
                role,
                ContributorDelta {
                    kind: ContributorKind::SwitchArm,
                    depth: state.current_depth,
                    cognitive: 0,
                    cyclomatic: 1,
                },
            );
            walk_explain_children(node, env, state.with_logical(None), acc);
        }
        Some(ControlRole::SwitchDefaultArm) | None => {
            walk_explain_children(node, env, state, acc);
        }
        Some(ControlRole::Lambda) => walk_lambda(node, env, state, acc),
        Some(role @ ControlRole::Logical(op)) => walk_logical(node, role, op, env, state, acc),
        Some(role @ ControlRole::Exit) => {
            if state.lambda == LambdaContext::Direct {
                acc.explicit_exits += 1;
                acc.push_contributor(
                    env,
                    node,
                    role,
                    ContributorDelta {
                        kind: ContributorKind::Exit,
                        depth: state.current_depth,
                        cognitive: 0,
                        cyclomatic: 0,
                    },
                );
            }
            walk_explain_children(node, env, state.with_logical(None), acc);
        }
        Some(role @ ControlRole::LabeledJump) => {
            acc.cognitive += 1;
            acc.push_contributor(
                env,
                node,
                role,
                ContributorDelta {
                    kind: ContributorKind::LabeledJump,
                    depth: state.current_depth,
                    cognitive: 1,
                    cyclomatic: 0,
                },
            );
            walk_explain_children(node, env, state.with_logical(None), acc);
        }
    }
}

fn walk_if_like(
    node: Node<'_>,
    role: ControlRole,
    kind: ContributorKind,
    cognitive: u64,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    let depth = state.nesting + 1;
    acc.cognitive += cognitive;
    acc.cyclomatic += 1;
    acc.max_nesting = acc.max_nesting.max(depth);
    acc.push_contributor(
        env,
        node,
        role,
        ContributorDelta {
            kind,
            depth,
            cognitive,
            cyclomatic: 1,
        },
    );
    walk_explain_branch_children(node, env, state, acc);
}

fn walk_else(node: Node<'_>, env: &ExplainEnv<'_>, state: WalkState, acc: &mut ExplainAccumulator) {
    if wraps_elif(node, env.index) {
        walk_explain_children(node, env, state.with_logical(None), acc);
        return;
    }

    let depth = match state.branch {
        BranchContext::IfContinuation => state.nesting + 1,
        BranchContext::Standalone => state.current_depth,
    };
    acc.cognitive += 1;
    acc.push_contributor(
        env,
        node,
        ControlRole::Else,
        ContributorDelta {
            kind: ContributorKind::Else,
            depth,
            cognitive: 1,
            cyclomatic: 0,
        },
    );
    let child_state = state.with_nesting(state.nesting + 1, depth);
    walk_explain_children(node, env, child_state, acc);
}

fn walk_nested_construct(
    node: Node<'_>,
    role: ControlRole,
    kind: ContributorKind,
    cyclomatic: u64,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    let cognitive = 1 + state.nesting;
    let depth = state.nesting + 1;
    acc.cognitive += cognitive;
    acc.cyclomatic += cyclomatic;
    acc.max_nesting = acc.max_nesting.max(depth);
    acc.push_contributor(
        env,
        node,
        role,
        ContributorDelta {
            kind,
            depth,
            cognitive,
            cyclomatic,
        },
    );
    let child_state = state.with_nesting(depth, depth);
    walk_explain_children(node, env, child_state, acc);
}

fn walk_lambda(
    node: Node<'_>,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    let insert_idx = acc.contributors.len();
    let lambda_depth = state.nesting + 1;
    walk_explain_children(node, env, state.enter_lambda(), acc);

    // Emit the closure only when control flow inside it actually incurs the extra nesting level.
    let raised_nesting = acc.contributors[insert_idx..]
        .iter()
        .any(|contrib| contrib.depth > lambda_depth);
    if raised_nesting {
        let contrib = build_contributor(
            env,
            node,
            ControlRole::Lambda,
            ContributorDelta {
                kind: ContributorKind::Lambda,
                depth: lambda_depth,
                cognitive: 0,
                cyclomatic: 0,
            },
        );
        acc.contributors.insert(insert_idx, contrib);
    }
}

fn walk_logical(
    node: Node<'_>,
    role: ControlRole,
    op: LogicalOp,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    let (kind, cognitive) = if state.parent_logical == Some(op) {
        (ContributorKind::LogicalContinuation, 0)
    } else {
        (ContributorKind::LogicalSwitch, 1)
    };
    acc.cognitive += cognitive;
    acc.cyclomatic += 1;
    acc.push_contributor(
        env,
        node,
        role,
        ContributorDelta {
            kind,
            depth: state.current_depth,
            cognitive,
            cyclomatic: 1,
        },
    );
    walk_explain_children(node, env, state.with_logical(Some(op)), acc);
}

fn walk_explain_branch_children(
    node: Node<'_>,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    let body_depth = state.nesting + 1;
    let body_state = state.with_nesting(body_depth, body_depth);
    let continuation_state = state.for_if_continuation();

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            env.index.role(child),
            Some(ControlRole::Else | ControlRole::ElseIf)
        ) {
            walk_explain(child, env, continuation_state, acc);
        } else if env.index.role(child).is_none() && wraps_branch_continuation(child, env.index) {
            walk_explain_branch_children(child, env, state, acc);
        } else {
            walk_explain(child, env, body_state, acc);
        }
    }
}

fn walk_explain_children(
    node: Node<'_>,
    env: &ExplainEnv<'_>,
    state: WalkState,
    acc: &mut ExplainAccumulator,
) {
    if node.named_child_count() == 0 {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_explain(child, env, state, acc);
    }
}

fn contributor_line(role: ControlRole, node: Node<'_>) -> usize {
    if matches!(role, ControlRole::Logical(_))
        && let Some(op_node) = node.child_by_field_name("operator")
    {
        return op_node.start_position().row + 1;
    }
    node.start_position().row + 1
}

fn contributor_label(role: ControlRole, node: Node<'_>, source: &[u8]) -> String {
    let keyword = leading_keyword(node, source);
    let label = match role {
        ControlRole::If => match_keyword(keyword, &["if", "unless", "guard", "when"], "if"),
        ControlRole::ElseIf => match_keyword(keyword, &["elif", "elsif"], "else if"),
        ControlRole::Else => "else",
        ControlRole::Switch => match_keyword(
            keyword,
            &["match", "switch", "select", "case", "when", "cond"],
            "switch",
        ),
        ControlRole::SwitchArm | ControlRole::SwitchDefaultArm => {
            match_keyword(keyword, &["case", "when"], "arm")
        }
        ControlRole::Ternary => "?:",
        ControlRole::Catch => match_keyword(keyword, &["catch", "except", "rescue"], "catch"),
        ControlRole::Loop => match_keyword(
            keyword,
            &["for", "while", "loop", "do", "until", "foreach"],
            "loop",
        ),
        ControlRole::Lambda => match_keyword(keyword, &["lambda"], "closure"),
        ControlRole::Logical(op) => return logical_label(op, node, source),
        ControlRole::Exit => match_keyword(
            keyword,
            &["return", "throw", "raise", "panic", "yield"],
            "return",
        ),
        ControlRole::LabeledJump => match_keyword(keyword, &["break", "continue", "goto"], "jump"),
    };
    label.to_owned()
}

fn logical_label(op: LogicalOp, node: Node<'_>, source: &[u8]) -> String {
    if let Some(op_node) = node.child_by_field_name("operator")
        && let Ok(text) = op_node.utf8_text(source)
    {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    match op {
        LogicalOp::And => String::from("&&"),
        LogicalOp::Or => String::from("||"),
    }
}

fn leading_keyword<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let slice = source.get(node.start_byte()..node.end_byte())?;
    let trimmed = slice.trim_start();
    let end = trimmed
        .iter()
        .position(|byte| !byte.is_ascii_alphabetic())
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    std::str::from_utf8(trimmed.get(..end)?).ok()
}

fn match_keyword(
    keyword: Option<&str>,
    allowed: &[&'static str],
    fallback: &'static str,
) -> &'static str {
    let Some(word) = keyword else {
        return fallback;
    };
    allowed
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(word))
        .unwrap_or(fallback)
}

fn snippet_for_line(source_lines: &[&[u8]], line: usize) -> String {
    let Some(&raw) = line.checked_sub(1).and_then(|idx| source_lines.get(idx)) else {
        return String::new();
    };
    let decoded = String::from_utf8_lossy(raw);
    let cleaned: String = decoded
        .trim()
        .chars()
        .filter(|&ch| ch != '\r')
        .map(|ch| if ch == '\t' { ' ' } else { ch })
        .collect();

    if cleaned.chars().count() <= MAX_SNIPPET_CHARS {
        return cleaned;
    }

    let mut truncated: String = cleaned.chars().take(MAX_SNIPPET_CHARS - 3).collect();
    truncated.push_str("...");
    truncated
}
