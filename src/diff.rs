use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::Mutex;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use ignore::WalkBuilder;
use ignore::WalkState;
use num_bigint::BigUint;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use rustc_hash::FxHashSet;
use serde::Serialize;
use serde::Serializer;
use serde::ser::SerializeStruct;

use crate::dupes::DiffWindowFilter;
use crate::dupes::DuplicateCluster;
use crate::dupes::DuplicationMode;
use crate::dupes::FileTokenInput;
use crate::dupes::LineRange;
use crate::dupes::SourceToken;
use crate::dupes::TokenNormalization;
use crate::dupes::TokenStream;
use crate::dupes::detect_duplicates;
use crate::dupes::filter_diff_duplicates;
use crate::error::Error;
use crate::git::canonical_utf8;
use crate::git::load_blobs_at_ref;
use crate::git::resolve_repo_context;
use crate::git::run_git;
use crate::git::run_git_bytes;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::metrics::FileMetrics;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::Metrics;
use crate::metrics::TokenExtraction;
use crate::metrics::UninstalledPackHint;
use crate::metrics::analyze_bytes_in_registry;
use crate::metrics::extract_file_tokens_in_registry;
use crate::metrics::find_enclosing_function;
use crate::walk::PathKind;
use crate::walk::SkippedPackCounts;
use crate::walk::WalkOptions;
use crate::walk::record_uninstalled_pack;

const CAT_FILE_BATCH_SIZE: usize = 128;

/// What the "after" side of a diff compares against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffTarget {
    /// Compare against the current working tree (including untracked non-ignored files).
    WorkingTree,
    /// Compare against a specific git commit/tree ref (ignoring the working tree).
    Commit(String),
}

/// Parsed git reference or commit range for `bp diff [REF]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSpec {
    /// Single ref `<base>`: compare `<base>` against the working tree.
    WorkingTree { base: String },
    /// Two-dot range `<base>..<head>`: compare `<base>` directly against `<head>`.
    TwoDot { base: String, head: String },
    /// Three-dot range `<base>...<head>`: compare `git merge-base <base> <head>` against `<head>`.
    ThreeDot { base: String, head: String },
}

impl DiffSpec {
    /// Parse a git ref or range (`<base>`, `<base>..<head>`, or `<base>...<head>`).
    ///
    /// Empty endpoints in ranges default to `"HEAD"`, matching `git diff`.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let default_head = |part: &str| {
            if part.is_empty() {
                String::from("HEAD")
            } else {
                part.to_owned()
            }
        };

        if let Some((base, head)) = raw.split_once("...") {
            Self::ThreeDot {
                base: default_head(base),
                head: default_head(head),
            }
        } else if let Some((base, head)) = raw.split_once("..") {
            Self::TwoDot {
                base: default_head(base),
                head: default_head(head),
            }
        } else {
            Self::WorkingTree {
                base: default_head(raw),
            }
        }
    }
}

/// Snapshot of a single function's metrics on one side of a diff.
#[derive(Debug, Clone, Serialize)]
pub struct MetricSnapshot {
    line: usize,
    #[serde(flatten)]
    metrics: Metrics,
}

impl MetricSnapshot {
    fn from_function(func: &FunctionMetrics) -> Self {
        Self {
            line: func.line(),
            metrics: func.metrics().clone(),
        }
    }

    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    #[must_use]
    pub const fn metrics(&self) -> &Metrics {
        &self.metrics
    }
}

/// How a function's metrics differ between the base ref and the working tree.
#[derive(Debug, Clone)]
pub enum FunctionChange {
    Added {
        after: MetricSnapshot,
    },
    Changed {
        before: MetricSnapshot,
        after: MetricSnapshot,
    },
    Removed {
        before: MetricSnapshot,
    },
}

impl FunctionChange {
    /// Lowercase name of the change, as shown in text and JSON reports.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Added { .. } => "added",
            Self::Changed { .. } => "changed",
            Self::Removed { .. } => "removed",
        }
    }

    #[must_use]
    pub const fn before(&self) -> Option<&MetricSnapshot> {
        match self {
            Self::Added { .. } => None,
            Self::Changed { before, .. } | Self::Removed { before } => Some(before),
        }
    }

    #[must_use]
    pub const fn after(&self) -> Option<&MetricSnapshot> {
        match self {
            Self::Added { after } | Self::Changed { after, .. } => Some(after),
            Self::Removed { .. } => None,
        }
    }
}

// JSON keeps the `status`, `before`, and `after` keys, with `null` for the missing side.
impl Serialize for FunctionChange {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("FunctionChange", 3)?;
        state.serialize_field("status", self.label())?;
        state.serialize_field("before", &self.before())?;
        state.serialize_field("after", &self.after())?;
        state.end()
    }
}

/// Before/after comparison for a single added, changed, or removed function.
#[derive(Debug, Clone, Serialize)]
pub struct FunctionDiff {
    name: String,
    file: Utf8PathBuf,
    language: String,
    #[serde(flatten)]
    change: FunctionChange,
    cognitive_delta: i128,
    cyclomatic_delta: i128,
    nesting_delta: i128,
    exits_delta: i128,
    lines_delta: i128,
}

impl FunctionDiff {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn file(&self) -> &Utf8Path {
        &self.file
    }

    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    #[must_use]
    pub const fn change(&self) -> &FunctionChange {
        &self.change
    }

    #[must_use]
    pub const fn cognitive_delta(&self) -> i128 {
        self.cognitive_delta
    }

    #[must_use]
    pub const fn cyclomatic_delta(&self) -> i128 {
        self.cyclomatic_delta
    }

    #[must_use]
    pub const fn nesting_delta(&self) -> i128 {
        self.nesting_delta
    }

    #[must_use]
    pub const fn exits_delta(&self) -> i128 {
        self.exits_delta
    }

    #[must_use]
    pub const fn lines_delta(&self) -> i128 {
        self.lines_delta
    }

    /// Display line number (the after-side line, or the before-side line for removed functions).
    #[must_use]
    pub const fn display_line(&self) -> usize {
        match &self.change {
            FunctionChange::Added { after } | FunctionChange::Changed { after, .. } => after.line,
            FunctionChange::Removed { before } => before.line,
        }
    }

