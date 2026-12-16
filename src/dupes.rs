pub mod sais;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::num::NonZeroUsize;
use std::sync::Arc;

use camino::Utf8Path;
use rayon::prelude::*;
use rustc_hash::FxBuildHasher;
use rustc_hash::FxHashMap;
use serde::Serialize;
use tree_sitter::Tree;

use crate::query::QueryIndex;
use crate::query::count_merged_rows;

/// Default minimum Tree-sitter leaf-token count for a reported duplicate block.
pub const DEFAULT_MIN_TOKENS: usize = 35;

/// Default minimum line span for a reported duplicate block.
pub const DEFAULT_MIN_LINES: usize = 4;

/// Default minimum number of occurrences required to form a duplicate cluster.
pub const DEFAULT_MIN_OCCURRENCES: usize = 2;

/// How Tree-sitter leaf tokens are hashed during duplication extraction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TokenNormalization {
    /// Type-1 clones: exact leaf text + Tree-sitter node kind (ignoring comments and whitespace).
    #[default]
    Exact,
    /// Type-2 clones: normalize identifiers (`$IDENT`) and literals (`$STR`, `$NUM`, `$CHAR`).
    Normalized,
}

/// Sort key for duplicate clusters in `bp report --duplicates`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DuplicateSort {
    /// Highest total duplicated tokens `(occurrences - 1) * tokens` first.
    #[default]
    Impact,
    /// Largest token sequence per occurrence first.
    Tokens,
    /// Longest line span per occurrence first.
    Lines,
    /// Most occurrences in the cluster first.
    Count,
}

/// Tuning knobs for token-stream duplication detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DuplicationConfig {
    tokens: usize,
    lines: usize,
    occurrences: usize,
    normalization: TokenNormalization,
    threads: Option<NonZeroUsize>,
}

/// Whether per-file token extraction and cross-file duplication detection run during a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicationMode {
    Enabled(DuplicationConfig),
    Disabled,
}

impl Default for DuplicationMode {
    fn default() -> Self {
        Self::Enabled(DuplicationConfig::default())
    }
}

impl Default for DuplicationConfig {
    fn default() -> Self {
        Self {
            tokens: DEFAULT_MIN_TOKENS,
            lines: DEFAULT_MIN_LINES,
            occurrences: DEFAULT_MIN_OCCURRENCES,
            normalization: TokenNormalization::Exact,
            threads: None,
        }
    }
}

impl DuplicationConfig {
    #[must_use]
    pub const fn new(min_tokens: usize, min_lines: usize) -> Self {
        Self {
            tokens: min_tokens,
            lines: min_lines,
            occurrences: DEFAULT_MIN_OCCURRENCES,
            normalization: TokenNormalization::Exact,
            threads: None,
        }
    }

    #[must_use]
    pub const fn with_min_tokens(mut self, min_tokens: usize) -> Self {
        self.tokens = min_tokens;
        self
    }

    #[must_use]
    pub const fn with_min_lines(mut self, min_lines: usize) -> Self {
        self.lines = min_lines;
        self
    }

    #[must_use]
    pub const fn with_min_occurrences(mut self, min_occurrences: usize) -> Self {
        self.occurrences = min_occurrences;
        self
    }

    /// Run each language's detection on up to `threads` threads; unset uses every available core.
    #[must_use]
    pub const fn with_threads(mut self, threads: NonZeroUsize) -> Self {
        self.threads = Some(threads);
        self
    }

    #[must_use]
    pub const fn with_normalization(mut self, normalization: TokenNormalization) -> Self {
        self.normalization = normalization;
        self
    }

    #[must_use]
    pub const fn min_tokens(&self) -> usize {
        self.tokens
    }

    #[must_use]
    pub const fn min_lines(&self) -> usize {
        self.lines
    }

    #[must_use]
    pub const fn min_occurrences(&self) -> usize {
        self.occurrences
    }

    #[must_use]
    pub const fn threads(&self) -> Option<NonZeroUsize> {
        self.threads
    }

    #[must_use]
    pub const fn normalization(&self) -> TokenNormalization {
        self.normalization
    }
}

/// Compact leaf token extracted from a Tree-sitter CST (comments and whitespace excluded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceToken {
    hash: u64,
    start_line: u32,
    end_line: u32,
}

impl SourceToken {
    #[must_use]
    pub const fn hash(&self) -> u64 {
        self.hash
    }

    #[must_use]
    pub const fn start_line(&self) -> usize {
        self.start_line as usize
    }

    #[must_use]
    pub const fn end_line(&self) -> usize {
        self.end_line as usize
    }
}

/// One file's leaf tokens, plus what normalized detection needs to judge a match.
#[derive(Debug, Clone, Default)]
pub struct TokenStream {
    tokens: Vec<SourceToken>,
    /// Normalized mode only: each token's verbatim hash, which tells identical copies apart
    /// from copies that differ in identifier names or literal values.
    verbatim_hashes: Vec<u64>,
    /// Normalized mode only: sorted indices of tokens that start a branching construct.
    branch_starts: Vec<u32>,
}

impl TokenStream {
    #[must_use]
    pub fn tokens(&self) -> &[SourceToken] {
        &self.tokens
    }
}

/// Token stream input for one parsed source file.
#[derive(Debug, Clone, Copy)]
pub struct FileTokenInput<'a> {
    path: &'a Arc<Utf8Path>,
    language: &'a Arc<str>,
    language_display: &'a Arc<str>,
    tokens: &'a [SourceToken],
    verbatim_hashes: &'a [u64],
    branch_starts: &'a [u32],
    hash_source: HashSource,
}

/// Which hash a detection pass matches tokens by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashSource {
    /// The token's own hash: verbatim in exact mode, normalized in normalized mode.
    Token,
    /// The verbatim hash kept alongside a normalized token.
    Verbatim,
}

impl<'a> FileTokenInput<'a> {
    #[must_use]
    pub fn new(
        path: &'a Arc<Utf8Path>,
        language: &'a Arc<str>,
        language_display: &'a Arc<str>,
        stream: &'a TokenStream,
    ) -> Self {
        Self {
            path,
            language,
            language_display,
            tokens: &stream.tokens,
            verbatim_hashes: &stream.verbatim_hashes,
            branch_starts: &stream.branch_starts,
            hash_source: HashSource::Token,
        }
    }

    /// The same file, matched by verbatim hashes when it carries normalized tokens.
    const fn verbatim(mut self) -> Self {
        if !self.verbatim_hashes.is_empty() {
            self.hash_source = HashSource::Verbatim;
        }
        self
    }

    fn hash(&self, idx: usize) -> u64 {
        match self.hash_source {
            HashSource::Token => self.tokens[idx].hash,
            HashSource::Verbatim => self.verbatim_hashes[idx],
        }
    }

    /// Whether `tokens[start..start + len]` contains the start of a branching construct.
    fn has_branch_in(&self, start: usize, len: usize) -> bool {
        let idx = self
            .branch_starts
            .partition_point(|&tok| (tok as usize) < start);
        self.branch_starts
            .get(idx)
            .is_some_and(|&tok| (tok as usize) < start + len)
    }
}

/// Whether a duplicate's first line is entirely part of it, or only from some token onward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstLine {
    /// The duplicate begins with the line's first token.
    Whole,
    /// The duplicate begins partway into the line, after code that differs between the copies.
    Partial,
}

/// A single location where a duplicated token sequence occurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateOccurrence {
    file: Arc<Utf8Path>,
    start_line: usize,
    end_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    function: Option<String>,
    #[serde(skip)]
    first_line: FirstLine,
}

impl DuplicateOccurrence {
    #[must_use]
    pub fn file(&self) -> &Utf8Path {
        &self.file
    }

    #[must_use]
    pub const fn start_line(&self) -> usize {
        self.start_line
    }

    #[must_use]
    pub const fn end_line(&self) -> usize {
        self.end_line
    }

    #[must_use]
    pub const fn lines(&self) -> usize {
        self.end_line.saturating_sub(self.start_line) + 1
    }

    #[must_use]
    pub fn function(&self) -> Option<&str> {
        self.function.as_deref()
    }

    #[must_use]
    pub const fn first_line(&self) -> FirstLine {
        self.first_line
    }

    pub(crate) fn set_function(&mut self, function: Option<String>) {
        self.function = function;
    }
}

/// Group of two or more locations sharing an identical Tree-sitter token sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateCluster {
    language: Arc<str>,
    language_display: Arc<str>,
    tokens: usize,
    lines: usize,
    duplicated_tokens: usize,
    #[serde(skip)]
    fingerprint: u64,
    occurrences: Vec<DuplicateOccurrence>,
}

