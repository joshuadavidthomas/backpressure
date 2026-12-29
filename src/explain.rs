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
use crate::metrics::FlowScore;
use crate::metrics::FlowSink;
use crate::metrics::FunctionMetrics;
use crate::metrics::InjectionQueryMode;
use crate::metrics::MAX_INJECTION_DEPTH;
use crate::metrics::MetricKind;
use crate::metrics::collect_function_nodes;
use crate::metrics::finish_function_metrics;
use crate::metrics::parse_injected_tree;
use crate::metrics::parse_with_cached_parser;
use crate::metrics::walk_function_flow;
use crate::pack::Catalog;
use crate::query::ControlRole;
use crate::query::LogicalOp;
use crate::query::QueryIndex;
use crate::query::RoleMarker;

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
    Block,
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
            | Self::Block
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
            Self::Block => "block",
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

    /// Compare two explained functions descending by `metric`, matching `bp report --by function`.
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

/// Explain every function in a UTF-8 source string, resolving `@injection.content` regions against
/// `registry`.
pub fn explain_source_in_registry(
    path: &Utf8Path,
    spec: &LanguageSpec,
    source: &str,
    registry: &LanguageRegistry,
) -> Result<FileExplanation, Error> {
    let target = ExplainTarget::File {
        path: path.to_owned(),
    };
    explain_bytes_for_target_in_registry(&target, spec, source.as_bytes(), &[], Some(registry))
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
    explain_bytes_for_target_in_registry(target, spec, &source, options.functions(), Some(registry))
}

/// Explain raw source bytes for a parsed [`ExplainTarget`] and optional `--function` filter.
pub fn explain_bytes_for_target(
    target: &ExplainTarget,
    spec: &LanguageSpec,
    source: &[u8],
    function_filter: &[String],
) -> Result<FileExplanation, Error> {
    explain_bytes_for_target_in_registry(target, spec, source, function_filter, None)
}

/// Explain raw source bytes for a parsed [`ExplainTarget`], resolving `@injection.content` regions
/// against `registry`.
pub fn explain_bytes_for_target_in_registry(
    target: &ExplainTarget,
    spec: &LanguageSpec,
    source: &[u8],
    function_filter: &[String],
    registry: Option<&LanguageRegistry>,
) -> Result<FileExplanation, Error> {
    let path = target.path();
    let compiled = spec.compiled()?;
    let tree = parse_with_cached_parser(path, spec, compiled, source)?;
    let index = QueryIndex::build(compiled, &tree, source);
    let source_lines: Vec<&[u8]> = source.lines().collect();

    let shared_path: Arc<Utf8Path> = Arc::from(path);
    let shared_lang = spec.slug_arc();

    let Some(registry) =
        registry.filter(|_| compiled.has_injections() && !index.injections().is_empty())
    else {
        let env = ExplainEnv {
            path: &shared_path,
            language_slug: &shared_lang,
            index: &index,
            source,
            source_lines: &source_lines,
        };
        let nodes = collect_function_nodes(tree.root_node(), env.index);
        let functions = match target {
            ExplainTarget::File { .. } => collect_file_explanations(nodes, &env, function_filter)?,
            ExplainTarget::Line { line, .. } => {
                collect_line_explanation(nodes, &env, *line, function_filter)?
            }
        };
        return Ok(FileExplanation {
            path: shared_path,
            language: shared_lang,
            language_display: spec.display_name_arc(),
            functions,
        });
    };

    let mut collected = Vec::new();
    let mut ctx = InjectionExplainContext {
        path,
        shared_path: &shared_path,
        shared_lang: &shared_lang,
        source,
        source_lines: &source_lines,
        registry,
        collected: &mut collected,
    };
    collect_explanations_with_injections(&tree, &index, 0, &mut ctx)?;
    collected.sort_by(|a, b| {
        a.explanation
            .metrics
            .line()
            .cmp(&b.explanation.metrics.line())
            .then_with(|| {
                a.explanation
                    .metrics
                    .end_line()
                    .cmp(&b.explanation.metrics.end_line())
            })
    });

    let functions = select_injected_explanations(collected, target, &shared_path, function_filter)?;

    Ok(FileExplanation {
        path: shared_path,
        language: shared_lang,
        language_display: spec.display_name_arc(),
        functions,
    })
}

struct SpannedExplanation {
    start_byte: usize,
    end_byte: usize,
    explanation: FunctionExplanation,
}

struct InjectionExplainContext<'a> {
    path: &'a Utf8Path,
    shared_path: &'a Arc<Utf8Path>,
    shared_lang: &'a Arc<str>,
    source: &'a [u8],
    source_lines: &'a [&'a [u8]],
    registry: &'a LanguageRegistry,
    collected: &'a mut Vec<SpannedExplanation>,
}

