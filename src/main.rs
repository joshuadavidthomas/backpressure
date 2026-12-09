use std::io::{BufWriter, Write};
use std::process::ExitCode;

use camino::Utf8Path;
use clap::Parser;

use backpressure::cli::{Cli, CommandMode};
use backpressure::config::load_registry;
use backpressure::lang::{LanguageOrigin, LanguageRegistry};
use backpressure::report::render;
use backpressure::walk::analyze_paths;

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

    if cli.command_mode() == CommandMode::ListLanguages {
        return print_languages(&registry);
    }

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

    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());
    if let Err(err) = render(&report, cli.render_options(), &mut writer) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn print_languages(registry: &LanguageRegistry) -> ExitCode {
    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());
    if writeln!(
        writer,
        "  {:<14} {:<10} {:<14} extensions",
        "language", "origin", "display"
    )
    .is_err()
    {
        return ExitCode::FAILURE;
    }

    for spec in registry.iter() {
        let origin = match spec.origin() {
            LanguageOrigin::Builtin => "builtin",
            LanguageOrigin::Plugin => "plugin",
        };
        let exts = spec
            .extensions()
            .iter()
            .map(|ext| format!(".{ext}"))
            .collect::<Vec<_>>()
            .join(", ");
        if writeln!(
            writer,
            "  {:<14} {:<10} {:<14} {exts}",
            spec.slug(),
            origin,
            spec.display_name(),
        )
        .is_err()
        {
            return ExitCode::FAILURE;
        }
    }

    ExitCode::SUCCESS
}
