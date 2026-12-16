use std::collections::BTreeSet;
use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::Mutex;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use ignore::DirEntry;
use ignore::WalkBuilder;
use ignore::WalkState;
use ignore::gitignore::Gitignore;
use ignore::overrides::Override;
use ignore::overrides::OverrideBuilder;
use rustc_hash::FxHashMap;

use crate::dupes::DuplicationConfig;
use crate::dupes::DuplicationMode;
use crate::error::Error;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSlug;
use crate::lang::LanguageSpec;
use crate::lang::is_ignored_bundle;
use crate::metrics::FileMetrics;
use crate::metrics::RepoReport;
use crate::metrics::TokenExtraction;
use crate::metrics::UninstalledPackHint;
use crate::metrics::analyze_bytes_in_registry;
use crate::pack::Catalog;

/// Whether a path names a file or a directory, for excludes that match only directories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    File,
    Directory,
}

/// Options controlling file discovery, glob overrides, and duplication thresholds.
#[derive(Debug, Clone)]
pub struct WalkOptions {
    languages: HashSet<LanguageSlug>,
    globs: Vec<String>,
    excludes: Vec<Gitignore>,
    duplication: DuplicationMode,
    threads: Option<NonZeroUsize>,
}

impl WalkOptions {
    #[must_use]
    pub const fn new(languages: HashSet<LanguageSlug>) -> Self {
        Self {
            languages,
            globs: Vec::new(),
            excludes: Vec::new(),
            duplication: DuplicationMode::Enabled(DuplicationConfig::new(
                crate::dupes::DEFAULT_MIN_TOKENS,
                crate::dupes::DEFAULT_MIN_LINES,
            )),
            threads: None,
        }
    }

    /// Attach ripgrep-style include/exclude globs (prefix with `!` to exclude).
    #[must_use]
    pub fn with_globs(mut self, globs: Vec<String>) -> Self {
        self.globs = globs;
        self
    }

    /// Skip paths matched by config `exclude` rules (see [`crate::config::Config::excludes`]).
    #[must_use]
    pub fn with_excludes(mut self, excludes: Vec<Gitignore>) -> Self {
        self.excludes = excludes;
        self
    }

    /// Whether a config `exclude` rule matches `path`, which must be absolute and canonical.
    #[must_use]
    pub fn is_excluded(&self, path: &Utf8Path, kind: PathKind) -> bool {
        is_excluded(&self.excludes, path.as_std_path(), kind)
    }

    pub(crate) fn excludes(&self) -> &[Gitignore] {
        &self.excludes
    }

    /// Walk directories with exactly `threads` workers, and detect duplicates on at most that
    /// many, instead of one per available core.
    #[must_use]
    pub const fn with_threads(mut self, threads: NonZeroUsize) -> Self {
        self.threads = Some(threads);
        self
    }

    /// Worker thread count set with [`Self::with_threads`]; `None` picks it from available cores.
    #[must_use]
    pub const fn threads(&self) -> Option<NonZeroUsize> {
        self.threads
    }

    /// Configure token/line thresholds for duplication detection.
    #[must_use]
    pub const fn with_duplication(mut self, duplication: DuplicationConfig) -> Self {
        self.duplication = DuplicationMode::Enabled(duplication);
        self
    }

    /// Skip per-file token extraction and cross-file duplication detection.
    #[must_use]
    pub const fn without_duplication(mut self) -> Self {
        self.duplication = DuplicationMode::Disabled;
        self
    }

    /// Worker count for a directory walk: `threads` when set, otherwise every available core.
    /// The `ignore` crate's own default stops at 12, leaving cores idle on larger machines.
    pub(crate) fn walker_threads(&self) -> usize {
        self.threads.map_or_else(
            || std::thread::available_parallelism().map_or(1, NonZeroUsize::get),
            NonZeroUsize::get,
        )
    }

    /// Active duplication detection mode.
    #[must_use]
    pub const fn duplication_mode(&self) -> DuplicationMode {
        match (self.duplication, self.threads) {
            (DuplicationMode::Enabled(config), Some(threads)) => {
                DuplicationMode::Enabled(config.with_threads(threads))
            }
            (mode, _) => mode,
        }
    }

    #[must_use]
    pub fn allows_slug(&self, slug: &LanguageSlug) -> bool {
        self.languages.is_empty() || self.languages.contains(slug)
    }

    #[must_use]
    pub fn has_language_filter(&self) -> bool {
        !self.languages.is_empty()
    }

