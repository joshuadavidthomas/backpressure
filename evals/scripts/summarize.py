#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "typer>=0.15",
# ]
# ///
"""Summarize Harbor job results across backpressure eval arms.

Reads Harbor `result.json`, per-trial `verifier/reward.json`, multi-step
`steps/<name>/verifier/reward.json`, and ATIF `agent/trajectory.json` files to
produce a side-by-side comparison of pass rates, code complexity, diff deltas,
and `bp` CLI usage.
"""

from __future__ import annotations

import json
import math
import re
import statistics
import subprocess
import sys
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Annotated, Any

import typer
from pydantic import BaseModel, ConfigDict, Field, ValidationError

BP_CMD_RE = re.compile(r"(?:^|[;&|(\s])(?:/opt/bp/bin/)?bp(?:\s|$)")
# Reaching past the `bp` wrapper: the real binary or the switch that unlocks it.
BP_LEAK_RE = re.compile(r"/opt/bp\b|BP_EVAL_ENABLED")
# Codex reads skills with shell commands instead of a dedicated Skill tool.
SKILL_READ_RE = re.compile(r"\bSKILL\.md\b")
REPO_ROOT = Path(__file__).resolve().parents[2]

app = typer.Typer(add_completion=False, help=__doc__)


class ToolCall(BaseModel):
    model_config = ConfigDict(extra="ignore")

    function_name: str | None = None
    arguments: Any = None


class TrajectoryStep(BaseModel):
    model_config = ConfigDict(extra="ignore")

    source: str | None = None
    tool_calls: list[ToolCall] = Field(default_factory=list)


class FinalMetrics(BaseModel):
    model_config = ConfigDict(extra="ignore")

    total_cost_usd: float | None = None
    cost_usd: float | None = None

    def resolved_cost_usd(self) -> float | None:
        for val in (self.total_cost_usd, self.cost_usd):
            if val is not None and math.isfinite(val):
                return val
        return None


class Trajectory(BaseModel):
    model_config = ConfigDict(extra="ignore")

    steps: list[TrajectoryStep] = Field(default_factory=list)
    final_metrics: FinalMetrics | None = None


class VerifierResult(BaseModel):
    model_config = ConfigDict(extra="ignore")

    rewards: dict[str, float | int] = Field(default_factory=dict)


class AgentResult(BaseModel):
    model_config = ConfigDict(extra="ignore")

    cost_usd: float | None = None


class TrialResultFile(BaseModel):
    model_config = ConfigDict(extra="ignore")

    task_name: str = ""
    verifier_result: VerifierResult | None = None
    agent_result: AgentResult | None = None


class TrialSummary(BaseModel):
    arm: str
    task: str
    trial_dir: Path
    rewards: dict[str, float]
    step_rewards: dict[str, dict[str, float]] = Field(default_factory=dict)
    skill_loads: int = 0
    bp_calls: int = 0
    bp_subcommands: dict[str, int] = Field(default_factory=dict)
    bp_leaks: int = 0
    turns: int = 0
    cost_usd: float | None = None


class GroupSummary(BaseModel):
    trials: int
    passed: int
    pass_rate: float
    tests_modified_trials: int = 0
    bp_leak_trials: int = 0
    erosion_mean: float | None = None
    erosion_std: float | None = None
    verbosity_mean: float | None = None
    tiny_fn_ratio_mean: float | None = None
    stray_files_mean: float | None = None
    worst_cognitive_mean: float | None = None
    worst_cognitive_std: float | None = None
    avg_cognitive_mean: float | None = None
    worst_cyclomatic_mean: float | None = None
    worst_nesting_mean: float | None = None
    worst_npath_log10_median: float | None = None
    functions_mean: float | None = None
    code_lines_mean: float | None = None
    diff_cognitive_delta_mean: float | None = None
    cost_usd_mean: float | None = None
    cost_per_pass: float | None = None
    skill_loads_mean: float = 0.0
    bp_calls_mean: float = 0.0
    turns_mean: float = 0.0
    strict_ckpt_rate: float | None = None
    isolated_ckpt_rate: float | None = None
    erosion_delta_mean: float | None = None
    erosion_increase_rate: float | None = None


