use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::process::Command;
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
use crate::dupes::detect_duplicates;
use crate::dupes::filter_diff_duplicates;
use crate::error::Error;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::metrics::FileMetrics;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::TokenExtraction;
use crate::metrics::analyze_bytes_with_tokens;
use crate::metrics::extract_file_tokens;
use crate::metrics::find_enclosing_function;
use crate::metrics::serialize_npath;
use crate::walk::PathKind;
use crate::walk::WalkOptions;

/// Snapshot of a single function's metrics on one side of a diff.
#[derive(Debug, Clone, Serialize)]
pub struct MetricSnapshot {
    line: usize,
    lines: usize,
    cognitive: u64,
    cyclomatic: u64,
    nesting: u64,
    #[serde(serialize_with = "serialize_npath")]
    npath: BigUint,
    exits: u64,
}

impl MetricSnapshot {
    fn from_function(func: &FunctionMetrics) -> Self {
        Self {
            line: func.line(),
            lines: func.lines(),
            cognitive: func.cognitive(),
            cyclomatic: func.cyclomatic(),
            nesting: func.nesting(),
            npath: func.npath().clone(),
            exits: func.exits(),
        }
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

/// Full before/after complexity and duplication diff report against a git ref.
#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    base_ref: String,
    #[serde(skip)]
    repo_root: Utf8PathBuf,
    summary: DiffSummary,
    functions: Vec<FunctionDiff>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    duplicates: Vec<DuplicateCluster>,
}

impl DiffReport {
    #[must_use]
    pub fn base_ref(&self) -> &str {
        &self.base_ref
    }

    #[must_use]
    pub fn repo_root(&self) -> &Utf8Path {
        &self.repo_root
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

/// Compute per-function complexity deltas between git `base_ref` and the current working tree.
pub fn analyze_diff(
    paths: &[Utf8PathBuf],
    base_ref: &str,
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<DiffReport, Error> {
    let probe = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), Utf8PathBuf::as_path);
    let repo_root = resolve_repo_root(probe)?;
    let pathspecs = build_pathspecs(&repo_root, paths)?;

    let changed_files = collect_changed_files(&repo_root, base_ref, &pathspecs, registry, options)?;

    let token_extraction = match options.duplication_mode() {
        DuplicationMode::Enabled(config) => TokenExtraction::Collect(config.normalization()),
        DuplicationMode::Disabled => TokenExtraction::Skip,
    };
    let diff_files = || -> Result<Vec<FileDiffResult>, Error> {
        changed_files
            .par_iter()
            .map(|entry| diff_single_file(&repo_root, base_ref, entry, token_extraction))
            .collect()
    };
    let per_file = match options.threads() {
        Some(threads) => rayon::ThreadPoolBuilder::new()
            .num_threads(threads.get())
            .build()
            .map_err(|source| Error::ThreadPool {
                threads: threads.get(),
                source,
            })?
            .install(diff_files),
        None => diff_files(),
    };

    let mut all_diffs = Vec::new();
    let mut files_with_changes = 0usize;
    let mut before_files = Vec::new();
    let mut after_files = Vec::new();
    let mut before_lines = 0usize;
    let mut after_lines = 0usize;

    for result in per_file? {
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
            base_ref,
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
        base_ref: base_ref.to_owned(),
        repo_root,
        summary,
        functions: all_diffs,
        duplicates,
    })
}

fn resolve_repo_root(probe: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    let dir = if probe.is_file() {
        probe.parent().unwrap_or_else(|| Utf8Path::new("."))
    } else {
        probe
    };
    let output = run_git(dir, &["rev-parse", "--show-toplevel"])?;
    let trimmed = output.trim();
    Ok(Utf8PathBuf::from(trimmed))
}

fn build_pathspecs(repo_root: &Utf8Path, paths: &[Utf8PathBuf]) -> Result<Vec<String>, Error> {
    let cwd = std::env::current_dir().map_err(Error::GitIo)?;
    let cwd_utf8 = Utf8PathBuf::from_path_buf(cwd).unwrap_or_else(|_| Utf8PathBuf::from("."));
    let canonical_root = std::fs::canonicalize(repo_root.as_std_path())
        .ok()
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .unwrap_or_else(|| repo_root.to_owned());

    let mut specs = Vec::new();
    for path in paths {
        let abs = if path.is_absolute() {
            path.clone()
        } else {
            cwd_utf8.join(path)
        };
        let canonical = std::fs::canonicalize(abs.as_std_path())
            .ok()
            .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
            .unwrap_or(abs);

        if let Ok(rel) = canonical.strip_prefix(&canonical_root)
            && !rel.as_str().is_empty()
        {
            specs.push(rel.to_string());
        }
    }
    Ok(specs)
}

fn collect_changed_files<'a>(
    repo_root: &Utf8Path,
    base_ref: &str,
    pathspecs: &[String],
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
) -> Result<Vec<ChangedFile<'a>>, Error> {
    let mut by_path: BTreeMap<Utf8PathBuf, FileChangeKind> = BTreeMap::new();

    let mut diff_args = vec![
        String::from("diff"),
        String::from("--name-status"),
        String::from("--no-renames"),
        base_ref.to_owned(),
        // Always separate so git rejects a base ref that is really a path (`bp diff src`).
        String::from("--"),
    ];
    diff_args.extend(pathspecs.iter().cloned());
    let diff_refs: Vec<&str> = diff_args.iter().map(String::as_str).collect();
    let diff_out = run_git(repo_root, &diff_refs)?;

    for line in diff_out.lines() {
        let Some((status_raw, rel_raw)) = line.split_once('\t') else {
            continue;
        };
        let kind = match status_raw.chars().next() {
            Some('A') => FileChangeKind::Added,
            Some('D') => FileChangeKind::Deleted,
            Some('M' | 'T' | 'U') => FileChangeKind::Modified,
            _ => continue,
        };
        by_path.insert(Utf8PathBuf::from(rel_raw), kind);
    }

    let mut untracked_args = vec![
        String::from("ls-files"),
        String::from("--others"),
        String::from("--exclude-standard"),
    ];
    if !pathspecs.is_empty() {
        untracked_args.push(String::from("--"));
        untracked_args.extend(pathspecs.iter().cloned());
    }
    let untracked_refs: Vec<&str> = untracked_args.iter().map(String::as_str).collect();
    let untracked_out = run_git(repo_root, &untracked_refs)?;
    for line in untracked_out.lines() {
        if !line.trim().is_empty() {
            by_path
                .entry(Utf8PathBuf::from(line.trim()))
                .or_insert(FileChangeKind::Added);
        }
    }

    select_changed_files(repo_root, pathspecs, by_path, registry, options)
}

