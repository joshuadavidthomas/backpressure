use std::ffi::c_void;
use std::io::BufWriter;
use std::io::Write;
use std::process::ExitCode;

use backpressure::churn::analyze_hotspots;
use backpressure::cli::Cli;
use backpressure::cli::CommandMode;
use backpressure::cli::DiffArgs;
use backpressure::cli::ExplainArgs;
use backpressure::cli::HotspotsArgs;
use backpressure::cli::LangCommand;
use backpressure::cli::ReportArgs;
use backpressure::cli::SelfCommand;
use backpressure::cli::SkillCommand;
use backpressure::config::Config;
use backpressure::config::load_config;
use backpressure::diff::analyze_diff_spec;
use backpressure::error::Error;
use backpressure::error::InvalidPackNameReason;
use backpressure::explain::ExplainTarget;
use backpressure::explain::explain_target;
use backpressure::pack::PackName;
use backpressure::pack::cache_dir;
use backpressure::pack::inspect_installed_packs;
use backpressure::pack::install::CacheMaintenance;
use backpressure::pack::install::InstallAction;
use backpressure::pack::install::init_pack;
use backpressure::pack::install::install_packs_parallel;
use backpressure::pack::install::maintain_cache;
use backpressure::pack::install::remove_pack;
use backpressure::pack::install::update_packs;
use backpressure::pack::packs_dir;
use backpressure::report::ColorPreference;
use backpressure::report::ViewMode;
use backpressure::report::render;
use backpressure::report::render_diff;
use backpressure::report::render_explain;
use backpressure::report::render_hotspots;
use backpressure::report::render_languages;
use backpressure::report::render_pack_list;
use backpressure::selfupdate::Applied;
use backpressure::selfupdate::Executable;
use backpressure::selfupdate::InstallOwner;
use backpressure::selfupdate::Installed;
use backpressure::selfupdate::UpdateStatus;
use backpressure::selfupdate::Updater;
use backpressure::skill::SKILL_MD;
use backpressure::skill::SkillState;
use backpressure::skill::skill_locations;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::Parser;
use tabwriter::TabWriter;

/// Parse with mimalloc instead of the system allocator. Tree-sitter allocates throughout a parse,
/// and with a parser on every core the macOS allocator's contention more than doubled parse time.
fn use_mimalloc_for_tree_sitter() {
    let allocator = tree_sitter::Allocator {
        malloc: ts_malloc,
        calloc: ts_calloc,
        realloc: ts_realloc,
        free: libmimalloc_sys::mi_free,
    };
    // SAFETY: the four functions come from one allocator, return libc-aligned memory, never
    // return null for a non-zero size, and are installed before any other tree-sitter call, on
    // the main thread, before workers start.
    unsafe { tree_sitter::set_allocator(Some(allocator)) };
}

/// Abort when out of memory, as tree-sitter's own allocator does, instead of returning null.
fn or_abort(ptr: *mut c_void, size: usize) -> *mut c_void {
    if ptr.is_null() && size != 0 {
        std::process::abort();
    }
    ptr
}

unsafe extern "C" fn ts_malloc(size: usize) -> *mut c_void {
    // SAFETY: `mi_malloc` accepts any size.
    or_abort(unsafe { libmimalloc_sys::mi_malloc(size) }, size)
}

unsafe extern "C" fn ts_calloc(count: usize, size: usize) -> *mut c_void {
    // SAFETY: `mi_calloc` accepts any count and size, returning null on overflow.
    or_abort(
        unsafe { libmimalloc_sys::mi_calloc(count, size) },
        count.saturating_mul(size),
    )
}

unsafe extern "C" fn ts_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: tree-sitter only passes null or a pointer from these same functions.
    or_abort(unsafe { libmimalloc_sys::mi_realloc(ptr, size) }, size)
}