class RunMeta(BaseModel):
    date: str
    git_sha: str | None = None
    bp_version: str | None = None
    agent: str | None = None
    model: str | None = None
    effort: str | None = None
    samples: int | None = None
    suite: str = "local-5"


class RunRecord(BaseModel):
    schema_version: int = 1
    meta: RunMeta
    arms: list[str]
    tasks: dict[str, dict[str, GroupSummary]]


def load_json(path: Path) -> Any:
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def to_float_rewards(raw: Any) -> dict[str, float]:
    if not isinstance(raw, dict):
        return {}
    return {
        k: float(v)
        for k, v in raw.items()
        if isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(float(v))
    }


def extract_command_strings(obj: Any) -> list[str]:
    found: list[str] = []
    if isinstance(obj, str):
        found.append(obj)
    elif isinstance(obj, dict):
        for key, value in obj.items():
            if key in {"command", "cmd", "input", "bash", "script"} and isinstance(value, str):
                found.append(value)
            else:
                found.extend(extract_command_strings(value))
    elif isinstance(obj, list):
        for item in obj:
            found.extend(extract_command_strings(item))
    return found


def inspect_trajectory(
    trial_dir: Path,
) -> tuple[int, int, dict[str, int], int, int, float | None]:
    skill_loads = 0
    bp_calls = 0
    bp_leaks = 0
    subcommands: dict[str, int] = defaultdict(int)
    turns = 0
    cost_usd: float | None = None

    traj_paths = list(trial_dir.glob("agent/trajectory*.json")) + list(
        trial_dir.glob("steps/*/agent/trajectory*.json")
    )
    for traj_path in traj_paths:
        raw = load_json(traj_path)
        if raw is None:
            continue
        try:
            traj = Trajectory.model_validate(raw)
        except ValidationError:
            continue

        for step in traj.steps:
            if step.source == "agent":
                turns += 1
            for call in step.tool_calls:
                commands = extract_command_strings(call.arguments)
                if (call.function_name or "").lower() == "skill" or any(
                    SKILL_READ_RE.search(text) for text in commands
                ):
                    skill_loads += 1
                for text in commands:
                    if BP_LEAK_RE.search(text):
                        bp_leaks += 1
                    if not BP_CMD_RE.search(text):
                        continue
                    bp_calls += 1
                    for sub in ("report", "diff", "--help", "help", "lang", "skill"):
                        if re.search(rf"\bbp\b[^\n;&|]*\b{re.escape(sub)}\b", text):
                            subcommands[sub] += 1
                            break
                    else:
                        subcommands["other"] += 1

        if traj.final_metrics is not None:
            cost = traj.final_metrics.resolved_cost_usd()
            if cost is not None:
                cost_usd = (cost_usd or 0.0) + cost

    return skill_loads, bp_calls, dict(subcommands), bp_leaks, turns, cost_usd


def load_arm_trials(arm: str, job_dir: Path) -> list[TrialSummary]:
    trials: list[TrialSummary] = []
    if not job_dir.is_dir():
        return trials

    for child in sorted(job_dir.iterdir()):
        if not child.is_dir():
            continue
        raw_result = load_json(child / "result.json")
        raw_reward = load_json(child / "verifier" / "reward.json")

        if raw_result is None and raw_reward is None:
            continue

        task_name = ""
        rewards: dict[str, float] = {}
        result_cost: float | None = None
        if raw_result is not None:
            try:
                parsed = TrialResultFile.model_validate(raw_result)
                task_name = parsed.task_name
                if parsed.verifier_result is not None:
                    rewards = to_float_rewards(parsed.verifier_result.rewards)
                if parsed.agent_result is not None and parsed.agent_result.cost_usd is not None:
                    if math.isfinite(parsed.agent_result.cost_usd):
                        result_cost = parsed.agent_result.cost_usd
            except ValidationError:
                pass
        if not rewards:
            rewards = to_float_rewards(raw_reward)
        if not task_name:
            task_name = child.name.rsplit("__", 1)[0]

        step_rewards: dict[str, dict[str, float]] = {}
        steps_dir = child / "steps"
        if steps_dir.is_dir():
            for step_dir in sorted(steps_dir.iterdir()):
                parsed_step = to_float_rewards(load_json(step_dir / "verifier" / "reward.json"))
                if parsed_step:
                    step_rewards[step_dir.name] = parsed_step

        skill_loads, bp_calls, bp_subs, bp_leaks, turns, traj_cost = inspect_trajectory(child)
        cost = traj_cost if traj_cost is not None else result_cost
        trials.append(
            TrialSummary(
                arm=arm,
                task=task_name,
                trial_dir=child,
                rewards=rewards,
                step_rewards=step_rewards,
                skill_loads=skill_loads,
                bp_calls=bp_calls,
                bp_subcommands=bp_subs,
                bp_leaks=bp_leaks,
                turns=turns,
                cost_usd=cost,
            )
        )

    return trials