    /// Sort descending by metric delta (worst regressions first).
    #[must_use]
    pub fn cmp_by_delta_desc(&self, other: &Self, metric: MetricKind) -> Ordering {
        let primary = match metric {
            MetricKind::Cognitive => other.cognitive_delta.cmp(&self.cognitive_delta),
            MetricKind::Cyclomatic => other.cyclomatic_delta.cmp(&self.cyclomatic_delta),
            MetricKind::Nesting => other.nesting_delta.cmp(&self.nesting_delta),
            MetricKind::NPath => compare_npath_delta_desc(self, other),
            MetricKind::Exits => other.exits_delta.cmp(&self.exits_delta),
            MetricKind::Lines => other.lines_delta.cmp(&self.lines_delta),
        };
        primary
            .then_with(|| other.cognitive_delta.cmp(&self.cognitive_delta))
            .then_with(|| self.file.cmp(&other.file))
            .then_with(|| self.display_line().cmp(&other.display_line()))
            .then_with(|| self.name.cmp(&other.name))
    }
}

/// Summary totals across all changed functions in a diff.
#[derive(Debug, Clone, Serialize)]
pub struct DiffSummary {
    files_changed: usize,
    added: usize,
    changed: usize,
    removed: usize,
    cognitive_added: i128,
    cognitive_removed: i128,
    cognitive_net: i128,
    cyclomatic_added: i128,
    cyclomatic_removed: i128,
    cyclomatic_net: i128,
}

impl DiffSummary {
    #[must_use]
    pub const fn files_changed(&self) -> usize {
        self.files_changed
    }

    #[must_use]
    pub const fn added(&self) -> usize {
        self.added
    }

    #[must_use]
    pub const fn changed(&self) -> usize {
        self.changed
    }

    #[must_use]
    pub const fn removed(&self) -> usize {
        self.removed
    }

    #[must_use]
    pub const fn cognitive_added(&self) -> i128 {
        self.cognitive_added
    }

    #[must_use]
    pub const fn cognitive_removed(&self) -> i128 {
        self.cognitive_removed
    }

    #[must_use]
    pub const fn cognitive_net(&self) -> i128 {
        self.cognitive_net
    }

    #[must_use]
    pub const fn cyclomatic_added(&self) -> i128 {
        self.cyclomatic_added
    }

    #[must_use]
    pub const fn cyclomatic_removed(&self) -> i128 {
        self.cyclomatic_removed
    }

    #[must_use]
    pub const fn cyclomatic_net(&self) -> i128 {
        self.cyclomatic_net
    }
}

/// Which kind of comparison a diff made, named after the `bp diff` argument that selects it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffRange {
    /// `REF`: the working tree against `REF`.
    WorkingTree,
    /// `BASE..HEAD`: commit `HEAD` against commit `BASE`.
    TwoDot,
    /// `BASE...HEAD`: commit `HEAD` against the merge base of `BASE` and `HEAD`.
    ThreeDot,
}

/// Full before/after complexity and duplication diff report against a git ref or commit range.
#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    range: DiffRange,
    base_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_ref: Option<String>,
    /// Commit the `before` side was read from for `BASE...HEAD`, which `base_ref` alone does not name.
    #[serde(skip_serializing_if = "Option::is_none")]
    merge_base: Option<String>,
    #[serde(skip)]
    target_label: String,
    #[serde(skip)]
    repo_root: Utf8PathBuf,
    #[serde(skip)]
    files_compared: usize,
    summary: DiffSummary,
    functions: Vec<FunctionDiff>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    duplicates: Vec<DuplicateCluster>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    uninstalled_packs: Vec<UninstalledPackHint>,
}

impl DiffReport {
    #[must_use]
    pub const fn range(&self) -> DiffRange {
        self.range
    }

    /// Merge-base commit compared against for `BASE...HEAD`, or `None` for other ranges.
    #[must_use]
    pub fn merge_base(&self) -> Option<&str> {
        self.merge_base.as_deref()
    }

    #[must_use]
    pub fn base_ref(&self) -> &str {
        &self.base_ref
    }

    /// Head git ref when comparing two commits (`base..head` or `base...head`), or `None` for working-tree diffs.
    #[must_use]
    pub fn head_ref(&self) -> Option<&str> {
        self.head_ref.as_deref()
    }

    /// What the diff compares, for display: `vs REF`, `BASE..HEAD`, or `BASE...HEAD`.
    #[must_use]
    pub fn target_label(&self) -> &str {
        &self.target_label
    }

    #[must_use]
    pub fn repo_root(&self) -> &Utf8Path {
        &self.repo_root
    }

    /// Number of changed files analyzed, whether or not any of their functions changed.
    #[must_use]
    pub const fn files_compared(&self) -> usize {
        self.files_compared
    }

    #[must_use]
    pub const fn summary(&self) -> &DiffSummary {
        &self.summary
    }

    #[must_use]
    pub fn functions(&self) -> &[FunctionDiff] {
        &self.functions
    }

    /// Duplicate clusters introduced or expanded by the diff.
    #[must_use]
    pub fn duplicates(&self) -> &[DuplicateCluster] {
        &self.duplicates
    }

    /// Changed files skipped because their official language packs are not installed, counted per
    /// pack.
    #[must_use]
    pub fn uninstalled_packs(&self) -> &[UninstalledPackHint] {
        &self.uninstalled_packs
    }

    /// Return functions sorted descending by delta for `metric`.
    #[must_use]
    pub fn sorted_functions(&self, metric: MetricKind) -> Vec<&FunctionDiff> {
        let mut list: Vec<&FunctionDiff> = self.functions.iter().collect();
        list.sort_by(|a, b| a.cmp_by_delta_desc(b, metric));
        list
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileChangeKind {
    Modified,
    Added,
    Deleted,
}

struct ChangedFile<'a> {
    rel_path: Utf8PathBuf,
    kind: FileChangeKind,
    spec: &'a LanguageSpec,
}

/// The changed files a diff compares, and those it skips for want of a language pack.
struct ChangedFiles<'a> {
    compared: Vec<ChangedFile<'a>>,
    uninstalled_packs: Vec<UninstalledPackHint>,
}

struct ResolvedDiffRange {
    range: DiffRange,
    before_ref: String,
    display_base: String,
    target: DiffTarget,
    /// What the diff compares, as written on the command line (`vs REF`, `BASE..HEAD`, or `BASE...HEAD`).
    label: String,
}

