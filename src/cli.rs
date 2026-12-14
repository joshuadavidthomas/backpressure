use std::collections::HashSet;
use std::num::NonZeroUsize;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::ArgAction;
use clap::Args;
use clap::Parser;
use clap::Subcommand;
use clap::ValueEnum;
use clap::builder::BoolishValueParser;
use clap::builder::TypedValueParser;

use crate::churn::DEFAULT_CHURN_WINDOW;
use crate::churn::HotspotSort;
use crate::config::Config;
use crate::diff::DiffSpec;
use crate::dupes::DuplicateSort;
use crate::dupes::TokenNormalization;
use crate::error::Error;
use crate::explain::ExplainOptions;
use crate::metrics::MetricKind;
use crate::pack::Catalog;
use crate::pack::PackName;
use crate::pack::PackSource;
use crate::pack::install::CacheMaintenance;
use crate::pack::install::ReinstallMode;
use crate::report::ColorPreference;
use crate::report::DuplicateLayout;
use crate::report::HotspotsRenderOptions;
use crate::report::MetricFilters;
use crate::report::OutputFormat;
use crate::report::PackListScope;
use crate::report::RenderOptions;
use crate::report::SnippetMode;
use crate::report::ViewMode;
use crate::walk::WalkOptions;

const DEFAULT_HOTSPOTS_TOP: usize = 20;

/// Top-level command requested by the CLI.
#[derive(Debug, Clone)]
pub enum CommandMode<'a> {
    Report(&'a ReportArgs),
    Diff(&'a DiffArgs),
    Explain(&'a ExplainArgs),
    Hotspots(&'a HotspotsArgs),
    Lang(LangCommand),
    Skill(SkillCommand),
    SelfUpdate(SelfCommand),
}

/// `bp self` subcommand: check for and install new releases of `bp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum SelfCommand {
    /// Compare this bp with the latest stable release.
    #[command(after_long_help = SELF_CHECK_AFTER_LONG_HELP)]
    Check,
    /// Replace this bp with the latest stable release, then update installed language packs.
    #[command(after_long_help = SELF_UPDATE_AFTER_LONG_HELP)]
    Update,
}

/// `bp skill` subcommand: manage the companion agent skill embedded in `bp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum SkillCommand {
    /// Install or update the skill for Claude Code and for agents that read `~/.agents/skills`.
    Install,
    /// Print the embedded `SKILL.md`.
    Show,
    /// Show where the skill is installed and whether it matches this `bp`.
    Status,
    /// Remove the skill from every location `bp skill install` writes to.
    Remove,
}

/// Resolved `bp lang` subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LangCommand {
    Add {
        sources: Vec<PackSource>,
        reinstall: ReinstallMode,
    },
    List {
        scope: PackListScope,
    },
    /// List every language active from the current directory: installed packs plus config-defined languages.
    ListActive {
        config: Option<Utf8PathBuf>,
    },
    Remove {
        names: Vec<PackName>,
    },
    Update {
        names: Vec<PackName>,
        reinstall: ReinstallMode,
    },
    Init {
        dir: Utf8PathBuf,
        name: Option<PackName>,
    },
    Cache {
        mode: CacheMaintenance,
    },
}

const LONG_ABOUT: &str = "\
Code complexity backpressure via Tree-sitter.

bp is triage, not a score to chase: judge clarity from the code itself. Inherently algorithmic code (parsers, state machines, layout engines) legitimately scores high—leave it intact when it reads cleanly.";

const AFTER_LONG_HELP: &str = "\
Workflow:
  1. Triage (when auditing or refactoring): `bp report` shows where complexity and duplication concentrate, with views that narrow to directories, files, functions, one metric's distribution, or duplicate clusters; `bp hotspots` ranks the complex files that change most often. Read the flagged code, using `bp explain` to see which lines drive a function's score, to separate accidental complexity or duplication from inherent structure.
  2. Simplify accidental complexity and consolidate repeated blocks using the moves below.
  3. Verify as you go (after each refactor, feature, or optimization): `bp diff` shows how the functions you touched changed and which duplicates you introduced, for uncommitted work or a commit range. Every touched function with a sharp complexity jump or newly introduced duplicate cluster is either simplified or surfaced to the user with the tradeoff.

Refactoring moves:
  - Flatten nesting with guard clauses and early returns; a higher `exits` count is expected and healthy.
  - Collapse branching state into enums, unions, or structs with exhaustive `match`/`switch` dispatch.
  - Use declarative pipelines (`filter`, `map`, iterators) for collection transforms.
  - Extract a cohesive sub-operation at `nesting >= 4` or high cognitive complexity; leave clear linear code inline.
  - When identical setup or context blocks repeat across call sites, push that work into the callee or context manager instead of copying it at each site.

Keeping bp current:
  `bp self check` says whether a newer release exists; `bp self update` installs it and updates your language packs. bp never checks on its own.

Exit status:
  bp exits 0 whenever analysis succeeds, whatever the numbers say: the metrics are advisory. A non-zero exit means bp itself failed, such as an invalid argument, an invalid config file, or a failed git command. `bp self check` is the exception: its exit status says whether an update is available.

Run `bp help <COMMAND>` for a command's views, options, output, and examples.";