def natural_sort_key(name: str) -> list[int | str]:
    return [int(part) if part.isdigit() else part for part in re.split(r"(\d+)", name)]


def trial_passed(trial: TrialSummary) -> bool:
    if "tests_passed" in trial.rewards:
        return trial.rewards["tests_passed"] >= 1.0
    if "strict_pass_rate" in trial.rewards:
        return trial.rewards["strict_pass_rate"] >= 1.0
    return trial.rewards.get("reward", 0.0) >= 1.0


def step_strict_ok(step: dict[str, float]) -> bool:
    if "strict_passed" in step:
        return step["strict_passed"] >= 1.0
    if "strict_pass_rate" in step:
        return step["strict_pass_rate"] >= 1.0
    if "tests_passed" in step:
        return step["tests_passed"] >= 1.0
    return step.get("reward", 0.0) >= 1.0


def step_isolated_ok(step: dict[str, float]) -> bool:
    if "isolated_passed" in step:
        return step["isolated_passed"] >= 1.0
    if "isolated_pass_rate" in step:
        return step["isolated_pass_rate"] >= 1.0
    return step_strict_ok(step)


def compute_multistep_stats(
    trials: list[TrialSummary],
) -> tuple[float | None, float | None, float | None, float | None]:
    """Compute strict/isolated checkpoint pass rates, erosion delta, and erosion increase rate."""
    strict_hits = 0
    isolated_hits = 0
    total_ckpts = 0
    erosion_deltas: list[float] = []
    erosion_increases = 0
    erosion_transitions = 0

    for trial in trials:
        if not trial.step_rewards:
            continue
        ordered = sorted(trial.step_rewards.keys(), key=natural_sort_key)
        prior_strict = True
        erosions: list[float] = []
        for step_name in ordered:
            step = trial.step_rewards[step_name]
            total_ckpts += 1
            if step_isolated_ok(step):
                isolated_hits += 1
            prior_strict = prior_strict and step_strict_ok(step)
            if prior_strict:
                strict_hits += 1
            if "erosion" in step:
                erosions.append(step["erosion"])
        if len(erosions) >= 2:
            erosion_deltas.append(erosions[-1] - erosions[0])
            for prev, curr in zip(erosions, erosions[1:]):
                erosion_transitions += 1
                if curr > prev + 1e-9:
                    erosion_increases += 1

    strict_rate = (strict_hits / total_ckpts) if total_ckpts else None
    isolated_rate = (isolated_hits / total_ckpts) if total_ckpts else None
    delta_mean = statistics.fmean(erosion_deltas) if erosion_deltas else None
    inc_rate = (erosion_increases / erosion_transitions) if erosion_transitions else None
    return strict_rate, isolated_rate, delta_mean, inc_rate


def mean_or_dash(values: list[float], fmt: str = "{:.1f}") -> str:
    return fmt.format(statistics.fmean(values)) if values else "-"