impl ResolvedDiffRange {
    fn resolve(repo_root: &Utf8Path, spec: &DiffSpec) -> Result<Self, Error> {
        match spec {
            DiffSpec::WorkingTree { base } => Ok(Self {
                range: DiffRange::WorkingTree,
                before_ref: base.clone(),
                display_base: base.clone(),
                target: DiffTarget::WorkingTree,
                label: format!("vs {base}"),
            }),
            DiffSpec::TwoDot { base, head } => Ok(Self {
                range: DiffRange::TwoDot,
                before_ref: base.clone(),
                display_base: base.clone(),
                target: DiffTarget::Commit(head.clone()),
                label: format!("{base}..{head}"),
            }),
            DiffSpec::ThreeDot { base, head } => {
                let merge_base = run_git(repo_root, &["merge-base", base, head])?;
                Ok(Self {
                    range: DiffRange::ThreeDot,
                    before_ref: merge_base.trim().to_owned(),
                    display_base: base.clone(),
                    target: DiffTarget::Commit(head.clone()),
                    label: format!("{base}...{head}"),
                })
            }
        }
    }

    fn merge_base(&self) -> Option<String> {
        match self.range {
            DiffRange::ThreeDot => Some(self.before_ref.clone()),
            DiffRange::WorkingTree | DiffRange::TwoDot => None,
        }
    }

    fn head_ref(&self) -> Option<String> {
        match &self.target {
            DiffTarget::WorkingTree => None,
            DiffTarget::Commit(head) => Some(head.clone()),
        }
    }
}

/// Compute per-function complexity and duplication deltas for a git ref or commit range.
///
/// Accepts a single ref (`HEAD`, `main`), a two-dot range (`base..head`), or a three-dot
/// merge-base range (`base...head`).
pub fn analyze_diff(
    paths: &[Utf8PathBuf],
    ref_spec: &str,
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<DiffReport, Error> {
    analyze_diff_spec(paths, &DiffSpec::parse(ref_spec), registry, options)
}

/// Compute per-function complexity and duplication deltas for a pre-parsed [`DiffSpec`].
pub fn analyze_diff_spec(
    paths: &[Utf8PathBuf],
    spec: &DiffSpec,
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<DiffReport, Error> {
    let (repo_root, pathspecs) = resolve_repo_context(paths)?;
    let range = ResolvedDiffRange::resolve(&repo_root, spec)?;

    let ChangedFiles {
        compared: changed_files,
        uninstalled_packs,
    } = collect_changed_files(&repo_root, &range, &pathspecs, registry, options)?;

    let token_extraction = match options.duplication_mode() {
        DuplicationMode::Enabled(config) => TokenExtraction::Collect(config.normalization()),
        DuplicationMode::Disabled => TokenExtraction::Skip,
    };
    let per_file = run_with_threads(options.threads(), || {
        changed_files
            .par_iter()
            .map(|entry| diff_single_file(&repo_root, &range, entry, token_extraction, registry))
            .collect::<Result<Vec<_>, _>>()
    })?;

    let mut all_diffs = Vec::new();
    let mut files_with_changes = 0usize;
    let mut before_files = Vec::new();
    let mut after_files = Vec::new();
    let mut before_lines = 0usize;
    let mut after_lines = 0usize;

    for result in per_file {
        if !result.diffs.is_empty() {
            files_with_changes += 1;
            all_diffs.extend(result.diffs);
        }
        if let Some(before) = result.before {
            before_lines += before.lines();
            before_files.push(before);
        }
        if let Some(after) = result.after {
            after_lines += after.lines();
            after_files.push(after);
        }
    }

    let duplicates = match options.duplication_mode() {
        DuplicationMode::Enabled(dup_config) => compute_diff_duplicates(
            &repo_root,
            &range,
            &pathspecs,
            &changed_files,
            &before_files,
            before_lines,
            &after_files,
            after_lines,
            registry,
            options,
            dup_config,
        )?,
        DuplicationMode::Disabled => Vec::new(),
    };

    let summary = summarize_diffs(files_with_changes, &all_diffs);
    Ok(DiffReport {
        range: range.range,
        base_ref: range.display_base.clone(),
        head_ref: range.head_ref(),
        merge_base: range.merge_base(),
        target_label: range.label,
        repo_root,
        files_compared: changed_files.len(),
        summary,
        functions: all_diffs,
        duplicates,
        uninstalled_packs,
    })
}

fn run_with_threads<T, F>(threads: Option<NonZeroUsize>, work: F) -> Result<T, Error>
where
    T: Send,
    F: FnOnce() -> Result<T, Error> + Send,
{
    match threads {
        Some(count) => rayon::ThreadPoolBuilder::new()
            .num_threads(count.get())
            .build()
            .map_err(|source| Error::ThreadPool {
                threads: count.get(),
                source,
            })?
            .install(work),
        None => work(),
    }
}

struct PathFilter<'a> {
    overrides: ignore::overrides::Override,
    canonical_root: Utf8PathBuf,
    explicit_excluded: Vec<Utf8PathBuf>,
    options: &'a WalkOptions,
}

impl<'a> PathFilter<'a> {
    fn build(
        repo_root: &Utf8Path,
        pathspecs: &[String],
        options: &'a WalkOptions,
    ) -> Result<Self, Error> {
        let overrides = options.build_overrides(repo_root)?;
        let canonical_root = canonical_utf8(repo_root);
        // A path given on the command line is compared even when config excludes it.
        let explicit_excluded: Vec<Utf8PathBuf> = pathspecs
            .iter()
            .map(|spec| canonical_root.join(spec))
            .filter(|path| {
                let kind = if path.is_dir() {
                    PathKind::Directory
                } else {
                    PathKind::File
                };
                options.is_excluded(path, kind)
            })
            .collect();
        Ok(Self {
            overrides,
            canonical_root,
            explicit_excluded,
            options,
        })
    }

    fn allows(&self, rel_path: &Utf8Path) -> bool {
        let is_dir = false;
        if self
            .overrides
            .matched(rel_path.as_std_path(), is_dir)
            .is_ignore()
        {
            return false;
        }
        let abs_path = self.canonical_root.join(rel_path);
        let excluded = self.options.is_excluded(&abs_path, PathKind::File)
            && !self
                .explicit_excluded
                .iter()
                .any(|explicit| abs_path.starts_with(explicit));
        !excluded
    }
}

fn collect_changed_files<'a>(
    repo_root: &Utf8Path,
    range: &ResolvedDiffRange,
    pathspecs: &[String],
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
) -> Result<ChangedFiles<'a>, Error> {
    let mut diff_args = vec![
        String::from("diff"),
        String::from("--name-status"),
        String::from("--no-renames"),
        String::from("-z"),
        range.before_ref.clone(),
    ];
    if let DiffTarget::Commit(head) = &range.target {
        diff_args.push(head.clone());
    }
    // Always separate so git rejects a base ref that is really a path (`bp diff src`).
    diff_args.push(String::from("--"));
    diff_args.extend(pathspecs.iter().cloned());

    let diff_refs: Vec<&str> = diff_args.iter().map(String::as_str).collect();
    let diff_out = run_git_bytes(repo_root, &diff_refs)?;
    let mut by_path = parse_name_status_z(&diff_out);

    if matches!(range.target, DiffTarget::WorkingTree) {
        collect_untracked_files(repo_root, pathspecs, &mut by_path)?;
    }

    select_changed_files(repo_root, pathspecs, by_path, registry, options)
}

