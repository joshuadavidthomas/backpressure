use std::collections::HashSet;

use camino::{Utf8Path, Utf8PathBuf};
use ignore::WalkBuilder;
use rayon::prelude::*;

use crate::error::Error;
use crate::lang::{LanguageRegistry, LanguageSpec};
use crate::metrics::{FileMetrics, RepoReport, TestInclusion, analyze_source};

/// Options controlling file discovery and filtering.
#[derive(Debug, Clone)]
pub struct WalkOptions {
    languages: HashSet<String>,
    tests: TestInclusion,
}

impl WalkOptions {
    #[must_use]
    pub const fn new(languages: HashSet<String>, tests: TestInclusion) -> Self {
        Self { languages, tests }
    }

    #[must_use]
    pub const fn tests(&self) -> TestInclusion {
        self.tests
    }

    #[must_use]
    pub fn allows_slug(&self, slug: &str) -> bool {
        self.languages.is_empty() || self.languages.contains(slug)
    }

    fn allows_language(&self, spec: &LanguageSpec) -> bool {
        self.allows_slug(spec.slug())
    }
}

struct DiscoveredFile<'a> {
    disk_path: Utf8PathBuf,
    display_path: Utf8PathBuf,
    spec: &'a LanguageSpec,
}

/// Discover and analyze all supported source files under `paths` in parallel.
pub fn analyze_paths(
    paths: &[Utf8PathBuf],
    registry: &LanguageRegistry,
    options: &WalkOptions,
) -> Result<RepoReport, Error> {
    let targets = discover_files(paths, registry, options);

    let file_metrics: Result<Vec<FileMetrics>, Error> = targets
        .par_iter()
        .map(|target| {
            let source =
                std::fs::read_to_string(&target.disk_path).map_err(|err| Error::ReadFile {
                    path: target.display_path.clone(),
                    source: err,
                })?;
            analyze_source(&target.display_path, target.spec, &source)
        })
        .collect();

    Ok(RepoReport::from_files(file_metrics?, options.tests()))
}

fn discover_files<'a>(
    paths: &[Utf8PathBuf],
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
) -> Vec<DiscoveredFile<'a>> {
    let mut seen: HashSet<Utf8PathBuf> = HashSet::new();
    let mut files: Vec<DiscoveredFile<'a>> = Vec::new();

    for root in paths {
        if root.is_file() {
            push_if_matched(root, root, registry, options, &mut seen, &mut files);
        } else {
            discover_directory(root, registry, options, &mut seen, &mut files);
        }
    }

    files.sort_by(|a, b| a.display_path.cmp(&b.display_path));
    files
}

fn discover_directory<'a>(
    root: &Utf8Path,
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
    seen: &mut HashSet<Utf8PathBuf>,
    files: &mut Vec<DiscoveredFile<'a>>,
) {
    let walker = WalkBuilder::new(root).standard_filters(true).build();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Ok(disk_path) = Utf8PathBuf::from_path_buf(entry.into_path()) else {
            continue;
        };
        push_if_matched(root, &disk_path, registry, options, seen, files);
    }
}

fn push_if_matched<'a>(
    root: &Utf8Path,
    disk_path: &Utf8Path,
    registry: &'a LanguageRegistry,
    options: &WalkOptions,
    seen: &mut HashSet<Utf8PathBuf>,
    files: &mut Vec<DiscoveredFile<'a>>,
) {
    let Some(spec) = registry.for_path(disk_path) else {
        return;
    };
    if !options.allows_language(spec) {
        return;
    }
    let display_path = display_relative_to(root, disk_path);
    if seen.insert(display_path.clone()) {
        files.push(DiscoveredFile {
            disk_path: disk_path.to_owned(),
            display_path,
            spec,
        });
    }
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
