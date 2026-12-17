use std::io::Write;

use serde::Serialize;

use super::RenderOptions;
use super::ViewMode;
use super::bands::CognitiveBand;
use super::bands::build_cognitive_bands;
use super::dirs::DirRow;
use super::dirs::build_dir_rows;
use super::duplicates::DuplicationTotals;
use super::files::FileRow;
use super::files::build_file_rows;
use super::format::write_json;
use super::functions::build_function_rows;
use crate::error::Error;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricSummary;
use crate::metrics::RepoReport;
use crate::metrics::UninstalledPackHint;

#[derive(Serialize)]
struct JsonEnvelope<'a> {
    schema_version: u32,
    overview: JsonOverview<'a>,
    complexity: JsonComplexity<'a>,
    cognitive_bands: Vec<CognitiveBand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Vec<FileRow<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    functions: Option<Vec<&'a FunctionMetrics>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dirs: Option<Vec<DirRow>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    uninstalled_packs: &'a [UninstalledPackHint],
}

#[derive(Serialize)]
struct JsonOverview<'a> {
    functions: usize,
    files: usize,
    lines: usize,
    duplication: DuplicationTotals,
    languages: &'a [crate::metrics::LanguageSummary],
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
    let (mut files, mut functions, mut dirs) = (None, None, None);
    match options.view {
        ViewMode::Overview => {}
        ViewMode::Files => files = Some(build_file_rows(report, options).into_shown()),
        ViewMode::Functions => functions = Some(build_function_rows(report, options).into_shown()),
        ViewMode::Dirs => dirs = Some(build_dir_rows(report, options).into_shown()),
    }

    let envelope = JsonEnvelope {
        schema_version: 2,
        overview: JsonOverview {
            functions: report.functions(),
            files: report.files(),
            lines: report.lines(),
            duplication: DuplicationTotals::new(report),
            languages: report.languages(),
        },
        complexity: JsonComplexity {
            cognitive: report.cognitive(),
            cyclomatic: report.cyclomatic(),
            nesting: report.nesting(),
            npath: report.npath(),
            exits: report.exits(),
        },
        cognitive_bands: build_cognitive_bands(report),
        files,
        functions,
        dirs,
        uninstalled_packs: report.uninstalled_packs(),
    };

    write_json(writer, &envelope)
}
