use std::cell::RefCell;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, QueryCursor, StreamingIterator, Tree};

use crate::lang::LanguageSpec;

thread_local! {
    static QUERY_CURSOR: RefCell<QueryCursor> = RefCell::new(QueryCursor::new());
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

/// Captured metadata for a single file after running its language query.
#[derive(Debug)]
pub struct QueryIndex {
    functions: FxHashMap<usize, String>,
    roles: FxHashMap<usize, ControlRole>,
    test_nodes: FxHashSet<usize>,
    test_scopes: FxHashSet<usize>,
    comment_lines: FxHashSet<usize>,
}

impl QueryIndex {
    /// Run the pre-compiled query from `spec` against `tree`.
    #[must_use]
    pub fn build(spec: &LanguageSpec, tree: &Tree, source: &[u8]) -> Self {
        let query = spec.query();
        let capture_names = query.capture_names();
        let mut builder = IndexBuilder::default();

        QUERY_CURSOR.with(|cell| {
            let mut cursor = cell.borrow_mut();
            let mut matches = cursor.matches(query, tree.root_node(), source);
            while let Some(query_match) = matches.next() {
                builder.record_match(query_match.captures(), capture_names, source);
            }
        });

        builder.finish()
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
    pub fn is_test_node(&self, node: Node<'_>) -> bool {
        !self.test_nodes.is_empty() && self.test_nodes.contains(&node.id())
    }

    #[must_use]
    pub fn is_test_scope(&self, node: Node<'_>) -> bool {
        !self.test_scopes.is_empty() && self.test_scopes.contains(&node.id())
    }

    #[must_use]
    pub fn comment_line_count(&self) -> usize {
        self.comment_lines.len()
    }
}

#[derive(Default)]
struct IndexBuilder {
    functions: FxHashMap<usize, String>,
    roles: FxHashMap<usize, ControlRole>,
    test_nodes: FxHashSet<usize>,
    test_scopes: FxHashSet<usize>,
    comment_lines: FxHashSet<usize>,
}

impl IndexBuilder {
    fn record_match(
        &mut self,
        captures: &[tree_sitter::QueryCapture<'_>],
        capture_names: &[&str],
        source: &[u8],
    ) {
        let mut matched_fn_id: Option<usize> = None;
        let mut matched_fn_name: Option<String> = None;

        for capture in captures {
            let Some(name) = capture_names.get(capture.index as usize).copied() else {
                continue;
            };
            let node = capture.node;
            match name {
                "function" => matched_fn_id = Some(node.id()),
                "function.name" => {
                    if let Ok(text) = node.utf8_text(source) {
                        matched_fn_name = Some(text.to_owned());
                    }
                }
                "test" => {
                    self.test_nodes.insert(node.id());
                }
                "test.scope" => {
                    self.test_scopes.insert(node.id());
                }
                "comment" => {
                    for row in node.start_position().row..=node.end_position().row {
                        self.comment_lines.insert(row);
                    }
                }
                role_name => self.record_role(node.id(), role_name),
            }
        }

        if let Some(fn_id) = matched_fn_id {
            let fn_name = matched_fn_name.unwrap_or_else(|| String::from("<anonymous>"));
            self.functions.entry(fn_id).or_insert(fn_name);
        }
    }

    fn record_role(&mut self, id: usize, name: &str) {
        match name {
            "lambda" => {
                self.roles.entry(id).or_insert(ControlRole::Lambda);
            }
            "branch.if" => {
                self.roles.entry(id).or_insert(ControlRole::If);
            }
            "branch.elif" => {
                // `else if` takes precedence over plain `if`.
                self.roles.insert(id, ControlRole::ElseIf);
            }
            "branch.else" => {
                self.roles.entry(id).or_insert(ControlRole::Else);
            }
            "branch.switch" => {
                self.roles.insert(id, ControlRole::Switch);
            }
            "branch.arm" => {
                self.roles.entry(id).or_insert(ControlRole::SwitchArm);
            }
            "branch.arm.default" => {
                // Default/wildcard arm takes precedence over generic arm.
                self.roles.insert(id, ControlRole::SwitchDefaultArm);
            }
            "branch.ternary" => {
                self.roles.insert(id, ControlRole::Ternary);
            }
            "branch.catch" => {
                self.roles.insert(id, ControlRole::Catch);
            }
            "loop" => {
                self.roles.insert(id, ControlRole::Loop);
            }
            "logical.and" => {
                self.roles.insert(id, ControlRole::Logical(LogicalOp::And));
            }
            "logical.or" => {
                self.roles.insert(id, ControlRole::Logical(LogicalOp::Or));
            }
            "exit" => {
                self.roles.insert(id, ControlRole::Exit);
            }
            "jump.labeled" => {
                self.roles.insert(id, ControlRole::LabeledJump);
            }
            _ => {}
        }
    }

    fn finish(mut self) -> QueryIndex {
        // Remove any `@lambda` role on nodes that were also captured as named `@function`.
        for fn_id in self.functions.keys() {
            if self.roles.get(fn_id) == Some(&ControlRole::Lambda) {
                self.roles.remove(fn_id);
            }
        }
        QueryIndex {
            functions: self.functions,
            roles: self.roles,
            test_nodes: self.test_nodes,
            test_scopes: self.test_scopes,
            comment_lines: self.comment_lines,
        }
    }
}