fn main() -> ExitCode {
    use_mimalloc_for_tree_sitter();
    let cli = Cli::parse();
    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    let color = cli.color_preference();
    match cli.command_mode() {
        CommandMode::Lang(cmd) => run_lang(&cmd, color, &mut writer),
        CommandMode::Skill(cmd) => run_skill(cmd, &mut writer),
        CommandMode::SelfUpdate(SelfCommand::Check) => run_self_check(&mut writer),
        CommandMode::SelfUpdate(SelfCommand::Update) => run_self_update(&mut writer),
        CommandMode::Diff(args) => run_diff(args, color, &mut writer),
        CommandMode::Explain(args) => run_explain(args, color, &mut writer),
        CommandMode::Hotspots(args) => run_hotspots(args, color, &mut writer),
        CommandMode::Report(args) => run_report(args, color, &mut writer),
    }
}

/// Report a failed command, staying quiet when the reader closed the pipe early: that is how
/// `bp report --json | head` ends, not a failure.
fn output_failed(err: &Error) -> ExitCode {
    if err.is_broken_pipe() {
        return ExitCode::SUCCESS;
    }
    eprintln!("error: {err}");
    ExitCode::FAILURE
}

fn run_lang<W: Write>(command: &LangCommand, color: ColorPreference, writer: &mut W) -> ExitCode {
    match execute_lang_command(command, color, writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => output_failed(&err),
    }
}

fn run_skill<W: Write>(command: SkillCommand, writer: &mut W) -> ExitCode {
    match execute_skill_command(command, writer).and_then(|()| writer.flush().map_err(Error::Write))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => output_failed(&err),
    }
}

/// `bp self check`: exit 0 when up to date, 1 when an update is available, 2 when this build
/// can't be compared, and 3 when the check fails.
fn run_self_check<W: Write>(writer: &mut W) -> ExitCode {
    let check = match Updater::for_this_build().and_then(|updater| updater.check()) {
        Ok(check) => check,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(3);
        }
    };
    let current = check.current();
    let latest = check.latest();
    let (message, code) = match check.status() {
        UpdateStatus::UpToDate => (
            format!("bp {current} is up to date (latest release: {latest})."),
            0,
        ),
        UpdateStatus::Available => {
            let cargo = Executable::current()
                .is_ok_and(|executable| executable.owner() == InstallOwner::Cargo);
            let how = if cargo {
                "cargo install backpressure"
            } else {
                "bp self update"
            };
            (
                format!(
                    "bp {latest} is available (this is {current}): run `{how}`.\nRelease notes: {}",
                    check.release_url()
                ),
                1,
            )
        }
        UpdateStatus::NotComparable => (
            format!(
                "The latest release is bp {latest}. This bp ({current}) is not a stable release build, so it can't be compared."
            ),
            2,
        ),
    };
    match writeln!(writer, "{message}").and_then(|()| writer.flush()) {
        Ok(()) => ExitCode::from(code),
        Err(err) => output_failed(&Error::Write(err)),
    }
}

fn run_self_update<W: Write>(writer: &mut W) -> ExitCode {
    match execute_self_update(writer) {
        Ok(code) => code,
        Err(err) => output_failed(&err),
    }
}

fn execute_self_update<W: Write>(writer: &mut W) -> Result<ExitCode, Error> {
    let updater = Updater::for_this_build()?;
    let executable = Executable::current()?;
    let current = updater.installable(&executable)?;
    let check = updater.check()?;
    if check.status() != UpdateStatus::Available {
        writeln!(writer, "bp {current} is already the latest release.")?;
        return Ok(ExitCode::SUCCESS);
    }
    let (installed, error) = match updater.apply(&check, &executable)? {
        Applied::Installed(installed) => (installed, None),
        Applied::InstalledWithError(installed, err) => (installed, Some(err)),
    };
    writeln!(
        writer,
        "Updated bp {} -> {} at {}",
        installed.previous(),
        installed.version(),
        installed.executable().display()
    )?;
    writer.flush()?;
    if let Some(err) = error {
        eprintln!("error: {err}");
        eprintln!("The new bp is installed; run `bp lang update` to update your language packs.");
        return Ok(ExitCode::FAILURE);
    }
    Ok(update_packs_with(&installed))
}

