use std::cell::RefCell;

use rustc_hash::FxHashMap;
use rustc_hash::FxHashSet;
use tree_sitter::Node;
use tree_sitter::Query;
use tree_sitter::QueryCursor;
use tree_sitter::StreamingIterator;
use tree_sitter::Tree;

use crate::error::Error;
use crate::lang::CompiledLanguage;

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

/// Captured metadata for a single file after running its language query.
#[derive(Debug)]
pub struct QueryIndex {
    functions: FxHashMap<usize, String>,
    roles: FxHashMap<usize, ControlRole>,
    comment_nodes: FxHashSet<usize>,
    decl_offsets: Vec<usize>,
    flow_offsets: Vec<usize>,
    branch_offsets: Vec<usize>,
    comment_line_count: usize,
}

impl QueryIndex {
    /// Run the pre-compiled query from `compiled` against `tree`.
    #[must_use]
    pub fn build(compiled: &CompiledLanguage, tree: &Tree, source: &[u8]) -> Self {
        let query = compiled.query();
        let capture_kinds = compiled.capture_kinds();
        let mut builder = IndexBuilder::default();

        QUERY_CURSOR.with(|cell| {
            let mut cursor = cell.borrow_mut();
            let mut matches = cursor.matches(query, tree.root_node(), source);
            while let Some(query_match) = matches.next() {
                builder.record_match(query_match.captures(), capture_kinds, source);
            }
        });

        builder.finish()
    }

    /// Build a lightweight index for token extraction: non-`extra` `@comment` nodes and the start
    /// of each branching construct.
    #[must_use]
    pub fn comments_only(compiled: &CompiledLanguage, tree: &Tree, source: &[u8]) -> Self {
        let query = compiled.query();
        let capture_kinds = compiled.capture_kinds();
        let mut comment_nodes = FxHashSet::default();
        let mut branch_offsets = Vec::new();

        QUERY_CURSOR.with(|cell| {
            let mut cursor = cell.borrow_mut();
            let mut matches = cursor.matches(query, tree.root_node(), source);
            while let Some(query_match) = matches.next() {
                for capture in query_match.captures() {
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
            }
        });

        Self {
            functions: FxHashMap::default(),
            roles: FxHashMap::default(),
            comment_nodes,
            decl_offsets: Vec::new(),
            flow_offsets: Vec::new(),
            branch_offsets: sorted_unique(branch_offsets),
            comment_line_count: 0,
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
struct IndexBuilder {
    functions: FxHashMap<usize, String>,
    roles: FxHashMap<usize, ControlRole>,
    comment_nodes: FxHashSet<usize>,
    decl_offsets: Vec<usize>,
    flow_offsets: Vec<usize>,
    branch_offsets: Vec<usize>,
    comment_spans: Vec<(usize, usize)>,
}

impl IndexBuilder {
    fn record_match(
        &mut self,
        captures: &[tree_sitter::QueryCapture<'_>],
        capture_kinds: &[CaptureKind],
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
                    self.comment_spans
                        .push((node.start_position().row, node.end_position().row));
                }
                CaptureKind::Ignored => {}
                CaptureKind::Role(role) => {
                    if role.branches() {
                        self.branch_offsets.push(branch_marker_offset(node));
                    }
                    self.record_role(node.id(), node.start_byte(), role);
                }
            }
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
            comment_line_count,
        }
    }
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