const REPORT_AFTER_LONG_HELP: &str = "\
Views (default: the overview):
  (none)        Overview: file, function, and line counts per language, with each language's average and maximum cognitive complexity and duplication share; then for each metric its total, average, median (p50), 95th percentile (p95), maximum, and worst function. Nesting has no total and NPath has neither total nor average, shown as `-`: a sum of depths means nothing, and NPath values span so many orders of magnitude that the largest one decides both.
  --dirs        One row per directory, grouping files by their first --depth path components (default: 2; top-level files group under `.`): total and maximum cognitive and cyclomatic complexity, maximum nesting, duplicated lines and their share, and file, function, and line counts.
  --files       One row per file: the highest value of each metric among its functions, plus function and line counts.
  --functions   One row per function: every metric and its `file:line`.
  --metric M    One metric across all functions: percentiles from p50 to p99 and the maximum, how many functions fall in each of five bands (for cognitive: 0, 1-5, 6-15, 16-30, 31+), and the worst functions (default: 20).
  --duplicates  Duplicate clusters: each repeated block's copy count, token count, line span, and language, followed by every location and its enclosing function. --snippet adds the block's first 3 lines; --by-file shows one row per file instead: duplicated lines, total lines, their share, and cluster count.

Rows sort by --sort and duplicate clusters by --dupe-sort, highest first; --top N keeps the first N rows or clusters.

--json always includes the overview's `overview` and `complexity` objects, plus the view's own `functions`, `files`, `dirs`, `metric`, `duplicates`, or `duplicate_files` key.

Thresholds apply to --functions, --files, and --metric: --min-cognitive, --min-cyclomatic, --min-nesting, --min-exits, and --min-lines keep only functions at or above every threshold given, with --min-lines comparing function length. --files keeps files with at least one such function or, when --min-lines is the only threshold, files at least that many lines long. In the other views --min-lines sets the minimum line span of duplicate blocks.

Duplicates are maximal runs of Tree-sitter leaf tokens, ignoring comments and whitespace, that occur at least twice and meet --min-tokens and --min-lines. --normalized also matches copies that differ only in identifier names or literal values, as long as they contain a branch, loop, exception handler, boolean operator, or jump: renamed imports, lists, tables, and dictionaries all look alike once names and values are ignored, so those still have to match exactly. A `[duplicates]` table in `.bp.toml` sets the defaults.

PATHs default to the current directory. bp respects `.gitignore`, skips hidden directories, and skips `exclude` patterns from `.bp.toml` except for paths named on the command line.

Examples:
  bp report
  bp report --functions --top 20
  bp report --functions src --sort nesting --top 10
  bp report --functions --min-nesting 4
  bp report --dirs --depth 1
  bp report --metric cognitive
  bp report --files --lang rust
  bp report --duplicates --top 10
  bp report --duplicates --snippet --dupe-sort lines
  bp report --duplicates --by-file
  bp report -g 'src/**' --exclude 'src/generated/**'";

const EXPLAIN_AFTER_LONG_HELP: &str = "\
TARGET is a file, or `FILE:LINE` to explain the innermost function spanning that line. A file alone explains every function in it, sorted by --sort; --function NAME selects functions by name.

Output:
  Each function prints its location and metric totals, then one row per line that contributes to them:
  cog     Cognitive increment. `+N (1+P)` is 1 for the construct plus P for the nesting around it; `-` adds nothing.
  cyc     Cyclomatic increment, or `-`.
  depth   Control-flow nesting depth of the construct; `(peak)` marks the deepest level, which is the function's nesting score.
  role    The construct as written in the source: if, else, match, case, for, catch, &&, return, and so on.
  source  The line's code, truncated to 100 characters.
  The cog column sums to the function's cognitive score and the cyc column to its cyclomatic score minus 1. Return, throw, and similar rows make up the exits count, which is at least 1. NPath is reported as a total only.

Examples:
  bp explain src/metrics.rs:780
  bp explain src/metrics.rs --top 5
  bp explain src/metrics.rs --function walk_flow
  bp explain script --lang rust --json";

const HOTSPOTS_AFTER_LONG_HELP: &str = "\
Ranks files by score = commits * max_cog: how many commits touched the file within --since, times the cognitive complexity of its most complex function. Complex code that changes often costs the most to maintain; complex code nobody touches can usually wait.

Output:
  score     commits * max_cog.
  commits   Commits that touched the file within the --since window.
  max_cog   Cognitive complexity of the file's most complex function.
  tot_cog   Total cognitive complexity of all the file's functions.
  max_nest  Deepest control-flow nesting in the file.
  lines     Total lines in the file.

--since accepts a number followed by d, w, m, or y (days, weeks, months, years), or any date `git log --since` understands.

Examples:
  bp hotspots
  bp hotspots --since 30d --top 10
  bp hotspots --sort churn src
  bp hotspots --since 2026-01-01 --json";

const LANG_ADD_AFTER_LONG_HELP: &str = "\
Official packs come from the backpressure repository at the release or commit this bp was built from, so they always match this version of bp (`bp --version` names the commit when it is not a release). Installing fetches the pack with git and compiles its grammar with a C compiler (CC, or cc, clang, or gcc); analysis runs afterwards stay offline.

--path and --git install a pack from a directory or git repository instead. Setting BP_LANG_REGISTRY to a directory or git URL makes official pack names install from there; a git URL is read at its default branch.

Examples:
  bp lang add rust typescript
  bp lang add --path ./my-lang
  bp lang add --git https://github.com/me/my-lang-pack
  bp lang add --reinstall python";

const LANG_UPDATE_AFTER_LONG_HELP: &str = "\
Reinstalls each pack from where it was installed: official packs from the release or commit this bp was built from, --path packs from their directory, and --git packs from their repository. After upgrading bp, run it to get the packs that match the new version.