fn parse_name_status_z(stdout: &[u8]) -> BTreeMap<Utf8PathBuf, FileChangeKind> {
    let mut by_path = BTreeMap::new();
    let mut parts = stdout.split(|&byte| byte == 0);
    while let Some(status_bytes) = parts.next() {
        if status_bytes.is_empty() {
            continue;
        }
        let Some(path_bytes) = parts.next() else {
            break;
        };
        let Ok(rel_str) = std::str::from_utf8(path_bytes) else {
            continue;
        };
        let kind = match status_bytes.first().copied() {
            Some(b'A') => FileChangeKind::Added,
            Some(b'D') => FileChangeKind::Deleted,
            Some(b'M' | b'T' | b'U') => FileChangeKind::Modified,
            Some(_) | None => continue,
        };
        by_path.insert(Utf8PathBuf::from(rel_str), kind);
    }
    by_path
}

fn collect_untracked_files(
    repo_root: &Utf8Path,
    pathspecs: &[String],
    by_path: &mut BTreeMap<Utf8PathBuf, FileChangeKind>,
) -> Result<(), Error> {
    let mut untracked_args = vec![
        String::from("ls-files"),
        String::from("--others"),
        String::from("--exclude-standard"),
        String::from("-z"),
    ];
    if !pathspecs.is_empty() {
        untracked_args.push(String::from("--"));
        untracked_args.extend(pathspecs.iter().cloned());
    }
    let untracked_refs: Vec<&str> = untracked_args.iter().map(String::as_str).collect();
    let untracked_out = run_git_bytes(repo_root, &untracked_refs)?;
    for path_bytes in untracked_out.split(|&byte| byte == 0) {
        if path_bytes.is_empty() {
            continue;
        }
        if let Ok(rel_str) = std::str::from_utf8(path_bytes) {
            by_path
                .entry(Utf8PathBuf::from(rel_str))
                .or_insert(FileChangeKind::Added);
        }
    }
    Ok(())
}

/// Keep the changed files `bp diff` compares: those with an active language that no
/// `--lang`, `--glob`/`--exclude`, or config `exclude` rule filters out. Files that pass those
/// rules but lack an installed language pack are counted instead.
fn select_changed_files<'a>(
    repo_root: &Utf8Path,
    pathspecs: &[String],
    by_path: BTreeMap<Utf8PathBuf, FileChangeKind>,
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
) -> Result<ChangedFiles<'a>, Error> {
    let filter = PathFilter::build(repo_root, pathspecs, options)?;
    let mut skipped = SkippedPackCounts::default();
    let compared = by_path
        .into_iter()
        .filter(|(rel_path, _)| filter.allows(rel_path))
        .filter_map(|(rel_path, kind)| {
            let Some(spec) = registry.for_path(&rel_path) else {
                record_uninstalled_pack(&rel_path, options, &mut skipped);
                return None;
            };
            options.allows_slug(spec.slug()).then_some(ChangedFile {
                rel_path,
                kind,
                spec,
            })
        })
        .collect();
    Ok(ChangedFiles {
        compared,
        uninstalled_packs: skipped.into_hints(),
    })
}

struct FileDiffResult {
    diffs: Vec<FunctionDiff>,
    before: Option<FileMetrics>,
    after: Option<FileMetrics>,
}

fn diff_single_file(
    repo_root: &Utf8Path,
    range: &ResolvedDiffRange,
    entry: &ChangedFile<'_>,
    token_extraction: TokenExtraction,
    registry: &LanguageRegistry,
) -> Result<FileDiffResult, Error> {
    let before = match entry.kind {
        FileChangeKind::Added => None,
        FileChangeKind::Modified | FileChangeKind::Deleted => {
            let spec_arg = format!("{}:{}", range.before_ref, entry.rel_path);
            let source = run_git_bytes(repo_root, &["show", &spec_arg])?;
            Some(analyze_bytes_in_registry(
                &entry.rel_path,
                entry.spec,
                &source,
                token_extraction,
                Some(registry),
            )?)
        }
    };

    let after = match entry.kind {
        FileChangeKind::Deleted => None,
        FileChangeKind::Added | FileChangeKind::Modified => {
            let source = read_after_bytes(repo_root, &range.target, &entry.rel_path)?;
            Some(analyze_bytes_in_registry(
                &entry.rel_path,
                entry.spec,
                &source,
                token_extraction,
                Some(registry),
            )?)
        }
    };

    let before_funcs = before.as_ref().map_or(&[][..], FileMetrics::functions);
    let after_funcs = after.as_ref().map_or(&[][..], FileMetrics::functions);
    let diffs = match_function_diffs(before_funcs, after_funcs);

    Ok(FileDiffResult {
        diffs,
        before,
        after,
    })
}

