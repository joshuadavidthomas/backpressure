//! Text and JSON output for every command. `cli` runs a command and hands its results here;
//! each submodule renders one output (a `bp report` view, duplicates, a diff, hotspots, an
//! explanation, pack lists), with `format` and `rows` shared by all of them.

mod diff;
mod dirs;
mod duplicates;
mod explain;
mod files;
mod format;
mod functions;
mod hotspots;
mod json;
mod overview;
mod pack_hints;
mod packs;
mod ranges;
mod rows;

use std::io::IsTerminal;
use std::io::Write;
use std::num::NonZeroUsize;

use self::diff::render_diff_json;
use self::diff::render_diff_text;
use self::dirs::render_dirs;
use self::duplicates::render_duplicates_json;
use self::duplicates::render_duplicates_text;
use self::explain::render_explain_json;
use self::explain::render_explain_text;
use self::files::render_files;
use self::functions::render_functions;
use self::hotspots::render_hotspots_json;
use self::hotspots::render_hotspots_text;
use self::json::render_json;
use self::overview::render_overview;
use self::pack_hints::PackCoverage;
use self::pack_hints::render_with_pack_hints;
use self::packs::render_available_pack_table;
use self::packs::render_installed_pack_table;
pub use self::packs::render_languages as languages;
use self::ranges::render_ranges;
use crate::churn::HotspotSort;
use crate::churn::HotspotsReport;
use crate::diff::DiffReport;
use crate::dupes::DuplicateSort;
use crate::error::Error;
use crate::explain::FileExplanation;
use crate::metrics::FileMetrics;
use crate::metrics::FunctionMetrics;
use crate::metrics::MetricKind;
use crate::metrics::RepoReport;
use crate::pack::PackEntryStatus;

/// Default directory component depth for `bp report --by dir`.
pub const DEFAULT_DIR_DEPTH: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1);

/// Which report view to render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Overview,
    Files,
    Functions,
    Dirs,
    Ranges,
}

/// Minimum thresholds for the functions that `bp report --by` lists or counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetricFilters {
    cognitive: Option<u64>,
    cyclomatic: Option<u64>,
    nesting: Option<u64>,
    exits: Option<u64>,
    lines: Option<usize>,
}

impl MetricFilters {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            cognitive: None,
            cyclomatic: None,
            nesting: None,
            exits: None,
            lines: None,
        }
    }

    #[must_use]
    pub const fn with_min_cognitive(mut self, min: u64) -> Self {
        self.cognitive = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_cyclomatic(mut self, min: u64) -> Self {
        self.cyclomatic = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_nesting(mut self, min: u64) -> Self {
        self.nesting = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_exits(mut self, min: u64) -> Self {
        self.exits = Some(min);
        self
    }

    #[must_use]
    pub const fn with_min_lines(mut self, min: usize) -> Self {
        self.lines = Some(min);
        self
    }

    /// True when no threshold filter is active.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.cognitive.is_none()
            && self.cyclomatic.is_none()
            && self.nesting.is_none()
            && self.exits.is_none()
            && self.lines.is_none()
    }

    /// True when `func` satisfies every configured minimum threshold (inclusive `>=`).
    #[must_use]
    pub const fn matches_function(&self, func: &FunctionMetrics) -> bool {
        let metrics = func.metrics();
        if let Some(min) = self.cognitive
            && metrics.cognitive() < min
        {
            return false;
        }
        if let Some(min) = self.cyclomatic
            && metrics.cyclomatic() < min
        {
            return false;
        }
        if let Some(min) = self.nesting
            && metrics.nesting() < min
        {
            return false;
        }
        if let Some(min) = self.exits
            && metrics.exits() < min
        {
            return false;
        }
        if let Some(min) = self.lines
            && metrics.lines() < min
        {
            return false;
        }
        true
    }

    /// True when `file` has a function that satisfies every threshold, or when there are none.
    #[must_use]
    pub fn matches_file(&self, file: &FileMetrics) -> bool {
        self.is_empty()
            || file
                .functions()
                .iter()
                .any(|func| self.matches_function(func))
    }
}

/// Output encoding format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
}

/// ANSI color output preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPreference {
    Auto,
    Always,
    Never,
}

/// Whether duplicate cluster listings include a lazily read code preview snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnippetMode {
    Hidden,
    Preview,
}

/// What `bp duplicates` lists: repeated blocks, or the files they are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateLayout {
    Clusters,
    ByFile,
}

/// Resolved color state after inspecting TTY and `NO_COLOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolvedColor {
    Ansi,
    Plain,
}

impl ColorPreference {
    fn resolve(self) -> ResolvedColor {
        match self {
            Self::Always => ResolvedColor::Ansi,
            Self::Never => ResolvedColor::Plain,
            Self::Auto => {
                let no_color = std::env::var_os("NO_COLOR").is_some_and(|val| !val.is_empty());
                let dumb_term = std::env::var_os("TERM").is_some_and(|val| val == "dumb");
                if !no_color && !dumb_term && std::io::stdout().is_terminal() {
                    ResolvedColor::Ansi
                } else {
                    ResolvedColor::Plain
                }
            }
        }
    }
}

/// Rendering options passed to the formatter.
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    view: ViewMode,
    format: OutputFormat,
    sort: MetricKind,
    top: Option<usize>,
    color: ColorPreference,
    dir_depth: NonZeroUsize,
    filters: MetricFilters,
    snippet: SnippetMode,
}

impl RenderOptions {
    #[must_use]
    pub const fn new(
        view: ViewMode,
        format: OutputFormat,
        sort: MetricKind,
        top: Option<usize>,
    ) -> Self {
        Self {
            view,
            format,
            sort,
            top,
            color: ColorPreference::Never,
            dir_depth: DEFAULT_DIR_DEPTH,
            filters: MetricFilters::new(),
            snippet: SnippetMode::Hidden,
        }
    }

