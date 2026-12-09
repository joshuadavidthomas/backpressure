use std::io::BufWriter;
use std::io::Write;
use std::process::ExitCode;

use backpressure::cli::Cli;
use backpressure::cli::CommandMode;
use backpressure::config::load_registry;
use backpressure::diff::analyze_diff;
use backpressure::lang::LanguageRegistry;
use backpressure::report::render;
use backpressure::report::render_diff;
use backpressure::report::render_languages;
use backpressure::walk::analyze_paths;
use camino::Utf8Path;
use camino::Utf8PathBuf;
use clap::Parser;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = cli.resolved_paths();
    let search_start = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), |p| p.as_path());

    let registry = match load_registry(search_start, cli.config_path()) {
        Ok(reg) => reg,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    match cli.command_mode() {
        CommandMode::ListLanguages => {
            if let Err(err) = render_languages(&registry, cli.color_preference(), &mut writer) {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        CommandMode::Diff(base_ref) => run_diff(&cli, &paths, &base_ref, &registry, &mut writer),
        CommandMode::Analyze => run_analyze(&cli, &paths, &registry, &mut writer),
    }
}

fn run_diff<W: Write>(
    cli: &Cli,
    paths: &[Utf8PathBuf],
    base_ref: &str,
    registry: &LanguageRegistry,
    writer: &mut W,
) -> ExitCode {
    let walk_options = match cli.walk_options(registry) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let diff_report = match analyze_diff(paths, base_ref, registry, &walk_options) {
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

fn run_analyze<W: Write>(
    cli: &Cli,
    paths: &[Utf8PathBuf],
    registry: &LanguageRegistry,
    writer: &mut W,
) -> ExitCode {
    let walk_options = match cli.walk_options(registry) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let report = match analyze_paths(paths, registry, &walk_options) {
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