/// Run the new executable's `bp lang update`: it fetches packs from the new release's tag.
fn update_packs_with(installed: &Installed) -> ExitCode {
    let status = std::process::Command::new(installed.executable())
        .args(["lang", "update"])
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => {
            eprintln!(
                "error: bp {} is installed, but `bp lang update` failed; run it again.",
                installed.version()
            );
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!(
                "error: bp {} is installed, but `bp lang update` could not start: {err}",
                installed.version()
            );
            ExitCode::FAILURE
        }
    }
}

fn execute_skill_command<W: Write>(command: SkillCommand, writer: &mut W) -> Result<(), Error> {
    if command == SkillCommand::Show {
        return write!(writer, "{SKILL_MD}").map_err(Error::Write);
    }
    let mut locations = skill_locations()?;
    if command == SkillCommand::Remove {
        // `npx skills add` links Claude Code's skill to `~/.agents/skills`; unlink it first.
        locations.reverse();
    }
    let mut table = TabWriter::new(&mut *writer).padding(2);
    for location in locations {
        let state = match command {
            SkillCommand::Install => location.install()?,
            SkillCommand::Remove => location.remove()?,
            SkillCommand::Status | SkillCommand::Show => location.state()?,
        };
        let line = match (command, state) {
            (_, SkillState::AgentAbsent) => format!("skipped ({state})"),
            (SkillCommand::Install, SkillState::Current) => "already up to date".to_owned(),
            (SkillCommand::Install, SkillState::Missing) => "installed".to_owned(),
            (SkillCommand::Install, SkillState::Outdated) => "updated".to_owned(),
            (SkillCommand::Remove, SkillState::Current | SkillState::Outdated) => {
                "removed".to_owned()
            }
            (SkillCommand::Remove, SkillState::Missing) => "not installed".to_owned(),
            (
                SkillCommand::Install
                | SkillCommand::Remove
                | SkillCommand::Status
                | SkillCommand::Show,
                _,
            ) => state.to_string(),
        };
        writeln!(table, "{}\t{line}\t{}", location.target(), location.dir())
            .map_err(Error::Write)?;
    }
    table.flush().map_err(Error::Write)
}

fn execute_lang_command<W: Write>(
    command: &LangCommand,
    color: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    match command {
        LangCommand::Add { sources, reinstall } => {
            let root = packs_dir()?;
            let installed = install_packs_parallel(&root, sources, *reinstall)?;
            write_pack_outcomes(writer, &installed, "Installed")
        }
        LangCommand::List { scope } => {
            let root = packs_dir()?;
            let entries = inspect_installed_packs(&root)?;
            render_pack_list(&entries, *scope, color, writer)
        }
        LangCommand::ListActive { config } => {
            let loaded = load_config(Utf8Path::new("."), config.as_deref())?;
            render_languages(loaded.registry(), color, writer)
        }
        LangCommand::Remove { names } => {
            let root = packs_dir()?;
            for name in names {
                let removed = remove_pack(&root, name)?;
                writeln!(writer, "Removed pack `{name}` ({removed})").map_err(Error::Write)?;
            }
            Ok(())
        }
        LangCommand::Update { names, reinstall } => {
            let root = packs_dir()?;
            let updated = update_packs(&root, names, *reinstall)?;
            if updated.is_empty() {
                writeln!(writer, "No language packs installed.").map_err(Error::Write)?;
                Ok(())
            } else {
                write_pack_outcomes(writer, &updated, "Updated")
            }
        }
        LangCommand::Init { dir, name } => {
            let pack_name = match name {
                Some(explicit) => explicit.clone(),
                None => PackName::new(dir.file_name().ok_or_else(|| Error::InvalidPackName {
                    name: dir.to_string(),
                    reason: InvalidPackNameReason::MissingDirName,
                })?)?,
            };
            let manifest = init_pack(dir, &pack_name)?;
            writeln!(
                writer,
                "Initialized language pack `{pack_name}` at {manifest}"
            )
            .map_err(Error::Write)?;
            Ok(())
        }
        LangCommand::Cache { mode } => {
            let root = cache_dir()?;
            let report = maintain_cache(&root, *mode)?;
            let verb = match mode {
                CacheMaintenance::Clean => "Cleaned",
                CacheMaintenance::Prune => "Pruned",
            };
            let noun = if report.removed_entries() == 1 {
                "entry"
            } else {
                "entries"
            };
            writeln!(
                writer,
                "{verb} {} cache {noun} in {root}",
                report.removed_entries()
            )
            .map_err(Error::Write)?;
            Ok(())
        }
    }
}