    /// Build compiled `ignore::overrides::Override` rules rooted at `root`.
    pub fn build_overrides(&self, root: &Utf8Path) -> Result<Override, Error> {
        let mut builder = OverrideBuilder::new(root.as_std_path());
        for pattern in &self.globs {
            builder.add(pattern).map_err(|err| Error::InvalidOverride {
                pattern: pattern.clone(),
                source: err,
            })?;
        }
        builder.build().map_err(|err| Error::InvalidOverride {
            pattern: self.globs.join(", "),
            source: err,
        })
    }

    fn allows_language(&self, spec: &LanguageSpec) -> bool {
        self.allows_slug(spec.slug())
    }
}

fn is_excluded(excludes: &[Gitignore], path: &std::path::Path, kind: PathKind) -> bool {
    let is_dir = kind == PathKind::Directory;
    // `matched_path_or_any_parents` panics on paths outside the matcher's root.
    excludes.iter().any(|rules| {
        path.starts_with(rules.path())
            && rules.matched_path_or_any_parents(path, is_dir).is_ignore()
    })
}

/// Files skipped because their official language pack is not installed, counted per pack.
#[derive(Default)]
pub(crate) struct SkippedPackCounts(
    FxHashMap<&'static str, (&'static str, usize, BTreeSet<String>)>,
);

impl SkippedPackCounts {
    fn record(&mut self, pack: &'static str, display: &'static str, ext: String) {
        let entry = self
            .0
            .entry(pack)
            .or_insert_with(|| (display, 0, BTreeSet::new()));
        entry.1 += 1;
        entry.2.insert(ext);
    }

    fn merge(&mut self, other: Self) {
        for (pack, (display, count, exts)) in other.0 {
            let entry = self
                .0
                .entry(pack)
                .or_insert_with(|| (display, 0, BTreeSet::new()));
            entry.1 += count;
            entry.2.extend(exts);
        }
    }

    pub(crate) fn into_hints(self) -> Vec<UninstalledPackHint> {
        let mut hints: Vec<UninstalledPackHint> = self
            .0
            .into_iter()
            .map(|(pack, (display, files, exts))| {
                UninstalledPackHint::new(
                    pack.to_owned(),
                    display.to_owned(),
                    files,
                    exts.into_iter().collect(),
                )
            })
            .collect();
        hints.sort_by(|a, b| {
            b.files()
                .cmp(&a.files())
                .then_with(|| a.pack().cmp(b.pack()))
        });
        hints
    }
}

#[derive(Default)]
struct WalkAccumulator {
    results: Vec<Result<FileMetrics, Error>>,
    skipped: SkippedPackCounts,
}

/// Discover and analyze all supported source files under `paths` using parallel traversal.
pub fn analyze_paths(
    paths: &[Utf8PathBuf],
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<RepoReport, Error> {
    let collected: Mutex<WalkAccumulator> = Mutex::new(WalkAccumulator::default());

    for root in paths {
        if root.is_file() {
            let mut skipped = SkippedPackCounts::default();
            let result = try_analyze_file(root, root, registry, options, &mut skipped);
            let mut guard = collected
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(res) = result {
                guard.results.push(res);
            }
            guard.skipped.merge(skipped);
        } else {
            analyze_directory_parallel(root, registry, options, &collected)?;
        }
    }

    let accumulator = collected
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let mut seen: HashSet<Utf8PathBuf> = HashSet::new();
    let mut files = Vec::with_capacity(accumulator.results.len());
    for item in accumulator.results {
        let metrics = item?;
        if seen.insert(metrics.path().to_owned()) {
            files.push(metrics);
        }
    }

    let hints = accumulator.skipped.into_hints();
    Ok(
        RepoReport::from_files_with_mode(files, options.duplication_mode())
            .with_uninstalled_packs(hints),
    )
}

struct ThreadBatch<'a> {
    shared: &'a Mutex<WalkAccumulator>,
    local_results: Vec<Result<FileMetrics, Error>>,
    local_skipped: SkippedPackCounts,
}

impl<'a> ThreadBatch<'a> {
    fn new(shared: &'a Mutex<WalkAccumulator>) -> Self {
        Self {
            shared,
            local_results: Vec::new(),
            local_skipped: SkippedPackCounts::default(),
        }
    }

    /// Analyze one walk entry when it is a regular file with a UTF-8 path.
    fn analyze_entry(
        &mut self,
        entry_result: Result<DirEntry, ignore::Error>,
        root: &Utf8Path,
        registry: &LanguageRegistry,
        options: &WalkOptions,
    ) {
        let Ok(entry) = entry_result else {
            return;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            return;
        }
        let Ok(disk_path) = Utf8PathBuf::from_path_buf(entry.into_path()) else {
            return;
        };
        if let Some(res) =
            try_analyze_file(root, &disk_path, registry, options, &mut self.local_skipped)
        {
            self.local_results.push(res);
        }
    }
}

