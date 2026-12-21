use std::cell::RefCell;

use rustc_hash::FxHashMap;
use rustc_hash::FxHashSet;
use tree_sitter::Node;
use tree_sitter::Query;
use tree_sitter::QueryCursor;
use tree_sitter::Range;
use tree_sitter::StreamingIterator;
use tree_sitter::Tree;

use crate::error::Error;
use crate::lang::CompiledLanguage;
use crate::lang::InjectionSupport;

thread_local! {
    static QUERY_CURSOR: RefCell<QueryCursor> = RefCell::new(QueryCursor::new());
}

/// Pre-resolved capture role mapped from a compiled Tree-sitter query's capture names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    Function,
    FunctionName,
    Role(ControlRole),
    Comment,
    InjectionContent,
    InjectionLanguage,
    Ignored,
}

impl CaptureKind {
    /// Resolve all capture names of `query` once at language registration time.
    ///
    /// A capture whose name starts with `_` is a helper (for example one a predicate tests) and
    /// is ignored; any other name outside the vocabulary is an error, so a query written for a
    /// newer capture vocabulary fails loudly instead of silently skewing metrics.
    pub fn table_for_query(query: &Query, language: &str) -> Result<Vec<Self>, Error> {
        query
            .capture_names()
            .iter()
            .map(|&name| {
                if name.starts_with('_') {
                    return Ok(Self::Ignored);
                }
                Self::from_name(name).ok_or_else(|| Error::UnknownCapture {
                    language: language.to_owned(),
                    capture: name.to_owned(),
                })
            })
            .collect()
    }

    fn from_name(name: &str) -> Option<Self> {
        let kind = match name {
            "function" => Self::Function,
            "function.name" => Self::FunctionName,
            "lambda" => Self::Role(ControlRole::Lambda),
            "branch.if" => Self::Role(ControlRole::If),
            "branch.elif" => Self::Role(ControlRole::ElseIf),
            "branch.else" => Self::Role(ControlRole::Else),
            "branch.switch" => Self::Role(ControlRole::Switch),
            "branch.arm" => Self::Role(ControlRole::SwitchArm),
            "branch.arm.default" => Self::Role(ControlRole::SwitchDefaultArm),
            "branch.ternary" => Self::Role(ControlRole::Ternary),
            "branch.catch" => Self::Role(ControlRole::Catch),
            "loop" => Self::Role(ControlRole::Loop),
            "logical.and" => Self::Role(ControlRole::Logical(LogicalOp::And)),
            "logical.or" => Self::Role(ControlRole::Logical(LogicalOp::Or)),
            "exit" => Self::Role(ControlRole::Exit),
            "jump.labeled" => Self::Role(ControlRole::LabeledJump),
            "comment" => Self::Comment,
            "injection.content" => Self::InjectionContent,
            "injection.language" => Self::InjectionLanguage,
            _ => return None,
        };
        Some(kind)
    }
}

/// Logical operator kind for cognitive complexity operator-switch detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
}

/// Control-flow or structural role assigned to a CST node by a language's `.scm` query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRole {
    If,
    ElseIf,
    Else,
    Switch,
    SwitchArm,
    SwitchDefaultArm,
    Ternary,
    Catch,
    Loop,
    Lambda,
    Logical(LogicalOp),
    Exit,
    LabeledJump,
}

impl ControlRole {
    /// Whether the construct chooses between paths: a branch, loop, handler, boolean operator,
    /// or jump. Exits, closures, and default arms do not.
    #[must_use]
    pub const fn branches(self) -> bool {
        match self {
            Self::If
            | Self::ElseIf
            | Self::Else
            | Self::Switch
            | Self::SwitchArm
            | Self::Ternary
            | Self::Catch
            | Self::Loop
            | Self::Logical(_)
            | Self::LabeledJump => true,
            Self::SwitchDefaultArm | Self::Lambda | Self::Exit => false,
        }
    }
}

/// A host-tree node whose byte/point range should be re-parsed with another language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectionRange {
    node_id: usize,
    range: Range,
    language: String,
}

impl InjectionRange {
    #[must_use]
    pub const fn node_id(&self) -> usize {
        self.node_id
    }

    #[must_use]
    pub const fn range(&self) -> Range {
        self.range
    }

    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }
}

