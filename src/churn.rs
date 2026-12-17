use std::cmp::Ordering;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::error::Error;
use crate::git::canonical_utf8;
use crate::git::resolve_repo_context;
use crate::git::run_git_bytes;
use crate::lang::LanguageRegistry;
use crate::metrics::FileMetrics;
use crate::metrics::UninstalledPackHint;
use crate::walk::WalkOptions;
use crate::walk::analyze_paths;

/// Default git history window for `bp hotspots`.
pub const DEFAULT_CHURN_WINDOW: &str = "90d";

/// Transparent formula used to compute [`FileHotspot::hotspot_score`].
pub const HOTSPOT_SCORE_FORMULA: &str = "commits * max_cognitive";

/// Sort key for `bp hotspots`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotspotSort {
    Hotspot,
    Churn,
    Cognitive,
    Cyclomatic,
    Nesting,
    Lines,
}

/// Churn and complexity summary for a single source file.
///
/// `hotspot_score` is `commits * max_cognitive` (saturating on overflow) so frequently modified
/// files containing complex functions surface at the top.
#[derive(Debug, Clone, Serialize)]
pub struct FileHotspot {
    path: Utf8PathBuf,
    language: String,
    hotspot_score: u64,
    commits: u64,
    functions: usize,
    lines: usize,
    max_cognitive: u64,
    total_cognitive: u64,
    max_cyclomatic: u64,
    max_nesting: u64,
}

impl FileHotspot {
    #[must_use]
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }

    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Churn-weighted score: `commits * max_cognitive`.
    #[must_use]
    pub const fn hotspot_score(&self) -> u64 {
        self.hotspot_score
    }

    /// Number of git commits touching this file within the requested `--since` window.
    #[must_use]
    pub const fn commits(&self) -> u64 {
        self.commits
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
    pub const fn max_cognitive(&self) -> u64 {
        self.max_cognitive
    }

    #[must_use]
    pub const fn total_cognitive(&self) -> u64 {
        self.total_cognitive
    }

    #[must_use]
    pub const fn max_cyclomatic(&self) -> u64 {
        self.max_cyclomatic
    }

    #[must_use]
    pub const fn max_nesting(&self) -> u64 {
        self.max_nesting
    }

    /// Compare two files descending by `sort`, breaking ties deterministically.
    #[must_use]
    pub fn cmp_by_desc(&self, other: &Self, sort: HotspotSort) -> Ordering {
        let primary = match sort {
            HotspotSort::Hotspot => other.hotspot_score.cmp(&self.hotspot_score),
            HotspotSort::Churn => other.commits.cmp(&self.commits),
            HotspotSort::Cognitive => other.max_cognitive.cmp(&self.max_cognitive),
            HotspotSort::Cyclomatic => other.max_cyclomatic.cmp(&self.max_cyclomatic),
            HotspotSort::Nesting => other.max_nesting.cmp(&self.max_nesting),
            HotspotSort::Lines => other.lines.cmp(&self.lines),
        };
        primary
            .then_with(|| other.hotspot_score.cmp(&self.hotspot_score))
            .then_with(|| other.commits.cmp(&self.commits))
            .then_with(|| other.max_cognitive.cmp(&self.max_cognitive))
            .then_with(|| other.total_cognitive.cmp(&self.total_cognitive))
            .then_with(|| self.path.cmp(&other.path))
    }
}

/// Churn-weighted complexity hotspot report across analyzed files.
#[derive(Debug, Clone, Serialize)]
pub struct HotspotsReport {
    since: String,
    git_since: String,
    files: usize,
    hotspots: Vec<FileHotspot>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    uninstalled_packs: Vec<UninstalledPackHint>,
}

impl HotspotsReport {
    /// Window label passed by the caller (e.g. `"90d"` or `"2025-01-01"`).
    #[must_use]
    pub fn since(&self) -> &str {
        &self.since
    }