fn read_after_bytes(
    repo_root: &Utf8Path,
    target: &DiffTarget,
    rel_path: &Utf8Path,
) -> Result<Vec<u8>, Error> {
    match target {
        DiffTarget::WorkingTree => {
            let disk_path = repo_root.join(rel_path);
            std::fs::read(&disk_path).map_err(|err| Error::ReadFile {
                path: rel_path.to_owned(),
                source: err,
            })
        }
        DiffTarget::Commit(head) => {
            let spec_arg = format!("{head}:{rel_path}");
            run_git_bytes(repo_root, &["show", &spec_arg])
        }
    }
}

struct UntouchedFileTokens {
    path: Arc<Utf8Path>,
    language: Arc<str>,
    language_display: Arc<str>,
    tokens: TokenStream,
}

impl UntouchedFileTokens {
    fn as_input(&self) -> FileTokenInput<'_> {
        FileTokenInput::new(
            &self.path,
            &self.language,
            &self.language_display,
            &self.tokens,
        )
    }

    fn max_line(&self) -> usize {
        self.tokens.tokens().last().map_or(0, SourceToken::end_line)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Diff duplication helper combining before/after files, untouched repo files, and git hunks."
)]
fn compute_diff_duplicates(
    repo_root: &Utf8Path,
    range: &ResolvedDiffRange,
    pathspecs: &[String],
    changed_files: &[ChangedFile<'_>],
    before_files: &[FileMetrics],
    before_lines: usize,
    after_files: &[FileMetrics],
    after_lines: usize,
    registry: &LanguageRegistry,
    options: &WalkOptions,
    config: crate::dupes::DuplicationConfig,
) -> Result<Vec<DuplicateCluster>, Error> {
    if after_files.is_empty() {
        return Ok(Vec::new());
    }

    let changed_lines = collect_changed_lines(repo_root, range, pathspecs, changed_files)?;
    let after_changed_inputs: Vec<FileTokenInput<'_>> =
        after_files.iter().map(FileMetrics::token_input).collect();
    let window_filter = DiffWindowFilter::build(&after_changed_inputs, &changed_lines, config);
    if window_filter.is_empty() {
        return Ok(Vec::new());
    }

    let untouched = match &range.target {
        DiffTarget::WorkingTree => collect_matching_untouched_files(
            repo_root,
            changed_files,
            registry,
            options,
            &window_filter,
            config.normalization(),
        )?,
        DiffTarget::Commit(head) => collect_matching_untouched_commit_files(
            repo_root,
            head,
            pathspecs,
            changed_files,
            registry,
            options,
            &window_filter,
            config.normalization(),
        )?,
    };
    let untouched_lines: usize = untouched.iter().map(UntouchedFileTokens::max_line).sum();

    let mut after_inputs = Vec::with_capacity(after_changed_inputs.len() + untouched.len());
    after_inputs.extend(after_changed_inputs);
    after_inputs.extend(untouched.iter().map(UntouchedFileTokens::as_input));

    let after_dupes = detect_duplicates(&after_inputs, after_lines + untouched_lines, config);
    if after_dupes.clusters().is_empty() {
        return Ok(Vec::new());
    }

    let mut before_inputs = Vec::with_capacity(before_files.len() + untouched.len());
    before_inputs.extend(before_files.iter().map(FileMetrics::token_input));
    before_inputs.extend(untouched.iter().map(UntouchedFileTokens::as_input));

    let before_dupes = detect_duplicates(&before_inputs, before_lines + untouched_lines, config);
    let mut introduced = filter_diff_duplicates(&before_dupes, &after_dupes, &changed_lines);
    attach_diff_duplicate_functions(
        &mut introduced,
        after_files,
        repo_root,
        &range.target,
        registry,
    );
    Ok(introduced)
}

fn attach_diff_duplicate_functions(
    clusters: &mut [DuplicateCluster],
    after_files: &[FileMetrics],
    repo_root: &Utf8Path,
    target: &DiffTarget,
    registry: &LanguageRegistry,
) {
    if clusters.is_empty() {
        return;
    }
    let after_by_path: FxHashMap<&Utf8Path, &[FunctionMetrics]> = after_files
        .iter()
        .map(|file| (file.path(), file.functions()))
        .collect();
    let mut untouched_cache: FxHashMap<Utf8PathBuf, Vec<FunctionMetrics>> = FxHashMap::default();

    let mut resolve = |path: &Utf8Path, start_line: usize| -> Option<String> {
        if let Some(funcs) = after_by_path.get(path) {
            return find_enclosing_function(funcs, start_line).map(str::to_owned);
        }
        let funcs = untouched_cache
            .entry(path.to_owned())
            .or_insert_with(|| load_untouched_functions(repo_root, target, path, registry));
        find_enclosing_function(funcs, start_line).map(str::to_owned)
    };

    for cluster in clusters {
        cluster.attach_functions(&mut resolve);
    }
}

fn load_untouched_functions(
    repo_root: &Utf8Path,
    target: &DiffTarget,
    rel_path: &Utf8Path,
    registry: &LanguageRegistry,
) -> Vec<FunctionMetrics> {
    let Some(spec) = registry.for_path(rel_path) else {
        return Vec::new();
    };
    let bytes = match target {
        DiffTarget::WorkingTree => {
            let disk_path = repo_root.join(rel_path);
            let Ok(bytes) = std::fs::read(&disk_path) else {
                return Vec::new();
            };
            bytes
        }
        DiffTarget::Commit(head) => {
            let spec_arg = format!("{head}:{rel_path}");
            let Ok(bytes) = run_git_bytes(repo_root, &["show", &spec_arg]) else {
                return Vec::new();
            };
            bytes
        }
    };
    match analyze_bytes_in_registry(
        rel_path,
        spec,
        &bytes,
        TokenExtraction::Skip,
        Some(registry),
    ) {
        Ok(metrics) => metrics.functions().to_vec(),
        Err(_) => Vec::new(),
    }
}

/// Discover untouched files at `head_ref` via `git ls-tree`, read their blobs via
/// `git cat-file --batch`, and keep only those hitting `window_filter`.
#[expect(
    clippy::too_many_arguments,
    reason = "Commit-range untouched file scanning needs repo context, filters, and token normalization."
)]
fn collect_matching_untouched_commit_files(
    repo_root: &Utf8Path,
    head_ref: &str,
    pathspecs: &[String],
    changed_files: &[ChangedFile<'_>],
    registry: &LanguageRegistry,
    options: &WalkOptions,
    window_filter: &DiffWindowFilter,
    normalization: TokenNormalization,
) -> Result<Vec<UntouchedFileTokens>, Error> {
    let changed_paths: FxHashSet<&Utf8Path> = changed_files
        .iter()
        .map(|entry| entry.rel_path.as_path())
        .collect();
    let filter = PathFilter::build(repo_root, pathspecs, options)?;

    let mut args = vec![
        String::from("ls-tree"),
        String::from("-r"),
        String::from("-z"),
        String::from("--name-only"),
        head_ref.to_owned(),
        String::from("--"),
    ];
    args.extend(pathspecs.iter().cloned());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = run_git_bytes(repo_root, &arg_refs)?;

    let candidates: Vec<(Utf8PathBuf, &LanguageSpec)> = stdout
        .split(|&byte| byte == 0)
        .filter(|slice| !slice.is_empty())
        .filter_map(|slice| std::str::from_utf8(slice).ok())
        .filter_map(|rel_str| {
            let rel_path = Utf8PathBuf::from(rel_str);
            if changed_paths.contains(rel_path.as_path()) || !filter.allows(&rel_path) {
                return None;
            }
            let spec = registry.for_path(&rel_path)?;
            (options.allows_slug(spec.slug()) && window_filter.wants_language(spec.slug().as_str()))
                .then_some((rel_path, spec))
        })
        .collect();

    let mut matched = Vec::new();
    for chunk in candidates.chunks(CAT_FILE_BATCH_SIZE) {
        let loaded = load_commit_candidate_bytes(repo_root, head_ref, chunk)?;
        let chunk_matches = run_with_threads(options.threads(), || {
            loaded
                .par_iter()
                .filter_map(|file| {
                    scan_untouched_bytes(
                        &file.rel_path,
                        file.spec,
                        &file.bytes,
                        registry,
                        window_filter,
                        normalization,
                    )
                    .transpose()
                })
                .collect::<Result<Vec<_>, _>>()
        })?;
        matched.extend(chunk_matches);
    }

    matched.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(matched)
}

struct LoadedCommitFile<'a> {
    rel_path: Utf8PathBuf,
    spec: &'a LanguageSpec,
    bytes: Vec<u8>,
}