impl DuplicateCluster {
    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    #[must_use]
    pub fn language_display(&self) -> &str {
        &self.language_display
    }

    #[must_use]
    pub const fn tokens(&self) -> usize {
        self.tokens
    }

    #[must_use]
    pub const fn lines(&self) -> usize {
        self.lines
    }

    /// Extra tokens beyond the first occurrence: `(occurrences - 1) * tokens`.
    #[must_use]
    pub const fn duplicated_tokens(&self) -> usize {
        self.duplicated_tokens
    }

    #[must_use]
    pub const fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    #[must_use]
    pub fn occurrences(&self) -> &[DuplicateOccurrence] {
        &self.occurrences
    }

    /// Compare two clusters descending by impact (`duplicated_tokens`), breaking ties deterministically.
    #[must_use]
    pub fn cmp_by_impact_desc(&self, other: &Self) -> Ordering {
        self.cmp_by_desc(other, DuplicateSort::Impact)
    }

    /// Compare two clusters descending by `sort`, breaking ties deterministically.
    #[must_use]
    pub fn cmp_by_desc(&self, other: &Self, sort: DuplicateSort) -> Ordering {
        let primary = match sort {
            DuplicateSort::Impact => other.duplicated_tokens.cmp(&self.duplicated_tokens),
            DuplicateSort::Tokens => other.tokens.cmp(&self.tokens),
            DuplicateSort::Lines => other.lines.cmp(&self.lines),
            DuplicateSort::Count => other.occurrences.len().cmp(&self.occurrences.len()),
        };
        primary
            .then_with(|| other.duplicated_tokens.cmp(&self.duplicated_tokens))
            .then_with(|| other.tokens.cmp(&self.tokens))
            .then_with(|| other.occurrences.len().cmp(&self.occurrences.len()))
            .then_with(|| other.lines.cmp(&self.lines))
            .then_with(|| first_site_key(self).cmp(&first_site_key(other)))
    }

    pub(crate) fn attach_functions(
        &mut self,
        resolve: &mut impl FnMut(&Utf8Path, usize) -> Option<String>,
    ) {
        for occ in &mut self.occurrences {
            let func = resolve(occ.file(), occ.start_line());
            occ.set_function(func);
        }
    }
}

fn first_site_key(cluster: &DuplicateCluster) -> (&str, usize, usize) {
    cluster.occurrences.first().map_or(("", 0, 0), |occ| {
        (occ.file.as_str(), occ.start_line, occ.end_line)
    })
}

/// Summary and cluster list for duplication across a set of analyzed files.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DuplicationReport {
    clusters_count: usize,
    duplicated_lines: usize,
    duplication_pct: f64,
    clusters: Vec<DuplicateCluster>,
}

impl DuplicationReport {
    #[must_use]
    pub const fn clusters_count(&self) -> usize {
        self.clusters_count
    }

    #[must_use]
    pub const fn duplicated_lines(&self) -> usize {
        self.duplicated_lines
    }

    #[must_use]
    pub const fn duplication_pct(&self) -> f64 {
        self.duplication_pct
    }

    #[must_use]
    pub fn clusters(&self) -> &[DuplicateCluster] {
        &self.clusters
    }

    /// Count of unique duplicated lines per file path across all duplicate clusters.
    #[must_use]
    pub fn duplicated_lines_by_file(&self) -> FxHashMap<&Utf8Path, usize> {
        unique_duplicated_lines_by_file(&self.clusters)
    }

    /// Return clusters sorted descending by `sort`.
    #[must_use]
    pub fn sorted_clusters(&self, sort: DuplicateSort) -> Vec<&DuplicateCluster> {
        let mut list: Vec<&DuplicateCluster> = self.clusters.iter().collect();
        list.sort_by(|a, b| a.cmp_by_desc(b, sort));
        list
    }

