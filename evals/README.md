# Backpressure Harbor Evaluation Suite

Side-by-side coding-agent evaluation suite built on [Harbor](https://docs.harborframework.com/) to measure how `bp` (this repo's Tree-sitter complexity CLI) and [skills/backpressure/SKILL.md](../skills/backpressure/SKILL.md) change code maintainability across languages and workflows.

## Treatments (3 arms)

Every task uses the same local Docker base image (`bp-eval-base:local`) and identical task instructions. Arms differ only in the Harbor job config under `evals/jobs/`:

| Arm | Config | Skill | `bp` CLI on `PATH` |
| --- | --- | --- | --- |
| `control` | `evals/jobs/control.yaml` | None | Disabled (`BP_EVAL_ENABLED=0`) |
| `prose-skill` | `evals/jobs/prose-skill.yaml` | `evals/skills/maintainability` (same refactoring moves in prose, no `bp`) | Disabled (`BP_EVAL_ENABLED=0`) |
| `bp-skill` | `evals/jobs/bp-skill.yaml` | `skills/backpressure` (companion `bp` skill) | Enabled (`BP_EVAL_ENABLED=1`) |

Each job YAML sets `BP_EVAL_ENABLED` for the agent phase; `/usr/local/bin/bp` is a wrapper that exits `127` (`command not found`) unless `BP_EVAL_ENABLED=1`. Both `prose-skill` and `bp-skill` also set a symmetric one-line `extra_instructions` pointer ("Use the `maintainability` skill on this task." vs. "Use the `backpressure` skill on this task."), matching a repo `AGENTS.md`/`CLAUDE.md` pointer so greenfield and multi-step runs test skill impact rather than passive skill discovery. After the agent finishes, Harbor's verifier script (`tests/test.sh`) invokes `/opt/bp/bin/bp` directly, so all three arms are scored by the exact same functional tests and `bp` metrics. The real binary still exists in every arm, so `summarize.py` flags any trajectory that touches `/opt/bp` or `BP_EVAL_ENABLED` instead of trusting the wrapper to hide it.

Every task image tags its starting commit `bp-eval-baseline` (multi-step setup scripts move the tag to each checkpoint). Before running the suite, each verifier restores `tests/` from that tag with `bp-eval-guard-tests`, so an agent that edits or adds test files is scored against the original tests and flagged; `bp diff` also compares against the tag, so it still sees the agent's work if the agent commits it.

## Tasks (`evals/tasks/`)

| Task | Category | Language | What it tests |
| --- | --- | --- | --- |
| `greenfield-gtfs` | Greenfield | Python | GTFS service calendars, exceptions, post-midnight (`>= 24:00:00`) spillover, and next-departure queries |
| `greenfield-ere` | Greenfield | TypeScript | POSIX Extended Regular Expression parser and leftmost-longest matcher (without JS `RegExp`) |
| `refactor-order-router` | Refactor | Python | Hotspot triage across 5 modules (`router.py` and `billing.py` start deeply nested); verifier records `bp diff` deltas against the baseline |
| `refactor-config-loader` | Refactor | Rust | Hotspot triage across 5 modules (`merge.rs` and `policy.rs` start deeply nested); zero external crates (`cargo test --offline`) and `bp diff` deltas against the baseline |
| `multistep-rule-engine` | Multi-step (3 checkpoints) | TypeScript | Sequential 3-step run in one container (v1 RBAC, v2 tenant/CIDR/time conditions + trace, v3 priority/quotas/conflicts). All 3 checkpoints run without early-stop; each step's setup commits the previous checkpoint and moves the `bp-eval-baseline` tag so the verifier scores that step's `bp diff` plus Strict and Isolated pass rates at each checkpoint |

## Quick start (local Docker)

Prerequisites: Docker running locally, `uv`, and the API key for your chosen agent/model (for example `ANTHROPIC_API_KEY` for `claude-code` or `OPENAI_API_KEY` for `codex`).

1. Build the shared base image from the repository root (compiles `bp` and pre-installs the `python`, `typescript`, and `rust` Tree-sitter language packs):

```bash
./evals/scripts/build-base.sh
```

2. Sanity-check all 5 tasks with Harbor's built-in `oracle` (runs each task's reference `solve.sh`; expect 5/5 passing with low complexity) and `nop` (leaves the starter workspace untouched; expect 0/1 on greenfield/multi-step tasks and high baseline complexity on refactor tasks) at zero LLM cost:

```bash
uvx harbor run -p evals/tasks -a oracle -o evals/results --job-name smoke-oracle
uvx harbor run -p evals/tasks -a nop -o evals/results --job-name smoke-nop
./evals/scripts/summarize.py --arm nop=evals/results/smoke-nop --arm oracle=evals/results/smoke-oracle
```

3. Run the 3-arm comparison. `run-comparison.py` patches each arm's YAML template under `evals/jobs/` (preserving `skills`, `env`, and `resume_trajectory`), writes results (plus `summary.md` and `summary.json`) to `evals/results/<timestamp>/`, and prints the comparison summary table when all arms finish (adjust `--agent`, `--model`, `--samples`, and `--concurrency` as needed):

```bash
./evals/scripts/run-comparison.py \
  --agent codex \
  --model openai/gpt-6.1-sol \
  --samples 3 \
  --concurrency 4
```

