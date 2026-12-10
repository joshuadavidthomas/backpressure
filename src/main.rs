use std::io::BufWriter;
use std::io::Write;
use std::process::ExitCode;

use backpressure::cli::AnalysisArgs;
use backpressure::cli::Cli;
use backpressure::cli::CommandMode;
use backpressure::cli::DiffArgs;
use backpressure::cli::LangCommand;
use backpressure::cli::ReportArgs;
use backpressure::config::load_registry;
use backpressure::diff::analyze_diff;
use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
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
use backpressure::report::render_languages;
use backpressure::report::render_pack_list;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::Parser;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    let color = cli.color_preference();
    match cli.command_mode() {
        CommandMode::Lang(cmd) => run_lang(&cmd, color, &mut writer),
        CommandMode::Diff(args) => run_diff(args, color, &mut writer),
        CommandMode::Report(args) => run_report(args, color, &mut writer),
    }
}

fn run_lang<W: Write>(command: &LangCommand, color: ColorPreference, writer: &mut W) -> ExitCode {
    if let Err(err) = execute_lang_command(command, color, writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn execute_lang_command<W: Write>(
    command: &LangCommand,
    color: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    match command {
        LangCommand::Add { targets, reinstall } => {
            let root = packs_dir()?;
            let installed = install_packs_parallel(&root, targets, *reinstall)?;
            write_pack_outcomes(writer, &installed, "Installed")
        }
        LangCommand::List { scope } => {
            let root = packs_dir()?;
            let entries = inspect_installed_packs(&root)?;
            render_pack_list(&entries, *scope, color, writer)
        }
        LangCommand::ListActive { config } => {
            let registry = load_registry(Utf8Path::new("."), config.as_deref())?;
            render_languages(&registry, color, writer)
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

fn load_active_registry(
    analysis: &AnalysisArgs,
    paths: &[Utf8PathBuf],
) -> Result<LanguageRegistry, ExitCode> {
    let search_start = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), |p| p.as_path());
    load_registry(search_start, analysis.config_path()).map_err(|err| {
        eprintln!("error: {err}");
        ExitCode::FAILURE
    })
}

fn run_diff<W: Write>(args: &DiffArgs, color: ColorPreference, writer: &mut W) -> ExitCode {
    let paths = args.resolved_paths();
    let analysis = args.analysis();
    let Ok(registry) = load_active_registry(analysis, &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match analysis.walk_options(&registry) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let diff_report = match analyze_diff(&paths, args.base_ref(), &registry, &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let options = analysis.render_options(ViewMode::Overview, color);
    if let Err(err) = render_diff(&diff_report, options, writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_report<W: Write>(args: &ReportArgs, color: ColorPreference, writer: &mut W) -> ExitCode {
    let paths = args.resolved_paths();
    let analysis = args.analysis();
    let Ok(registry) = load_active_registry(analysis, &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match analysis.walk_options(&registry) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let report = match analyze_paths(&paths, &registry, &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = render(&report, analysis.render_options(args.view(), color), writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