A pack whose manifest, query, and grammar are unchanged is skipped; --reinstall rebuilds it anyway.

Examples:
  bp lang update
  bp lang update rust python
  bp lang update --reinstall";

const LANG_INIT_AFTER_LONG_HELP: &str = "\
Writes two files into DIR: `pack.toml`, the manifest, and `<name>.scm`, the Tree-sitter query that marks the nodes bp measures. Edit both, then install the pack with `bp lang add --path DIR`, which compiles the grammar and checks the query.

pack.toml:
  [pack] format   The pack format the manifest and query are written for. bp refuses a pack whose format is newer than it understands, and says to upgrade bp. Keep the value the scaffold writes.
  [pack] version  The pack's own version. Change it when you change the pack; `bp lang update` reinstalls a pack whose manifest or query changed.
  [languages.<slug>]  One table per language: its extensions, aliases, query file, and grammar (a prebuilt shared library, or a grammar repository and rev to compile).

Query captures:
  @function, @function.name   A function and its name.
  @lambda                     An anonymous function.
  @branch.if, @branch.elif, @branch.else
  @branch.switch, @branch.arm, @branch.arm.default
  @branch.ternary, @branch.catch
  @loop                       Any loop.
  @logical.and, @logical.or   Boolean operators.
  @exit                       return, throw, and other early exits.
  @jump.labeled               break or continue to a label.
  @comment                    Comments.
A capture whose name starts with `_` is a helper (for example, one a predicate tests) and is ignored. Any other name is an error when the pack is installed.

Examples:
  bp lang init ./my-lang
  bp lang init ./grammars/forma --name forma
  bp lang add --path ./my-lang";

const SELF_AFTER_LONG_HELP: &str = "\
bp never checks for updates on its own: only these commands go online. Pre-releases are never offered.

Examples:
  bp self check
  bp self update";

const SELF_CHECK_AFTER_LONG_HELP: &str = "\
Asks GitHub for the latest stable release of bp and compares its version with this one. A pre-release, or a development build such as one built from a git checkout (`bp --version` names its commit), has no stable version to compare.

Exit status:
  0  This bp is the latest release, or newer.
  1  A newer release is available.
  2  This bp is a pre-release or development build, so the versions can't be compared.
  3  The check failed, for example because GitHub couldn't be reached.

Examples:
  bp self check";

const SELF_UPDATE_AFTER_LONG_HELP: &str = "\
Downloads the latest stable release's archive for this platform from GitHub, checks it against the SHA-256 digest GitHub reports for it, and replaces this executable with the `bp` inside. Then it runs the new bp's `bp lang update`, so installed packs match the new version.

Only a bp installed from a release archive replaces itself. A bp installed with `cargo install` is left alone (run `cargo install backpressure` to update it), and a pre-release or development build can't update itself.

Exits 0 when bp was updated or is already the latest release, and 1 when the update or the pack update failed.

Examples:
  bp self update";

const DIFF_AFTER_LONG_HELP: &str = "\
What is compared:
  REF           The working tree, including untracked files that are not ignored, against REF (default: HEAD).
  BASE..HEAD    Commit HEAD against commit BASE, ignoring the working tree.
  BASE...HEAD   Commit HEAD against the merge base of BASE and HEAD: only the branch's own changes, as in a pull request. Ignores the working tree.
Pass PATHs after `--` to limit the comparison.

Output:
  A summary line of added, changed, and removed functions with the net change in cognitive and cyclomatic complexity, then one row per touched function sorted by --sort. Added functions show `+value`, removed functions `-value`, and changed functions `before->after (delta)`.
  Duplicates introduced: clusters the change creates, whether the block repeats within changed files or copies code from files the change did not touch, listed as in `bp report --duplicates`. --snippet adds each block's first 3 lines, and --normalized also matches copies of logic that differ only in identifier names or literal values, as in `bp report`.
  --json names the comparison in `range` (`working_tree`, `two_dot`, or `three_dot`) with `base_ref`, `head_ref` for commit ranges, and `merge_base` for the commit a three-dot range compared against.

Examples:
  bp diff
  bp diff main --top 20
  bp diff main...HEAD
  bp diff v1.2.0..v1.3.0
  bp diff main -- src
  bp diff --normalized --snippet
  bp diff --json";

#[derive(Debug, Parser)]
#[command(
    name = "bp",
    version = env!("BP_LONG_VERSION"),
    about = "Code complexity backpressure via Tree-sitter",
    long_about = LONG_ABOUT,
    after_long_help = AFTER_LONG_HELP,
    arg_required_else_help = true,
)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,

    /// Control ANSI color output.
    #[arg(long, global = true, value_enum, default_value_t = ColorArg::Auto)]
    color: ColorArg,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Report complexity and duplication metrics: overview, per-directory, per-file, per-function, per-metric, or duplicate clusters.
    #[command(after_long_help = REPORT_AFTER_LONG_HELP)]
    Report(ReportArgs),
    /// Compare against a git ref or commit range (`REF`, `BASE..HEAD`, `BASE...HEAD`), showing complexity deltas and new duplicates.
    #[command(after_long_help = DIFF_AFTER_LONG_HELP)]
    Diff(DiffArgs),
    /// Attribute complexity metrics line by line for a file or function (`<FILE>` or `<FILE>:<LINE>`).
    #[command(after_long_help = EXPLAIN_AFTER_LONG_HELP)]
    Explain(ExplainArgs),
    /// Rank files by git churn weighted by complexity (`commits * max_cognitive`).
    #[command(after_long_help = HOTSPOTS_AFTER_LONG_HELP)]
    Hotspots(HotspotsArgs),
    /// Manage language packs (`add`, `list`, `remove`, `update`, `init`, `cache`).
    Lang {
        #[command(subcommand)]
        action: LangSubcommand,
    },
    /// Manage the companion agent skill (`install`, `show`, `status`, `remove`).
    Skill {
        #[command(subcommand)]
        action: SkillCommand,
    },
    /// Check for and install new releases of bp (`check`, `update`).
    #[command(name = "self", after_long_help = SELF_AFTER_LONG_HELP)]
    SelfUpdate {
        #[command(subcommand)]
        action: SelfCommand,
    },
}