/// Captured metadata for a single file after running its language query.
#[derive(Debug)]
pub struct QueryIndex {
    functions: FxHashMap<usize, String>,
    roles: FxHashMap<usize, ControlRole>,
    comment_nodes: FxHashSet<usize>,
    decl_offsets: Vec<usize>,
    flow_offsets: Vec<usize>,
    branch_offsets: Vec<usize>,
    comment_spans: Vec<(usize, usize)>,
    comment_line_count: usize,
    injections: Vec<InjectionRange>,
}

impl QueryIndex {
    /// Run the pre-compiled query from `compiled` against `tree`.
    #[must_use]
    pub fn build(compiled: &CompiledLanguage, tree: &Tree, source: &[u8]) -> Self {
        let query = compiled.query();
        let capture_kinds = compiled.capture_kinds();
        let injection_support = compiled.injection_support();
        let mut builder = IndexBuilder::default();

        QUERY_CURSOR.with(|cell| {
            let mut cursor = cell.borrow_mut();
            let mut matches = cursor.matches(query, tree.root_node(), source);
            while let Some(query_match) = matches.next() {
                builder.record_match(
                    query_match.captures(),
                    capture_kinds,
                    query,
                    query_match.pattern_index,
                    injection_support,
                    source,
                );
            }
        });

        builder.finish()
    }

    /// Build a lightweight index for token extraction: non-`extra` `@comment` nodes, branching
    /// construct starts, and any `@injection.content` ranges.
    #[must_use]
    pub fn comments_only(compiled: &CompiledLanguage, tree: &Tree, source: &[u8]) -> Self {
        let query = compiled.query();
        let capture_kinds = compiled.capture_kinds();
        let has_injections = compiled.has_injections();
        let mut comment_nodes = FxHashSet::default();
        let mut branch_offsets = Vec::new();
        let mut injections = InjectionCollector::default();

        QUERY_CURSOR.with(|cell| {
            let mut cursor = cell.borrow_mut();
            let mut matches = cursor.matches(query, tree.root_node(), source);
            while let Some(query_match) = matches.next() {
                let captures = query_match.captures();
                for capture in captures {
                    match capture_kinds.get(capture.index as usize) {
                        Some(CaptureKind::Comment) if !capture.node.is_extra() => {
                            comment_nodes.insert(capture.node.id());
                        }
                        Some(CaptureKind::Role(role)) if role.branches() => {
                            branch_offsets.push(branch_marker_offset(capture.node));
                        }
                        _ => {}
                    }
                }
                if has_injections {
                    injections.record_match(
                        captures,
                        capture_kinds,
                        query,
                        query_match.pattern_index,
                        source,
                    );
                }
            }
        });

        Self {
            functions: FxHashMap::default(),
            roles: FxHashMap::default(),
            comment_nodes,
            decl_offsets: Vec::new(),
            flow_offsets: Vec::new(),
            branch_offsets: sorted_unique(branch_offsets),
            comment_spans: Vec::new(),
            comment_line_count: 0,
            injections: injections.finish(),
        }
    }

    #[must_use]
    pub fn function_name(&self, node: Node<'_>) -> Option<&str> {
        if self.functions.is_empty() {
            return None;
        }
        self.functions.get(&node.id()).map(String::as_str)
    }

    #[must_use]
    pub fn is_function(&self, node: Node<'_>) -> bool {
        !self.functions.is_empty() && self.functions.contains_key(&node.id())
    }

    #[must_use]
    pub fn role(&self, node: Node<'_>) -> Option<ControlRole> {
        if self.roles.is_empty() {
            return None;
        }
        self.roles.get(&node.id()).copied()
    }

    #[must_use]
    pub fn is_comment(&self, node: Node<'_>) -> bool {
        !self.comment_nodes.is_empty() && self.comment_nodes.contains(&node.id())
    }

    /// Return true if `[start_byte, end_byte)` contains any `@function`.
    #[must_use]
    pub fn has_decl_in(&self, start_byte: usize, end_byte: usize) -> bool {
        has_offset_in(&self.decl_offsets, start_byte, end_byte)
    }

    /// Return true if `[start_byte, end_byte)` contains any control-flow role or nested `@function`.
    #[must_use]
    pub fn has_flow_in(&self, start_byte: usize, end_byte: usize) -> bool {
        has_offset_in(&self.flow_offsets, start_byte, end_byte)
    }

    /// Sorted start bytes of every branching construct (see [`ControlRole::branches`]).
    #[must_use]
    pub fn branch_offsets(&self) -> &[usize] {
        &self.branch_offsets
    }

    #[must_use]
    pub const fn comment_line_count(&self) -> usize {
        self.comment_line_count
    }