impl Drop for ThreadBatch<'_> {
    fn drop(&mut self) {
        if !self.local_results.is_empty() || !self.local_skipped.0.is_empty() {
            let mut guard = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.results.append(&mut self.local_results);
            let skipped = std::mem::take(&mut self.local_skipped);
            guard.skipped.merge(skipped);
        }
    }
}

fn analyze_directory_parallel(
    root: &Utf8Path,
    registry: &LanguageRegistry,
    options: &WalkOptions,
    collected: &Mutex<WalkAccumulator>,
) -> Result<(), Error> {
    let overrides = options.build_overrides(root)?;
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(true)
        .overrides(overrides)
        .threads(options.walker_threads());
    let canonical_root = std::fs::canonicalize(root).map_err(|err| Error::ReadFile {
        path: root.to_owned(),
        source: err,
    })?;
    // A path given on the command line is analyzed even when config excludes it.
    if !is_excluded(&options.excludes, &canonical_root, PathKind::Directory) {
        let walk_root = root.as_std_path().to_owned();
        let excludes = options.excludes.clone();
        builder.filter_entry(move |entry| {
            let rel = entry
                .path()
                .strip_prefix(&walk_root)
                .unwrap_or(entry.path());
            let kind = if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                PathKind::Directory
            } else {
                PathKind::File
            };
            !is_excluded(&excludes, &canonical_root.join(rel), kind)
        });
    }
    // With one thread, walk on the calling thread in file-name order: a single spawned worker
    // gains no parallelism, and its per-run thread setup and the filesystem's directory order
    // make peak memory vary from run to run and machine to machine.
    if options.threads() == Some(NonZeroUsize::MIN) {
        let mut batch = ThreadBatch::new(collected);
        for entry_result in builder.sort_by_file_name(Ord::cmp).build() {
            batch.analyze_entry(entry_result, root, registry, options);
        }
        return Ok(());
    }

    builder.build_parallel().run(|| {
        let mut batch = ThreadBatch::new(collected);
        Box::new(move |entry_result| {
            batch.analyze_entry(entry_result, root, registry, options);
            WalkState::Continue
        })
    });

    Ok(())
}

fn try_analyze_file(
    root: &Utf8Path,
    disk_path: &Utf8Path,
    registry: &LanguageRegistry,
    options: &WalkOptions,
    skipped: &mut SkippedPackCounts,
) -> Option<Result<FileMetrics, Error>> {
    if let Some(spec) = registry.for_path(disk_path) {
        if !options.allows_language(spec) {
            return None;
        }
        let display_path = display_relative_to(root, disk_path);
        let token_extraction = match options.duplication_mode() {
            DuplicationMode::Enabled(config) => TokenExtraction::Collect(config.normalization()),
            DuplicationMode::Disabled => TokenExtraction::Skip,
        };
        return Some(read_and_analyze(
            disk_path,
            &display_path,
            spec,
            token_extraction,
            registry,
        ));
    }

    record_uninstalled_pack(disk_path, options, skipped);
    None
}

/// Count `path`, which no active language matches, when an official pack would cover it.
/// With `--lang`, files in other languages are skipped on purpose and not counted.
pub(crate) fn record_uninstalled_pack(
    path: &Utf8Path,
    options: &WalkOptions,
    skipped: &mut SkippedPackCounts,
) {
    if options.has_language_filter() {
        return;
    }
    let Some(file_name) = path.file_name() else {
        return;
    };
    if is_ignored_bundle(file_name) {
        return;
    }
    let Some(ext) = path.extension() else {
        return;
    };
    let lower_ext = ext.to_ascii_lowercase();
    if let Some(pack) = Catalog::embedded().pack_for_extension(&lower_ext) {
        skipped.record(pack.name(), pack.display(), lower_ext);
    }
}

fn read_and_analyze(
    disk_path: &Utf8Path,
    display_path: &Utf8Path,
    spec: &LanguageSpec,
    token_extraction: TokenExtraction,
    registry: &LanguageRegistry,
) -> Result<FileMetrics, Error> {
    let bytes = std::fs::read(disk_path).map_err(|err| Error::ReadFile {
        path: display_path.to_owned(),
        source: err,
    })?;
    analyze_bytes_in_registry(display_path, spec, &bytes, token_extraction, Some(registry))
}

fn display_relative_to(root: &Utf8Path, path: &Utf8Path) -> Utf8PathBuf {
    if root.as_str() == "."
        && let Ok(stripped) = path.strip_prefix(".")
    {
        return stripped.to_owned();
    }
    clean_display_path(path)
}

fn clean_display_path(path: &Utf8Path) -> Utf8PathBuf {
    path.strip_prefix(".").unwrap_or(path).to_owned()
}