fn collect_explanations_with_injections(
    tree: &tree_sitter::Tree,
    index: &QueryIndex,
    depth: usize,
    ctx: &mut InjectionExplainContext<'_>,
) -> Result<(), Error> {
    let env = ExplainEnv {
        path: ctx.shared_path,
        language_slug: ctx.shared_lang,
        index,
        source: ctx.source,
        source_lines: ctx.source_lines,
    };
    for (node, name) in collect_function_nodes(tree.root_node(), index) {
        ctx.collected.push(SpannedExplanation {
            start_byte: node.start_byte(),
            end_byte: node.end_byte(),
            explanation: explain_function(node, name, &env),
        });
    }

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
            collect_explanations_with_injections(&inj_tree, &inj_index, depth + 1, ctx)?;
        }
    }

    Ok(())
}

fn select_injected_explanations(
    collected: Vec<SpannedExplanation>,
    target: &ExplainTarget,
    path: &Arc<Utf8Path>,
    function_filter: &[String],
) -> Result<Vec<FunctionExplanation>, Error> {
    match target {
        ExplainTarget::File { .. } => {
            let explanations: Vec<FunctionExplanation> = collected
                .into_iter()
                .map(|item| item.explanation)
                .filter(|exp| {
                    function_filter.is_empty()
                        || function_filter
                            .iter()
                            .any(|wanted| wanted == exp.metrics.name())
                })
                .collect();
            if !function_filter.is_empty() && explanations.is_empty() {
                return Err(Error::FunctionNotFound {
                    path: path.to_path_buf(),
                    names: function_filter.to_vec(),
                });
            }
            Ok(explanations)
        }
        ExplainTarget::Line { line, .. } => {
            let innermost = collected
                .into_iter()
                .filter(|item| {
                    item.explanation.metrics.line() <= *line
                        && *line <= item.explanation.metrics.end_line()
                })
                .min_by_key(|item| {
                    (
                        item.end_byte.saturating_sub(item.start_byte),
                        Reverse(item.start_byte),
                    )
                });
            let Some(item) = innermost else {
                return Err(Error::NoFunctionAtLine {
                    path: path.to_path_buf(),
                    line: *line,
                });
            };
            if !function_filter.is_empty()
                && !function_filter
                    .iter()
                    .any(|wanted| wanted == item.explanation.metrics.name())
            {
                return Err(Error::FunctionNotFound {
                    path: path.to_path_buf(),
                    names: function_filter.to_vec(),
                });
            }
            Ok(vec![item.explanation])
        }
    }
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

impl ContributorKind {
    fn of(score: FlowScore) -> Self {
        match score.role() {
            ControlRole::If => Self::Branch,
            ControlRole::ElseIf => Self::ElseIf,
            ControlRole::Else => Self::Else,
            ControlRole::Switch => Self::Switch,
            ControlRole::SwitchArm | ControlRole::SwitchDefaultArm => Self::SwitchArm,
            ControlRole::Ternary => Self::Ternary,
            ControlRole::Catch => Self::Catch,
            ControlRole::Loop => Self::Loop,
            ControlRole::Lambda => Self::Lambda,
            ControlRole::Block => Self::Block,
            // An operator adds cognitive complexity only when it starts a new sequence.
            ControlRole::Logical(_) if score.cognitive() == 0 => Self::LogicalContinuation,
            ControlRole::Logical(_) => Self::LogicalSwitch,
            ControlRole::Exit => Self::Exit,
            ControlRole::LabeledJump => Self::LabeledJump,
        }
    }
}

/// Records each construct the shared flow walk scores as a line-attributed contributor.
struct ContributorRecorder<'a> {
    env: &'a ExplainEnv<'a>,
    contributors: Vec<Contributor>,
    closure_starts: Vec<usize>,
}

impl FlowSink for ContributorRecorder<'_> {
    fn scored(&mut self, node: Node<'_>, score: FlowScore) {
        self.contributors
            .push(build_contributor(self.env, node, score));
    }

    fn enter_closure(&mut self) {
        self.closure_starts.push(self.contributors.len());
    }

    fn exit_closure(&mut self, node: Node<'_>, role: ControlRole, depth: u64) {
        let start = self.closure_starts.pop().unwrap_or(self.contributors.len());
        // Show the closure only when control flow inside it actually incurs the extra nesting level.
        let raised_nesting = self.contributors[start..]
            .iter()
            .any(|contrib| contrib.depth > depth);
        if raised_nesting {
            let score = FlowScore::unscored(role, depth);
            let contrib = build_contributor(self.env, node, score);
            self.contributors.insert(start, contrib);
        }
    }
}

fn build_contributor(env: &ExplainEnv<'_>, node: Node<'_>, score: FlowScore) -> Contributor {
    let role = score.role();
    let marker = score.marker();
    let line = marker.map_or_else(|| contributor_line(role, node), RoleMarker::line);
    let label = marker
        .and_then(|marker| marker_text(marker, env.source))
        .map_or_else(|| contributor_label(role, node, env.source), str::to_owned);
    Contributor {
        line,
        kind: ContributorKind::of(score),
        label,
        depth: score.depth(),
        cognitive: score.cognitive(),
        cyclomatic: score.cyclomatic(),
        snippet: snippet_for_line(env.source_lines, line),
    }
}