/// Keep the changed files `bp diff` compares: those with an active language that no
/// `--lang`, `--glob`/`--exclude`, or config `exclude` rule filters out.
fn select_changed_files<'a>(
    repo_root: &Utf8Path,
    pathspecs: &[String],
    by_path: BTreeMap<Utf8PathBuf, FileChangeKind>,
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
) -> Result<Vec<ChangedFile<'a>>, Error> {
    let overrides = options.build_overrides(repo_root)?;
    let canonical_root = std::fs::canonicalize(repo_root.as_std_path())
        .ok()
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .unwrap_or_else(|| repo_root.to_owned());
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
    let config_excluded = |rel_path: &Utf8Path| {
        let abs_path = canonical_root.join(rel_path);
        options.is_excluded(&abs_path, PathKind::File)
            && !explicit_excluded
                .iter()
                .any(|explicit| abs_path.starts_with(explicit))
    };

    let files = by_path
        .into_iter()
        .filter(|(rel_path, _)| {
            let is_dir = false;
            !overrides
                .matched(rel_path.as_std_path(), is_dir)
                .is_ignore()
                && !config_excluded(rel_path)
        })
        .filter_map(|(rel_path, kind)| {
            let spec = registry.for_path(&rel_path)?;
            options.allows_slug(spec.slug()).then_some(ChangedFile {
                rel_path,
                kind,
                spec,
            })
        })
        .collect();
    Ok(files)
}

struct FileDiffResult {
    diffs: Vec<FunctionDiff>,
    before: Option<FileMetrics>,
    after: Option<FileMetrics>,
}