    #[must_use]
    pub const fn with_color(mut self, color: ColorPreference) -> Self {
        self.color = color;
        self
    }

    #[must_use]
    pub const fn with_dir_depth(mut self, depth: NonZeroUsize) -> Self {
        self.dir_depth = depth;
        self
    }

    #[must_use]
    pub const fn with_filters(mut self, filters: MetricFilters) -> Self {
        self.filters = filters;
        self
    }

    #[must_use]
    pub const fn with_snippet(mut self, snippet: SnippetMode) -> Self {
        self.snippet = snippet;
        self
    }
}

/// Render `report` into `writer` according to `options`.
pub fn report<W: Write>(
    report: &RepoReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_json(report, options, writer),
        OutputFormat::Text => {
            let color = options.color.resolve();
            render_with_pack_hints(
                PackCoverage::new(report.files(), report.uninstalled_packs()),
                "files found in this directory",
                color,
                writer,
                |writer| match options.view {
                    ViewMode::Overview => render_overview(report, color, writer),
                    ViewMode::Files => render_files(report, options, color, writer),
                    ViewMode::Functions => render_functions(report, options, color, writer),
                    ViewMode::Dirs => render_dirs(report, options, color, writer),
                    ViewMode::Ranges => render_ranges(report, options, color, writer),
                },
            )
        }
    }
}

/// Rendering options for `bp duplicates`.
#[derive(Debug, Clone, Copy)]
pub struct DuplicatesRenderOptions {
    format: OutputFormat,
    layout: DuplicateLayout,
    sort: DuplicateSort,
    top: Option<usize>,
    snippet: SnippetMode,
    color: ColorPreference,
}

impl DuplicatesRenderOptions {
    #[must_use]
    pub const fn new(format: OutputFormat, top: Option<usize>) -> Self {
        Self {
            format,
            layout: DuplicateLayout::Clusters,
            sort: DuplicateSort::Impact,
            top,
            snippet: SnippetMode::Hidden,
            color: ColorPreference::Never,
        }
    }

    #[must_use]
    pub const fn with_layout(mut self, layout: DuplicateLayout) -> Self {
        self.layout = layout;
        self
    }

    #[must_use]
    pub const fn with_sort(mut self, sort: DuplicateSort) -> Self {
        self.sort = sort;
        self
    }

    #[must_use]
    pub const fn with_snippet(mut self, snippet: SnippetMode) -> Self {
        self.snippet = snippet;
        self
    }

    #[must_use]
    pub const fn with_color(mut self, color: ColorPreference) -> Self {
        self.color = color;
        self
    }
}

/// Render the duplicates in `report` into `writer` as text or structured JSON.
pub fn duplicates<W: Write>(
    report: &RepoReport,
    options: DuplicatesRenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_duplicates_json(report, options, writer),
        OutputFormat::Text => {
            let color = options.color.resolve();
            render_with_pack_hints(
                PackCoverage::new(report.files(), report.uninstalled_packs()),
                "files found in this directory",
                color,
                writer,
                |writer| render_duplicates_text(report, options, color, writer),
            )
        }
    }
}

/// Rendering options for `bp hotspots`.
#[derive(Debug, Clone, Copy)]
pub struct HotspotsRenderOptions {
    format: OutputFormat,
    sort: HotspotSort,
    top: Option<usize>,
    color: ColorPreference,
}

impl HotspotsRenderOptions {
    #[must_use]
    pub const fn new(format: OutputFormat, sort: HotspotSort, top: Option<usize>) -> Self {
        Self {
            format,
            sort,
            top,
            color: ColorPreference::Never,
        }
    }

    #[must_use]
    pub const fn with_color(mut self, color: ColorPreference) -> Self {
        self.color = color;
        self
    }
}

/// Render a `bp diff` report into `writer` as compact text or structured JSON.
pub fn diff<W: Write>(
    report: &DiffReport,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_diff_json(report, options, writer),
        OutputFormat::Text => {
            let color = options.color.resolve();
            render_with_pack_hints(
                PackCoverage::new(report.files_compared(), report.uninstalled_packs()),
                "changed files",
                color,
                writer,
                |writer| render_diff_text(report, options, color, writer),
            )
        }
    }
}

/// Render a `bp explain` attribution report into `writer` as aligned text or structured JSON.
pub fn explain<W: Write>(
    explanation: &FileExplanation,
    options: RenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_explain_json(explanation, options, writer),
        OutputFormat::Text => {
            render_explain_text(explanation, options, options.color.resolve(), writer)
        }
    }
}

/// Render a `bp hotspots` report into `writer` as an aligned table or structured JSON.
pub fn hotspots<W: Write>(
    report: &HotspotsReport,
    options: HotspotsRenderOptions,
    writer: &mut W,
) -> Result<(), Error> {
    match options.format {
        OutputFormat::Json => render_hotspots_json(report, options, writer),
        OutputFormat::Text => {
            let color = options.color.resolve();
            render_with_pack_hints(
                PackCoverage::new(report.files(), report.uninstalled_packs()),
                "files found in this directory",
                color,
                writer,
                |writer| render_hotspots_text(report, options, color, writer),
            )
        }
    }
}

/// Which packs to display in `bp lang list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackListScope {
    Installed,
    Available,
}

/// Render installed or catalog-available language packs for `bp lang list`.
pub fn pack_list<W: Write>(
    entries: &[PackEntryStatus],
    scope: PackListScope,
    color_pref: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    let color = color_pref.resolve();
    match scope {
        PackListScope::Installed => render_installed_pack_table(entries, color, writer),
        PackListScope::Available => render_available_pack_table(entries, color, writer),
    }
}
