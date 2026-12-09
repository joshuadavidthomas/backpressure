use std::io::BufWriter;
use std::io::Write;
use std::process::ExitCode;

use backpressure::cli::Cli;
use backpressure::cli::CommandMode;
use backpressure::cli::LangCommand;
use backpressure::config::load_lang_downloads_policy;
use backpressure::config::load_registry;
use backpressure::diff::analyze_diff;
use backpressure::error::Error;
use backpressure::lang::LanguageRegistry;
use backpressure::pack::LangDownloads;
use backpressure::pack::cache_dir;
use backpressure::pack::git::Connectivity;
use backpressure::pack::inspect_installed_packs;
use backpressure::pack::install::CacheMaintenance;
use backpressure::pack::install::InstallAction;
use backpressure::pack::install::InstallOptions;
use backpressure::pack::install::ReinstallMode;
use backpressure::pack::install::init_pack;
use backpressure::pack::install::install_packs_parallel;
use backpressure::pack::install::maintain_cache;
use backpressure::pack::install::remove_pack;
use backpressure::pack::install::update_packs;
use backpressure::pack::packs_dir;
use backpressure::report::ColorPreference;
use backpressure::report::HintContext;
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

    match cli.command_mode() {
        CommandMode::Lang(cmd) => run_lang(&cli, &cmd, cli.color_preference(), &mut writer),
        CommandMode::ListLanguages => run_list_languages(&cli, &mut writer),
        CommandMode::Diff(base_ref) => run_diff_mode(&cli, &base_ref, &mut writer),
        CommandMode::Analyze => run_analyze_mode(&cli, &mut writer),
    }
}

fn run_lang<W: Write>(
    cli: &Cli,
    command: &LangCommand,
    color: ColorPreference,
    writer: &mut W,
) -> ExitCode {
    if let Err(err) = execute_lang_command(cli, command, color, writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn execute_lang_command<W: Write>(
    cli: &Cli,
    command: &LangCommand,
    color: ColorPreference,
    writer: &mut W,
) -> Result<(), Error> {
    let search_start = Utf8Path::new(".");
    let configured = load_lang_downloads_policy(search_start, cli.config_path());
    let downloads = cli.resolve_downloads(configured);
    let connectivity = cli.connectivity();

    match command {
        LangCommand::Add { targets, reinstall } => {
            let root = packs_dir()?;
            let options = InstallOptions::new(connectivity, *reinstall, downloads);
            let installed = install_packs_parallel(&root, targets, options)?;
            write_pack_outcomes(writer, &installed, "Installed")
        }
        LangCommand::List { scope } => {
            let root = packs_dir()?;
            let entries = inspect_installed_packs(&root)?;
            render_pack_list(&entries, *scope, color, writer)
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
            let options = InstallOptions::new(connectivity, *reinstall, downloads);
            let updated = update_packs(&root, names, options)?;
            if updated.is_empty() {
                writeln!(writer, "No language packs installed.").map_err(Error::Write)?;
                Ok(())
            } else {
                write_pack_outcomes(writer, &updated, "Updated")
            }
        }
        LangCommand::Init { dir, name } => {
            let pack_name = match name {
                Some(explicit) => explicit.as_str(),
                None => dir.file_name().ok_or_else(|| Error::InvalidPackName {
                    name: dir.to_string(),
                })?,
            };
            let manifest = init_pack(dir, pack_name)?;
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

fn load_active_registry(cli: &Cli, paths: &[Utf8PathBuf]) -> Result<LanguageRegistry, ExitCode> {
    let search_start = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), |p| p.as_path());
    load_registry(search_start, cli.config_path()).map_err(|err| {
        eprintln!("error: {err}");
        ExitCode::FAILURE
    })
}

fn run_list_languages<W: Write>(cli: &Cli, writer: &mut W) -> ExitCode {
    let paths = cli.resolved_paths();
    let Ok(registry) = load_active_registry(cli, &paths) else {
        return ExitCode::FAILURE;
    };
    if let Err(err) = render_languages(&registry, cli.color_preference(), writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_diff_mode<W: Write>(cli: &Cli, base_ref: &str, writer: &mut W) -> ExitCode {
    let paths = cli.resolved_paths();
    let Ok(registry) = load_active_registry(cli, &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match cli.walk_options(&registry) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let diff_report = match analyze_diff(&paths, base_ref, &registry, &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = render_diff(&diff_report, cli.render_options(), writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_analyze_mode<W: Write>(cli: &Cli, writer: &mut W) -> ExitCode {
    let paths = cli.resolved_paths();
    let search_start = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), |p| p.as_path());
    let configured = load_lang_downloads_policy(search_start, cli.config_path());
    let downloads = cli.resolve_downloads(configured);
    let connectivity = cli.connectivity();

    let Ok(registry) = load_active_registry(cli, &paths) else {
        return ExitCode::FAILURE;
    };
    let walk_options = match cli.walk_options(&registry) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let mut report = match analyze_paths(&paths, &registry, &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if downloads.is_automatic()
        && connectivity == Connectivity::Online
        && !report.uninstalled_packs().is_empty()
        && let Some(updated) = try_auto_install(cli, &paths, &report, connectivity)
    {
        report = updated;
    }

    let render_options = cli
        .render_options()
        .with_hint_context(HintContext::new(downloads, connectivity));
    if let Err(err) = render(&report, render_options, writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn try_auto_install(
    cli: &Cli,
    paths: &[Utf8PathBuf],
    report: &backpressure::metrics::RepoReport,
    connectivity: Connectivity,
) -> Option<backpressure::metrics::RepoReport> {
    let missing: Vec<String> = report
        .uninstalled_packs()
        .iter()
        .map(|hint| hint.pack().to_owned())
        .collect();
    eprintln!("Installing language packs: {}...", missing.join(", "));
    let install_opts = InstallOptions::new(
        connectivity,
        ReinstallMode::IfNeeded,
        LangDownloads::Automatic,
    );
    if let Err(err) =
        packs_dir().and_then(|root| install_packs_parallel(&root, &missing, install_opts))
    {
        eprintln!("warning: auto-install failed: {err}");
        return None;
    }
    let reloaded = load_active_registry(cli, paths).ok()?;
    let walk_options = cli.walk_options(&reloaded).ok()?;
    analyze_paths(paths, &reloaded, &walk_options).ok()
}