fn diff_single_file(
    repo_root: &Utf8Path,
    base_ref: &str,
    entry: &ChangedFile<'_>,
    token_extraction: TokenExtraction,
) -> Result<FileDiffResult, Error> {
    let before = match entry.kind {
        FileChangeKind::Added => None,
        FileChangeKind::Modified | FileChangeKind::Deleted => {
            let spec_arg = format!("{base_ref}:{}", entry.rel_path);
            let source = run_git_bytes(repo_root, &["show", &spec_arg])?;
            Some(analyze_bytes_with_tokens(
                &entry.rel_path,
                entry.spec,
                &source,
                token_extraction,
            )?)
        }
    };

    let after = match entry.kind {
        FileChangeKind::Deleted => None,
        FileChangeKind::Added | FileChangeKind::Modified => {
            let disk_path = repo_root.join(&entry.rel_path);
            let source = std::fs::read(&disk_path).map_err(|err| Error::ReadFile {
                path: entry.rel_path.clone(),
                source: err,
            })?;
            Some(analyze_bytes_with_tokens(
                &entry.rel_path,
                entry.spec,
                &source,
                token_extraction,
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

struct UntouchedFileTokens {
    path: Arc<Utf8Path>,
    language: Arc<str>,
    language_display: Arc<str>,
    tokens: Vec<SourceToken>,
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
        self.tokens.last().map_or(0, SourceToken::end_line)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Diff duplication helper combining before/after files, untouched repo files, and git hunks."
)]
fn compute_diff_duplicates(
    repo_root: &Utf8Path,
    base_ref: &str,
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

    let changed_lines = collect_changed_lines(repo_root, base_ref, pathspecs, changed_files)?;
    let after_changed_inputs: Vec<FileTokenInput<'_>> =
        after_files.iter().map(FileMetrics::token_input).collect();
    let window_filter = DiffWindowFilter::build(&after_changed_inputs, &changed_lines, config);
    if window_filter.is_empty() {
        return Ok(Vec::new());
    }

    let untouched = collect_matching_untouched_files(
        repo_root,
        changed_files,
        registry,
        options,
        &window_filter,
        config.normalization(),
    )?;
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
    attach_diff_duplicate_functions(&mut introduced, after_files, repo_root, registry);
    Ok(introduced)
}

fn attach_diff_duplicate_functions(
    clusters: &mut [DuplicateCluster],
    after_files: &[FileMetrics],
    repo_root: &Utf8Path,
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
            .or_insert_with(|| load_untouched_functions(repo_root, path, registry));
        find_enclosing_function(funcs, start_line).map(str::to_owned)
    };

    for cluster in clusters {
        cluster.attach_functions(&mut resolve);
    }
}

fn load_untouched_functions(
    repo_root: &Utf8Path,
    rel_path: &Utf8Path,
    registry: &LanguageRegistry,
) -> Vec<FunctionMetrics> {
    let Some(spec) = registry.for_path(rel_path) else {
        return Vec::new();
    };
    let disk_path = repo_root.join(rel_path);
    let Ok(bytes) = std::fs::read(&disk_path) else {
        return Vec::new();
    };
    match analyze_bytes_with_tokens(rel_path, spec, &bytes, TokenExtraction::Skip) {
        Ok(metrics) => metrics.functions().to_vec(),
        Err(_) => Vec::new(),
    }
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
        .threads(options.threads().map_or(0, NonZeroUsize::get));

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
    match scan_untouched_file(&disk_path, rel_path, spec, window_filter, normalization) {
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
    window_filter: &DiffWindowFilter,
    normalization: TokenNormalization,
) -> Result<Option<UntouchedFileTokens>, Error> {
    let bytes = std::fs::read(disk_path).map_err(|err| Error::ReadFile {
        path: rel_path.to_owned(),
        source: err,
    })?;
    let tokens = extract_file_tokens(rel_path, spec, &bytes, normalization)?;
    if !window_filter.matches_tokens(spec.slug().as_str(), &tokens) {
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
    base_ref: &str,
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
        String::from("diff"),
        String::from("-U0"),
        String::from("--no-renames"),
        base_ref.to_owned(),
        String::from("--"),
    ];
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
    FunctionDiff {
        name: after.name().to_owned(),
        file: after.file().to_owned(),
        language: after.language().to_owned(),
        change: FunctionChange::Added {
            after: MetricSnapshot::from_function(after),
        },
        cognitive_delta: i128::from(after.cognitive()),
        cyclomatic_delta: i128::from(after.cyclomatic()),
        nesting_delta: i128::from(after.nesting()),
        exits_delta: i128::from(after.exits()),
        lines_delta: usize_to_i128(after.lines()),
    }
}

fn build_removed_diff(before: &FunctionMetrics) -> FunctionDiff {
    FunctionDiff {
        name: before.name().to_owned(),
        file: before.file().to_owned(),
        language: before.language().to_owned(),
        change: FunctionChange::Removed {
            before: MetricSnapshot::from_function(before),
        },
        cognitive_delta: -i128::from(before.cognitive()),
        cyclomatic_delta: -i128::from(before.cyclomatic()),
        nesting_delta: -i128::from(before.nesting()),
        exits_delta: -i128::from(before.exits()),
        lines_delta: -usize_to_i128(before.lines()),
    }
}

fn build_changed_diff(before: &FunctionMetrics, after: &FunctionMetrics) -> Option<FunctionDiff> {
    let cog = i128::from(after.cognitive()) - i128::from(before.cognitive());
    let cyc = i128::from(after.cyclomatic()) - i128::from(before.cyclomatic());
    let nest = i128::from(after.nesting()) - i128::from(before.nesting());
    let exits = i128::from(after.exits()) - i128::from(before.exits());
    let lines = usize_to_i128(after.lines()) - usize_to_i128(before.lines());
    let npath_changed = before.npath() != after.npath();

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
    let before = diff.change.before().map_or(&zero, MetricSnapshot::npath);
    let after = diff.change.after().map_or(&zero, MetricSnapshot::npath);

    match after.cmp(before) {
        Ordering::Greater => (1, after - before),
        Ordering::Equal => (0, BigUint::ZERO),
        Ordering::Less => (-1, before - after),
    }
}

fn run_git_bytes(dir: &Utf8Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir.as_std_path())
        .args(args)
        .output()
        .map_err(Error::GitIo)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(Error::GitCommand {
            command: format!("git {}", args.join(" ")),
            detail: stderr,
        });
    }

    Ok(output.stdout)
}

fn run_git(dir: &Utf8Path, args: &[&str]) -> Result<String, Error> {
    let stdout = run_git_bytes(dir, args)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn usize_to_i128(value: usize) -> i128 {
    i128::try_from(value).unwrap_or(i128::MAX)
}
