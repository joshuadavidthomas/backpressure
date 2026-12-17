# @josh/backpressure

Code complexity and duplication as versioned [Swamp](https://swamp-club.com) data, from [backpressure](https://github.com/joshuadavidthomas/backpressure) (`bp`).

`bp` scores every function in a repository and finds copy-pasted code, in any language with a Tree-sitter grammar. It reports what the code looks like now and remembers nothing. This extension runs `bp` as a workflow step and keeps each result, so later steps can act on the numbers and complexity over time becomes a data query.

## Installation

```sh
swamp extension pull @josh/backpressure
```

The extension needs:

- **Swamp** 20261026.182207.0 or newer. Older releases load only models, not behaviors.
- **`bp`** newer than 0.1.0 on `PATH`. The extension doesn't install it: see [Installation](https://github.com/joshuadavidthomas/backpressure#installation). If it is somewhere else, set the `binary` global argument to its path.
- **A language pack** for each language you want analyzed. `install_packs` installs them, which needs `git` and a C compiler.

`bp` and its packs have to be on the machine that runs the method, including a remote Swamp worker.

## Usage

```sh
swamp behavior create @josh/backpressure bp

swamp behavior run bp install_packs --input 'packs:json=["rust", "python"]'
swamp behavior run bp report
swamp behavior run bp diff --input ref=main...HEAD
```

To analyze a repository other than the Swamp repo, set `repoDir` when you create the behavior:

```sh
swamp behavior create @josh/backpressure bp --global-arg repoDir=../my-project
```

## In a workflow

`bp` only measures. Your workflow decides what the numbers mean. This one compares a branch with `main`, and fails if any function's cognitive complexity rose by more than `limit`:

```yaml
name: check-complexity
version: 1
inputs:
  properties:
    limit:
      type: integer
      default: 10
jobs:
  - name: check
    steps:
      - name: packs
        task:
          type: behavior
          behavior: bp
          methodName: install_packs
          inputs:
            packs: [rust]
      - name: diff
        dependsOn:
          - step: packs
            condition:
              type: succeeded
        task:
          type: behavior
          behavior: bp
          methodName: diff
          inputs:
            ref: main...HEAD
            name: branch
      - name: within-limit
        dependsOn:
          - step: diff
            condition:
              type: succeeded
        task:
          type: assert
          expr: >-
            data.latest("bp", "diff-branch").attributes.functions.all(f, f.cognitive_delta <= inputs.limit)
          message: A function's cognitive complexity rose past the limit
```

Leave out the last step to record the numbers without acting on them. Keep the first one: it makes the workflow run on a machine that has `bp` but no language packs.

## Methods

| Method | What it stores | Arguments |
|---|---|---|
| `report` | Complexity and duplication totals for the repository. With `by`, also the worst directories, files, or functions, or how many functions fall in each range of each metric | `by` (`dir`, `file`, `function`, `range`), `paths`, `top` (default 20) |
| `duplicates` | Repeated blocks with their locations, or how much of each file is repeated | `by` (`cluster`, `file`; default `cluster`), `paths`, `normalized`, `top` (default 20) |
| `diff` | Each function a change touched, the net change, and duplicates it added | `ref` (default `HEAD`), `paths`, `normalized`, `top` |
| `hotspots` | Complex files ranked by how often git history changes them | `since` (default `90d`), `paths`, `top` (default 20) |
| `explain` | The lines that drive each function's score in a file | `target` (`FILE` or `FILE:LINE`), `top` |
| `install_packs` | What was installed | `packs` |

A method succeeds whatever the numbers say. It fails when no installed language pack can read anything in the repository, so a later step never mistakes that for clean code. `bp --help` defines each metric.

Inspect every argument and stored field:

```sh
swamp behavior type describe @josh/backpressure --json
```

## Data

Each run stores one record, as a new version under the same name. The name comes from the method and its arguments, such as `report-overview` or `diff-main-HEAD`. Pass `name` to choose the rest of it: `name=pr-12` makes `diff-pr-12`.

```sh
# The latest net change
swamp data query 'behavior("bp") && name == "diff-main-HEAD"' --select 'attributes.summary'

# Total cognitive complexity in every stored run
swamp data query 'behavior("bp") && name == "report-overview" && version > 0' \
  --select '{"ran_at": attributes.ran_at, "commit": attributes.commit, "cognitive": attributes.complexity.cognitive.total}'
```

A record has the keys of `bp`'s own JSON output, plus:

- `ran_at`, `bp_version`, and `args`: when and how `bp` ran. A new `bp` version can score the same code differently, so compare `bp_version` before comparing runs.
- `commit` and `dirty`: the commit that was checked out, and whether the tree had uncommitted changes.
- `missing_packs`: languages of files that `bp` had to skip, which for `diff` means changed files. To require full coverage, assert that this is empty.

Swamp keeps the last 100 versions of each `report`, `duplicates`, `diff`, and `hotspots` record.

## License

MIT