fn marker_text(marker: RoleMarker, source: &[u8]) -> Option<&str> {
    let slice = source.get(marker.start_byte()..marker.end_byte())?;
    let text = std::str::from_utf8(slice).ok()?.trim();
    (!text.is_empty()).then_some(text)
}

fn explain_function(fn_node: Node<'_>, name: &str, env: &ExplainEnv<'_>) -> FunctionExplanation {
    let mut recorder = ContributorRecorder {
        env,
        contributors: Vec::new(),
        closure_starts: Vec::new(),
    };
    let flow = walk_function_flow(fn_node, env.index, &mut recorder);

    let mut contributors = recorder.contributors;
    contributors.sort_by_key(Contributor::line);

    FunctionExplanation {
        metrics: finish_function_metrics(
            fn_node,
            name,
            env.path,
            env.language_slug,
            env.index,
            flow,
        ),
        explicit_exits: flow.explicit_exits(),
        contributors,
    }
}

fn contributor_line(role: ControlRole, node: Node<'_>) -> usize {
    if matches!(role, ControlRole::Logical(_))
        && let Some(op_node) = logical_operator(node)
    {
        return op_node.start_position().row + 1;
    }
    node.start_position().row + 1
}

fn contributor_label(role: ControlRole, node: Node<'_>, source: &[u8]) -> String {
    let keyword = |allowed: &[&'static str], fallback| {
        source_keyword(node, source, allowed).unwrap_or(fallback)
    };
    let label = match role {
        ControlRole::If => keyword(&["if", "unless", "guard", "when", "with"], "if"),
        ControlRole::ElseIf => keyword(&["elif", "elsif", "elseif"], "else if"),
        ControlRole::Else => "else",
        ControlRole::Switch => keyword(
            &["match", "switch", "select", "case", "when", "cond"],
            "switch",
        ),
        ControlRole::SwitchArm | ControlRole::SwitchDefaultArm => keyword(&["case", "when"], "arm"),
        ControlRole::Ternary => keyword(&["if"], "?:"),
        ControlRole::Catch => keyword(&["catch", "except", "rescue"], "catch"),
        ControlRole::Loop => keyword(
            &["for", "while", "loop", "do", "until", "foreach", "repeat"],
            "loop",
        ),
        ControlRole::Lambda => keyword(&["lambda"], "closure"),
        ControlRole::Block => "block",
        ControlRole::Logical(op) => return logical_label(op, node, source),
        ControlRole::Exit => keyword(EXIT_KEYWORDS, "exit"),
        ControlRole::LabeledJump => keyword(&["break", "continue", "goto"], "jump"),
    };
    label.to_owned()
}

/// Keywords and exit functions captured as `@exit` across the bundled packs.
const EXIT_KEYWORDS: &[&str] = &[
    "return",
    "throw",
    "raise",
    "fail",
    "panic",
    "unreachable",
    "todo",
    "unimplemented",
    "TODO",
    "error",
    "fatalError",
    "preconditionFailure",
    "exit",
    "die",
    "discard",
    "rethrow",
    "reraise",
    "stop",
    "failwith",
    "invalid_arg",
    "raise_notrace",
];

fn logical_label(op: LogicalOp, node: Node<'_>, source: &[u8]) -> String {
    logical_operator(node)
        .and_then(|op_node| op_node.utf8_text(source).ok())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map_or_else(
            || match op {
                LogicalOp::And => String::from("&&"),
                LogicalOp::Or => String::from("||"),
            },
            str::to_owned,
        )
}

/// The operator token of a logical expression: its `operator` field, else its first anonymous
/// child (grammars such as `tree-sitter-luau` leave `and` / `or` unfielded).
fn logical_operator(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("operator").or_else(|| {
        let mut cursor = node.walk();
        node.children(&mut cursor).find(|child| !child.is_named())
    })
}

/// The first allowed keyword among the node's leading word and its anonymous tokens, so infix
/// keywords such as Python's `a if c else b` or Zig's `x orelse unreachable` are found too.
/// An exact match wins over a case-insensitive one, so Kotlin's `TODO` and Rust's `todo!`
/// keep their own spelling.
fn source_keyword(node: Node<'_>, source: &[u8], allowed: &[&'static str]) -> Option<&'static str> {
    let matching = |word: &str| {
        allowed
            .iter()
            .copied()
            .find(|&candidate| candidate == word)
            .or_else(|| {
                allowed
                    .iter()
                    .copied()
                    .find(|candidate| candidate.eq_ignore_ascii_case(word))
            })
    };
    if let Some(found) = leading_keyword(node, source).and_then(matching) {
        return Some(found);
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| !child.is_named())
        .find_map(|child| child.utf8_text(source).ok().and_then(matching))
}

/// The node's first word, skipping a leading `@` sigil as on Zig's `@panic`.
fn leading_keyword<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let slice = source.get(node.start_byte()..node.end_byte())?;
    let trimmed = slice.trim_start();
    let trimmed = trimmed.strip_prefix(b"@").unwrap_or(trimmed);
    let end = trimmed
        .iter()
        .position(|&byte| !(byte.is_ascii_alphabetic() || byte == b'_'))
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    std::str::from_utf8(trimmed.get(..end)?).ok()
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