    pub(crate) fn attach_functions(
        &mut self,
        mut resolve: impl FnMut(&Utf8Path, usize) -> Option<String>,
    ) {
        for cluster in &mut self.clusters {
            cluster.attach_functions(&mut resolve);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BranchBound {
    Inclusive,
    Exclusive,
}

struct NormalizedCollector<'a> {
    branch_offsets: &'a [usize],
    next_branch: usize,
    tokens: Vec<SourceToken>,
    verbatim_hashes: Vec<u64>,
    branch_starts: Vec<u32>,
}

impl<'a> NormalizedCollector<'a> {
    fn new(source_len: usize, branch_offsets: &'a [usize]) -> Self {
        Self {
            branch_offsets,
            next_branch: 0,
            tokens: Vec::with_capacity(source_len / 4),
            verbatim_hashes: Vec::with_capacity(source_len / 4),
            branch_starts: Vec::new(),
        }
    }

    fn push_leaf(&mut self, node: tree_sitter::Node<'_>, source: &[u8]) {
        let Some(verbatim) = push_leaf_token_normalized(&mut self.tokens, node, source) else {
            return;
        };
        self.verbatim_hashes.push(verbatim);
        // A construct starts at its first leaf; one opening on a skipped comment or blank maps
        // to the next real token.
        let token_idx = u32::try_from(self.tokens.len() - 1).unwrap_or(u32::MAX);
        if self.advance_branches_to(node.start_byte(), BranchBound::Inclusive) {
            self.branch_starts.push(token_idx);
        }
    }

    fn splice(&mut self, sub: TokenStream, node_end_byte: usize) {
        let base = u32::try_from(self.tokens.len()).unwrap_or(u32::MAX);
        self.tokens.extend(sub.tokens);
        self.verbatim_hashes.extend(sub.verbatim_hashes);
        self.branch_starts.extend(
            sub.branch_starts
                .into_iter()
                .map(|idx| base.saturating_add(idx)),
        );
        self.advance_branches_to(node_end_byte, BranchBound::Exclusive);
    }

    fn advance_branches_to(&mut self, limit: usize, bound: BranchBound) -> bool {
        let mut crossed = false;
        while self
            .branch_offsets
            .get(self.next_branch)
            .is_some_and(|&offset| match bound {
                BranchBound::Inclusive => offset <= limit,
                BranchBound::Exclusive => offset < limit,
            })
        {
            crossed = true;
            self.next_branch += 1;
        }
        crossed
    }

    fn finish(mut self) -> TokenStream {
        self.tokens.shrink_to_fit();
        self.verbatim_hashes.shrink_to_fit();
        TokenStream {
            tokens: self.tokens,
            verbatim_hashes: self.verbatim_hashes,
            branch_starts: self.branch_starts,
        }
    }
}

enum LeafVisit<'a> {
    Injected(TokenStream, usize),
    Leaf(tree_sitter::Node<'a>),
}

/// Extract non-whitespace, non-comment leaf tokens from `tree`, replacing any host nodes present
/// in `injected` with their parsed embedded-language [`TokenStream`].
#[must_use]
pub(crate) fn extract_tokens_with_injections(
    tree: &Tree,
    source: &[u8],
    index: &QueryIndex,
    normalization: TokenNormalization,
    injected: &mut FxHashMap<usize, TokenStream>,
) -> TokenStream {
    if injected.is_empty() {
        return extract_tokens(tree, source, index, normalization);
    }

    match normalization {
        TokenNormalization::Exact => {
            let mut tokens = Vec::with_capacity(source.len() / 4);
            walk_non_comment_leaves(tree, index, injected, |visit| match visit {
                LeafVisit::Injected(sub, _) => tokens.extend(sub.tokens),
                LeafVisit::Leaf(node) => push_leaf_token(&mut tokens, node, source),
            });
            tokens.shrink_to_fit();
            TokenStream {
                tokens,
                ..TokenStream::default()
            }
        }
        TokenNormalization::Normalized => {
            let mut collector = NormalizedCollector::new(source.len(), index.branch_offsets());
            walk_non_comment_leaves(tree, index, injected, |visit| match visit {
                LeafVisit::Injected(sub, end_byte) => collector.splice(sub, end_byte),
                LeafVisit::Leaf(node) => collector.push_leaf(node, source),
            });
            collector.finish()
        }
    }
}

fn walk_non_comment_leaves<'tree, F>(
    tree: &'tree Tree,
    index: &QueryIndex,
    injected: &mut FxHashMap<usize, TokenStream>,
    mut on_visit: F,
) where
    F: FnMut(LeafVisit<'tree>),
{
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if let Some(sub) = injected.remove(&node.id()) {
            on_visit(LeafVisit::Injected(sub, node.end_byte()));
        } else {
            let skip = node.is_extra() || node.is_missing() || index.is_comment(node);
            if !skip && cursor.goto_first_child() {
                continue;
            }
            if !skip {
                on_visit(LeafVisit::Leaf(node));
            }
        }

        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// Extract non-whitespace, non-comment leaf tokens from `tree` in source order.
///
/// Uses an iterative `TreeCursor` walk so deeply nested or adversarial inputs never overflow
/// the call stack.
#[must_use]
pub fn extract_tokens(
    tree: &Tree,
    source: &[u8],
    index: &QueryIndex,
    normalization: TokenNormalization,
) -> TokenStream {
    match normalization {
        TokenNormalization::Exact => TokenStream {
            tokens: extract_tokens_with(tree, source, index, |tokens, node, source| {
                push_leaf_token(tokens, node, source);
            }),
            ..TokenStream::default()
        },
        TokenNormalization::Normalized => extract_normalized_stream(tree, source, index),
    }
}

/// Extract normalized tokens along with their verbatim hashes and the tokens that start each
/// branching construct.
fn extract_normalized_stream(tree: &Tree, source: &[u8], index: &QueryIndex) -> TokenStream {
    let mut collector = NormalizedCollector::new(source.len(), index.branch_offsets());
    let mut empty = FxHashMap::default();
    walk_non_comment_leaves(tree, index, &mut empty, |visit| {
        if let LeafVisit::Leaf(node) = visit {
            collector.push_leaf(node, source);
        }
    });
    collector.finish()
}

fn extract_tokens_with<F>(
    tree: &Tree,
    source: &[u8],
    index: &QueryIndex,
    mut push_leaf: F,
) -> Vec<SourceToken>
where
    F: FnMut(&mut Vec<SourceToken>, tree_sitter::Node<'_>, &[u8]),
{
    let mut tokens = Vec::with_capacity(source.len() / 4);
    let mut cursor = tree.walk();

    loop {
        let node = cursor.node();
        let skip = node.is_extra() || node.is_missing() || index.is_comment(node);

        if !skip && cursor.goto_first_child() {
            continue;
        }

        if !skip {
            push_leaf(&mut tokens, node, source);
        }

        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                // Capacity is reserved for one token per 4 source bytes, but real code averages
                // about one per 7: shrink so every analyzed file does not hold the slack until
                // duplicate detection runs.
                tokens.shrink_to_fit();
                return tokens;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NormalizedTokenKind {
    Verbatim,
    Identifier,
    StringLiteral,
    NumberLiteral,
    CharLiteral,
}

const NORMALIZED_IDENT_HASH: u64 = hash_canonical_tag(b"\0$IDENT");
const NORMALIZED_STR_HASH: u64 = hash_canonical_tag(b"\0$STR");
const NORMALIZED_NUM_HASH: u64 = hash_canonical_tag(b"\0$NUM");
const NORMALIZED_CHAR_HASH: u64 = hash_canonical_tag(b"\0$CHAR");

const fn hash_canonical_tag(tag: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < tag.len() {
        h ^= tag[i] as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    fmix64(h)
}

fn classify_normalized_kind(kind: &str) -> NormalizedTokenKind {
    if kind == "identifier"
        || kind.ends_with("_identifier")
        || matches!(kind, "variable_name" | "label" | "constant")
    {
        return NormalizedTokenKind::Identifier;
    }
    if kind.starts_with("string")
        || kind.starts_with("raw_string")
        || kind.starts_with("template_string")
        || kind.starts_with("interpreted_string")
        || matches!(
            kind,
            "byte_string_literal" | "c_string_literal" | "verbatim_string_literal"
        )
    {
        return NormalizedTokenKind::StringLiteral;
    }
    if kind == "number"
        || kind.starts_with("integer")
        || kind.starts_with("float")
        || kind.ends_with("_integer_literal")
        || kind.ends_with("_floating_point_literal")
        || matches!(
            kind,
            "number_literal"
                | "int_literal"
                | "numeric_literal"
                | "real_literal"
                | "imaginary_literal"
        )
    {
        return NormalizedTokenKind::NumberLiteral;
    }
    if kind.starts_with("char") || kind.starts_with("rune") {
        return NormalizedTokenKind::CharLiteral;
    }
    NormalizedTokenKind::Verbatim
}

#[inline]
fn leaf_bytes<'a>(node: tree_sitter::Node<'_>, source: &'a [u8]) -> Option<&'a [u8]> {
    let bytes = source.get(node.start_byte()..node.end_byte())?;
    let &first = bytes.first()?;
    if first.is_ascii_whitespace() && bytes.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    Some(bytes)
}

#[inline]
fn hash_verbatim_bytes(kind_id: u16, bytes: &[u8]) -> (u64, u32) {
    let mut newlines = 0u32;
    let mut h: u64 = (0xcbf2_9ce4_8422_2325 ^ u64::from(kind_id)).wrapping_mul(0x0100_0000_01b3);
    for &byte in bytes {
        newlines += u32::from(byte == b'\n');
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (fmix64(h), newlines)
}

/// Push the normalized token for `node`, returning its verbatim hash when a token was pushed.
fn push_leaf_token_normalized(
    tokens: &mut Vec<SourceToken>,
    node: tree_sitter::Node<'_>,
    source: &[u8],
) -> Option<u64> {
    let bytes = leaf_bytes(node, source)?;

    let kind = if node.is_named() {
        classify_normalized_kind(node.kind())
    } else {
        NormalizedTokenKind::Verbatim
    };

    let (verbatim, newlines) = hash_verbatim_bytes(node.kind_id(), bytes);
    let hash = match kind {
        NormalizedTokenKind::Identifier => NORMALIZED_IDENT_HASH,
        NormalizedTokenKind::StringLiteral => NORMALIZED_STR_HASH,
        NormalizedTokenKind::NumberLiteral => NORMALIZED_NUM_HASH,
        NormalizedTokenKind::CharLiteral => NORMALIZED_CHAR_HASH,
        NormalizedTokenKind::Verbatim => verbatim,
    };

    let start_line = clamp_line(node.start_position().row.saturating_add(1));
    tokens.push(SourceToken {
        hash,
        start_line,
        end_line: start_line.saturating_add(newlines),
    });
    Some(verbatim)
}

fn push_leaf_token(tokens: &mut Vec<SourceToken>, node: tree_sitter::Node<'_>, source: &[u8]) {
    let Some(bytes) = leaf_bytes(node, source) else {
        return;
    };
    let (hash, newlines) = hash_verbatim_bytes(node.kind_id(), bytes);
    let start_line = clamp_line(node.start_position().row.saturating_add(1));
    tokens.push(SourceToken {
        hash,
        start_line,
        end_line: start_line.saturating_add(newlines),
    });
}

fn clamp_line(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}

const fn fmix64(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^ (h >> 33)
}

fn fingerprint_tokens(hashes: &[u64]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &tok in hashes {
        h ^= tok;
        h = h.wrapping_mul(0x0100_0000_01b3);
        h = h.rotate_left(13);
    }
    fmix64(h)
}

/// Detect maximal duplicated token blocks across `files` grouped by language.
#[must_use]
pub fn detect_duplicates(
    files: &[FileTokenInput<'_>],
    total_lines: usize,
    config: DuplicationConfig,
) -> DuplicationReport {
    let effective = DuplicationConfig {
        tokens: config.tokens.max(1),
        lines: config.lines.max(1),
        occurrences: config.occurrences.max(2),
        normalization: config.normalization,
        threads: config.threads,
    };

    let mut by_language: BTreeMap<&str, Vec<FileTokenInput<'_>>> = BTreeMap::new();
    for &file in files {
        if file.tokens.is_empty() {
            continue;
        }
        by_language
            .entry(file.language.as_ref())
            .or_default()
            .push(file);
    }

    let groups: Vec<Vec<FileTokenInput<'_>>> = by_language
        .into_values()
        .map(|mut group| {
            group.sort_by(|a, b| a.path.cmp(b.path));
            group
        })
        .collect();
    let mut clusters: Vec<DuplicateCluster> = detect_groups(&groups, effective)
        .into_iter()
        .flatten()
        .collect();

    clusters.sort_by(DuplicateCluster::cmp_by_impact_desc);

    let duplicated_lines = count_unique_duplicated_lines(&clusters).min(total_lines);
    let duplication_pct = if total_lines == 0 {
        0.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "Duplication percentage only needs approximate floating-point precision."
        )]
        {
            (duplicated_lines as f64) * 100.0 / (total_lines as f64)
        }
    };

    DuplicationReport {
        clusters_count: clusters.len(),
        duplicated_lines,
        duplication_pct,
        clusters,
    }
}

fn unique_duplicated_lines_by_file(clusters: &[DuplicateCluster]) -> FxHashMap<&Utf8Path, usize> {
    let mut by_file: FxHashMap<&Utf8Path, Vec<(usize, usize)>> = FxHashMap::default();
    for cluster in clusters {
        for occ in &cluster.occurrences {
            by_file
                .entry(occ.file.as_ref())
                .or_default()
                .push((occ.start_line, occ.end_line));
        }
    }

    by_file
        .into_iter()
        .map(|(file, mut spans)| (file, count_merged_rows(&mut spans)))
        .collect()
}

fn count_unique_duplicated_lines(clusters: &[DuplicateCluster]) -> usize {
    unique_duplicated_lines_by_file(clusters).values().sum()
}

#[derive(Debug, Clone, Copy)]
struct CandidateInterval {
    lo: u32,
    hi: u32,
    len: u32,
    /// Earliest stream position among the interval's suffixes. Segments enter the stream in file
    /// and token order, so this orders candidates by where their first copy sits in the code,
    /// whichever tokens the pre-filter let through.
    first: u32,
}

impl CandidateInterval {
    const fn upper_bound_impact(self) -> usize {
        (self.hi.saturating_sub(self.lo) as usize).saturating_mul(self.len as usize)
    }
}

/// A contiguous token slice from one file that survived the rolling-hash repeat pre-filter.
#[derive(Debug, Clone, Copy)]
struct ActiveSegment {
    stream_start: usize,
    file_idx: u32,
    token_offset: u32,
    len: u32,
}

struct FileLayout<'a> {
    files: &'a [FileTokenInput<'a>],
    segments: Vec<ActiveSegment>,
    file_uncovered: Vec<usize>,
    /// For each stream position, the stream position of the first branching-construct token at
    /// or after it within its segment (`u32::MAX` when none). Empty unless the pass keeps only
    /// matches that contain a branch.
    next_branch: Vec<u32>,
}

impl FileLayout<'_> {
    /// Mark the active stream positions of `range` as covered, so candidates that mostly repeat
    /// it are not reported again.
    fn mark_reported(&mut self, range: ReportedRange, state: &mut AcceptanceState) {
        let end = range.offset + range.len;
        // Segments are ordered by file, then by token offset.
        let first = self.segments.partition_point(|seg| {
            let seg_end = seg.token_offset as usize + seg.len as usize;
            (seg.file_idx as usize, seg_end) <= (range.file_idx, range.offset)
        });
        for seg in &self.segments[first..] {
            let seg_start = seg.token_offset as usize;
            if seg.file_idx as usize != range.file_idx || seg_start >= end {
                break;
            }
            let from = range.offset.max(seg_start);
            let to = end.min(seg_start + seg.len as usize);
            if from < to {
                let pos = seg.stream_start + (from - seg_start);
                state.mark_range(pos, to - from, range.file_idx, &mut self.file_uncovered);
            }
        }
    }

    /// Fill `next_branch` from each segment's file-level branch starts in one backward sweep, so
    /// checking a candidate's occurrences for a branch needs neither `locate` nor a search.
    fn index_branches(&mut self, stream_len: usize) {
        let mut next_branch = vec![u32::MAX; stream_len];
        for seg in &self.segments {
            let starts = self.files[seg.file_idx as usize].branch_starts;
            let seg_start = seg.token_offset as usize;
            let seg_end = seg_start + seg.len as usize;
            let lo = starts.partition_point(|&tok| (tok as usize) < seg_start);
            let hi = starts.partition_point(|&tok| (tok as usize) < seg_end);
            let mut branches = starts[lo..hi].iter().rev().peekable();
            let mut next = u32::MAX;
            for local in (seg_start..seg_end).rev() {
                let pos = seg.stream_start + (local - seg_start);
                if branches.next_if(|&&tok| tok as usize == local).is_some() {
                    next = u32::try_from(pos).unwrap_or(u32::MAX);
                }
                next_branch[pos] = next;
            }
        }
        self.next_branch = next_branch;
    }

    /// Whether the `len` tokens starting at stream position `pos` contain a branch start. An
    /// occurrence never crosses its segment's unique sentinel, so this matches
    /// [`FileTokenInput::has_branch_in`] on the located file offset.
    fn has_branch_at(&self, pos: usize, len: usize) -> bool {
        self.next_branch
            .get(pos)
            .is_some_and(|&next| (next as usize) < pos + len)
    }

    /// Resolve a global stream position to `(file_idx, local_token_offset)` if it points at a
    /// real token (returns `None` for segment-boundary sentinels).
    fn locate(&self, pos: usize) -> Option<(usize, usize)> {
        let next_idx = self.segments.partition_point(|seg| seg.stream_start <= pos);
        let seg = self.segments.get(next_idx.checked_sub(1)?)?;
        let offset = pos - seg.stream_start;
        (offset < seg.len as usize)
            .then_some((seg.file_idx as usize, seg.token_offset as usize + offset))
    }
}

/// Odd 64-bit polynomial base (golden ratio) for wrapping `min_tokens`-window rolling hashes.
const ROLLING_BASE: u64 = 0x9e37_79b9_7f4a_7c15;

const fn wrapping_pow(mut base: u64, mut exp: usize) -> u64 {
    let mut acc = 1u64;
    while exp > 0 {
        if exp & 1 == 1 {
            acc = acc.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exp >>= 1;
    }
    acc
}

/// Compact 3-probe Bloom bitset backed by `u64` words, with all three probes in one word.
///
/// The filters span tens of megabytes on large repositories, so every probe in a separate word
/// costs a cache miss. Keeping a hash's three bits in one word costs a single miss, for a slightly
/// higher false-positive rate; false positives only let extra tokens through to the suffix array,
/// and there are still no false negatives.
struct BloomBits {
    words: Vec<u64>,
    word_mask: usize,
}

impl BloomBits {
    fn with_bits(min_bits: usize) -> Self {
        let words = min_bits.max(64).next_power_of_two() / 64;
        Self {
            words: vec![0u64; words],
            word_mask: words - 1,
        }
    }

    /// The word holding `hash`'s bits, chosen from the low bits of the mixed hash, and the three
    /// bits within it, chosen from the high bits.
    fn probe(&self, hash: u64) -> (usize, u64) {
        let mixed = fmix64(hash);
        let word = usize::try_from(mixed & 0xffff_ffff).unwrap_or(0) & self.word_mask;
        let bits = (1u64 << ((mixed >> 40) & 63))
            | (1u64 << ((mixed >> 46) & 63))
            | (1u64 << ((mixed >> 52) & 63));
        (word, bits)
    }

    fn contains(&self, hash: u64) -> bool {
        let (word, bits) = self.probe(hash);
        self.words[word] & bits == bits
    }

    fn insert(&mut self, hash: u64) {
        let (word, bits) = self.probe(hash);
        self.words[word] |= bits;
    }

    /// Insert `hash`, returning `true` if all three of its bits were already set.
    fn insert_and_was_present(&mut self, hash: u64) -> bool {
        let (word, bits) = self.probe(hash);
        let previous = self.words[word];
        self.words[word] = previous | bits;
        previous & bits == bits
    }
}

fn for_each_window_hash(
    len: usize,
    hash_at: impl Fn(usize) -> u64,
    window: usize,
    pow_base: u64,
    mut visit: impl FnMut(usize, u64),
) {
    if len < window {
        return;
    }
    let mut hash = 0u64;
    for idx in 0..window {
        hash = hash.wrapping_mul(ROLLING_BASE).wrapping_add(hash_at(idx));
    }
    visit(0, hash);

    for i in 0..(len - window) {
        hash = hash
            .wrapping_sub(hash_at(i).wrapping_mul(pow_base))
            .wrapping_mul(ROLLING_BASE)
            .wrapping_add(hash_at(i + window));
        visit(i + 1, hash);
    }
}

/// Where detection work runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Threading {
    /// Everything on the calling thread, for `-j 1`.
    CallingThread,
    /// Rayon's current pool: the global one, or the `-j` pool installed around detection.
    Pool,
}

/// Candidate scans over fewer windows than this stay on one thread: splitting them costs more
/// than it saves, and a small run should not start a thread pool.
const PARALLEL_SCAN_MIN_WINDOWS: usize = 1 << 20;

/// Detect each language group's duplicates, on up to `config.threads` threads: groups run in
/// parallel, and so does each large group's candidate scan. Results stay in group order, so the
/// output does not depend on scheduling.
fn detect_groups(
    groups: &[Vec<FileTokenInput<'_>>],
    config: DuplicationConfig,
) -> Vec<Vec<DuplicateCluster>> {
    let detect_all = |threading: Threading| -> Vec<Vec<DuplicateCluster>> {
        match threading {
            Threading::Pool if groups.len() > 1 => groups
                .par_iter()
                .map(|group| detect_group(group, config, threading))
                .collect(),
            Threading::Pool | Threading::CallingThread => groups
                .iter()
                .map(|group| detect_group(group, config, threading))
                .collect(),
        }
    };
    match config.threads {
        None => detect_all(Threading::Pool),
        Some(threads) if threads.get() > 1 => rayon::ThreadPoolBuilder::new()
            .num_threads(threads.get())
            .build()
            .map_or_else(
                |_| detect_all(Threading::CallingThread),
                |pool| pool.install(|| detect_all(Threading::Pool)),
            ),
        Some(_) => detect_all(Threading::CallingThread),
    }
}

/// Detect duplicates among one language's files, sorted by path.
fn detect_group(
    files: &[FileTokenInput<'_>],
    config: DuplicationConfig,
    threading: Threading,
) -> Vec<DuplicateCluster> {
    let mut clusters = Vec::new();
    let total_tokens: usize = files.iter().map(|f| f.tokens.len()).sum();
    if total_tokens < config.tokens.saturating_mul(config.occurrences) {
        return clusters;
    }
    match config.normalization {
        TokenNormalization::Exact => {
            let segments =
                collect_candidate_segments(files, &whole_files(files), config.tokens, threading);
            let mut pass = DetectionPass::new(MatchFilter::AnyMatch, &[], &mut clusters);
            detect_language_duplicates(files, &segments, config, &mut pass);
        }
        TokenNormalization::Normalized => {
            detect_normalized_duplicates(files, config, threading, &mut clusters);
        }
    }
    clusters
}

/// A file index and a half-open token range within that file.
type Segment = (u32, usize, usize);

/// Every file's full token range, for a scan that nothing narrows.
fn whole_files(files: &[FileTokenInput<'_>]) -> Vec<Segment> {
    files
        .iter()
        .enumerate()
        .map(|(idx, file)| (u32::try_from(idx).unwrap_or(u32::MAX), 0, file.tokens.len()))
        .collect()
}

/// Filter `regions` of `files` down to contiguous segments covered by at least one repeating
/// `window`-token rolling hash. Guarantees zero false negatives while discarding unique code
/// before suffix-array construction. `regions` must not overlap or touch within a file.
fn collect_candidate_segments(
    files: &[FileTokenInput<'_>],
    regions: &[Segment],
    window: usize,
    threading: Threading,
) -> Vec<Segment> {
    let total_windows: usize = regions
        .iter()
        .map(|&(_, start, end)| (end - start).saturating_add(1).saturating_sub(window))
        .sum();
    if total_windows < 2 {
        return Vec::new();
    }

    let pow_base = wrapping_pow(ROLLING_BASE, window - 1);
    let bit_count = total_windows.saturating_mul(8);
    let mut seen = BloomBits::with_bits(bit_count);
    let mut dup = BloomBits::with_bits(bit_count);
    let mut any_dup = false;

    for &(file_idx, start, end) in regions {
        let file = &files[file_idx as usize];
        for_each_window_hash(
            end - start,
            |i| file.hash(start + i),
            window,
            pow_base,
            |_, hash| {
                if seen.insert_and_was_present(hash) {
                    dup.insert(hash);
                    any_dup = true;
                }
            },
        );
    }
    drop(seen);

    if !any_dup {
        return Vec::new();
    }

    // The second pass only reads `dup`, so large scans split it across regions; collecting keeps
    // region order either way.
    let segments_in = |region: &Segment| {
        let mut segments = Vec::new();
        push_window_runs(
            files,
            *region,
            window,
            pow_base,
            |hash| dup.contains(hash),
            &mut segments,
        );
        segments
    };
    match threading {
        Threading::Pool if total_windows >= PARALLEL_SCAN_MIN_WINDOWS => {
            regions.par_iter().flat_map_iter(segments_in).collect()
        }
        Threading::Pool | Threading::CallingThread => {
            regions.iter().flat_map(segments_in).collect()
        }
    }
}

/// Push the runs of `region` covered by `window`-token windows whose hash `keep` accepts, merging
/// windows that overlap or touch, in token order.
fn push_window_runs(
    files: &[FileTokenInput<'_>],
    (file_idx, region_start, region_end): Segment,
    window: usize,
    pow_base: u64,
    keep: impl Fn(u64) -> bool,
    out: &mut Vec<Segment>,
) {
    let file = &files[file_idx as usize];
    let mut active: Option<(usize, usize)> = None;
    for_each_window_hash(
        region_end - region_start,
        |i| file.hash(region_start + i),
        window,
        pow_base,
        |offset, hash| {
            if !keep(hash) {
                return;
            }
            let pos = region_start + offset;
            let end = pos + window;
            match active {
                Some((start, cur_end)) if pos <= cur_end => active = Some((start, end)),
                Some((start, cur_end)) => {
                    out.push((file_idx, start, cur_end));
                    active = Some((pos, end));
                }
                None => active = Some((pos, end)),
            }
        },
    );
    if let Some((start, end)) = active {
        out.push((file_idx, start, end));
    }
}

fn build_segmented_stream<'a>(
    files: &'a [FileTokenInput<'a>],
    raw_segments: &[Segment],
) -> (Vec<u32>, FileLayout<'a>, usize, usize) {
    let active_tokens: usize = raw_segments.iter().map(|&(_, s, e)| e - s).sum();
    let total_len = active_tokens + raw_segments.len();

    let mut intern: FxHashMap<u64, u32> =
        FxHashMap::with_capacity_and_hasher((active_tokens / 4).min(65_536), FxBuildHasher);
    // Reserve +1 slot for SA-IS's temporary trailing `0` sentinel so `push(0)` never reallocates.
    let mut stream = Vec::with_capacity(total_len + 1);
    let mut segments = Vec::with_capacity(raw_segments.len());
    let mut file_uncovered = vec![0usize; files.len()];
    let mut next_id: u32 = 1;

    for &(file_idx, start, end) in raw_segments {
        let stream_start = stream.len();
        let file = &files[file_idx as usize];
        file_uncovered[file_idx as usize] += end - start;
        for idx in start..end {
            let id = *intern.entry(file.hash(idx)).or_insert_with(|| {
                let assigned = next_id;
                next_id = next_id.saturating_add(1);
                assigned
            });
            stream.push(id);
        }
        // Placeholder patched below once `vocab_size` (`next_id - 1`) is known, keeping the
        // initial alphabet compact (`vocab_size + segments.len()`).
        stream.push(0);
        segments.push(ActiveSegment {
            stream_start,
            file_idx,
            token_offset: u32::try_from(start).unwrap_or(u32::MAX),
            len: u32::try_from(end - start).unwrap_or(u32::MAX),
        });
    }

    let mut max_val = next_id.saturating_sub(1);
    for (idx, seg) in segments.iter().enumerate() {
        let sentinel = next_id.saturating_add(u32::try_from(idx).unwrap_or(0));
        stream[seg.stream_start + seg.len as usize] = sentinel;
        max_val = max_val.max(sentinel);
    }

    let layout = FileLayout {
        files,
        segments,
        file_uncovered,
        next_branch: Vec::new(),
    };
    (stream, layout, max_val as usize, active_tokens)
}

/// Normalized detection in two passes over one language's files.
///
/// Pass 1 matches verbatim hashes, so every identical copy is reported exactly as without
/// `--normalized`. Pass 2 matches normalized hashes and adds what pass 1 missed, starting with
/// pass 1's ranges already covered. It keeps only matches containing a branching construct (a
/// branch, loop, handler, boolean operator, or jump): with names and values abstracted away,
/// import blocks, `__all__` lists, column and route tables, and enum members all look alike, and
/// they would swamp the logic worth extracting.
fn detect_normalized_duplicates(
    files: &[FileTokenInput<'_>],
    config: DuplicationConfig,
    threading: Threading,
    out: &mut Vec<DuplicateCluster>,
) {
    // A token's normalized hash depends only on what its verbatim hash covers, so identical code
    // is identical once normalized: every verbatim repeat lies inside a normalized candidate
    // segment, and the verbatim scan only needs to look there.
    let normalized_segments =
        collect_candidate_segments(files, &whole_files(files), config.tokens, threading);
    let verbatim: Vec<FileTokenInput<'_>> = files.iter().map(|file| file.verbatim()).collect();
    let verbatim_segments =
        collect_candidate_segments(&verbatim, &normalized_segments, config.tokens, threading);
    let mut exact = DetectionPass::new(MatchFilter::AnyMatch, &[], out);
    detect_language_duplicates(&verbatim, &verbatim_segments, config, &mut exact);
    let reported = exact.reported;

    let branching_segments = segments_reaching_branches(files, normalized_segments, config.tokens);
    let mut normalized = DetectionPass::new(MatchFilter::BranchingOnly, &reported, out);
    detect_language_duplicates(files, &branching_segments, config, &mut normalized);
}

/// Narrow the normalized segments to the parts that can hold a copy of a match containing a
/// branch.
///
/// A segment with a branch stays whole. A branch-free segment keeps only its runs of windows that
/// also occur in a segment with a branch: the same tokens parse without branch nodes inside a
/// macro, so a copy of branching logic can sit in a segment with no branch of its own, but every
/// window of that copy also occurs in a copy that has one. The rest, mostly imports and data
/// tables, never reach the suffix array. False positives in the window filter only keep extra
/// tokens, which cannot yield a match.
fn segments_reaching_branches(
    files: &[FileTokenInput<'_>],
    segments: Vec<Segment>,
    window: usize,
) -> Vec<Segment> {
    let has_branch = |&(file_idx, start, end): &Segment| {
        files[file_idx as usize].has_branch_in(start, end - start)
    };
    let branching_windows: usize = segments
        .iter()
        .filter(|segment| has_branch(segment))
        .map(|&(_, start, end)| (end - start).saturating_add(1).saturating_sub(window))
        .sum();
    if branching_windows == 0 {
        return Vec::new();
    }

    let pow_base = wrapping_pow(ROLLING_BASE, window - 1);
    let mut branching = BloomBits::with_bits(branching_windows.saturating_mul(8));
    for &(file_idx, start, end) in segments.iter().filter(|segment| has_branch(segment)) {
        let file = &files[file_idx as usize];
        for_each_window_hash(
            end - start,
            |i| file.hash(start + i),
            window,
            pow_base,
            |_, hash| {
                branching.insert(hash);
            },
        );
    }

    let mut kept = Vec::with_capacity(segments.len());
    for segment in segments {
        if has_branch(&segment) {
            kept.push(segment);
        } else {
            let reaches = |hash| branching.contains(hash);
            push_window_runs(files, segment, window, pow_base, reaches, &mut kept);
        }
    }
    kept
}

/// Which matches a detection pass reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchFilter {
    AnyMatch,
    /// Only matches containing the start of a branching construct.
    BranchingOnly,
}

/// One occurrence's token range, so a later pass can treat it as already reported.
#[derive(Debug, Clone, Copy)]
struct ReportedRange {
    file_idx: usize,
    offset: usize,
    len: usize,
}

/// What one detection pass accepts, what earlier passes reported, and where clusters go.
struct DetectionPass<'r> {
    filter: MatchFilter,
    already_reported: &'r [ReportedRange],
    reported: Vec<ReportedRange>,
    out: &'r mut Vec<DuplicateCluster>,
}

impl<'r> DetectionPass<'r> {
    const fn new(
        filter: MatchFilter,
        already_reported: &'r [ReportedRange],
        out: &'r mut Vec<DuplicateCluster>,
    ) -> Self {
        Self {
            filter,
            already_reported,
            reported: Vec::new(),
            out,
        }
    }
}

/// Find and accept the repeats within `raw_segments`, the candidate segments of `files`.
fn detect_language_duplicates(
    files: &[FileTokenInput<'_>],
    raw_segments: &[Segment],
    config: DuplicationConfig,
    pass: &mut DetectionPass<'_>,
) {
    if raw_segments.is_empty() {
        return;
    }

    let (mut stream, mut layout, max_val, active_tokens) =
        build_segmented_stream(files, raw_segments);
    let n = stream.len();
    if n < 2 {
        return;
    }
    if pass.filter == MatchFilter::BranchingOnly {
        layout.index_branches(n);
    }

    let sa = sais::build_suffix_array_sais(&mut stream, max_val);
    let lcp = build_lcp(&stream, &sa);
    let prev_diff = build_prev_diff_prefix(&stream, &sa);
    // Drop `stream` before candidate collection/acceptance so peak memory stays minimal.
    drop(stream);

    let mut candidates = collect_candidate_intervals(&sa, &lcp, &prev_diff, config.tokens);
    drop(lcp);
    drop(prev_diff);

    if candidates.is_empty() {
        return;
    }

    candidates.sort_by(|a, b| {
        b.upper_bound_impact()
            .cmp(&a.upper_bound_impact())
            .then_with(|| b.len.cmp(&a.len))
            .then_with(|| a.first.cmp(&b.first))
            .then_with(|| a.lo.cmp(&b.lo))
    });

    let mut state = AcceptanceState::new(n);
    for &range in pass.already_reported {
        layout.mark_reported(range, &mut state);
    }
    let mut scratch = AcceptanceScratch::default();

    for candidate in candidates {
        if state.total_covered >= active_tokens {
            break;
        }
        try_accept_candidate(
            candidate,
            &sa,
            &mut layout,
            &mut state,
            config,
            &mut scratch,
            pass,
        );
    }
}

#[derive(Default)]
struct AcceptanceScratch {
    positions: Vec<usize>,
    kept: Vec<KeptOccurrence>,
    covered: Vec<KeptOccurrence>,
    hashes: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenCoverage {
    Uncovered,
    Covered,
}

struct AcceptanceState {
    covered: Vec<TokenCoverage>,
    bit: FenwickTree,
    next_live_sa: Vec<u32>,
    total_covered: usize,
}

impl AcceptanceState {
    fn new(n: usize) -> Self {
        let next_live_sa = (0..=n)
            .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
            .collect();
        Self {
            covered: vec![TokenCoverage::Uncovered; n],
            bit: FenwickTree::new(n),
            next_live_sa,
            total_covered: 0,
        }
    }

    fn find_live(&mut self, mut idx: usize) -> usize {
        let mut root = idx;
        while root < self.next_live_sa.len() && self.next_live_sa[root] as usize != root {
            root = self.next_live_sa[root] as usize;
        }
        let root_u32 = u32::try_from(root).unwrap_or(u32::MAX);
        while idx != root {
            let next = self.next_live_sa[idx] as usize;
            self.next_live_sa[idx] = root_u32;
            idx = next;
        }
        root
    }

    fn retire_sa_index(&mut self, idx: usize) {
        let next = self.find_live(idx + 1);
        self.next_live_sa[idx] = u32::try_from(next).unwrap_or(u32::MAX);
    }

    fn mark_range(
        &mut self,
        pos: usize,
        len: usize,
        file_idx: usize,
        file_uncovered: &mut [usize],
    ) {
        let mut newly_covered = 0usize;
        let end = pos.saturating_add(len);
        for offset in pos..end {
            if self.covered[offset] == TokenCoverage::Uncovered {
                self.covered[offset] = TokenCoverage::Covered;
                self.bit.add(offset, 1);
                newly_covered += 1;
            }
        }
        self.total_covered += newly_covered;
        if let Some(remaining) = file_uncovered.get_mut(file_idx) {
            *remaining = remaining.saturating_sub(newly_covered);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct KeptOccurrence {
    pos: usize,
    file_idx: usize,
    local_offset: usize,
}

fn try_accept_candidate(
    candidate: CandidateInterval,
    sa: &[u32],
    layout: &mut FileLayout<'_>,
    state: &mut AcceptanceState,
    config: DuplicationConfig,
    scratch: &mut AcceptanceScratch,
    pass: &mut DetectionPass<'_>,
) {
    let lo = candidate.lo as usize;
    let hi = candidate.hi as usize;
    let len = candidate.len as usize;

    if !has_fresh_file_in_interval(lo, hi, sa, layout, state, config.tokens) {
        return;
    }

    scratch.positions.clear();
    scratch
        .positions
        .extend(sa[lo..=hi].iter().map(|&p| p as usize));
    if scratch.positions.len() < config.occurrences {
        return;
    }
    if pass.filter == MatchFilter::BranchingOnly
        && !scratch
            .positions
            .iter()
            .any(|&pos| layout.has_branch_at(pos, len))
    {
        // Cheap early exit: the full-length span is the widest any occurrence can be.
        return;
    }

    let mut effective_len = len;
    scratch.positions.sort_unstable();
    filter_non_overlapping(
        &scratch.positions,
        effective_len,
        layout,
        config.lines,
        &mut scratch.kept,
    );
    if scratch.kept.len() < config.occurrences
        && let (Some(&first), Some(&last)) = (scratch.positions.first(), scratch.positions.last())
    {
        let max_disjoint = (last - first) / config.occurrences.saturating_sub(1).max(1);
        if max_disjoint >= config.tokens && max_disjoint < effective_len {
            effective_len = max_disjoint;
            filter_non_overlapping(
                &scratch.positions,
                effective_len,
                layout,
                config.lines,
                &mut scratch.kept,
            );
        }
    }
    if scratch.kept.len() < config.occurrences {
        return;
    }

    if !select_cluster_occurrences(
        &mut scratch.kept,
        effective_len,
        &state.bit,
        config,
        &mut scratch.covered,
    ) {
        return;
    }

    if pass.filter == MatchFilter::BranchingOnly
        && !scratch
            .kept
            .iter()
            .any(|occ| layout.files[occ.file_idx].has_branch_in(occ.local_offset, effective_len))
    {
        return;
    }

    let cluster = accept_cluster(
        &scratch.kept,
        effective_len,
        layout,
        state,
        &mut scratch.hashes,
    );
    pass.reported
        .extend(scratch.kept.iter().map(|occ| ReportedRange {
            file_idx: occ.file_idx,
            offset: occ.local_offset,
            len: effective_len,
        }));
    pass.out.push(cluster);
}

/// Fast-path check: whether at least one suffix in `[lo..=hi]` lives in a file that still has
/// enough uncovered tokens to form a fresh occurrence. When present, we still scan all
/// `lo..=hi` so an already-covered file can partner with a brand-new duplicate elsewhere.
fn has_fresh_file_in_interval(
    lo: usize,
    hi: usize,
    sa: &[u32],
    layout: &FileLayout<'_>,
    state: &mut AcceptanceState,
    min_tokens: usize,
) -> bool {
    let mut probe = state.find_live(lo);
    while probe <= hi {
        let pos = sa[probe] as usize;
        let file_has_room = layout
            .locate(pos)
            .and_then(|(file_idx, _)| layout.file_uncovered.get(file_idx))
            .is_some_and(|&rem| rem >= min_tokens);
        if file_has_room {
            return true;
        }
        state.retire_sa_index(probe);
        probe = state.find_live(probe);
    }
    false
}

/// Partition `kept` into majority-uncovered ("fresh") sites and already-covered sites, retaining
/// all fresh sites plus at most `config.occurrences - 1` canonical covered partners.
///
/// Capping covered partners prevents shifted sub-slices of an already-reported block from echoing
/// dozens of covered sites back into the top results, while still letting a new copy pair with a
/// covered block and keeping cluster counts strictly monotonic as fresh copies are added.
fn select_cluster_occurrences(
    kept: &mut Vec<KeptOccurrence>,
    len: usize,
    bit: &FenwickTree,
    config: DuplicationConfig,
    covered_scratch: &mut Vec<KeptOccurrence>,
) -> bool {
    covered_scratch.clear();
    let mut fresh_len = 0usize;
    let mut total_fresh_tokens = 0usize;

    for i in 0..kept.len() {
        let occ = kept[i];
        let uncovered = len.saturating_sub(bit.range_sum(occ.pos, occ.pos + len));
        if uncovered.saturating_mul(2) >= len {
            total_fresh_tokens += uncovered;
            kept[fresh_len] = occ;
            fresh_len += 1;
        } else {
            covered_scratch.push(occ);
        }
    }
    kept.truncate(fresh_len);

    if fresh_len == 0 || total_fresh_tokens < config.tokens {
        return false;
    }

    let partner_cap = config.occurrences.saturating_sub(1);
    let partners_to_take = covered_scratch.len().min(partner_cap);
    if fresh_len + partners_to_take < config.occurrences {
        return false;
    }

    append_canonical_partners(kept, covered_scratch, partners_to_take);
    true
}

/// Append up to `count` deterministic covered partners, preferring files not already in `kept`.
fn append_canonical_partners(
    kept: &mut Vec<KeptOccurrence>,
    covered: &[KeptOccurrence],
    count: usize,
) {
    if count == 0 {
        return;
    }
    let fresh_count = kept.len();
    let mut added = 0usize;

    for &partner in covered {
        if added == count {
            return;
        }
        if !kept[..fresh_count]
            .iter()
            .any(|occ| occ.file_idx == partner.file_idx)
        {
            kept.push(partner);
            added += 1;
        }
    }

    for &partner in covered {
        if added == count {
            return;
        }
        if kept[..fresh_count]
            .iter()
            .any(|occ| occ.file_idx == partner.file_idx)
        {
            kept.push(partner);
            added += 1;
        }
    }
}

fn accept_cluster(
    kept: &[KeptOccurrence],
    len: usize,
    layout: &mut FileLayout<'_>,
    state: &mut AcceptanceState,
    hash_buf: &mut Vec<u64>,
) -> DuplicateCluster {
    let mut occurrences = Vec::with_capacity(kept.len());
    for occ in kept {
        state.mark_range(occ.pos, len, occ.file_idx, &mut layout.file_uncovered);
        let file = layout.files[occ.file_idx];
        let first_tok = file.tokens[occ.local_offset];
        let last_tok = file.tokens[occ.local_offset + len - 1];
        let first_line = match occ
            .local_offset
            .checked_sub(1)
            .map(|prev| file.tokens[prev])
        {
            Some(prev) if prev.end_line == first_tok.start_line => FirstLine::Partial,
            _ => FirstLine::Whole,
        };
        occurrences.push(DuplicateOccurrence {
            file: Arc::clone(file.path),
            start_line: first_tok.start_line as usize,
            end_line: last_tok.end_line as usize,
            function: None,
            first_line,
        });
    }

    let sample = kept[0];
    let sample_file = layout.files[sample.file_idx];
    hash_buf.clear();
    hash_buf.extend((sample.local_offset..sample.local_offset + len).map(|i| sample_file.hash(i)));
    let fingerprint = fingerprint_tokens(hash_buf);

    occurrences.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.start_line.cmp(&b.start_line))
            .then_with(|| a.end_line.cmp(&b.end_line))
    });

    let first_file = layout.files[0];
    let lines = occurrences.first().map_or(0, DuplicateOccurrence::lines);
    let duplicated_tokens = occurrences.len().saturating_sub(1).saturating_mul(len);

    DuplicateCluster {
        language: Arc::clone(first_file.language),
        language_display: Arc::clone(first_file.language_display),
        tokens: len,
        lines,
        duplicated_tokens,
        fingerprint,
        occurrences,
    }
}

fn filter_non_overlapping(
    sorted_positions: &[usize],
    len: usize,
    layout: &FileLayout<'_>,
    min_lines: usize,
    out: &mut Vec<KeptOccurrence>,
) {
    out.clear();
    let mut next_allowed = 0usize;
    for &pos in sorted_positions {
        if pos < next_allowed {
            continue;
        }
        let Some((file_idx, local_offset)) = layout.locate(pos) else {
            continue;
        };
        let tokens = layout.files[file_idx].tokens;
        let Some(last_tok) = tokens.get(local_offset + len - 1) else {
            continue;
        };
        let first_tok = tokens[local_offset];
        let line_span =
            (last_tok.end_line as usize).saturating_sub(first_tok.start_line as usize) + 1;
        if line_span < min_lines {
            continue;
        }
        out.push(KeptOccurrence {
            pos,
            file_idx,
            local_offset,
        });
        next_allowed = pos + len;
    }
}

fn build_prev_diff_prefix(stream: &[u32], sa: &[u32]) -> Vec<u32> {
    let n = sa.len();
    let mut prefix = vec![0u32; n];
    let prev_sym = |pos: u32| -> u32 {
        if pos == 0 {
            0
        } else {
            stream[(pos - 1) as usize]
        }
    };
    for i in 1..n {
        let diff = u32::from(prev_sym(sa[i]) != prev_sym(sa[i - 1]));
        prefix[i] = prefix[i - 1] + diff;
    }
    prefix
}

fn collect_candidate_intervals(
    sa: &[u32],
    lcp: &[u32],
    prev_diff: &[u32],
    min_tokens: usize,
) -> Vec<CandidateInterval> {
    let n = lcp.len();
    // Each entry is an open interval's start, its LCP, and the smallest suffix position in the
    // part of the interval not covered by the entry above it, so popping folds the minimum up.
    let mut stack: Vec<(usize, usize, u32)> = Vec::new();
    let mut candidates = Vec::new();

    for i in 1..=n {
        let cur_lcp = lcp.get(i).copied().unwrap_or(0) as usize;
        let mut start = i - 1;
        let mut first = sa[i - 1];
        while let Some(&(lo, len, part_first)) = stack.last() {
            if len <= cur_lcp {
                break;
            }
            stack.pop();
            first = first.min(part_first);
            let hi = i - 1;
            if len >= min_tokens && prev_diff[hi] > prev_diff[lo] {
                candidates.push(CandidateInterval {
                    lo: u32::try_from(lo).unwrap_or(u32::MAX),
                    hi: u32::try_from(hi).unwrap_or(u32::MAX),
                    len: u32::try_from(len).unwrap_or(u32::MAX),
                    first,
                });
            }
            start = lo;
        }
        if cur_lcp >= min_tokens
            && stack
                .last()
                .is_none_or(|&(_, top_len, _)| top_len < cur_lcp)
        {
            stack.push((start, cur_lcp, first));
        } else if let Some(top) = stack.last_mut() {
            top.2 = top.2.min(first);
        }
    }

    candidates
}

/// Build the Kasai LCP array in `O(n)`: `lcp[i] = LCP(sa[i - 1], sa[i])`, `lcp[0] = 0`.
fn build_lcp(stream: &[u32], sa: &[u32]) -> Vec<u32> {
    let n = stream.len();
    let mut inv = vec![0u32; n];
    for (rank, &pos) in sa.iter().enumerate() {
        inv[pos as usize] = u32::try_from(rank).unwrap_or(u32::MAX);
    }

    let mut lcp = vec![0u32; n];
    let mut matched = 0usize;
    for pos in 0..n {
        let rank = inv[pos] as usize;
        if rank == 0 {
            matched = 0;
            continue;
        }
        let prev = sa[rank - 1] as usize;
        while pos + matched < n
            && prev + matched < n
            && stream[pos + matched] == stream[prev + matched]
        {
            matched += 1;
        }
        lcp[rank] = u32::try_from(matched).unwrap_or(u32::MAX);
        matched = matched.saturating_sub(1);
    }
    lcp
}

struct FenwickTree(Vec<u32>);

impl FenwickTree {
    fn new(n: usize) -> Self {
        Self(vec![0; n + 1])
    }

    fn add(&mut self, index: usize, delta: u32) {
        let mut i = index + 1;
        while i < self.0.len() {
            self.0[i] += delta;
            i += i.isolate_lowest_one();
        }
    }

    fn prefix_sum(&self, count: usize) -> usize {
        let mut sum = 0u32;
        let mut i = count;
        while i > 0 {
            sum += self.0[i];
            i -= i.isolate_lowest_one();
        }
        sum as usize
    }

    fn range_sum(&self, start: usize, end: usize) -> usize {
        self.prefix_sum(end).saturating_sub(self.prefix_sum(start))
    }
}

/// 1-indexed inclusive line range modified or added in a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
    start: usize,
    end: usize,
}

impl LineRange {
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    #[must_use]
    pub const fn overlaps(self, start: usize, end: usize) -> bool {
        self.start <= end && start <= self.end
    }
}

/// Per-language Bloom filter seeded with every `min_tokens` window in changed files that
/// overlaps a modified or added line range.
///
/// Lets `bp diff` scan untouched repository files in parallel and immediately discard any file
/// that cannot possibly share a duplicate with the diff.
pub struct DiffWindowFilter {
    window: usize,
    pow_base: u64,
    by_language: FxHashMap<String, BloomBits>,
}

impl DiffWindowFilter {
    /// Build a filter from the working-tree `after_files` and their changed line ranges.
    #[must_use]
    pub fn build<S: BuildHasher>(
        after_files: &[FileTokenInput<'_>],
        changed_lines: &HashMap<String, Vec<LineRange>, S>,
        config: DuplicationConfig,
    ) -> Self {
        let window = config.tokens.max(1);
        let pow_base = wrapping_pow(ROLLING_BASE, window - 1);

        let mut counts_by_lang: FxHashMap<&str, usize> = FxHashMap::default();
        for &file in after_files {
            if file.tokens.len() < window {
                continue;
            }
            if changed_lines.contains_key(file.path.as_str()) {
                *counts_by_lang.entry(file.language.as_ref()).or_insert(0) +=
                    file.tokens.len() + 1 - window;
            }
        }

        let mut by_language: FxHashMap<String, BloomBits> = FxHashMap::default();
        for &file in after_files {
            if file.tokens.len() < window {
                continue;
            }
            let Some(ranges) = changed_lines.get(file.path.as_str()) else {
                continue;
            };
            if ranges.is_empty() {
                continue;
            }

            let est_windows = counts_by_lang
                .get(file.language.as_ref())
                .copied()
                .unwrap_or(1);

            let hash_at = |i: usize| file.tokens[i].hash;
            for_each_window_hash(file.tokens.len(), hash_at, window, pow_base, |pos, hash| {
                let start_line = file.tokens[pos].start_line as usize;
                let end_line = file.tokens[pos + window - 1].end_line as usize;
                if !ranges.iter().any(|r| r.overlaps(start_line, end_line)) {
                    return;
                }
                let bloom = by_language
                    .entry(file.language.to_string())
                    .or_insert_with(|| BloomBits::with_bits(est_windows.saturating_mul(16)));
                bloom.insert(hash);
            });
        }

        Self {
            window,
            pow_base,
            by_language,
        }
    }

    /// True when no changed-line window in any modified/added file meets `min_tokens`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_language.is_empty()
    }

    /// Whether `slug` has any seeded changed-line windows worth checking untouched files against.
    #[must_use]
    pub fn wants_language(&self, slug: &str) -> bool {
        self.by_language.contains_key(slug)
    }

    /// Return `true` if `tokens` contains at least one `min_tokens` window hitting the filter
    /// for `language`.
    #[must_use]
    pub fn matches_tokens(&self, language: &str, tokens: &[SourceToken]) -> bool {
        let Some(bloom) = self.by_language.get(language) else {
            return false;
        };
        if tokens.len() < self.window {
            return false;
        }
        let mut hash = 0u64;
        for token in &tokens[..self.window] {
            hash = hash.wrapping_mul(ROLLING_BASE).wrapping_add(token.hash);
        }
        if bloom.contains(hash) {
            return true;
        }
        for i in 0..(tokens.len() - self.window) {
            hash = hash
                .wrapping_sub(tokens[i].hash.wrapping_mul(self.pow_base))
                .wrapping_mul(ROLLING_BASE)
                .wrapping_add(tokens[i + self.window].hash);
            if bloom.contains(hash) {
                return true;
            }
        }
        false
    }
}

/// Filter `after` duplicate clusters to those introduced or expanded by a diff.
///
/// A cluster qualifies when at least one occurrence overlaps a changed line range AND either its
/// token sequence did not appear as a duplicate in `before` or its copy count grew.
#[must_use]
pub fn filter_diff_duplicates<S: BuildHasher>(
    before: &DuplicationReport,
    after: &DuplicationReport,
    changed_lines: &HashMap<String, Vec<LineRange>, S>,
) -> Vec<DuplicateCluster> {
    let mut before_counts: FxHashMap<u64, usize> = FxHashMap::default();
    for cluster in before.clusters() {
        let entry = before_counts.entry(cluster.fingerprint()).or_insert(0);
        *entry = (*entry).max(cluster.occurrences().len());
    }

    let mut introduced: Vec<DuplicateCluster> = after
        .clusters()
        .iter()
        .filter(|cluster| {
            let touches_diff = cluster.occurrences().iter().any(|occ| {
                changed_lines
                    .get(occ.file().as_str())
                    .is_some_and(|ranges| {
                        ranges
                            .iter()
                            .any(|range| range.overlaps(occ.start_line(), occ.end_line()))
                    })
            });
            if !touches_diff {
                return false;
            }
            let prev = before_counts
                .get(&cluster.fingerprint())
                .copied()
                .unwrap_or(0);
            cluster.occurrences().len() > prev
        })
        .cloned()
        .collect();

    introduced.sort_by(DuplicateCluster::cmp_by_impact_desc);
    introduced
}

/// Deduplicated sorted list of unique file paths referenced by `clusters`.
#[must_use]
pub fn unique_files(clusters: &[DuplicateCluster]) -> BTreeSet<&str> {
    clusters
        .iter()
        .flat_map(|c| c.occurrences.iter().map(|o| o.file.as_str()))
        .collect()
}
