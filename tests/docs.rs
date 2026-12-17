//! Every `bp` command shown in the docs and in CLI help must parse, so docs cannot drift from the CLI.

use backpressure::cli::Cli;
use clap::CommandFactory;
use clap::Parser;
use clap::error::ErrorKind;

const DOCS: [(&str, &str); 4] = [
    ("README.md", include_str!("../README.md")),
    (
        "integrations/swamp/README.md",
        include_str!("../integrations/swamp/README.md"),
    ),
    ("SETUP.md", include_str!("../SETUP.md")),
    (
        "skills/backpressure/SKILL.md",
        include_str!("../skills/backpressure/SKILL.md"),
    ),
];

/// Placeholders that stand in for a real value in prose, mapped to a value that parses.
const PLACEHOLDERS: [(&str, &str); 3] = [
    ("<COMMAND>", "report"),
    ("<command>", "report"),
    (" ...", ""),
];

/// How completely a documented command must spell out its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// A full invocation (code block or help example): it must parse as written.
    Invocation,
    /// A command named in prose (`bp lang add`): required arguments may be left out.
    Mention,
}

fn is_command(text: &str) -> bool {
    text == "bp" || text.starts_with("bp ")
}

/// Text before an unquoted ` #` shell comment.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '#') if prev.is_whitespace() => return line[..i].trim_end(),
            _ => {}
        }
        prev = c;
    }
    line.trim_end()
}

/// Inline `` `code` `` spans in one line of prose.
fn inline_spans(line: &str) -> impl Iterator<Item = &str> {
    line.split('`').skip(1).step_by(2)
}

/// `bp` commands named in inline code spans of one line of prose.
fn mentions(line: &str) -> impl Iterator<Item = (Form, String)> {
    inline_spans(line)
        .filter(|span| is_command(span))
        .map(|span| (Form::Mention, span.to_owned()))
}

/// `bp` commands in a Markdown document: fenced code-block lines (with or without a `$ ` prompt)
/// and inline code spans.
fn markdown_commands(text: &str) -> Vec<(Form, String)> {
    let mut commands = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_block = !in_block;
        } else if in_block {
            let line = trimmed.strip_prefix("$ ").unwrap_or(trimmed);
            if is_command(line) {
                commands.push((Form::Invocation, strip_comment(line).to_owned()));
            }
        } else {
            commands.extend(mentions(line));
        }
    }
    commands
}

/// `bp` commands in rendered CLI help: lines of an `Examples:` section and inline code spans.
fn help_commands(text: &str) -> Vec<(Form, String)> {
    let mut commands = Vec::new();
    let mut in_examples = false;
    for line in text.lines() {
        if line == "Examples:" {
            in_examples = true;
            continue;
        }
        if in_examples && line.starts_with("  ") && is_command(line.trim()) {
            commands.push((Form::Invocation, strip_comment(line.trim()).to_owned()));
            continue;
        }
        in_examples = false;
        commands.extend(mentions(line));
    }
    commands
}

/// Split a shell command line into words, honoring single and double quotes.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut in_word = false;
    for c in line.chars() {
        match (quote, c) {
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            }
            (Some(q), _) if c == q => quote = None,
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            _ => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// Parse a documented command line, returning an error message when the CLI rejects it.
fn check(source: &str, form: Form, command: &str) -> Option<String> {
    let mut line = command.to_owned();
    for (placeholder, value) in PLACEHOLDERS {
        line = line.replace(placeholder, value);
    }
    match Cli::try_parse_from(shell_words(&line)) {
        Ok(_) => None,
        Err(err) if form == Form::Mention && err.kind() == ErrorKind::MissingRequiredArgument => {
            None
        }
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp
                    | ErrorKind::DisplayVersion
                    | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            ) =>
        {
            None
        }
        Err(err) => Some(format!("{source}: `{command}`\n{err}")),
    }
}

/// Rendered long help for `command` and every subcommand beneath it, labeled by command path.
fn rendered_help(command: &mut clap::Command, path: &str, out: &mut Vec<(String, String)>) {
    out.push((
        format!("{path} --help"),
        command.render_long_help().to_string(),
    ));
    for sub in command.get_subcommands_mut() {
        let sub_path = format!("{path} {}", sub.get_name());
        rendered_help(sub, &sub_path, out);
    }
}

#[test]
fn documented_commands_parse() {
    let mut checked = 0usize;
    let mut failures = Vec::new();

    for (source, text) in DOCS {
        for (form, command) in markdown_commands(text) {
            checked += 1;
            failures.extend(check(source, form, &command));
        }
    }

    let mut root = Cli::command();
    root.build();
    let mut helps = Vec::new();
    rendered_help(&mut root, "bp", &mut helps);
    for (source, text) in &helps {
        for (form, command) in help_commands(text) {
            checked += 1;
            failures.extend(check(source, form, &command));
        }
    }

    assert!(
        checked > 20,
        "expected to find documented commands, found {checked}"
    );
    assert!(
        failures.is_empty(),
        "documented commands that do not parse:\n\n{}",
        failures.join("\n\n")
    );
}

#[test]
fn shell_words_honors_quotes_and_comments() {
    assert_eq!(
        shell_words(strip_comment(
            "bp report -g 'src/**' --exclude \"a b\"   # note"
        )),
        ["bp", "report", "-g", "src/**", "--exclude", "a b"]
    );
}