    /// Expanded `--since` expression passed to `git log` (e.g. `"90 days ago"`).
    #[must_use]
    pub fn git_since(&self) -> &str {
        &self.git_since
    }

    /// Total number of analyzed source files.
    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    /// All analyzed files with their churn and complexity metrics.
    #[must_use]
    pub fn hotspots(&self) -> &[FileHotspot] {
        &self.hotspots
    }

    /// Files skipped because their official language packs are not installed, counted per pack.
    #[must_use]
    pub fn uninstalled_packs(&self) -> &[UninstalledPackHint] {
        &self.uninstalled_packs
    }

    /// Return files sorted descending by `sort`.
    #[must_use]
    pub fn sorted_hotspots(&self, sort: HotspotSort) -> Vec<&FileHotspot> {
        let mut list: Vec<&FileHotspot> = self.hotspots.iter().collect();
        list.sort_by(|a, b| a.cmp_by_desc(b, sort));
        list
    }
}

/// Expand compact duration shorthand (`30d`, `2w`, `6m`, `1y`) into a `git log --since` string.
///
/// Any other string (such as `"90 days ago"` or `"2025-01-01"`) is returned trimmed as-is.
#[must_use]
pub fn expand_since_window(window: &str) -> String {
    let trimmed = window.trim();
    if trimmed.is_empty() {
        return String::from("90 days ago");
    }

    let Some((&suffix, prefix)) = trimmed.as_bytes().split_last() else {
        return trimmed.to_owned();
    };
    let (singular, plural) = match suffix.to_ascii_lowercase() {
        b'd' => ("day", "days"),
        b'w' => ("week", "weeks"),
        b'm' => ("month", "months"),
        b'y' => ("year", "years"),
        _ => return trimmed.to_owned(),
    };
    let Some(count) = std::str::from_utf8(prefix)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return trimmed.to_owned();
    };
    let word = if count == 1 { singular } else { plural };
    format!("{count} {word} ago")
}