fn load_commit_candidate_bytes<'a>(
    repo_root: &Utf8Path,
    head_ref: &str,
    candidates: &[(Utf8PathBuf, &'a LanguageSpec)],
) -> Result<Vec<LoadedCommitFile<'a>>, Error> {
    let mut batch_items = Vec::new();
    let mut fallback_items = Vec::new();
    for (rel_path, spec) in candidates {
        if rel_path.as_str().contains(['\n', '\r']) {
            fallback_items.push((rel_path, *spec));
        } else {
            batch_items.push((rel_path, *spec));
        }
    }

    let mut loaded = Vec::with_capacity(candidates.len());
    if !batch_items.is_empty() {
        let batch_paths: Vec<&Utf8Path> =
            batch_items.iter().map(|(path, _)| path.as_path()).collect();
        let blobs = load_blobs_at_ref(repo_root, head_ref, &batch_paths)?;
        for ((rel_path, spec), blob) in batch_items.into_iter().zip(blobs) {
            if let Some(bytes) = blob {
                loaded.push(LoadedCommitFile {
                    rel_path: rel_path.clone(),
                    spec,
                    bytes,
                });
            }
        }
    }

    for (rel_path, spec) in fallback_items {
        let spec_arg = format!("{head_ref}:{rel_path}");
        let bytes = run_git_bytes(repo_root, &["show", &spec_arg])?;
        loaded.push(LoadedCommitFile {
            rel_path: rel_path.clone(),
            spec,
            bytes,
        });
    }

    Ok(loaded)
}

/// Walk untouched repository files in matching languages in parallel, keeping only those with at
/// least one `min_tokens` window hitting `window_filter`.
fn collect_matching_untouched_files(
    repo_root: &Utf8Path,
    changed_files: &[ChangedFile<'_>],
    registry: &LanguageRegistry,
    options: &WalkOptions,
    window_filter: &DiffWindowFilter,
    normalization: TokenNormalization,
) -> Result<Vec<UntouchedFileTokens>, Error> {
    let changed_paths: FxHashSet<&Utf8Path> = changed_files
        .iter()
        .map(|entry| entry.rel_path.as_path())
        .collect();
    let walker = build_untouched_walker(repo_root, options)?;
    let collected: Mutex<Vec<Result<UntouchedFileTokens, Error>>> = Mutex::new(Vec::new());

    walker.run(|| {
        let mut batch = UntouchedBatch {
            shared: &collected,
            local: Vec::new(),
        };
        let changed = &changed_paths;
        Box::new(move |entry_result| {
            if let Some(res) = try_scan_untouched_entry(
                entry_result,
                repo_root,
                changed,
                registry,
                options,
                window_filter,
                normalization,
            ) {
                batch.local.push(res);
            }
            WalkState::Continue
        })
    });

    let results = collected
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut matched = Vec::with_capacity(results.len());
    for item in results {
        matched.push(item?);
    }
    matched.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(matched)
}

fn build_untouched_walker(
    repo_root: &Utf8Path,
    options: &WalkOptions,
) -> Result<ignore::WalkParallel, Error> {
    let overrides = options.build_overrides(repo_root)?;
    let canonical_root =
        std::fs::canonicalize(repo_root.as_std_path()).map_err(|err| Error::ReadFile {
            path: repo_root.to_owned(),
            source: err,
        })?;

    let mut builder = WalkBuilder::new(repo_root);
    builder
        .standard_filters(true)
        .overrides(overrides)
        .threads(options.walker_threads());

    let excludes = options.excludes().to_vec();
    if !excludes.is_empty() {
        let walk_root = repo_root.as_std_path().to_owned();
        builder.filter_entry(move |entry| {
            let rel = entry
                .path()
                .strip_prefix(&walk_root)
                .unwrap_or(entry.path());
            let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
            let abs = canonical_root.join(rel);
            !excludes.iter().any(|rules| {
                abs.starts_with(rules.path())
                    && rules.matched_path_or_any_parents(&abs, is_dir).is_ignore()
            })
        });
    }

    Ok(builder.build_parallel())
}

fn try_scan_untouched_entry(
    entry_result: Result<ignore::DirEntry, ignore::Error>,
    repo_root: &Utf8Path,
    changed: &FxHashSet<&Utf8Path>,
    registry: &LanguageRegistry,
    options: &WalkOptions,
    window_filter: &DiffWindowFilter,
    normalization: TokenNormalization,
) -> Option<Result<UntouchedFileTokens, Error>> {
    let entry = entry_result.ok()?;
    if !entry.file_type().is_some_and(|ft| ft.is_file()) {
        return None;
    }
    let disk_path = Utf8PathBuf::from_path_buf(entry.into_path()).ok()?;
    let rel_path = disk_path
        .strip_prefix(repo_root)
        .unwrap_or(disk_path.as_path());
    if changed.contains(rel_path) {
        return None;
    }
    let spec = registry.for_path(&disk_path)?;
    if !options.allows_slug(spec.slug()) || !window_filter.wants_language(spec.slug().as_str()) {
        return None;
    }
    match scan_untouched_file(
        &disk_path,
        rel_path,
        spec,
        registry,
        window_filter,
        normalization,
    ) {
        Ok(Some(file_tokens)) => Some(Ok(file_tokens)),
        Ok(None) => None,
        Err(err) => Some(Err(err)),
    }
}

struct UntouchedBatch<'a> {
    shared: &'a Mutex<Vec<Result<UntouchedFileTokens, Error>>>,
    local: Vec<Result<UntouchedFileTokens, Error>>,
}

