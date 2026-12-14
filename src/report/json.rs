use std::io::Write;

use serde::Serialize;

use crate::dupes::DuplicateCluster;
use crate::error::Error;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricSummary;
use crate::metrics::RepoReport;
use crate::metrics::UninstalledPackHint;

use super::DuplicateLayout;
use super::RenderOptions;
use super::ViewMode;
use super::dirs::DirRow;
use super::dirs::build_dir_rows;
use super::duplicates::DuplicateFileRow;
use super::duplicates::build_duplicate_file_rows;
use super::files::FileRow;
use super::files::build_file_rows;
use super::format::write_json;
use super::functions::filtered_sorted_functions;
use super::metric::JsonMetricView;
use super::metric::build_metric_view;

#[derive(Serialize)]
struct JsonEnvelope<'a> {
    schema_version: u32,
    overview: JsonOverview<'a>,
    complexity: JsonComplexity<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Vec<FileRow<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    functions: Option<Vec<&'a FunctionMetrics>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dirs: Option<Vec<DirRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicates: Option<Vec<&'a DuplicateCluster>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metric: Option<JsonMetricView<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicate_files: Option<Vec<DuplicateFileRow<'a>>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    uninstalled_packs: &'a [UninstalledPackHint],
}

#[derive(Serialize)]
struct JsonOverview<'a> {
    functions: usize,
    files: usize,
    lines: usize,
    duplication: JsonDuplication,
    languages: &'a [crate::metrics::LanguageSummary],
}

#[derive(Serialize)]
struct JsonDuplication {
    clusters: usize,
    duplicated_lines: usize,
    duplication_pct: f64,
}

#[derive(Serialize)]
struct JsonComplexity<'a> {
    cognitive: &'a MetricSummary,
    cyclomatic: &'a MetricSummary,
    nesting: &'a MetricSummary,
    npath: &'a MetricSummary,
    exits: &'a MetricSummary,
}

pub(super) fn render_json<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    let files = match options.view {
        ViewMode::Files => Some(build_file_rows(report, options)),
        ViewMode::Overview
        | ViewMode::Functions
        | ViewMode::Dirs
        | ViewMode::Duplicates
        | ViewMode::Metric(_) => None,
    };

    let functions = match options.view {
        ViewMode::Functions => Some(filtered_sorted_functions(report, options.sort, options)),
        ViewMode::Overview
        | ViewMode::Files
        | ViewMode::Dirs
        | ViewMode::Duplicates
        | ViewMode::Metric(_) => None,
    };

    let dirs = match options.view {
        ViewMode::Dirs => Some(build_dir_rows(report, options)),
        ViewMode::Overview
        | ViewMode::Files
        | ViewMode::Functions
        | ViewMode::Duplicates
        | ViewMode::Metric(_) => None,
    };

    let (duplicates, duplicate_files) = match (options.view, options.duplicate_layout) {
        (ViewMode::Duplicates, DuplicateLayout::Clusters) => {
            let mut list = report.duplication().sorted_clusters(options.duplicate_sort);
            if let Some(limit) = options.top {
                list.truncate(limit);
            }
            (Some(list), None)
        }
        (ViewMode::Duplicates, DuplicateLayout::ByFile) => {
            (None, Some(build_duplicate_file_rows(report, options.top)))
        }
        (
            ViewMode::Overview
            | ViewMode::Files
            | ViewMode::Functions
            | ViewMode::Dirs
            | ViewMode::Metric(_),
            DuplicateLayout::Clusters | DuplicateLayout::ByFile,
        ) => (None, None),
    };

    let metric = match options.view {
        ViewMode::Metric(kind) => Some(build_metric_view(report, kind, options)),
        ViewMode::Overview
        | ViewMode::Files
        | ViewMode::Functions
        | ViewMode::Dirs
        | ViewMode::Duplicates => None,
    };

    let dup = report.duplication();
    let envelope = JsonEnvelope {
        schema_version: 2,
        overview: JsonOverview {
            functions: report.functions(),
            files: report.files(),
            lines: report.lines(),
            duplication: JsonDuplication {
                clusters: dup.clusters_count(),
                duplicated_lines: dup.duplicated_lines(),
                duplication_pct: dup.duplication_pct(),
            },
            languages: report.languages(),
        },
        complexity: JsonComplexity {
            cognitive: report.cognitive(),
            cyclomatic: report.cyclomatic(),
            nesting: report.nesting(),
            npath: report.npath(),
            exits: report.exits(),
        },
        files,
        functions,
        dirs,
        duplicates,
        metric,
        duplicate_files,
        uninstalled_packs: report.uninstalled_packs(),
    };

    write_json(writer, &envelope)
}
