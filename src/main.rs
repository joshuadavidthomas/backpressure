use std::io::BufWriter;
use std::io::Write;
use std::process::ExitCode;

use backpressure::cli::Cli;
use backpressure::cli::CommandMode;
use backpressure::cli::LangCommand;
use backpressure::config::load_registry;
use backpressure::diff::analyze_diff;
use backpressure::lang::LanguageRegistry;
use backpressure::pack::install::init_pack;
use backpressure::pack::install::install_pack;
use backpressure::pack::install::remove_pack;
use backpressure::pack::install::update_packs;
use backpressure::pack::list_installed_packs;
use backpressure::pack::packs_dir;
use backpressure::report::ColorPreference;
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
        CommandMode::Lang(cmd) => run_lang(&cmd, cli.color_preference(), &mut writer),
        CommandMode::ListLanguages => run_list_languages(&cli, &mut writer),
        CommandMode::Diff(base_ref) => run_diff_mode(&cli, &base_ref, &mut writer),
        CommandMode::Analyze => run_analyze_mode(&cli, &mut writer),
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
) -> Result<(), backpressure::error::Error> {
    let root = packs_dir()?;

    match command {
        LangCommand::Add { targets } => {
            for target in targets {
                let installed = install_pack(&root, target)?;
                let langs = installed.languages().join(", ");
                writeln!(
                    writer,
                    "Installed pack `{}` v{} ({langs}) -> {}",
                    installed.name(),
                    installed.version(),
                    installed.dest()
                )
                .map_err(backpressure::error::Error::Write)?;
            }
            Ok(())
        }
        LangCommand::List { scope } => {
            let installed = list_installed_packs(&root)?;
            render_pack_list(&installed, *scope, color, writer)
        }
        LangCommand::Remove { names } => {
            for name in names {
                let removed = remove_pack(&root, name)?;
                writeln!(writer, "Removed pack `{name}` ({removed})")
                    .map_err(backpressure::error::Error::Write)?;
            }
            Ok(())
        }
        LangCommand::Update { names } => {
            let updated = update_packs(&root, names)?;
            if updated.is_empty() {
                writeln!(writer, "No language packs installed.")
                    .map_err(backpressure::error::Error::Write)?;
            } else {
                for pack in updated {
                    let langs = pack.languages().join(", ");
                    writeln!(
                        writer,
                        "Updated pack `{}` v{} ({langs})",
                        pack.name(),
                        pack.version()
                    )
                    .map_err(backpressure::error::Error::Write)?;
                }
            }
            Ok(())
        }
        LangCommand::Init { dir, name } => {
            let pack_name = match name {
                Some(explicit) => explicit.as_str(),
                None => {
                    dir.file_name()
                        .ok_or_else(|| backpressure::error::Error::InvalidPackName {
                            name: dir.to_string(),
                        })?
                }
            };
            let manifest = init_pack(dir, pack_name)?;
            writeln!(
                writer,
                "Initialized language pack `{pack_name}` at {manifest}"
            )
            .map_err(backpressure::error::Error::Write)?;
            Ok(())
        }
    }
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
    let report = match analyze_paths(&paths, &registry, &walk_options) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = render(&report, cli.render_options(), writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