/// Arguments for `bp report`.
#[derive(Debug, Args)]
pub struct ReportArgs {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// Show per-file complexity summary.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "files",
        conflicts_with_all = ["functions", "dirs", "duplicates", "metric"],
        value_parser = flag(ViewMode::Files, ViewMode::Overview)
    )]
    files: ViewMode,

    /// Show per-function complexity details.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "functions",
        conflicts_with_all = ["files", "dirs", "duplicates", "metric"],
        value_parser = flag(ViewMode::Functions, ViewMode::Overview)
    )]
    functions: ViewMode,

    /// Show per-directory complexity and duplication rollup.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "dirs",
        conflicts_with_all = ["files", "functions", "duplicates", "metric"],
        value_parser = flag(ViewMode::Dirs, ViewMode::Overview)
    )]
    dirs: ViewMode,

    /// Directory component depth for `--dirs` grouping (default: 2).
    #[arg(long, value_name = "N", requires = "dirs")]
    depth: Option<NonZeroUsize>,

    /// Show duplicate code clusters across analyzed files.
    #[arg(
        long,
        alias = "dupes",
        action = ArgAction::SetTrue,
        overrides_with = "duplicates",
        conflicts_with_all = ["files", "functions", "dirs", "metric"],
        value_parser = flag(ViewMode::Duplicates, ViewMode::Overview)
    )]
    duplicates: ViewMode,

    /// Show distribution, bands, and worst functions for a single metric.
    #[arg(
        long,
        value_enum,
        value_name = "METRIC",
        conflicts_with_all = ["files", "functions", "dirs", "duplicates"]
    )]
    metric: Option<SortKey>,

    /// Only include functions (or files with a matching function) with cognitive complexity >= N.
    #[arg(long, value_name = "N")]
    min_cognitive: Option<u64>,

    /// Only include functions (or files with a matching function) with cyclomatic complexity >= N.
    #[arg(long, value_name = "N")]
    min_cyclomatic: Option<u64>,

    /// Only include functions (or files with a matching function) with nesting depth >= N.
    #[arg(long, value_name = "N")]
    min_nesting: Option<u64>,

    /// Only include functions (or files with a matching function) with exit count >= N.
    #[arg(long, value_name = "N")]
    min_exits: Option<u64>,

    /// Sort key for `--duplicates` clusters.
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        requires = "duplicates",
        default_value_t = DuplicateSortArg::Impact
    )]
    dupe_sort: DuplicateSortArg,

    /// Roll up `--duplicates` into a per-file table sorted descending by duplicated lines.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "by_file",
        requires = "duplicates",
        value_parser = flag(DuplicateLayout::ByFile, DuplicateLayout::Clusters)
    )]
    by_file: DuplicateLayout,

    #[command(flatten)]
    analysis: AnalysisArgs,
}

/// Arguments for `bp diff`.
#[derive(Debug, Args)]
pub struct DiffArgs {
    /// Git ref or range to compare (`REF` vs working tree, `BASE..HEAD`, or `BASE...HEAD`).
    #[arg(value_name = "REF", default_value = "HEAD")]
    base_ref: String,

    /// Files or directories to compare (defaults to current directory).
    #[arg(value_name = "PATH", last = true)]
    paths: Vec<Utf8PathBuf>,

    #[command(flatten)]
    analysis: AnalysisArgs,
}

/// Arguments for `bp explain`.
#[derive(Debug, Args)]
pub struct ExplainArgs {
    /// File (`<FILE>`) or file with 1-indexed line (`<FILE>:<LINE>`) to explain.
    #[arg(value_name = "TARGET")]
    target: String,

    /// Filter to specific function name(s); repeatable.
    #[arg(short = 'f', long = "function", value_name = "NAME")]
    functions: Vec<String>,

    /// Path to a backpressure TOML config defining external languages.
    #[arg(long, value_name = "FILE")]
    config: Option<Utf8PathBuf>,

    /// Override language detection for `<TARGET>` (canonical slug or alias).
    #[arg(long = "lang", value_name = "LANG")]
    language: Option<String>,

    /// Sort key when explaining multiple functions in a file.
    #[arg(long, value_enum, default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    /// Limit number of functions shown.
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    /// Output machine-readable JSON.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "json",
        value_parser = flag(OutputFormat::Json, OutputFormat::Text)
    )]
    json: OutputFormat,
}

/// Arguments for `bp hotspots`.
#[derive(Debug, Args)]
pub struct HotspotsArgs {
    /// Files or directories to analyze (defaults to current directory).
    #[arg(value_name = "PATH")]
    paths: Vec<Utf8PathBuf>,