    #[must_use]
    pub fn comment_spans(&self) -> &[(usize, usize)] {
        &self.comment_spans
    }

    /// Embedded-language regions matched by `@injection.content`, in source order.
    #[must_use]
    pub fn injections(&self) -> &[InjectionRange] {
        &self.injections
    }
}

/// Where a branching construct makes its choice: its first keyword or operator token, such as
/// `if`, `for`, `except`, `or`, `?`, or `=>`. A node's own start can be an operand instead: a
/// boolean operator starts at its left operand, so a match ending at `a` in `a or b` would
/// otherwise count as containing the `or`.
fn branch_marker_offset(node: Node<'_>) -> usize {
    let mut cursor = node.walk();
    let marker = node.children(&mut cursor).find(|child| !child.is_named());
    marker.map_or_else(|| node.start_byte(), |child| child.start_byte())
}

fn sorted_unique(mut offsets: Vec<usize>) -> Vec<usize> {
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

fn has_offset_in(offsets: &[usize], start_byte: usize, end_byte: usize) -> bool {
    if offsets.is_empty() || start_byte >= end_byte {
        return false;
    }
    let idx = offsets.partition_point(|&pos| pos < start_byte);
    offsets.get(idx).is_some_and(|&pos| pos < end_byte)
}

#[derive(Default)]
struct InjectionCollector {
    seen_nodes: FxHashSet<usize>,
    seen_spans: FxHashSet<(usize, usize)>,
    injections: Vec<InjectionRange>,
}

impl InjectionCollector {
    fn record_match(
        &mut self,
        captures: &[tree_sitter::QueryCapture<'_>],
        capture_kinds: &[CaptureKind],
        query: &Query,
        pattern_index: usize,
        source: &[u8],
    ) {
        let mut content_nodes = Vec::new();
        let mut dynamic_lang: Option<String> = None;

        for capture in captures {
            match capture_kinds.get(capture.index as usize) {
                Some(CaptureKind::InjectionContent) => content_nodes.push(capture.node),
                Some(CaptureKind::InjectionLanguage) => {
                    dynamic_lang =
                        trimmed_lowercase_node_text(capture.node, source).or(dynamic_lang);
                }
                _ => {}
            }
        }
        if content_nodes.is_empty() {
            return;
        }

        let Some(language) =
            dynamic_lang.or_else(|| static_injection_language(query, pattern_index))
        else {
            return;
        };

        for node in content_nodes {
            self.push_node(node, &language);
        }
    }

    fn push_node(&mut self, node: Node<'_>, language: &str) {
        let range = node.range();
        if range.start_byte >= range.end_byte {
            return;
        }
        let span = (range.start_byte, range.end_byte);
        if self.seen_nodes.insert(node.id()) && self.seen_spans.insert(span) {
            self.injections.push(InjectionRange {
                node_id: node.id(),
                range,
                language: language.to_owned(),
            });
        }
    }

    fn finish(mut self) -> Vec<InjectionRange> {
        self.injections.sort_by_key(|item| item.range.start_byte);
        self.injections
    }
}

fn trimmed_lowercase_node_text(node: Node<'_>, source: &[u8]) -> Option<String> {
    let trimmed = node.utf8_text(source).ok()?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
}

fn static_injection_language(query: &Query, pattern_index: usize) -> Option<String> {
    query
        .property_settings(pattern_index)
        .iter()
        .find(|prop| prop.key.as_ref() == "injection.language")
        .and_then(|prop| prop.value.as_deref())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
}

#[derive(Default)]
struct IndexBuilder {
    functions: FxHashMap<usize, String>,
    roles: FxHashMap<usize, ControlRole>,
    comment_nodes: FxHashSet<usize>,
    decl_offsets: Vec<usize>,
    flow_offsets: Vec<usize>,
    branch_offsets: Vec<usize>,
    comment_spans: Vec<(usize, usize)>,
    injections: InjectionCollector,
}

impl IndexBuilder {
    fn record_match(
        &mut self,
        captures: &[tree_sitter::QueryCapture<'_>],
        capture_kinds: &[CaptureKind],
        query: &Query,
        pattern_index: usize,
        injection_support: InjectionSupport,
        source: &[u8],
    ) {
        let mut matched_fn: Option<(usize, usize)> = None;
        let mut matched_fn_name: Option<String> = None;

        for capture in captures {
            let Some(&kind) = capture_kinds.get(capture.index as usize) else {
                continue;
            };
            let node = capture.node;
            match kind {
                CaptureKind::Function => matched_fn = Some((node.id(), node.start_byte())),
                CaptureKind::FunctionName => {
                    if let Ok(text) = node.utf8_text(source) {
                        matched_fn_name = Some(text.to_owned());
                    }
                }
                CaptureKind::Comment => {
                    // Most grammars mark comments as `extra`, which `extract_tokens` skips
                    // without a map lookup; only record non-extra comments here.
                    if !node.is_extra() {
                        self.comment_nodes.insert(node.id());
                    }
                    self.comment_spans.push(comment_row_span(node));
                }
                CaptureKind::InjectionContent
                | CaptureKind::InjectionLanguage
                | CaptureKind::Ignored => {}
                CaptureKind::Role(role) => {
                    if role.branches() {
                        self.branch_offsets.push(branch_marker_offset(node));
                    }
                    self.record_role(node.id(), node.start_byte(), role);
                }
            }
        }

        if injection_support == InjectionSupport::Present {
            self.injections
                .record_match(captures, capture_kinds, query, pattern_index, source);
        }

        if let Some((fn_id, start_byte)) = matched_fn {
            match self.functions.get_mut(&fn_id) {
                Some(existing) if existing == "<anonymous>" => {
                    if let Some(name) = matched_fn_name {
                        *existing = name;
                    }
                }
                Some(_) => {}
                None => {
                    let fn_name = matched_fn_name.unwrap_or_else(|| String::from("<anonymous>"));
                    self.functions.insert(fn_id, fn_name);
                    self.decl_offsets.push(start_byte);
                    self.flow_offsets.push(start_byte);
                }
            }
        }
    }

    fn record_role(&mut self, id: usize, start_byte: usize, role: ControlRole) {
        let should_overwrite = matches!(
            role,
            ControlRole::ElseIf
                | ControlRole::Switch
                | ControlRole::SwitchDefaultArm
                | ControlRole::Ternary
                | ControlRole::Catch
                | ControlRole::Loop
                | ControlRole::Logical(_)
                | ControlRole::Exit
                | ControlRole::LabeledJump
        );
        if should_overwrite {
            if self.roles.insert(id, role).is_none() {
                self.flow_offsets.push(start_byte);
            }
        } else {
            self.roles.entry(id).or_insert_with(|| {
                self.flow_offsets.push(start_byte);
                role
            });
        }
    }

    fn finish(mut self) -> QueryIndex {
        // Remove any `@lambda` role on nodes that were also captured as named `@function`.
        for fn_id in self.functions.keys() {
            if self.roles.get(fn_id) == Some(&ControlRole::Lambda) {
                self.roles.remove(fn_id);
            }
        }

        self.decl_offsets.sort_unstable();
        self.decl_offsets.dedup();
        self.flow_offsets.sort_unstable();
        self.flow_offsets.dedup();

        let comment_line_count = count_merged_rows(&mut self.comment_spans);

        QueryIndex {
            functions: self.functions,
            roles: self.roles,
            comment_nodes: self.comment_nodes,
            decl_offsets: self.decl_offsets,
            flow_offsets: self.flow_offsets,
            branch_offsets: sorted_unique(self.branch_offsets),
            comment_spans: self.comment_spans,
            comment_line_count,
            injections: self.injections.finish(),
        }
    }
}

/// The inclusive rows a comment covers. Some grammars (e.g. Rust's `///` line comments) include
/// the trailing newline, so the node ends at column 0 of the following row; that row holds no
/// comment text and must not be counted.
fn comment_row_span(node: Node<'_>) -> (usize, usize) {
    let start = node.start_position();
    let end = node.end_position();
    let end_row = if end.column == 0 && end.row > start.row {
        end.row - 1
    } else {
        end.row
    };
    (start.row, end_row)
}

pub(crate) fn count_merged_rows(spans: &mut [(usize, usize)]) -> usize {
    if spans.is_empty() {
        return 0;
    }
    spans.sort_unstable();
    let mut total = 0usize;
    let (mut cur_start, mut cur_end) = spans[0];
    for &(start, end) in &spans[1..] {
        if start <= cur_end.saturating_add(1) {
            cur_end = cur_end.max(end);
        } else {
            total += cur_end.saturating_sub(cur_start) + 1;
            cur_start = start;
            cur_end = end;
        }
    }
    total += cur_end.saturating_sub(cur_start) + 1;
    total
}