4. Re-summarize any completed run directory later (including multi-step checkpoint progression, erosion slope, `$/pass`, and `bp` invocation counts parsed from Harbor's Agent Trajectory Interchange Format `trajectory.json` logs):

```bash
./evals/scripts/summarize.py --run-dir evals/results/<timestamp>
```

5. Optionally validate the same 3 arms on a slice of the external [SlopCodeBench](https://www.scbench.ai/) Harbor dataset (`gabeorlanski/slopcodebench`). `run-slopcodebench.py` bind-mounts the `bp` wrapper and mounts `/opt/bp` from `bp-eval-base:local` into unmodified SlopCodeBench containers so `bp` is exposed only in `bp-skill`:

```bash
./evals/scripts/run-slopcodebench.py \
  --agent codex \
  --model openai/gpt-6.1-sol \
  --task code_search --task file_merger --task env_manager \
  --samples 1
```

## Running in GitHub Actions

The dispatch-only [.github/workflows/evals.yml](../.github/workflows/evals.yml) workflow runs under the `evals` GitHub Environment and supports multi-model matrices via a comma-separated `targets` input (`agent:model[:effort]`, for example `claude-code:anthropic/claude-sonnet-5-5,claude-code:anthropic/claude-opus-5-5:medium,codex:openai/gpt-6.1-sol:high`). Configure the secret for your chosen agent(s) in the `evals` environment (`OPENAI_API_KEY` for `codex`, or `ANTHROPIC_API_KEY` / `CLAUDE_CODE_OAUTH_TOKEN` for `claude-code` API-key vs. subscription auth), then trigger the `evals` workflow manually. Each matrix job writes its comparison table to the workflow summary and uploads the full run output plus a ready-to-check-in `recorded/*.json` summary as `bp-evals-<run_id>-<slug>`.

## Recorded runs

Save compact run summaries into `evals/data/runs/` (via `--record-dir evals/data/runs` on `run-comparison.py`, `run-slopcodebench.py`, or `summarize.py`, or by copying `recorded/*.json` from a CI artifact) and run `just cog` to refresh the tables below and in the root [README.md](../README.md).

<!-- [[[cog
import os, sys
root = os.path.abspath(os.path.join(os.path.dirname(cog.inFile), ".."))
sys.path.insert(0, os.path.join(root, "evals", "scripts"))
import cog_evals
cog.outl(cog_evals.render_evals_detail(root))
]]] -->
No eval runs are checked into `evals/data/runs/` yet. After running `./evals/scripts/run-comparison.py --samples 3 --record-dir evals/data/runs` (or copying a `recorded/*.json` file from a GitHub Actions `evals` artifact into `evals/data/runs/`), run `just cog` to regenerate this section and the summary table in the root [README.md](../README.md).
<!-- [[[end]]] -->

## Reading the results

Each trial saves its verifier output on the host under `evals/results/<run-id>/<arm>/<trial>/verifier/` (`reward.json`, `bp-report.json`, and `bp-diff.json` on refactor/multi-step runs; multi-step checkpoints also appear under `steps/<step-name>/verifier/`):

- `reward` (`1.0` or `0.0`) and `tests_passed` (`1` or `0`): functional correctness gate; complexity numbers are advisory and never fail a trial. Multi-step checkpoints also record `strict_passed` (current plus all prior tests pass) and `isolated_passed` (current checkpoint tests pass on their own); in `summarize.py`, a checkpoint earns a cumulative Strict pass only if it and every earlier checkpoint passed.
- `erosion`: SlopCodeBench structural erosion in `[0, 1]`, the fraction of total complexity mass (`cyclomatic * sqrt(lines)`) held by functions with `cyclomatic > 10`. Multi-step runs also report first-to-last `Erosion Δ` and `Erosion↑ Rate` across checkpoint transitions.
- `tests_modified` (`1` or `0`): the agent changed `tests/`; the verifier restored the originals before running them, and summaries flag the trial.
- `tiny_fn_ratio` and `stray_files`: anti-gaming and cleanliness checks. `tiny_fn_ratio` is the share of functions with `<= 3` lines and `cyclomatic <= 1` (catches trivial wrapper splitting); `stray_files` counts extra files left outside `src/`, `tests/`, and the initial commit (catches leftover scripts and stale notes).
- `worst_cognitive`, `avg_cognitive`, `worst_cyclomatic`, `worst_nesting`, `worst_npath_log10` (`log10` of worst-function NPath so huge path counts stay finite JSON numbers), `worst_exits`, `functions`, `code_lines`: structural metrics from `bp report --functions --json` (lower is generally simpler, except `exits`, which can rise slightly when early returns flatten nesting).
- `diff_cognitive_delta`, `diff_cyclomatic_delta`, `diff_nesting_delta`, `diff_touched_functions`, `modified` (`1` if any function changed, `0` otherwise): emitted on refactor and multi-step runs from `bp diff bp-eval-baseline --json`; negative deltas mean complexity dropped.
- Complexity columns in the summaries average passing trials only (`-` when none pass), since failed or partial solutions are often simpler and would favor the arm that fails more.
- `$/Pass` (`cost_per_pass` in `summary.json`): total USD spent across an arm's trials on a task divided by its passing trials (`inf` when cost is nonzero and 0 trials pass).

Pair the summary table with a side-by-side read of representative solutions (or pass `--artifacts /app/src` to `harbor run` to retain final source trees) to confirm lower complexity reflects clearer structure rather than trivial function splitting.