impl Drop for UntouchedBatch<'_> {
    fn drop(&mut self) {
        if !self.local.is_empty() {
            let mut guard = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.append(&mut self.local);
        }
    }
}

fn scan_untouched_file(
    disk_path: &Utf8Path,
    rel_path: &Utf8Path,
    spec: &LanguageSpec,
    registry: &LanguageRegistry,
    window_filter: &DiffWindowFilter,
    normalization: TokenNormalization,
) -> Result<Option<UntouchedFileTokens>, Error> {
    let bytes = std::fs::read(disk_path).map_err(|err| Error::ReadFile {
        path: rel_path.to_owned(),
        source: err,
    })?;
    scan_untouched_bytes(
        rel_path,
        spec,
        &bytes,
        registry,
        window_filter,
        normalization,
    )
}

fn scan_untouched_bytes(
    rel_path: &Utf8Path,
    spec: &LanguageSpec,
    bytes: &[u8],
    registry: &LanguageRegistry,
    window_filter: &DiffWindowFilter,
    normalization: TokenNormalization,
) -> Result<Option<UntouchedFileTokens>, Error> {
    let tokens =
        extract_file_tokens_in_registry(rel_path, spec, bytes, normalization, Some(registry))?;
    if !window_filter.matches_tokens(spec.slug().as_str(), tokens.tokens()) {
        return Ok(None);
    }
    Ok(Some(UntouchedFileTokens {
        path: Arc::from(rel_path),
        language: spec.slug_arc(),
        language_display: spec.display_name_arc(),
        tokens,
    }))
}

fn collect_changed_lines(
    repo_root: &Utf8Path,
    range: &ResolvedDiffRange,
    pathspecs: &[String],
    changed_files: &[ChangedFile<'_>],
) -> Result<FxHashMap<String, Vec<LineRange>>, Error> {
    let mut ranges: FxHashMap<String, Vec<LineRange>> = FxHashMap::default();
    for entry in changed_files {
        if entry.kind == FileChangeKind::Added {
            ranges
                .entry(entry.rel_path.to_string())
                .or_default()
                .push(LineRange::new(1, usize::MAX));
        }
    }

    let mut args = vec![
        String::from("-c"),
        String::from("core.quotePath=false"),
        String::from("-c"),
        String::from("diff.noprefix=false"),
        String::from("diff"),
        String::from("--unified=0"),
        String::from("--no-color"),
        String::from("--no-renames"),
        range.before_ref.clone(),
    ];
    if let DiffTarget::Commit(head) = &range.target {
        args.push(head.clone());
    }
    args.push(String::from("--"));
    args.extend(pathspecs.iter().cloned());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let diff_out = run_git(repo_root, &arg_refs)?;

    let mut current_file: Option<String> = None;
    for line in diff_out.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            current_file = rest.strip_prefix("b/").map(str::to_owned);
        } else if line.starts_with("@@ ")
            && let Some(file) = current_file.as_deref()
            && let Some(range) = parse_hunk_new_range(line)
        {
            ranges.entry(file.to_owned()).or_default().push(range);
        }
    }

    Ok(ranges)
}

fn parse_hunk_new_range(header: &str) -> Option<LineRange> {
    let plus_part = header.split('+').nth(1)?;
    let span = plus_part.split_whitespace().next()?;
    let (start_str, count_str) = match span.split_once(',') {
        Some((s, c)) => (s, Some(c)),
        None => (span, None),
    };
    let start: usize = start_str.parse().ok()?;
    let count: usize = match count_str {
        Some(c) => c.parse().ok()?,
        None => 1,
    };
    if count == 0 {
        return None;
    }
    let end = start.saturating_add(count.saturating_sub(1));
    Some(LineRange::new(start, end))
}

fn match_function_diffs(
    before: &[FunctionMetrics],
    after: &[FunctionMetrics],
) -> Vec<FunctionDiff> {
    let before_map = index_by_occurrence(before);
    let after_map = index_by_occurrence(after);

    let mut diffs = Vec::new();

    for (key, after_fn) in &after_map {
        match before_map.get(key) {
            None => diffs.push(build_added_diff(after_fn)),
            Some(before_fn) => {
                if let Some(diff) = build_changed_diff(before_fn, after_fn) {
                    diffs.push(diff);
                }
            }
        }
    }

    for (key, before_fn) in &before_map {
        if !after_map.contains_key(key) {
            diffs.push(build_removed_diff(before_fn));
        }
    }

    diffs
}

fn index_by_occurrence(funcs: &[FunctionMetrics]) -> HashMap<(String, usize), &FunctionMetrics> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut map = HashMap::with_capacity(funcs.len());
    for func in funcs {
        let idx = counts.entry(func.name()).or_insert(0);
        map.insert((func.name().to_owned(), *idx), func);
        *idx += 1;
    }
    map
}

