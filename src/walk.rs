use std::collections::HashSet;
use std::sync::Mutex;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use ignore::WalkBuilder;
use ignore::WalkState;
use ignore::overrides::Override;
use ignore::overrides::OverrideBuilder;

use crate::error::Error;
use crate::lang::LanguageRegistry;
use crate::lang::LanguageSpec;
use crate::metrics::FileMetrics;
use crate::metrics::RepoReport;
use crate::metrics::TestInclusion;
use crate::metrics::analyze_bytes;

/// Options controlling file discovery, glob overrides, and test filtering.
#[derive(Debug, Clone)]
pub struct WalkOptions {
    languages: HashSet<String>,
    globs: Vec<String>,
    tests: TestInclusion,
}

impl WalkOptions {
    #[must_use]
    pub const fn new(languages: HashSet<String>, tests: TestInclusion) -> Self {
        Self {
            languages,
            globs: Vec::new(),
            tests,
        }
    }

    /// Attach ripgrep-style include/exclude globs (prefix with `!` to exclude).
    #[must_use]
    pub fn with_globs(mut self, globs: Vec<String>) -> Self {
        self.globs = globs;
        self
    }

    #[must_use]
    pub const fn tests(&self) -> TestInclusion {
        self.tests
    }

    #[must_use]
    pub fn allows_slug(&self, slug: &str) -> bool {
        self.languages.is_empty() || self.languages.contains(slug)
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

/// Discover and analyze all supported source files under `paths` using parallel traversal.
pub fn analyze_paths(
    paths: &[Utf8PathBuf],
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<RepoReport, Error> {
    let collected: Mutex<Vec<Result<FileMetrics, Error>>> = Mutex::new(Vec::new());

    for root in paths {
        if root.is_file() {
            if let Some(res) = try_analyze_file(root, root, registry, options) {
                collected
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(res);
            }
        } else {
            analyze_directory_parallel(root, registry, options, &collected)?;
        }
    }

    let raw_results = collected
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let mut seen: HashSet<Utf8PathBuf> = HashSet::new();
    let mut files = Vec::with_capacity(raw_results.len());
    for item in raw_results {
        let metrics = item?;
        if seen.insert(metrics.path().to_owned()) {
            files.push(metrics);
        }
    }

    Ok(RepoReport::from_files(files, options.tests()))
}

struct ThreadBatch<'a> {
    shared: &'a Mutex<Vec<Result<FileMetrics, Error>>>,
    local: Vec<Result<FileMetrics, Error>>,
}

impl Drop for ThreadBatch<'_> {
    fn drop(&mut self) {
        if !self.local.is_empty() {
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .append(&mut self.local);
        }
    }
}

fn analyze_directory_parallel(
    root: &Utf8Path,
    registry: &LanguageRegistry,
    options: &WalkOptions,
    collected: &Mutex<Vec<Result<FileMetrics, Error>>>,
) -> Result<(), Error> {
    let overrides = options.build_overrides(root)?;
    let walker = WalkBuilder::new(root)
        .standard_filters(true)
        .overrides(overrides)
        .build_parallel();

    walker.run(|| {
        let mut batch = ThreadBatch {
            shared: collected,
            local: Vec::new(),
        };
        Box::new(move |entry_result| {
            let Ok(entry) = entry_result else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                return WalkState::Continue;
            }
            let Ok(disk_path) = Utf8PathBuf::from_path_buf(entry.into_path()) else {
                return WalkState::Continue;
            };
            if let Some(res) = try_analyze_file(root, &disk_path, registry, options) {
                batch.local.push(res);
            }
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
) -> Option<Result<FileMetrics, Error>> {
    let spec = registry.for_path(disk_path)?;
    if !options.allows_language(spec) {
        return None;
    }
    let display_path = display_relative_to(root, disk_path);
    Some(read_and_analyze(disk_path, &display_path, spec))
}

fn read_and_analyze(
    disk_path: &Utf8Path,
    display_path: &Utf8Path,
    spec: &LanguageSpec,
) -> Result<FileMetrics, Error> {
    let bytes = std::fs::read(disk_path).map_err(|err| Error::ReadFile {
        path: display_path.to_owned(),
        source: err,
    })?;
    analyze_bytes(display_path, spec, &bytes)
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
