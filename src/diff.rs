use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::process::Command;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use num_bigint::BigUint;
use rayon::prelude::*;
use serde::Serialize;
use serde::Serializer;
use serde::ser::SerializeStruct;

use crate::error::Error;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::metrics::FunctionKind;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::TestInclusion;
use crate::metrics::analyze_bytes;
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

/// Full before/after complexity diff report against a git ref.
#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    base_ref: String,
    summary: DiffSummary,
    functions: Vec<FunctionDiff>,
}

impl DiffReport {
    #[must_use]
    pub fn base_ref(&self) -> &str {
        &self.base_ref
    }

    #[must_use]
    pub const fn summary(&self) -> &DiffSummary {
        &self.summary
    }

    #[must_use]
    pub fn functions(&self) -> &[FunctionDiff] {
        &self.functions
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

    let diff_files = || -> Result<Vec<Vec<FunctionDiff>>, Error> {
        changed_files
            .par_iter()
            .map(|entry| diff_single_file(&repo_root, base_ref, entry, options.tests()))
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
    for file_diffs in per_file? {
        if !file_diffs.is_empty() {
            files_with_changes += 1;
            all_diffs.extend(file_diffs);
        }
    }

    let summary = summarize_diffs(files_with_changes, &all_diffs);
    Ok(DiffReport {
        base_ref: base_ref.to_owned(),
        summary,
        functions: all_diffs,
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

fn diff_single_file(
    repo_root: &Utf8Path,
    base_ref: &str,
    entry: &ChangedFile<'_>,
    tests: TestInclusion,
) -> Result<Vec<FunctionDiff>, Error> {
    let before_funcs = match entry.kind {
        FileChangeKind::Added => Vec::new(),
        FileChangeKind::Modified | FileChangeKind::Deleted => {
            let spec_arg = format!("{base_ref}:{}", entry.rel_path);
            let source = run_git_bytes(repo_root, &["show", &spec_arg])?;
            let metrics = analyze_bytes(&entry.rel_path, entry.spec, &source)?;
            filter_functions(metrics.functions(), tests)
        }
    };

    let after_funcs = match entry.kind {
        FileChangeKind::Deleted => Vec::new(),
        FileChangeKind::Added | FileChangeKind::Modified => {
            let disk_path = repo_root.join(&entry.rel_path);
            let source = std::fs::read(&disk_path).map_err(|err| Error::ReadFile {
                path: entry.rel_path.clone(),
                source: err,
            })?;
            let metrics = analyze_bytes(&entry.rel_path, entry.spec, &source)?;
            filter_functions(metrics.functions(), tests)
        }
    };

    Ok(match_function_diffs(&before_funcs, &after_funcs))
}

fn filter_functions(funcs: &[FunctionMetrics], tests: TestInclusion) -> Vec<FunctionMetrics> {
    funcs
        .iter()
        .filter(|func| match (func.kind(), tests) {
            (FunctionKind::Production, _) | (FunctionKind::Test, TestInclusion::Include) => true,
            (FunctionKind::Test, TestInclusion::Exclude) => false,
        })
        .cloned()
        .collect()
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
