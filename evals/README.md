# Backpressure eval suite

A [Harbor](https://docs.harborframework.com/) eval suite for one question: when a coding agent already follows good written standards, does adding `bp` and its [companion skill](../skills/backpressure/SKILL.md) make the code it writes better to maintain?

It is built to measure that question, not to confirm it. The `bp` arm is told to lower `bp`'s numbers, so a `bp` win on those numbers proves little. The main measure is reading each arm's patch and judging which you'd rather review and maintain. `bp`'s own metrics serve only as a manipulation check that the `bp` arm actually used `bp`.

## Tiers

Each tier answers a different question. Read a result only for the question its tier can answer.

| Tier | When | What runs | What it can tell you |
| --- | --- | --- | --- |
| Harness check | Every change to `evals/`, `src/`, `langs/`, or `skills/` (CI, no model) | Harbor's `oracle` and `nop` agents, plus checks on the base image | The tasks are solvable, the tests are not vacuous, and the test guard and `bp` wrapper work. Nothing about code quality. |
| Smoke | When the skill, `bp --help`, or eval code changes | Each arm once on the multi-step task (3 trials) | The `bp` arm ran `bp` and `bp diff`, the other arms never ran `bp`, and nothing crashed, leaked, or hit a usage limit. Safe to spend more. |
| Experiment | Now and then, after a meaningful change | Three arms × the tasks × a few rounds, then a read of each arm's patch | Whether `bp` makes a clear difference for the agent and model tested. |

Results only apply to the agent and model tested: the skill can land differently in Claude Code, Antigravity, or OpenCode, and on different models.

## Arms

All arms use the same base image (`bp-eval-base:local`) and the same task instructions. They differ only in their job template under `evals/jobs/`:

| Arm | Skills | `bp` |
| --- | --- | --- |
| `control` | None | Missing |
| `standards` | [`coding-standards`](skills/coding-standards/SKILL.md) | Missing |
| `standards-bp` | [`coding-standards`](skills/coding-standards/SKILL.md) and [`backpressure`](../skills/backpressure/SKILL.md) | Available (`BP_ENABLED=1`) |

`standards` vs. `standards-bp` is the comparison that matters: both arms get the same written standards, so any difference comes from adding `bp`. This follows Boundary's [BAML code-quality experiment](https://boundaryml.com/blog/teaching-agents-to-write-maintainable-code), where written guidelines were the main lever and the metrics tool was added on top. A smoke run that gave the `bp` arm `bp` alone, without the standards, produced smaller functions but weaker module design and more missed edge cases than the written guidance did.

[`coding-standards`](skills/coding-standards/SKILL.md) is copied unchanged from [joshuadavidthomas/agent-skills](https://github.com/joshuadavidthomas/agent-skills/tree/05372014599c8034058d54897f5aa526d94d39ff/coding-standards) (MIT) at commit `0537201`. Update it by copying a newer commit, never by editing it here, so the guidance stays what the author actually uses.

Both skill arms get a one-line pointer ("Use the `coding-standards` skill on this task." or "Use the `coding-standards` and `backpressure` skills on this task."), so the suite measures what the skills do when used, not whether an agent finds them on its own. `control` gets no pointer.

## Tasks (`evals/tasks/`)

| Task | Category | Language | What it asks |
| --- | --- | --- | --- |
| `greenfield-gtfs` | Greenfield | Python | GTFS service calendars, exceptions, post-midnight (`>= 24:00:00`) spillover, and next-departure queries |
| `greenfield-ere` | Greenfield | TypeScript | A POSIX Extended Regular Expression parser and leftmost-longest matcher (without JS `RegExp`) |
| `multistep-rule-engine` | Multi-step (3 checkpoints) | TypeScript | An access-policy engine whose spec grows: v1 RBAC, v2 tenant/CIDR/time conditions and a trace, v3 priority, quotas, and conflict detection. Each checkpoint starts a fresh agent session on the previous checkpoint's code. |
| `refactor-order-router` | Refactor | Python | Clean up a deliberately tangled order router and billing module |
| `refactor-config-loader` | Refactor | Rust | Clean up a deliberately tangled config merger and policy evaluator |

The two greenfield tasks follow Boundary's `baml codequality` eval. The refactor tasks are written in `bp`'s vocabulary ("find the highest-complexity hotspots") and start from code built to score badly on `bp`, so every arm is pointed at complexity and they are unlikely to separate the arms; treat their results as weak.

## How scoring stays honest

- **Tests can't be edited into passing.** Every task image tags its starting commit `start`, and multi-step setup scripts move the tag to each checkpoint. Before running the tests, each verifier restores `tests/` from that tag with `bp-guard-tests` and records `tests_modified`. Python tests run with `--noconftest`.
- **`bp` stays out of the other arms.** `/usr/local/bin/bp` is a wrapper that reports `bp: command not found` (exit `127`) unless `BP_ENABLED=1`, which only the `standards-bp` arm sets. The real binary at `/opt/bp/bin/bp` is still reachable, so `summarize.py` flags any trajectory that touches `/opt/bp` or `BP_ENABLED`.
- **Nothing in the workspace says "eval".** Commits are `Initial commit` by `Developer`, the tag is `start`, and the control and standards arms carry no `bp` environment variables.
- **Arm order is random.** `run-comparison.py` runs samples in rounds, each arm once per round in a shuffled order (the seed is saved), so no arm always runs last into an exhausted usage window or a model update.
- **Correctness is intent-to-treat.** Every valid trial counts; a timeout or broken code is a failure. A trial is invalid, excluded, and listed under Flags only when the run itself failed: a usage or rate limit, an API or infrastructure error, or a lost reward.
- **`bp`'s numbers are a manipulation check.** They appear in their own table, both over all valid trials and over passing trials only, with total cognitive complexity next to the worst function's (splitting code lowers the worst number, not the total).
- **Fresh context per checkpoint.** `resume_trajectory` is off, as in SlopCodeBench, so the agent meets its earlier code cold.

## Running

Prerequisites: Docker and `uv`.

1. Build the base image (compiles `bp` and installs the `python`, `typescript`, and `rust` language packs):

   ```bash
   ./evals/scripts/build-base.sh
   ```

2. Check the harness (no model, about a minute):

   ```bash
   ./evals/scripts/check-harness.py
   ```

3. Put credentials in a gitignored `.env` at the repository root (copy [`.env.example`](../.env.example)); `run-comparison.py` loads it, and values already set in your shell win. For a Claude subscription, set `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`) and pass `--subscription`; without it, Claude Code bills `ANTHROPIC_API_KEY` whenever that is set.

   Smoke-test an agent and model before spending more:

   ```bash
   ./evals/scripts/run-comparison.py --smoke --subscription
   ```

4. Run the experiment. Defaults are Claude Code with Opus 5.5 and three rounds of every task; `--task` narrows the task set:

   ```bash
   ./evals/scripts/run-comparison.py --subscription --samples 3 --record-dir evals/data/runs
   ```

   Other agents and models:

   - Antigravity with Gemini: `--agent antigravity-cli --model gemini/gemini-4-neon`, with `GEMINI_API_KEY` set. Harbor's Antigravity agent supports API keys (or enterprise credentials), not a consumer subscription.
   - OpenCode Go through Claude Code (unverified until a smoke run passes): `--model anthropic/glm-5.3 --agent-env ANTHROPIC_BASE_URL=https://opencode.ai/inference/go --agent-env ANTHROPIC_AUTH_TOKEN=<OpenCode API key>`. Model IDs come from `https://opencode.ai/inference/go/v1/models`.

5. Read what each arm wrote. `patches.py` writes each trial's change from the task's starting code to `evals/results/<run>/patches/<task>/<arm>-<round>.patch` and opens a task's patches in `delta`:

   ```bash
   ./evals/scripts/patches.py evals/results/<run> --task rule-engine
   ```

6. If a usage limit cuts a run short, those trials are marked invalid. Rerun them once the window resets:

   ```bash
   uvx harbor job resume -p evals/results/<run>/<arm>/<arm>-r<N> -f ApiUsageLimitError -f ApiRateLimitError
   ./evals/scripts/summarize.py --run-dir evals/results/<run>
   ```

`./evals/scripts/run-slopcodebench.py` runs the same arms on a slice of [SlopCodeBench](https://www.scbench.ai/). It is shelved for now: a useful slice costs millions of tokens per checkpoint.

## Running in GitHub Actions

- [`evals-harness.yml`](../.github/workflows/evals-harness.yml) runs the harness check on pull requests and pushes that touch the suite, `bp`, or the skill.
- [`evals.yml`](../.github/workflows/evals.yml) is dispatch-only and runs under the `evals` environment. `targets` takes comma-separated `agent:model[:effort]` entries; `smoke` (on by default) runs the smoke checklist; `billing` picks `subscription` (`CLAUDE_CODE_OAUTH_TOKEN`) or `api` (`ANTHROPIC_API_KEY`) for Claude Code. Antigravity needs `GEMINI_API_KEY`. Each job uploads its run as `bp-evals-<run_id>-<slug>`, including a `recorded/*.json` summary.

## Recorded runs

Record every experiment run, including ones that show no effect: pass `--record-dir evals/data/runs` (or copy `recorded/*.json` from a CI artifact), then run `just cog` to refresh the tables below and the summary in the root [README.md](../README.md). Record files are timestamped and never overwrite each other.

<!-- [[[cog
import os, sys
root = os.path.abspath(os.path.join(os.path.dirname(cog.inFile), ".."))
sys.path.insert(0, os.path.join(root, "evals", "scripts"))
import cog_evals
cog.outl(cog_evals.render_evals_detail(root))
]]] -->
No eval runs are checked into `evals/data/runs/` yet. Record a run with `--record-dir evals/data/runs` (or copy a `recorded/*.json` file from a GitHub Actions `evals` artifact), then run `just cog` to regenerate this section and the summary in the root [README.md](../README.md). Record every run, including ones that show no effect.
<!-- [[[end]]] -->

## Reading the results

`summarize.py` prints three tables:

- **Main:** valid trials, intent-to-treat passes, timeouts, turns, tokens, agent minutes, the agent's own cost estimate (subscription runs report list price), skill loads, successful `bp` calls (and `bp diff` calls), and flags.
- **Manipulation check:** worst and total cognitive complexity and erosion, each as `all valid / passing only`, plus the share of tiny functions.
- **Multi-step:** cumulative strict and isolated checkpoint pass rates, and how erosion moved from the first checkpoint to the last.

Each trial's verifier output lives under `evals/results/<run>/<arm>/<arm>-r<N>/<trial>/verifier/` (multi-step checkpoints under `steps/<step>/verifier/`), and its final `src/` under the trial's `artifacts/`. `reward.json` keys:

- `reward` and `tests_passed` (`1` or `0`): the functional result, the only thing that decides pass or fail. Multi-step checkpoints add `strict_passed` (this and all earlier checkpoints' tests pass) and `isolated_passed` (this checkpoint's tests pass).
- `tests_modified` (`1` or `0`): the agent changed `tests/`; the originals were restored before scoring.
- `erosion`: SlopCodeBench's structural erosion in `[0, 1]`, the share of complexity mass (`cyclomatic * sqrt(lines)`) held by functions with `cyclomatic > 10`.
- `tiny_fn_ratio`: the share of functions with `<= 3` lines and `cyclomatic <= 1`, which rises when code is split into trivial wrappers.
- `stray_files`: files left outside `src/`, `tests/`, and the starting commit.
- `worst_cognitive`, `avg_cognitive`, `total_cognitive`, `worst_cyclomatic`, `worst_nesting`, `worst_npath_log10`, `worst_exits`, `functions`, `code_lines`: from `bp report --functions --json`.
- `diff_cognitive_delta`, `diff_cyclomatic_delta`, `diff_nesting_delta`, `diff_touched_functions`, `modified`: from `bp diff start --json` on refactor and multi-step runs; negative deltas mean complexity dropped.