/// Compute churn-weighted complexity hotspots across `paths` using git history since `since`.
pub fn analyze_hotspots(
    paths: &[Utf8PathBuf],
    since: &str,
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<HotspotsReport, Error> {
    let (repo_root, pathspecs) = resolve_repo_context(paths)?;

    let since_trimmed = since.trim();
    let since_label = if since_trimmed.is_empty() {
        DEFAULT_CHURN_WINDOW.to_owned()
    } else {
        since_trimmed.to_owned()
    };
    let git_since = expand_since_window(&since_label);

    let churn = collect_file_churn(&repo_root, &git_since, &pathspecs)?;
    let light_options = options.clone().without_duplication();
    let repo_report = analyze_paths(paths, registry, &light_options)?;

    let cwd = std::env::current_dir().map_err(Error::GitIo)?;
    let cwd_utf8 = Utf8PathBuf::from_path_buf(cwd).unwrap_or_else(|_| Utf8PathBuf::from("."));
    let canonical_root = canonical_utf8(&repo_root);

    let mut hotspots: Vec<FileHotspot> = repo_report
        .file_metrics()
        .iter()
        .map(|file| {
            let rel_path = normalize_repo_path(file.path(), &cwd_utf8, &repo_root, &canonical_root);
            let commits = churn.get(&rel_path).copied().unwrap_or(0);
            build_file_hotspot(rel_path, file, commits)
        })
        .collect();
    hotspots.sort_by(|a, b| a.cmp_by_desc(b, HotspotSort::Hotspot));

    Ok(HotspotsReport {
        since: since_label,
        git_since,
        files: hotspots.len(),
        hotspots,
        uninstalled_packs: repo_report.uninstalled_packs().to_vec(),
    })
}

/// Count per-file git commit touches since `git_since` in a single `git log` invocation.
pub fn collect_file_churn(
    repo_root: &Utf8Path,
    git_since: &str,
    pathspecs: &[String],
) -> Result<FxHashMap<Utf8PathBuf, u64>, Error> {
    let since_arg = format!("--since={git_since}");
    let mut args = vec![
        String::from("log"),
        String::from("--format=format:"),
        String::from("--name-only"),
        String::from("-z"),
        since_arg,
        String::from("--"),
    ];
    args.extend(pathspecs.iter().cloned());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = run_git_bytes(repo_root, &arg_refs)?;

    Ok(count_churn_from_log_z(&stdout))
}

fn count_churn_from_log_z(stdout: &[u8]) -> FxHashMap<Utf8PathBuf, u64> {
    let mut counts: FxHashMap<Utf8PathBuf, u64> = FxHashMap::default();
    for slice in stdout.split(|&byte| byte == 0) {
        if slice.is_empty() {
            continue;
        }
        if let Ok(rel_str) = std::str::from_utf8(slice) {
            let path = Utf8PathBuf::from(rel_str);
            let entry = counts.entry(path).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }
    counts
}

fn normalize_repo_path(
    file_path: &Utf8Path,
    cwd: &Utf8Path,
    repo_root: &Utf8Path,
    canonical_root: &Utf8Path,
) -> Utf8PathBuf {
    let abs = if file_path.is_absolute() {
        file_path.to_owned()
    } else {
        cwd.join(file_path)
    };
    let canonical = canonical_utf8(&abs);
    let rel = canonical
        .strip_prefix(canonical_root)
        .ok()
        .or_else(|| canonical.strip_prefix(repo_root).ok())
        .unwrap_or(file_path);
    Utf8PathBuf::from(rel.as_str().replace('\\', "/"))
}

fn build_file_hotspot(path: Utf8PathBuf, file: &FileMetrics, commits: u64) -> FileHotspot {
    let mut total_cognitive = 0u64;
    let mut max_cognitive = 0u64;
    let mut max_cyclomatic = 0u64;
    let mut max_nesting = 0u64;

    for func in file.functions() {
        let metrics = func.metrics();
        total_cognitive = total_cognitive.saturating_add(metrics.cognitive());
        max_cognitive = max_cognitive.max(metrics.cognitive());
        max_cyclomatic = max_cyclomatic.max(metrics.cyclomatic());
        max_nesting = max_nesting.max(metrics.nesting());
    }

    FileHotspot {
        path,
        language: file.language().to_owned(),
        hotspot_score: commits.saturating_mul(max_cognitive),
        commits,
        functions: file.functions().len(),
        lines: file.lines(),
        max_cognitive,
        total_cognitive,
        max_cyclomatic,
        max_nesting,
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use super::count_churn_from_log_z;
    use super::expand_since_window;

    #[test]
    fn expand_since_window_handles_shorthand_and_passthrough() {
        assert_eq!(expand_since_window("90d"), "90 days ago");
        assert_eq!(expand_since_window("1d"), "1 day ago");
        assert_eq!(expand_since_window("2w"), "2 weeks ago");
        assert_eq!(expand_since_window("6m"), "6 months ago");
        assert_eq!(expand_since_window("1y"), "1 year ago");
        assert_eq!(expand_since_window("3Y"), "3 years ago");
        assert_eq!(expand_since_window("2025-01-01"), "2025-01-01");
        assert_eq!(expand_since_window("90 days ago"), "90 days ago");
        assert_eq!(expand_since_window(""), "90 days ago");
    }

    #[test]
    fn count_churn_counts_nul_separated_entries() {
        let raw = b"src/a.rs\0src/b.rs\0\0src/a.rs\0\0src/c.rs\0";
        let counts = count_churn_from_log_z(raw);
        assert_eq!(counts.get(&Utf8PathBuf::from("src/a.rs")), Some(&2));
        assert_eq!(counts.get(&Utf8PathBuf::from("src/b.rs")), Some(&1));
        assert_eq!(counts.get(&Utf8PathBuf::from("src/c.rs")), Some(&1));
    }
}