fn build_added_diff(after: &FunctionMetrics) -> FunctionDiff {
    let metrics = after.metrics();
    FunctionDiff {
        name: after.name().to_owned(),
        file: after.file().to_owned(),
        language: after.language().to_owned(),
        change: FunctionChange::Added {
            after: MetricSnapshot::from_function(after),
        },
        cognitive_delta: i128::from(metrics.cognitive()),
        cyclomatic_delta: i128::from(metrics.cyclomatic()),
        nesting_delta: i128::from(metrics.nesting()),
        exits_delta: i128::from(metrics.exits()),
        lines_delta: usize_to_i128(metrics.lines()),
    }
}

fn build_removed_diff(before: &FunctionMetrics) -> FunctionDiff {
    let metrics = before.metrics();
    FunctionDiff {
        name: before.name().to_owned(),
        file: before.file().to_owned(),
        language: before.language().to_owned(),
        change: FunctionChange::Removed {
            before: MetricSnapshot::from_function(before),
        },
        cognitive_delta: -i128::from(metrics.cognitive()),
        cyclomatic_delta: -i128::from(metrics.cyclomatic()),
        nesting_delta: -i128::from(metrics.nesting()),
        exits_delta: -i128::from(metrics.exits()),
        lines_delta: -usize_to_i128(metrics.lines()),
    }
}

fn build_changed_diff(before: &FunctionMetrics, after: &FunctionMetrics) -> Option<FunctionDiff> {
    let (b, a) = (before.metrics(), after.metrics());
    let cog = i128::from(a.cognitive()) - i128::from(b.cognitive());
    let cyc = i128::from(a.cyclomatic()) - i128::from(b.cyclomatic());
    let nest = i128::from(a.nesting()) - i128::from(b.nesting());
    let exits = i128::from(a.exits()) - i128::from(b.exits());
    let lines = usize_to_i128(a.lines()) - usize_to_i128(b.lines());
    let npath_changed = b.npath() != a.npath();

    if cog == 0 && cyc == 0 && nest == 0 && exits == 0 && lines == 0 && !npath_changed {
        return None;
    }

    Some(FunctionDiff {
        name: after.name().to_owned(),
        file: after.file().to_owned(),
        language: after.language().to_owned(),
        change: FunctionChange::Changed {
            before: MetricSnapshot::from_function(before),
            after: MetricSnapshot::from_function(after),
        },
        cognitive_delta: cog,
        cyclomatic_delta: cyc,
        nesting_delta: nest,
        exits_delta: exits,
        lines_delta: lines,
    })
}

fn summarize_diffs(files_changed: usize, diffs: &[FunctionDiff]) -> DiffSummary {
    let mut added = 0usize;
    let mut changed = 0usize;
    let mut removed = 0usize;
    let mut cog_pos = 0i128;
    let mut cog_neg = 0i128;
    let mut cyc_pos = 0i128;
    let mut cyc_neg = 0i128;

    for diff in diffs {
        match diff.change {
            FunctionChange::Added { .. } => added += 1,
            FunctionChange::Changed { .. } => changed += 1,
            FunctionChange::Removed { .. } => removed += 1,
        }
        if diff.cognitive_delta >= 0 {
            cog_pos += diff.cognitive_delta;
        } else {
            cog_neg += -diff.cognitive_delta;
        }
        if diff.cyclomatic_delta >= 0 {
            cyc_pos += diff.cyclomatic_delta;
        } else {
            cyc_neg += -diff.cyclomatic_delta;
        }
    }

    DiffSummary {
        files_changed,
        added,
        changed,
        removed,
        cognitive_added: cog_pos,
        cognitive_removed: cog_neg,
        cognitive_net: cog_pos - cog_neg,
        cyclomatic_added: cyc_pos,
        cyclomatic_removed: cyc_neg,
        cyclomatic_net: cyc_pos - cyc_neg,
    }
}

fn compare_npath_delta_desc(a: &FunctionDiff, b: &FunctionDiff) -> Ordering {
    let a_val = npath_signed_rank(a);
    let b_val = npath_signed_rank(b);
    b_val.cmp(&a_val)
}

fn npath_signed_rank(diff: &FunctionDiff) -> (i8, BigUint) {
    let zero = BigUint::ZERO;
    let before = diff
        .change
        .before()
        .map_or(&zero, |before| before.metrics().npath());
    let after = diff
        .change
        .after()
        .map_or(&zero, |after| after.metrics().npath());

    match after.cmp(before) {
        Ordering::Greater => (1, after - before),
        Ordering::Equal => (0, BigUint::ZERO),
        Ordering::Less => (-1, before - after),
    }
}

fn usize_to_i128(value: usize) -> i128 {
    i128::try_from(value).unwrap_or(i128::MAX)
}

#[cfg(test)]
mod tests {
    use super::DiffSpec;

    #[test]
    fn parse_diff_spec_single_two_dot_and_three_dot() {
        assert_eq!(
            DiffSpec::parse("HEAD"),
            DiffSpec::WorkingTree {
                base: String::from("HEAD"),
            }
        );
        assert_eq!(
            DiffSpec::parse("main"),
            DiffSpec::WorkingTree {
                base: String::from("main"),
            }
        );
        assert_eq!(
            DiffSpec::parse("main..feature"),
            DiffSpec::TwoDot {
                base: String::from("main"),
                head: String::from("feature"),
            }
        );
        assert_eq!(
            DiffSpec::parse("main.."),
            DiffSpec::TwoDot {
                base: String::from("main"),
                head: String::from("HEAD"),
            }
        );
        assert_eq!(
            DiffSpec::parse("..feature"),
            DiffSpec::TwoDot {
                base: String::from("HEAD"),
                head: String::from("feature"),
            }
        );
        assert_eq!(
            DiffSpec::parse("main...feature"),
            DiffSpec::ThreeDot {
                base: String::from("main"),
                head: String::from("feature"),
            }
        );
        assert_eq!(
            DiffSpec::parse("main..."),
            DiffSpec::ThreeDot {
                base: String::from("main"),
                head: String::from("HEAD"),
            }
        );
        assert_eq!(
            DiffSpec::parse("...feature"),
            DiffSpec::ThreeDot {
                base: String::from("HEAD"),
                head: String::from("feature"),
            }
        );
    }
}