def format_cost_per_pass(costs: list[float], passed_count: int) -> str:
    if not costs:
        return "-"
    total_cost = sum(costs)
    if passed_count == 0:
        return "inf" if total_cost > 0 else "-"
    return f"${total_cost / passed_count:.2f}"


def median_npath(log10_values: list[float]) -> str:
    if not log10_values:
        return "-"
    med = statistics.median(log10_values)
    if med <= 0:
        return "1"
    approx = 10.0**med
    return f"{approx:.1e}" if approx >= 1e6 else f"{round(approx):,}"


def tests_modified(trial: TrialSummary) -> bool:
    if trial.rewards.get("tests_modified", 0.0) >= 1.0:
        return True
    return any(step.get("tests_modified", 0.0) >= 1.0 for step in trial.step_rewards.values())


def format_flags(trials: list[TrialSummary]) -> str:
    """Trials whose numbers need a closer look: edited tests or reached past the `bp` wrapper."""
    flags = []
    tampered = sum(1 for t in trials if tests_modified(t))
    if tampered:
        flags.append(f"tests edited {tampered}")
    leaked = sum(1 for t in trials if t.bp_leaks)
    if leaked:
        flags.append(f"bp leak {leaked}")
    return ", ".join(flags) or "-"


def summarize_group(trials: list[TrialSummary]) -> GroupSummary:
    total = len(trials)
    passing = [t for t in trials if trial_passed(t)]

    # Quality metrics describe passing solutions only. Mixing in failed or partial
    # solutions (which are often simpler) would reward the arm that fails more.
    def collect(key: str) -> list[float]:
        return [t.rewards[key] for t in passing if key in t.rewards]

    def opt_mean(key: str) -> float | None:
        vals = collect(key)
        return statistics.fmean(vals) if vals else None

    def opt_std(key: str) -> float | None:
        vals = collect(key)
        return statistics.stdev(vals) if len(vals) >= 2 else None

    npath_vals = collect("worst_npath_log10")
    costs = [t.cost_usd for t in trials if t.cost_usd is not None]
    cost_mean = statistics.fmean(costs) if costs else None
    cost_per_pass = (sum(costs) / len(passing)) if (costs and passing) else None
    strict_ckpt, isolated_ckpt, erosion_delta, erosion_inc = compute_multistep_stats(trials)

    return GroupSummary(
        trials=total,
        passed=len(passing),
        pass_rate=(len(passing) / total) if total else 0.0,
        tests_modified_trials=sum(1 for t in trials if tests_modified(t)),
        bp_leak_trials=sum(1 for t in trials if t.bp_leaks),
        erosion_mean=opt_mean("erosion"),
        erosion_std=opt_std("erosion"),
        verbosity_mean=opt_mean("verbosity"),
        tiny_fn_ratio_mean=opt_mean("tiny_fn_ratio"),
        stray_files_mean=opt_mean("stray_files"),
        worst_cognitive_mean=opt_mean("worst_cognitive"),
        worst_cognitive_std=opt_std("worst_cognitive"),
        avg_cognitive_mean=opt_mean("avg_cognitive"),
        worst_cyclomatic_mean=opt_mean("worst_cyclomatic"),
        worst_nesting_mean=opt_mean("worst_nesting"),
        worst_npath_log10_median=statistics.median(npath_vals) if npath_vals else None,
        functions_mean=opt_mean("functions"),
        code_lines_mean=opt_mean("code_lines"),
        diff_cognitive_delta_mean=opt_mean("diff_cognitive_delta"),
        cost_usd_mean=cost_mean,
        cost_per_pass=cost_per_pass,
        skill_loads_mean=statistics.fmean([float(t.skill_loads) for t in trials]) if trials else 0.0,
        bp_calls_mean=statistics.fmean([float(t.bp_calls) for t in trials]) if trials else 0.0,
        turns_mean=statistics.fmean([float(t.turns) for t in trials]) if trials else 0.0,
        strict_ckpt_rate=strict_ckpt,
        isolated_ckpt_rate=isolated_ckpt,
        erosion_delta_mean=erosion_delta,
        erosion_increase_rate=erosion_inc,
    )