    /// Git history window for commit counts (e.g. `30d`, `90d`, `6m`, `1y`, or any `git log --since` expression).
    #[arg(long, value_name = "WINDOW", default_value = DEFAULT_CHURN_WINDOW)]
    since: String,

    /// Sort key for hotspot rows.
    #[arg(long, value_enum, default_value_t = HotspotSortArg::Hotspot)]
    sort: HotspotSortArg,

    /// Limit number of hotspot rows shown (defaults to 20 in text mode, all rows in JSON mode).
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    #[command(flatten)]
    discovery: DiscoveryArgs,
}

/// Discovery, filtering, and output options shared across analysis subcommands.
#[derive(Debug, Args)]
pub struct DiscoveryArgs {
    /// Path to a backpressure TOML config defining external languages.
    #[arg(long, value_name = "FILE")]
    config: Option<Utf8PathBuf>,

    /// Filter to specific language(s), e.g. --lang rust --lang contract.
    #[arg(long = "lang", value_name = "LANG", value_delimiter = ',')]
    languages: Vec<String>,

    /// Include or exclude files using ripgrep-style globs (prefix with `!` to exclude).
    #[arg(short = 'g', long = "glob", value_name = "GLOB")]
    globs: Vec<String>,

    /// Exclude files matching a glob pattern (shorthand for `--glob '!PATTERN'`).
    #[arg(long = "exclude", value_name = "GLOB")]
    excludes: Vec<String>,

    /// Number of threads used to analyze files (default: chosen from available CPU cores).
    #[arg(short = 'j', long, value_name = "N")]
    threads: Option<NonZeroUsize>,

    /// Output machine-readable JSON.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "json",
        value_parser = flag(OutputFormat::Json, OutputFormat::Text)
    )]
    json: OutputFormat,
}

/// Discovery, filtering, and output options shared by `bp report` and `bp diff`.
#[derive(Debug, Args)]
pub struct AnalysisArgs {
    #[command(flatten)]
    discovery: DiscoveryArgs,

    /// Sort key for table rows.
    #[arg(long, value_enum, default_value_t = SortKey::Cognitive)]
    sort: SortKey,

    /// Limit number of table rows shown.
    #[arg(long, value_name = "N")]
    top: Option<usize>,

    /// Minimum token count for duplicate detection (default: 35, or `[duplicates].min_tokens`).
    #[arg(long, value_name = "N")]
    min_tokens: Option<usize>,

    /// Minimum line span for duplicate detection (default: 4, or `[duplicates].min_lines`).
    #[arg(long, value_name = "N")]
    min_lines: Option<usize>,

    /// Show the first 3 lines of each duplicated block under its cluster.
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "snippet",
        value_parser = flag(SnippetMode::Preview, SnippetMode::Hidden)
    )]
    snippet: SnippetMode,

    /// Also match code containing a branch, loop, or other control flow whose copies differ only in identifier names or literal values (default: `[duplicates].normalized`).
    #[arg(
        long,
        action = ArgAction::SetTrue,
        overrides_with = "normalized",
        value_parser = flag(NormalizationFlag::Normalized, NormalizationFlag::Inherit)
    )]
    normalized: NormalizationFlag,
}

#[derive(Debug, Subcommand)]
enum LangSubcommand {
    /// Install official language packs by name, or a pack from a local directory or git repository.
    #[command(after_long_help = LANG_ADD_AFTER_LONG_HELP)]
    Add {
        /// Official pack names or aliases (see `bp lang list --available`).
        #[arg(
            value_name = "NAME",
            value_parser = parse_catalog_pack,
            required_unless_present_any = ["paths", "git"]
        )]
        names: Vec<PackName>,
        /// Install a pack from a local directory containing `pack.toml`; repeatable.
        #[arg(long = "path", value_name = "DIR")]
        paths: Vec<Utf8PathBuf>,
        /// Install a pack from a git repository URL; repeatable.
        #[arg(long, value_name = "URL")]
        git: Vec<String>,
        /// Rebuild and reinstall even if the pack is already up to date.
        #[arg(
            long,
            alias = "force",
            action = ArgAction::SetTrue,
            overrides_with = "reinstall",
            value_parser = flag(ReinstallMode::Force, ReinstallMode::IfNeeded)
        )]
        reinstall: ReinstallMode,
    },
    /// List installed language packs (`--available` catalog packs, or `--active` languages).
    List {
        /// Show all packs available in the official catalog.
        #[arg(
            long,
            action = ArgAction::SetTrue,
            overrides_with = "available",
            conflicts_with = "active",
            value_parser = flag(ListScope::Available, ListScope::Installed)
        )]
        available: ListScope,
        /// Show every language active here, including ones defined in `.bp.toml` or `--config`.
        #[arg(
            long,
            action = ArgAction::SetTrue,
            overrides_with = "active",
            value_parser = flag(ListScope::Active, ListScope::Installed)
        )]
        active: ListScope,
        /// Path to a backpressure TOML config defining external languages.
        #[arg(long, value_name = "FILE", requires = "active")]
        config: Option<Utf8PathBuf>,
    },
    /// Remove one or more installed language packs.
    Remove {
        #[arg(required = true, value_name = "NAME")]
        names: Vec<PackName>,
    },
    /// Update installed language packs (all if none specified).
    #[command(after_long_help = LANG_UPDATE_AFTER_LONG_HELP)]
    Update {
        #[arg(value_name = "NAME")]
        names: Vec<PackName>,
        /// Rebuild and reinstall even if packs match the latest manifest.
        #[arg(
            long,
            alias = "force",
            action = ArgAction::SetTrue,
            overrides_with = "reinstall",
            value_parser = flag(ReinstallMode::Force, ReinstallMode::IfNeeded)
        )]
        reinstall: ReinstallMode,
    },
    /// Scaffold a starter language pack directory (`pack.toml` + `.scm` query).
    #[command(after_long_help = LANG_INIT_AFTER_LONG_HELP)]
    Init {
        /// Directory to create the pack in.
        #[arg(value_name = "DIR")]
        dir: Utf8PathBuf,
        /// Pack name (defaults to directory name).
        #[arg(long, value_name = "NAME")]
        name: Option<PackName>,
    },
    /// Maintain the git grammar cache (`clean`, `prune`).
    Cache {
        #[command(subcommand)]
        action: CacheSubcommand,
    },
}

