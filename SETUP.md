# Set up backpressure (`bp`)

These steps are for a coding agent installing `bp` for its user. Run them from the root of the user's repository. When setup is done, continue with whatever else the user asked for in the same prompt.

## 1. Install `bp`

Install the prebuilt binary for this machine. On Linux or macOS:

```sh
mkdir -p ~/.local/bin
curl -fsSL "https://github.com/joshuadavidthomas/backpressure/releases/latest/download/bp_$(uname -s | tr '[:upper:]' '[:lower:]')_$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/').tar.gz" | tar -xz -C ~/.local/bin bp
```

On Windows, download `bp_windows_amd64.zip` (or `bp_windows_arm64.zip` on ARM) from https://github.com/joshuadavidthomas/backpressure/releases/latest and extract `bp.exe` into a directory on `PATH`.

- If `bp` is not found afterwards, the directory is missing from `PATH`. Tell the user, and use the full path for the rest of setup.
- If there is no prebuilt binary for this machine, build `bp` with `cargo install backpressure` instead. It needs the Rust version pinned in `rust-toolchain.toml` (or newer): if `cargo` is missing, ask the user before installing Rust with [rustup](https://rustup.rs), since it changes their system. The build takes a few minutes and installs `bp` to `~/.cargo/bin`.
- Step 2 also needs `git` and a C compiler (`cc`, `clang`, or `gcc`) on `PATH`.

## 2. Install language packs for the repository

`bp` ships without parsers; each language is a separate pack. Run `bp report` in the repository. When packs are missing for files it finds, it prints the `bp lang add ...` command to install them; run that command. It compiles each parser with the C compiler, which takes a few seconds per language. `bp lang list --available` shows every official pack; `bp` skips files in languages without one.

This step is done when `bp report` prints an `Overview` table with no `Skipped N <Language> files (no pack installed — run: bp lang add ...)` line after it. If the repository has no files in any supported language, tell the user and stop.

## 3. Install the companion skill

The skill is a short instruction file that coding agents load when a task involves complexity, so agents in later sessions know `bp` exists. `bp` carries it, so it always matches the installed version:

```sh
bp skill install
```

It writes the skill to `~/.agents/skills/backpressure`, which most coding agents read, and to Claude Code's skills directory when Claude Code is installed. Tell the user where it installed. `bp skill status` shows the same locations later.

## 4. Make checking edits a habit

A skill lets agents discover `bp`, but they use it after edits more reliably when the repository's instructions name it. Ask the user whether to add this line to the repository's `AGENTS.md`, or to `CLAUDE.md` if that is the instructions file the repository uses (if it has neither, offer to create `AGENTS.md`):

```markdown
Run `bp diff` after editing code. When a function's complexity jumps, simplify it or tell me why the increase is worth it. `bp --help` explains the metrics.
```

Add it only if the user agrees, and leave the commit to them.

## 5. Show the user what `bp` finds

Read `bp --help` before your first analysis. It explains the metrics, how to triage complex code, and how to check your own edits with `bp diff`.

Unless the user asked for something else, run `bp report --by function --top 5`, read those functions, and tell the user what makes each one complex.

## What setup changes

- The `bp` binary in `~/.local/bin` (or wherever step 1 put it). Delete it to remove it; if step 1 built it with `cargo`, run `cargo uninstall backpressure` instead.
- Rust, if step 1 installed it with the user's approval. Remove it with `rustup self uninstall`.
- Language packs in `~/.local/share/backpressure/langs` and parser sources in `~/.cache/backpressure`. Delete both directories to remove them. `XDG_DATA_HOME`, `XDG_CACHE_HOME`, `BP_LANGS_DIR`, and `BP_CACHE_DIR` move these directories when set.
- The `backpressure` skill in `~/.agents/skills` and Claude Code's skills directory. Remove it with `bp skill remove`, before uninstalling `bp`.

Setup changes the user's repository only if they approve the line in step 4.