fn write_pack_outcomes<W: Write>(
    writer: &mut W,
    packs: &[backpressure::pack::install::InstalledPack],
    verb: &str,
) -> Result<(), Error> {
    for pack in packs {
        let langs = pack.languages().join(", ");
        match pack.action() {
            InstallAction::Installed => {
                writeln!(
                    writer,
                    "{verb} pack `{}` v{} ({langs}) -> {}",
                    pack.name(),
                    pack.version(),
                    pack.dest()
                )
                .map_err(Error::Write)?;
            }
            InstallAction::AlreadyUpToDate => {
                writeln!(
                    writer,
                    "Pack `{}` v{} ({langs}) is already up to date",
                    pack.name(),
                    pack.version()
                )
                .map_err(Error::Write)?;
            }
        }
    }
    Ok(())
}

fn load_active_config(
    config_path: Option<&Utf8Path>,
    paths: &[Utf8PathBuf],
) -> Result<Config, ExitCode> {
    let search_start = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), |p| p.as_path());
    load_config(search_start, config_path).map_err(|err| {
        eprintln!("error: {err}");
        ExitCode::FAILURE
    })
}

fn run_diff<W: Write>(args: &DiffArgs, color: ColorPreference, writer: &mut W) -> ExitCode {
    let paths = args.resolved_paths();
    let analysis = args.analysis();
    let Ok(config) = load_active_config(analysis.config_path(), &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match analysis.walk_options(&config) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let diff_report =
        match analyze_diff_spec(&paths, &args.diff_spec(), config.registry(), &walk_options) {
            Ok(report) => report,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        };
    let options = analysis.render_options(ViewMode::Overview, color);
    match render_diff(&diff_report, options, writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => output_failed(&err),
    }
}

fn run_hotspots<W: Write>(args: &HotspotsArgs, color: ColorPreference, writer: &mut W) -> ExitCode {
    let paths = args.resolved_paths();
    let discovery = args.discovery();
    let Ok(config) = load_active_config(discovery.config_path(), &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match discovery.walk_options(&config) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let report = match analyze_hotspots(&paths, args.since(), config.registry(), &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    match render_hotspots(&report, args.render_options(color), writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => output_failed(&err),
    }
}

fn run_explain<W: Write>(args: &ExplainArgs, color: ColorPreference, writer: &mut W) -> ExitCode {
    let target = match ExplainTarget::parse(args.target()) {
        Ok(target) => target,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let config = match load_config(target.path(), args.config_path()) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let options = args.explain_options();
    let explanation = match explain_target(&target, config.registry(), &options) {
        Ok(explanation) => explanation,
        Err(err @ Error::UnknownLanguage { .. }) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    match render_explain(&explanation, args.render_options(color), writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => output_failed(&err),
    }
}

fn run_report<W: Write>(args: &ReportArgs, color: ColorPreference, writer: &mut W) -> ExitCode {
    let paths = args.resolved_paths();
    let analysis = args.analysis();
    let Ok(config) = load_active_config(analysis.config_path(), &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match args.walk_options(&config) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let report = match analyze_paths(&paths, config.registry(), &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    match render(&report, args.render_options(color), writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => output_failed(&err),
    }
}