#[derive(Debug, Subcommand)]
enum CacheSubcommand {
    /// Remove all cached grammar repositories and checkouts.
    Clean,
    /// Remove obsolete cache buckets while keeping the active git cache.
    Prune,
}

/// What `bp lang list` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListScope {
    Installed,
    Available,
    Active,
}

/// Whether `--normalized` was explicitly passed on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NormalizationFlag {
    Inherit,
    Normalized,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DuplicateSortArg {
    /// Total duplicated tokens `(occurrences - 1) * tokens`.
    Impact,
    /// Token count per occurrence.
    Tokens,
    /// Line span per occurrence.
    Lines,
    /// Number of occurrences in the cluster.
    Count,
}

impl From<DuplicateSortArg> for DuplicateSort {
    fn from(arg: DuplicateSortArg) -> Self {
        match arg {
            DuplicateSortArg::Impact => Self::Impact,
            DuplicateSortArg::Tokens => Self::Tokens,
            DuplicateSortArg::Lines => Self::Lines,
            DuplicateSortArg::Count => Self::Count,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SortKey {
    /// Sonar-style control-flow complexity weighted by nesting depth.
    Cognitive,
    /// Decision points plus 1 (branches, loops, cases, catches, logical operators).
    Cyclomatic,
    /// Maximum control-flow nesting depth inside a function.
    Nesting,
    /// Distinct acyclic execution paths through a function (sequential branches multiply).
    Npath,
    /// Explicit return/throw/raise exits (minimum 1 per function).
    Exits,
    /// Total line span.
    Lines,
}

impl From<SortKey> for MetricKind {
    fn from(key: SortKey) -> Self {
        match key {
            SortKey::Cognitive => Self::Cognitive,
            SortKey::Cyclomatic => Self::Cyclomatic,
            SortKey::Nesting => Self::Nesting,
            SortKey::Npath => Self::NPath,
            SortKey::Exits => Self::Exits,
            SortKey::Lines => Self::Lines,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum HotspotSortArg {
    /// Churn-weighted score (`commits * max_cognitive`).
    Hotspot,
    /// Git commit count within the `--since` window.
    Churn,
    /// Highest single-function cognitive complexity in the file.
    Cognitive,
    /// Highest single-function cyclomatic complexity in the file.
    Cyclomatic,
    /// Maximum control-flow nesting depth in the file.
    Nesting,
    /// Total line count in the file.
    Lines,
}

impl From<HotspotSortArg> for HotspotSort {
    fn from(arg: HotspotSortArg) -> Self {
        match arg {
            HotspotSortArg::Hotspot => Self::Hotspot,
            HotspotSortArg::Churn => Self::Churn,
            HotspotSortArg::Cognitive => Self::Cognitive,
            HotspotSortArg::Cyclomatic => Self::Cyclomatic,
            HotspotSortArg::Nesting => Self::Nesting,
            HotspotSortArg::Lines => Self::Lines,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ColorArg {
    Auto,
    Always,
    Never,
}

impl From<ColorArg> for ColorPreference {
    fn from(arg: ColorArg) -> Self {
        match arg {
            ColorArg::Auto => Self::Auto,
            ColorArg::Always => Self::Always,
            ColorArg::Never => Self::Never,
        }
    }
}

/// Value parser for a flag that takes no value: `set` when it is passed, `unset` otherwise.
fn flag<T>(set: T, unset: T) -> impl TypedValueParser<Value = T>
where
    T: Clone + Send + Sync + 'static,
{
    BoolishValueParser::new().map(move |passed| if passed { set.clone() } else { unset.clone() })
}

/// Value parser for an official pack name or alias, resolved to the pack's canonical name.
fn parse_catalog_pack(name: &str) -> Result<PackName, Error> {
    if let Some(pack) = Catalog::embedded().find(name) {
        return PackName::new(pack.name());
    }
    let flag = if name.contains("://") || name.starts_with("git@") {
        Some("--git")
    } else if name.contains(['/', '\\']) || name.starts_with('.') {
        Some("--path")
    } else {
        None
    };
    let name = name.to_owned();
    Err(match flag {
        Some(flag) => Error::PackNameIsSource { name, flag },
        None => Error::UnknownPack { name },
    })
}

impl Cli {
    /// Determine which top-level command was requested.
    #[must_use]
    pub fn command_mode(&self) -> CommandMode<'_> {
        match &self.command {
            Command::Report(args) => CommandMode::Report(args),
            Command::Diff(args) => CommandMode::Diff(args),
            Command::Explain(args) => CommandMode::Explain(args),
            Command::Hotspots(args) => CommandMode::Hotspots(args),
            Command::Lang { action } => CommandMode::Lang(action.resolve()),
            Command::Skill { action } => CommandMode::Skill(*action),
            Command::SelfUpdate { action } => CommandMode::SelfUpdate(*action),
        }
    }

    /// Requested color preference.
    #[must_use]
    pub fn color_preference(&self) -> ColorPreference {
        self.color.into()
    }
}

impl LangSubcommand {
    fn resolve(&self) -> LangCommand {
        match self {
            Self::Add {
                names,
                paths,
                git,
                reinstall,
            } => LangCommand::Add {
                sources: names
                    .iter()
                    .cloned()
                    .map(PackSource::Catalog)
                    .chain(paths.iter().cloned().map(PackSource::Path))
                    .chain(git.iter().cloned().map(PackSource::Git))
                    .collect(),
                reinstall: *reinstall,
            },
            // `--available` conflicts with `--active`, so at most one of them is not `Installed`.
            Self::List {
                available,
                active,
                config,
            } => match (*available, *active) {
                (_, ListScope::Active) => LangCommand::ListActive {
                    config: config.clone(),
                },
                (ListScope::Available, _) => LangCommand::List {
                    scope: PackListScope::Available,
                },
                _ => LangCommand::List {
                    scope: PackListScope::Installed,
                },
            },
            Self::Remove { names } => LangCommand::Remove {
                names: names.clone(),
            },
            Self::Update { names, reinstall } => LangCommand::Update {
                names: names.clone(),
                reinstall: *reinstall,
            },
            Self::Init { dir, name } => LangCommand::Init {
                dir: dir.clone(),
                name: name.clone(),
            },
            Self::Cache { action } => LangCommand::Cache {
                mode: match action {
                    CacheSubcommand::Clean => CacheMaintenance::Clean,
                    CacheSubcommand::Prune => CacheMaintenance::Prune,
                },
            },
        }
    }
}

impl ReportArgs {
    /// Target paths to scan (defaults to `.`).
    #[must_use]
    pub fn resolved_paths(&self) -> Vec<Utf8PathBuf> {
        resolve_paths(&self.paths)
    }

    /// Discovery, filtering, and output options.
    #[must_use]
    pub const fn analysis(&self) -> &AnalysisArgs {
        &self.analysis
    }

    /// Requested view: overview, `--dirs`, `--files`, `--functions`, `--metric`, or `--duplicates`.
    #[must_use]
    pub fn view(&self) -> ViewMode {
        // `--files`, `--functions`, `--dirs`, `--duplicates`, and `--metric` conflict.
        if let Some(metric) = self.metric {
            ViewMode::Metric(metric.into())
        } else if self.duplicates == ViewMode::Duplicates {
            self.duplicates
        } else if self.dirs == ViewMode::Dirs {
            self.dirs
        } else if self.functions == ViewMode::Functions {
            self.functions
        } else {
            self.files
        }
    }

    /// Configured minimum-threshold filters for `--functions`, `--files`, and `--metric`.
    #[must_use]
    pub fn metric_filters(&self) -> MetricFilters {
        let mut filters = MetricFilters::new();
        if let Some(min) = self.min_cognitive {
            filters = filters.with_min_cognitive(min);
        }
        if let Some(min) = self.min_cyclomatic {
            filters = filters.with_min_cyclomatic(min);
        }
        if let Some(min) = self.min_nesting {
            filters = filters.with_min_nesting(min);
        }
        if let Some(min) = self.min_exits {
            filters = filters.with_min_exits(min);
        }
        if let Some(min) = self.analysis.min_lines {
            filters = filters.with_min_lines(min);
        }
        filters
    }

    /// Build file-discovery options for this report view (skipping duplication when unused).
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        let view = self.view();
        let min_lines_target = match view {
            ViewMode::Overview | ViewMode::Dirs | ViewMode::Duplicates => {
                MinLinesTarget::Duplication
            }
            ViewMode::Files | ViewMode::Functions | ViewMode::Metric(_) => {
                MinLinesTarget::MetricFilter
            }
        };
        let opts = self.analysis.walk_options_for(config, min_lines_target)?;
        Ok(match (view, self.analysis.output_format()) {
            (ViewMode::Files | ViewMode::Functions | ViewMode::Metric(_), OutputFormat::Text) => {
                opts.without_duplication()
            }
            (ViewMode::Overview | ViewMode::Dirs | ViewMode::Duplicates, OutputFormat::Text)
            | (
                ViewMode::Overview
                | ViewMode::Files
                | ViewMode::Functions
                | ViewMode::Dirs
                | ViewMode::Duplicates
                | ViewMode::Metric(_),
                OutputFormat::Json,
            ) => opts,
        })
    }

    /// Build output rendering options for this report invocation.
    #[must_use]
    pub fn render_options(&self, color: ColorPreference) -> RenderOptions {
        let mut options = self
            .analysis
            .render_options(self.view(), color)
            .with_filters(self.metric_filters())
            .with_duplicate_sort(self.dupe_sort.into())
            .with_duplicate_layout(self.by_file);
        if let Some(depth) = self.depth {
            options = options.with_dir_depth(depth);
        }
        options
    }
}

impl DiffArgs {
    /// Raw git ref or range string passed on the command line.
    #[must_use]
    pub fn base_ref(&self) -> &str {
        &self.base_ref
    }

    /// Parsed git diff specification (`REF`, `BASE..HEAD`, or `BASE...HEAD`).
    #[must_use]
    pub fn diff_spec(&self) -> DiffSpec {
        DiffSpec::parse(&self.base_ref)
    }

    /// Target paths to compare (defaults to `.`).
    #[must_use]
    pub fn resolved_paths(&self) -> Vec<Utf8PathBuf> {
        resolve_paths(&self.paths)
    }

    /// Discovery, filtering, and output options.
    #[must_use]
    pub const fn analysis(&self) -> &AnalysisArgs {
        &self.analysis
    }
}

impl ExplainArgs {
    /// Raw `<FILE>` or `<FILE>:<LINE>` target string.
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Optional explicit `--config` path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Utf8Path> {
        self.config.as_deref()
    }

    /// Language override and `--function` filter options.
    #[must_use]
    pub fn explain_options(&self) -> ExplainOptions {
        ExplainOptions::new()
            .with_language(self.language.clone())
            .with_functions(self.functions.clone())
    }

    /// Build output rendering options for `bp explain`.
    #[must_use]
    pub fn render_options(&self, color: ColorPreference) -> RenderOptions {
        RenderOptions::new(ViewMode::Functions, self.json, self.sort.into(), self.top)
            .with_color(color)
    }
}

impl HotspotsArgs {
    /// Target paths to analyze (defaults to `.`).
    #[must_use]
    pub fn resolved_paths(&self) -> Vec<Utf8PathBuf> {
        resolve_paths(&self.paths)
    }

    /// Git history window for commit churn counts.
    #[must_use]
    pub fn since(&self) -> &str {
        &self.since
    }

    /// Discovery, filtering, and output options.
    #[must_use]
    pub const fn discovery(&self) -> &DiscoveryArgs {
        &self.discovery
    }

    /// Build output rendering options, defaulting to 20 rows in text mode when `--top` is omitted.
    #[must_use]
    pub fn render_options(&self, color: ColorPreference) -> HotspotsRenderOptions {
        let format = self.discovery.output_format();
        let top = match (self.top, format) {
            (Some(limit), OutputFormat::Text | OutputFormat::Json) => Some(limit),
            (None, OutputFormat::Text) => Some(DEFAULT_HOTSPOTS_TOP),
            (None, OutputFormat::Json) => None,
        };
        HotspotsRenderOptions::new(format, self.sort.into(), top).with_color(color)
    }
}

fn resolve_paths(paths: &[Utf8PathBuf]) -> Vec<Utf8PathBuf> {
    if paths.is_empty() {
        vec![Utf8PathBuf::from(".")]
    } else {
        paths.to_vec()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MinLinesTarget {
    Duplication,
    MetricFilter,
}

impl DiscoveryArgs {
    /// Optional explicit `--config` path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Utf8Path> {
        self.config.as_deref()
    }

    /// Build file-discovery options from these flags and `config`'s excludes, validating `--lang` names.
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        let registry = config.registry();
        let mut selected = HashSet::new();
        for name in &self.languages {
            let Some(spec) = registry.resolve_cli_name(name) else {
                return Err(Error::UnknownLanguage {
                    name: name.clone(),
                    installed: registry
                        .iter()
                        .map(|spec| spec.slug().to_string())
                        .collect(),
                });
            };
            selected.insert(spec.slug().clone());
        }

        let mut globs = self.globs.clone();
        for exclude in &self.excludes {
            if exclude.starts_with('!') {
                globs.push(exclude.clone());
            } else {
                globs.push(format!("!{exclude}"));
            }
        }

        let options = WalkOptions::new(selected)
            .with_globs(globs)
            .with_excludes(config.excludes().to_vec())
            .with_duplication(config.duplication());
        Ok(match self.threads {
            Some(threads) => options.with_threads(threads),
            None => options,
        })
    }

    /// Requested output format (`--json` vs text).
    #[must_use]
    pub const fn output_format(&self) -> OutputFormat {
        self.json
    }
}

impl AnalysisArgs {
    /// Optional explicit `--config` path.
    #[must_use]
    pub fn config_path(&self) -> Option<&Utf8Path> {
        self.discovery.config_path()
    }

    /// Build file-discovery options from these flags and `config`'s excludes, validating `--lang` names.
    pub fn walk_options(&self, config: &Config) -> Result<WalkOptions, Error> {
        self.walk_options_for(config, MinLinesTarget::Duplication)
    }

    fn walk_options_for(
        &self,
        config: &Config,
        min_lines_target: MinLinesTarget,
    ) -> Result<WalkOptions, Error> {
        let mut duplication = config.duplication();
        if let Some(min_tokens) = self.min_tokens {
            duplication = duplication.with_min_tokens(min_tokens);
        }
        if min_lines_target == MinLinesTarget::Duplication
            && let Some(min_lines) = self.min_lines
        {
            duplication = duplication.with_min_lines(min_lines);
        }
        match self.normalized {
            NormalizationFlag::Inherit => {}
            NormalizationFlag::Normalized => {
                duplication = duplication.with_normalization(TokenNormalization::Normalized);
            }
        }

        Ok(self
            .discovery
            .walk_options(config)?
            .with_duplication(duplication))
    }

    /// Requested output format (`--json` vs text).
    #[must_use]
    pub const fn output_format(&self) -> OutputFormat {
        self.discovery.output_format()
    }

    /// Build output rendering options for `view`.
    #[must_use]
    pub fn render_options(&self, view: ViewMode, color: ColorPreference) -> RenderOptions {
        RenderOptions::new(
            view,
            self.discovery.output_format(),
            self.sort.into(),
            self.top,
        )
        .with_color(color)
        .with_snippet(self.snippet)
    }
}
