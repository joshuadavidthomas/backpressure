# Set up backpressure (`bp`)

These steps are for a coding agent installing `bp` for its user. Run them from the root of the user's repository. When setup is done, continue with whatever else the user asked for in the same prompt.

## 1. Install `bp`

`bp` builds from source. It needs Rust 1.99.1 or newer, `git`, and a C compiler (`cc`, `clang`, or `gcc`) on `PATH`.

```sh
cargo install --git https://github.com/joshuadavidthomas/backpressure
```

- If `cargo` is missing, ask the user before installing Rust with [rustup](https://rustup.rs), since it changes their system.
- If the build fails with an error about the Rust version, run `rustup update stable` and build again.
- The build takes a few minutes. It installs `bp` to `~/.cargo/bin`; if `bp` is not found afterwards, that directory is missing from `PATH`.

## 2. Install language packs for the repository

`bp` ships without parsers; each language is a separate pack. Run `bp report` in the repository. When packs are missing for files it finds, it prints the `bp lang add ...` command to install them; run that command. It compiles each parser with the C compiler, which takes a few seconds per language. `bp lang list --available` shows every official pack; `bp` skips files in languages without one.

This step is done when `bp report` prints an `Overview` table with no `Skipped N <Language> files (no pack installed — run: bp lang add ...)` line after it. If the repository has no files in any supported language, tell the user and stop.

## 3. Install the companion skill

The skill is a short instruction file that coding agents load when a task involves complexity, so agents in later sessions know `bp` exists. It needs Node.js 22.20 or newer:

```sh
npx skills add joshuadavidthomas/backpressure --skill backpressure -g -y
```

`-g` installs it for the user rather than this repository, and `-y` skips the prompts. It installs into every coding agent it detects on the machine; tell the user which agents it installed into. If `npx` is not available, skip this step and tell the user; `bp --help` carries the same guidance.

## 4. Make checking edits a habit

A skill lets agents discover `bp`, but they use it after edits more reliably when the repository's instructions name it. Ask the user whether to add this line to the repository's `AGENTS.md`, or to `CLAUDE.md` if that is the instructions file the repository uses (if it has neither, offer to create `AGENTS.md`):

```markdown
Run `bp diff` after editing code. When a function's complexity jumps, simplify it or tell me why the increase is worth it. `bp --help` explains the metrics.
```

Add it only if the user agrees, and leave the commit to them.

## 5. Show the user what `bp` finds

Read `bp --help` before your first analysis. It explains the metrics, how to triage hotspots, and how to check your own edits with `bp diff`.

Unless the user asked for something else, run `bp report --functions --top 5`, read those functions, and tell the user what makes each one complex.

## What setup changes

- Rust, if step 1 installed it with the user's approval. Remove it with `rustup self uninstall`.
- The `bp` binary in `~/.cargo/bin`. Remove it with `cargo uninstall backpressure`.
- Language packs in `~/.local/share/backpressure/langs` and parser sources in `~/.cache/backpressure`. Delete both directories to remove them. `XDG_DATA_HOME`, `XDG_CACHE_HOME`, `BP_LANGS_DIR`, and `BP_CACHE_DIR` move these directories when set.
- The `backpressure` skill in each detected agent's skills directory. Remove it with `npx skills remove backpressure -g -y`.

Setup changes the user's repository only if they approve the line in step 4.