def render_markdown(arms: list[str], all_trials: list[TrialSummary]) -> str:
    by_task_arm: dict[tuple[str, str], list[TrialSummary]] = defaultdict(list)
    tasks: list[str] = []
    for trial in all_trials:
        if trial.task not in tasks:
            tasks.append(trial.task)
        by_task_arm[(trial.task, trial.arm)].append(trial)
    tasks.sort()

    lines = [
        "# Backpressure Eval Summary",
        "",
        (
            "Complexity metrics are averaged over passing runs only (`-` when none pass). "
            "Flags count trials that edited tests (restored before scoring) or reached past "
            "the `bp` wrapper; read those trajectories before trusting the row."
        ),
        "",
        "| Task | Arm | Pass | Erosion | Worst Cog | Avg Cog | Worst Cyc | Worst Nest | Med NPath | Fns | Tiny% | Stray | Diff Cog Δ | $/Pass | Skill | `bp` Calls | Flags |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]

    for task in tasks:
        for arm in arms:
            trials = by_task_arm.get((task, arm), [])
            if not trials:
                continue
            passing = [t for t in trials if trial_passed(t)]
            pool = passing
            erosion = [t.rewards["erosion"] for t in pool if "erosion" in t.rewards]
            cog = [t.rewards["worst_cognitive"] for t in pool if "worst_cognitive" in t.rewards]
            avg_cog = [t.rewards["avg_cognitive"] for t in pool if "avg_cognitive" in t.rewards]
            cyc = [t.rewards["worst_cyclomatic"] for t in pool if "worst_cyclomatic" in t.rewards]
            nest = [t.rewards["worst_nesting"] for t in pool if "worst_nesting" in t.rewards]
            npath = [
                t.rewards["worst_npath_log10"] for t in pool if "worst_npath_log10" in t.rewards
            ]
            fns = [t.rewards["functions"] for t in pool if "functions" in t.rewards]
            tiny = [t.rewards["tiny_fn_ratio"] for t in pool if "tiny_fn_ratio" in t.rewards]
            stray = [t.rewards["stray_files"] for t in pool if "stray_files" in t.rewards]
            diff_cog = [
                t.rewards["diff_cognitive_delta"]
                for t in pool
                if "diff_cognitive_delta" in t.rewards
            ]
            costs = [t.cost_usd for t in trials if t.cost_usd is not None]
            skill_loads = [float(t.skill_loads) for t in trials]
            bp_calls = [float(t.bp_calls) for t in trials]

            lines.append(
                f"| `{task}` | `{arm}` | {len(passing)}/{len(trials)} "
                f"| {mean_or_dash(erosion, '{:.3f}')} "
                f"| {mean_or_dash(cog)} | {mean_or_dash(avg_cog, '{:.2f}')} "
                f"| {mean_or_dash(cyc)} | {mean_or_dash(nest)} "
                f"| {median_npath(npath)} | {mean_or_dash(fns)} "
                f"| {mean_or_dash(tiny, '{:.0%}')} | {mean_or_dash(stray)} "
                f"| {mean_or_dash(diff_cog, '{:+.1f}')} "
                f"| {format_cost_per_pass(costs, len(passing))} "
                f"| {mean_or_dash(skill_loads)} "
                f"| {mean_or_dash(bp_calls)} "
                f"| {format_flags(trials)} |"
            )

    step_rows: list[str] = []
    trajectory_rows: list[str] = []
    for task in tasks:
        for arm in arms:
            trials = by_task_arm.get((task, arm), [])
            step_names = sorted({s for t in trials for s in t.step_rewards}, key=natural_sort_key)
            if not step_names:
                continue

            strict_by_trial_step: dict[tuple[Path, str], bool] = {}
            for trial in trials:
                prior_strict = True
                for s in step_names:
                    if s not in trial.step_rewards:
                        prior_strict = False
                        continue
                    prior_strict = prior_strict and step_strict_ok(trial.step_rewards[s])
                    strict_by_trial_step[(trial.trial_dir, s)] = prior_strict

            for step_name in step_names:
                trials_with_step = [t for t in trials if step_name in t.step_rewards]
                step_dicts = [t.step_rewards[step_name] for t in trials_with_step]
                strict_passed = sum(
                    1
                    for t in trials_with_step
                    if strict_by_trial_step.get((t.trial_dir, step_name), False)
                )
                isolated_passed = sum(1 for d in step_dicts if step_isolated_ok(d))
                erosion = [d["erosion"] for d in step_dicts if "erosion" in d]
                cog = [d["worst_cognitive"] for d in step_dicts if "worst_cognitive" in d]
                nest = [d["worst_nesting"] for d in step_dicts if "worst_nesting" in d]
                diff_cog = [
                    d["diff_cognitive_delta"] for d in step_dicts if "diff_cognitive_delta" in d
                ]
                step_rows.append(
                    f"| `{task}` | `{arm}` | `{step_name}` "
                    f"| {strict_passed}/{len(step_dicts)} | {isolated_passed}/{len(step_dicts)} "
                    f"| {mean_or_dash(erosion, '{:.3f}')} "
                    f"| {mean_or_dash(cog)} | {mean_or_dash(nest)} "
                    f"| {mean_or_dash(diff_cog, '{:+.1f}')} |"
                )

            strict_rate, isolated_rate, erosion_delta, erosion_inc = compute_multistep_stats(trials)
            strict_str = f"{strict_rate:.0%}" if strict_rate is not None else "-"
            iso_str = f"{isolated_rate:.0%}" if isolated_rate is not None else "-"
            delta_str = f"{erosion_delta:+.3f}" if erosion_delta is not None else "-"
            inc_str = f"{erosion_inc:.0%}" if erosion_inc is not None else "-"
            trajectory_rows.append(
                f"| `{task}` | `{arm}` | {strict_str} | {iso_str} | {delta_str} | {inc_str} |"
            )

    if step_rows:
        lines.extend(
            [
                "",
                "## Multi-step Checkpoint Progression",
                "",
                "| Task | Arm | Step | Strict | Isolated | Erosion | Worst Cog | Worst Nest | Step Diff Cog Δ |",
                "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |",
                *step_rows,
            ]
        )

    if trajectory_rows:
        lines.extend(
            [
                "",
                "## Multi-step Trajectory Summary",
                "",
                "| Task | Arm | Strict Ckpt% | Isolated Ckpt% | Erosion Δ (First→Last) | Erosion↑ Rate |",
                "| --- | --- | ---: | ---: | ---: | ---: |",
                *trajectory_rows,
            ]
        )

    return "\n".join(lines) + "\n"


def parse_arm_spec(spec: str) -> tuple[str, Path]:
    if "=" in spec:
        label, path = spec.split("=", 1)
        return label.strip(), Path(path).expanduser()
    path_obj = Path(spec).expanduser()
    return path_obj.name, path_obj


def detect_git_sha() -> str | None:
    proc = subprocess.run(
        ["git", "rev-parse", "--short", "HEAD"],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        check=False,
    )
    sha = proc.stdout.strip()
    return sha if proc.returncode == 0 and sha else None


def detect_bp_version() -> str | None:
    cargo_toml = REPO_ROOT / "Cargo.toml"
    if not cargo_toml.is_file():
        return None
    match = re.search(r'(?m)^version\s*=\s*"([^"]+)"', cargo_toml.read_text(encoding="utf-8"))
    return match.group(1) if match else None


def slugify(value: str) -> str:
    slug = re.sub(r"[^a-zA-Z0-9._-]+", "-", value.strip()).strip("-").lower()
    return slug or "unknown"


def record_filename(meta: RunMeta) -> str:
    parts = [meta.date]
    if meta.agent:
        parts.append(slugify(meta.agent))
    if meta.model:
        model_short = meta.model.split("/", 1)[-1]
        parts.append(slugify(model_short))
    if meta.effort and meta.effort != "default":
        parts.append(slugify(meta.effort))
    if meta.git_sha:
        parts.append(slugify(meta.git_sha[:7]))
    return "-".join(parts) + ".json"


@app.command()
def summarize(
    arm: Annotated[
        list[str] | None,
        typer.Option(
            help="Arm specification as `label=path/to/job_dir` (or `path/to/job_dir`). Repeatable."
        ),
    ] = None,
    run_dir: Annotated[
        Path | None,
        typer.Option(
            help="Parent directory containing per-arm job subdirectories (e.g. control/, prose-skill/, bp-skill/)."
        ),
    ] = None,
    json_out: Annotated[
        Path | None,
        typer.Option(help="Optional path to write structured RunRecord JSON."),
    ] = None,
    record_dir: Annotated[
        Path | None,
        typer.Option(
            help="Optional directory (e.g. evals/data/runs) to save a dated RunRecord JSON file."
        ),
    ] = None,
    agent: Annotated[str | None, typer.Option(help="Harbor agent name for run metadata.")] = None,
    model: Annotated[str | None, typer.Option(help="Model identifier for run metadata.")] = None,
    effort: Annotated[str | None, typer.Option(help="Reasoning effort for run metadata.")] = None,
    samples: Annotated[int | None, typer.Option(help="Samples per task for run metadata.")] = None,
    suite: Annotated[str, typer.Option(help="Benchmark suite name (e.g. local-5, slopcodebench).")] = "local-5",
    git_sha: Annotated[str | None, typer.Option(help="Commit SHA override for run metadata.")] = None,
    bp_version: Annotated[str | None, typer.Option(help="bp version override for run metadata.")] = None,
    date: Annotated[str | None, typer.Option(help="Run date (YYYY-MM-DD) override.")] = None,
) -> None:
    arm_specs: list[tuple[str, Path]] = [parse_arm_spec(s) for s in (arm or [])]
    if run_dir is not None and run_dir.is_dir():
        for child in sorted(run_dir.iterdir()):
            if child.is_dir() and not child.name.startswith("_"):
                arm_specs.append((child.name, child))

    if not arm_specs:
        sys.stderr.write("Provide at least one --arm label=dir or --run-dir.\n")
        raise typer.Exit(code=2)

    arms: list[str] = []
    all_trials: list[TrialSummary] = []
    for label, job_dir in arm_specs:
        if label not in arms:
            arms.append(label)
        all_trials.extend(load_arm_trials(label, job_dir))

    if not all_trials:
        sys.stderr.write("No Harbor trial results found.\n")
        raise typer.Exit(code=1)

    typer.echo(render_markdown(arms, all_trials), nl=False)

    if json_out is not None or record_dir is not None:
        grouped: dict[str, dict[str, GroupSummary]] = defaultdict(dict)
        by_task_arm: dict[tuple[str, str], list[TrialSummary]] = defaultdict(list)
        for trial in all_trials:
            by_task_arm[(trial.task, trial.arm)].append(trial)
        for (task, arm_label), trials in sorted(by_task_arm.items()):
            grouped[task][arm_label] = summarize_group(trials)

        inferred_samples = max((len(v) for v in by_task_arm.values()), default=0) or None
        meta = RunMeta(
            date=date or datetime.now(timezone.utc).strftime("%Y-%m-%d"),
            git_sha=git_sha or detect_git_sha(),
            bp_version=bp_version or detect_bp_version(),
            agent=agent,
            model=model,
            effort=effort or None,
            samples=samples or inferred_samples,
            suite=suite,
        )
        record = RunRecord(meta=meta, arms=arms, tasks=dict(grouped))
        serialized = json.dumps(record.model_dump(exclude_none=True), indent=2) + "\n"

        if json_out is not None:
            json_out.parent.mkdir(parents=True, exist_ok=True)
            json_out.write_text(serialized, encoding="utf-8")

        if record_dir is not None:
            record_dir.mkdir(parents=True, exist_ok=True)
            target = record_dir / record_filename(meta)
            target.write_text(serialized, encoding="utf-8")
            sys.stderr.write(f"Recorded run summary to {target}\n")


if __name__ == "__main__":
    app()
