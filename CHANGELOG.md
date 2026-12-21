# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project attempts to adhere to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!--
## [${version}]
### Added - for new features
### Changed - for changes in existing functionality
### Deprecated - for soon-to-be removed features
### Removed - for now removed features
### Fixed - for any bug fixes
### Security - in case of vulnerabilities
[${version}]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v${version}
-->

## [Unreleased]

### Added

- Added language packs for Godot (`gdscript` and `gdshader`).
- Added a language pack for PowerShell.
- Added language pack for R (`r`).
- Packagers can build `bp` with `BP_SELF_UPDATE_DISABLED_MESSAGE` set to their update instructions. `bp self update` then shows them, with a reminder to run `bp lang update`, instead of replacing itself.

### Changed

- `bp self update` leaves alone a `bp` that cargo, mise, or a package manager manages, and prints the command that updates it with that tool, followed by `bp lang update`. For cargo and mise it still checks GitHub first, and exits 0 when that `bp` is already the latest release.
- `bp self check` suggests the command that updates a `bp` cargo, mise, or a package manager manages, instead of `bp self update`.
- Exits now follow one rule across packs: exit keywords and statements count, and so do never-returning built-ins called unqualified, while library-qualified calls and conditional propagation don't. Newly counted: Rust `panic!`, `unreachable!`, `todo!`, and `unimplemented!`; Go `panic(...)`; Zig `@panic(...)` and `unreachable` (as a statement or the fallback of `orelse` / `catch`); Ruby `raise` and `fail` without a receiver; Julia `error(...)`; Elixir `exit(...)`; PHP `die(...)`; Swift `fatalError(...)` and `preconditionFailure(...)`; and Kotlin `error(...)` and `TODO(...)`. Odin `or_return` and OCaml module-qualified calls such as `Stdlib.raise` no longer count. Exits never change cognitive complexity.
- Odin `or_else` is a value fallback like `??` and `orelse`, so it no longer adds cognitive or cyclomatic complexity or breaks a run of `&&` / `||`. Zig `catch` still counts as a catch branch, even with a plain value.
- Haskell list comprehensions now count each generator (`x <- xs`) as a loop and each filter as an `if`, including parallel comprehensions. `let`, `then`, and `then group` qualifiers don't count.
- Zig `test` blocks are now reported as functions, named after the test's string (`test "adds things"` is `adds things`) or the declaration a doctest names, and `<anonymous>` for a bare `test { ... }`.
- An anonymous function bound at module, package, or class scope is now reported as a function named after its binding instead of going uncounted: Go package-level `var`s (and templ's), Kotlin top-level and class-body properties, Swift top-level and type-body stored properties, Python module- and class-level assignments, and Rust `static` and `const` items at module, `impl`, or `trait` scope. A spec or assignment that binds several names (`var a, b = ...`, `a, b = ...`) reports its functions as `<anonymous>`. Closures bound inside a function still count toward that function.

### Fixed

- `bp self update` now recognizes a `bp` installed by `cargo install` or `cargo binstall` in any install root, not only `~/.cargo/bin`, and one installed by mise, instead of replacing it.
- `bp self update` and `bp self check` now compare versions for a `bp` another tool manages even when the release has no archive for this platform.
- `bp self update` explains how to update a `bp` in a directory it can't write to, instead of failing with a bare permission error.
- A comment after a function's final `return` no longer adds an extra exit.
- A Rust `///` doc comment no longer counts the line after it, such as the `fn` it documents, as a comment line.
- A guarded wildcard arm (`_ if cond`, `_ when cond`, or `_ | cond`) in Rust, Scala, OCaml, C#, Razor, Dart, Haskell, or BAML now counts as a match arm instead of the default arm.
- A Ruby `return` inside a block passed to a method (`items.each { |x| return x }`, `do ... end`, `proc { }`) now counts toward the enclosing method's exits and shows in `bp explain`, since it returns from the method. A `return` in `lambda { }` or `-> { }` still stays with the lambda. Query packs can mark such blocks with the new `@block` capture (pack format `3`).
- Declarations without a body are no longer counted as functions: Java interface, abstract, and native methods, Go and Templ bodyless functions, Zig `extern fn`, Swift protocol `init` requirements, and C++/CUDA/HLSL/Slang `= default` and `= delete` definitions.
- Executable definitions that were missed now count as functions: Java record compact constructors, Swift `deinit`, C and Objective-C functions returning multi-level or function pointers, C++/CUDA/HLSL/Slang destructors, operators, conversion operators, and functions returning references or multi-level pointers, C# and Razor operators and conversion operators, and Julia short-form definitions with `where` or a return type.
- Ruby `case` now treats its `else` as the default arm, `case ... in` pattern matching counts as a switch with one arm per `in` clause, and `-> { }` and `-> do ... end` lambdas nest once instead of twice.
- OCaml `try ... with` and Zig `catch` now nest only their handlers under the catch, so branches in the protected expression or fallible operand no longer gain catch nesting, and each OCaml `with` case counts as its own catch. OCaml `let f = fun x -> ...` now scores like `let f x = ...` instead of nesting a lambda inside the function.
- JavaScript and TypeScript `function*` expressions assigned to a variable or class field now count as named functions, and inline ones count as lambdas, so their branches and exits no longer add to the enclosing function. A Lua or Luau function assigned after the first value, as in `local a, b = 1, function() end`, now counts as a lambda instead of being named after the first variable.
- Property accessors with a body now count as functions named after their property: C# and Razor `get`, `set`, and `init` accessors with a block or `=>` body, expression-bodied properties, and indexers (named `this`); Kotlin `get()` and `set()` with a body; and Swift computed properties (explicit `get`/`set` or an implicit getter), `willSet`/`didSet` observers, and subscripts (named `subscript`). Auto-properties, stored properties, and abstract, interface, and protocol accessors without a body still don't count.
- Missing decisions now count: a Java braceless `else`, Zig `else` and `else if` in `if` expressions, Rust `let ... else` and `let` chains, C++/CUDA `and` and `or`, WGSL `break if`, and Haskell function and binding guards (`otherwise` stays the default). Targeted jumps now count in Kotlin (`break@outer`), Swift (`break outer`), Zig (`continue :outer`), Julia (`@goto`), and Bash (`break 2`), and PHP `break 1` / `continue 1` no longer count as one.
- Elixir `with` now scores like an `if`: its success body counts toward NPath (alongside one fall-through path, or each `else` clause), and each further `<-` clause counts as a decision. Keyword-form `with ..., do: ...` now counts at all, and keyword-form `if`/`unless` (`if x, do: 1, else: 2`) now counts its `else:` branch.
- A braceless `else` or Zig `catch` handler that is itself a construct now counts as both, as in `else return x` (R, Java, Zig), `else for ...`, and Zig `catch return`, `catch if ...`, or `catch switch ...`: the `else` or `catch` scores and so does the `return`, loop, or branch it holds.
- `bp explain` labels now name the source keyword instead of a generic stand-in: exits show `exit`, `discard`, `rethrow`, `stop`, `panic`, and the like instead of `return` (an unrecognized exit shows `exit`), Python and Starlark conditional expressions show `if` instead of `?:`, Luau `and` / `or` no longer show as `&&` / `||`, Lua, Luau, and Swift `repeat` loops show `repeat`, Lua, Luau, Julia, and PHP `elseif` shows `elseif`, and Elixir `with` shows `with`.
- Starlark now recognizes `.bazel` files (such as `BUILD.bazel`). HTML and Astro `<script>` tags with unquoted attributes (`type=application/json`, `lang=ts`) are now handled like quoted ones, so data scripts are skipped instead of parsed as code (in Astro they were parsed as TypeScript), and HTML `lang=ts` scripts parse as TypeScript. Astro now treats `text/ecmascript` and `application/ecmascript` scripts as code, matching HTML.
- BAML function names no longer start with a space, and function names from any pack are trimmed of surrounding whitespace.

## [0.2.1]

### Added

- `bp lang add` falls back to `zig cc` when no other C compiler is found, and CC may now include arguments, such as `CC="zig cc"`.

### Fixed

- `bp lang add` now compiles grammars with the first C compiler that builds for bp's architecture, so packs load on Windows arm64, where an x86_64 `cc` comes first on PATH.

## [0.2.0]

### Added

- Added language packs for Astro, CUDA, GLSL, HLSL, HTML, Luau, Objective-C, Odin, Razor, Slang, Starlark, Svelte, Templ, Vue, and WGSL.
- Added analysis of code embedded in other languages, such as scripts in Svelte and Vue components, using Tree-sitter language injections.
- Added `requires` to pack manifests (pack format `2`) so `bp lang add` also installs the packs a language embeds.
- Added `bp duplicates` to list repeated code by block or by file.
- Added `bp report --by range` to count the functions in each range of every metric.
- Added a `lines` row for function length to the `bp report` overview.
- Added `--all` to `bp report`, `bp duplicates`, and `bp hotspots` to show every row.
- Added the release tag or commit each official pack was installed from to `bp lang list`, such as `catalog:rust@v0.1.1`.

### Changed

- **Breaking:** `bp report --by dir`, `--by file`, and `--by function` replace `--dirs`, `--files`, and `--functions`.
- **Breaking:** `bp report` now rejects options that do not apply to the chosen view instead of ignoring them.
- `bp report` and `bp hotspots` tables now show 10 rows by default. `--json` still has every row.
- `bp report --by file --min-lines N` now matches files with a function that long, not files that long.

### Removed

- **Breaking:** Removed `bp report --duplicates` and the other duplicate options. Use `bp duplicates`, with `--by file` for `--by-file` and `--sort` for `--dupe-sort`.
- **Breaking:** Removed `bp report --metric`, including its p75, p90, and p99. Use `--by range` for its bands and `--by function --sort <METRIC>` for its worst functions.
- **Breaking:** Removed `duplicates`, `duplicate_files`, and `metric` from `bp report --json`.

### Fixed

- Fixed named functions showing as `<anonymous>` when a query matched both.
- `bp self check` and `bp self update` now use `GITHUB_TOKEN` or `GH_TOKEN`, and explain GitHub rate-limit errors.
- `bp diff`, `bp hotspots`, and every `bp report` view now name missing language packs, as the `bp report` overview already did.

## [0.1.0]

Initial release! 🎉

### Added

- Added `bp`, a CLI that reports code complexity and duplication for any language with a Tree-sitter grammar.
- Added five per-function metrics: `cognitive`, `cyclomatic`, `nesting`, `npath`, and `exits`.
- Added `bp report` for an overview of a codebase, with views per directory, file, function, metric, or duplicate cluster.
- Added `bp diff` to show how changed functions' complexity moved and which duplicates a change added, against a ref, a `BASE..HEAD` range, or a `BASE...HEAD` merge base.
- Added `bp explain` to show which lines drive a function's score.
- Added `bp hotspots` to rank files by git churn times their highest cognitive complexity.
- Added duplicate detection over Tree-sitter tokens. `--normalized` also matches copies that differ only in names or literal values.
- Added `--json` output to `report`, `diff`, `explain`, and `hotspots`.
- Added language packs, installed with `bp lang add` from the official catalog, a local directory, or a git repository. Grammars are compiled locally on install.
- Official packs installed by `bp lang add` and `bp lang update` come from the release or commit `bp` was built from, so they always match the `bp` installing them. `bp --version` names the commit when it is not a release.
- Added a `format` field to language pack manifests. `bp` refuses a pack written for a newer format than it understands, and a query that uses a capture name outside its vocabulary.
- Added 24 official language packs: Bash, BAML, C, C++, C#, Dart, Elixir, Exact, Go, Haskell, Java, JavaScript, Julia, Kotlin, Lua, OCaml, PHP, Python, Ruby, Rust, Scala, Swift, TypeScript, and Zig.
- Added `.bp.toml` and user-level config for excluding paths, tuning duplicate detection, and defining languages without a pack.
- Added a companion agent skill, installed with `bp skill install`.
- Added `bp self check` and `bp self update` to check for and install the latest release of a prebuilt `bp`, then update installed language packs to match. `bp` never checks for updates on its own.
- Added prebuilt binaries for Linux, macOS, and Windows on x86_64 and arm64, on GitHub Releases with build attestations, and the `backpressure` crate on crates.io.

### New Contributors

- Josh Thomas <josh@joshthomas.dev> (maintainer)
- Han Ming ([@hanming5](https://github.com/hanming5)), thanks for [#53](https://github.com/joshuadavidthomas/backpressure/pull/53)!

[unreleased]: https://github.com/joshuadavidthomas/backpressure/compare/v0.2.1...HEAD
[0.1.0]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.1.0
[0.2.0]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.2.0
[0.2.1]: https://github.com/joshuadavidthomas/backpressure/releases/tag/v0.2.1
