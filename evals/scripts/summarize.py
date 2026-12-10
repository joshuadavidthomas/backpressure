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
import sys
from collections import defaultdict
from pathlib import Path
from typing import Annotated, Any

import typer
from pydantic import BaseModel, ConfigDict, Field, ValidationError

BP_CMD_RE = re.compile(r"(?:^|[;&|(\s])(?:/opt/bp/bin/)?bp(?:\s|$)")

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

    cost_usd: float | None = None


class Trajectory(BaseModel):
    model_config = ConfigDict(extra="ignore")

    steps: list[TrajectoryStep] = Field(default_factory=list)
    final_metrics: FinalMetrics | None = None


class VerifierResult(BaseModel):
    model_config = ConfigDict(extra="ignore")

    rewards: dict[str, float | int] = Field(default_factory=dict)


class TrialResultFile(BaseModel):
    model_config = ConfigDict(extra="ignore")

    task_name: str = ""
    verifier_result: VerifierResult | None = None


class TrialSummary(BaseModel):
    arm: str
    task: str
    trial_dir: Path
    rewards: dict[str, float]
    step_rewards: dict[str, dict[str, float]] = Field(default_factory=dict)
    bp_calls: int = 0
    bp_subcommands: dict[str, int] = Field(default_factory=dict)
    turns: int = 0
    cost_usd: float | None = None


class GroupSummary(BaseModel):
    trials: int
    passed: int
    pass_rate: float
    worst_cognitive_mean: float | None = None
    avg_cognitive_mean: float | None = None
    worst_cyclomatic_mean: float | None = None
    worst_nesting_mean: float | None = None
    worst_npath_log10_median: float | None = None
    functions_mean: float | None = None
    code_lines_mean: float | None = None
    diff_cognitive_delta_mean: float | None = None
    bp_calls_mean: float = 0.0
    turns_mean: float = 0.0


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


def inspect_trajectory(trial_dir: Path) -> tuple[int, dict[str, int], int, float | None]:
    bp_calls = 0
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
                for text in extract_command_strings(call.arguments):
                    if not BP_CMD_RE.search(text):
                        continue
                    bp_calls += 1
                    for sub in ("report", "diff", "--help", "help", "lang", "skill"):
                        if re.search(rf"\bbp\b[^\n;&|]*\b{re.escape(sub)}\b", text):
                            subcommands[sub] += 1
                            break
                    else:
                        subcommands["other"] += 1

        if traj.final_metrics and traj.final_metrics.cost_usd is not None:
            cost = traj.final_metrics.cost_usd
            if math.isfinite(cost):
                cost_usd = (cost_usd or 0.0) + cost

    return bp_calls, dict(subcommands), turns, cost_usd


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
        if raw_result is not None:
            try:
                parsed = TrialResultFile.model_validate(raw_result)
                task_name = parsed.task_name
                if parsed.verifier_result is not None:
                    rewards = to_float_rewards(parsed.verifier_result.rewards)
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

        bp_calls, bp_subs, turns, cost = inspect_trajectory(child)
        trials.append(
            TrialSummary(
                arm=arm,
                task=task_name,
                trial_dir=child,
                rewards=rewards,
                step_rewards=step_rewards,
                bp_calls=bp_calls,
                bp_subcommands=bp_subs,
                turns=turns,
                cost_usd=cost,
            )
        )

    return trials


def mean_or_dash(values: list[float], fmt: str = "{:.1f}") -> str:
    return fmt.format(statistics.fmean(values)) if values else "-"


def median_npath(log10_values: list[float]) -> str:
    if not log10_values:
        return "-"
    med = statistics.median(log10_values)
    if med <= 0:
        return "1"
    approx = 10.0**med
    return f"{approx:.1e}" if approx >= 1e6 else f"{round(approx):,}"


def summarize_group(trials: list[TrialSummary]) -> GroupSummary:
    total = len(trials)
    passing = [t for t in trials if t.rewards.get("tests_passed", 0.0) >= 1.0]
    pool = passing if passing else trials

    def collect(key: str) -> list[float]:
        return [t.rewards[key] for t in pool if key in t.rewards]

    def opt_mean(key: str) -> float | None:
        vals = collect(key)
        return statistics.fmean(vals) if vals else None

    npath_vals = collect("worst_npath_log10")
    return GroupSummary(
        trials=total,
        passed=len(passing),
        pass_rate=(len(passing) / total) if total else 0.0,
        worst_cognitive_mean=opt_mean("worst_cognitive"),
        avg_cognitive_mean=opt_mean("avg_cognitive"),
        worst_cyclomatic_mean=opt_mean("worst_cyclomatic"),
        worst_nesting_mean=opt_mean("worst_nesting"),
        worst_npath_log10_median=statistics.median(npath_vals) if npath_vals else None,
        functions_mean=opt_mean("functions"),
        code_lines_mean=opt_mean("code_lines"),
        diff_cognitive_delta_mean=opt_mean("diff_cognitive_delta"),
        bp_calls_mean=statistics.fmean([float(t.bp_calls) for t in trials]) if trials else 0.0,
        turns_mean=statistics.fmean([float(t.turns) for t in trials]) if trials else 0.0,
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
        "Complexity metrics are averaged over passing runs (`tests_passed == 1`).",
        "",
        "| Task | Arm | Pass | Worst Cog | Avg Cog | Worst Cyc | Worst Nest | Med NPath | Fns | Diff Cog Δ | `bp` Calls |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]

    for task in tasks:
        for arm in arms:
            trials = by_task_arm.get((task, arm), [])
            if not trials:
                continue
            passing = [t for t in trials if t.rewards.get("tests_passed", 0.0) >= 1.0]
            pool = passing if passing else trials
            cog = [t.rewards["worst_cognitive"] for t in pool if "worst_cognitive" in t.rewards]
            avg_cog = [t.rewards["avg_cognitive"] for t in pool if "avg_cognitive" in t.rewards]
            cyc = [t.rewards["worst_cyclomatic"] for t in pool if "worst_cyclomatic" in t.rewards]
            nest = [t.rewards["worst_nesting"] for t in pool if "worst_nesting" in t.rewards]
            npath = [
                t.rewards["worst_npath_log10"] for t in pool if "worst_npath_log10" in t.rewards
            ]
            fns = [t.rewards["functions"] for t in pool if "functions" in t.rewards]
            diff_cog = [
                t.rewards["diff_cognitive_delta"]
                for t in pool
                if "diff_cognitive_delta" in t.rewards
            ]
            bp_calls = [float(t.bp_calls) for t in trials]

            lines.append(
                f"| `{task}` | `{arm}` | {len(passing)}/{len(trials)} "
                f"| {mean_or_dash(cog)} | {mean_or_dash(avg_cog, '{:.2f}')} "
                f"| {mean_or_dash(cyc)} | {mean_or_dash(nest)} "
                f"| {median_npath(npath)} | {mean_or_dash(fns)} "
                f"| {mean_or_dash(diff_cog, '{:+.1f}')} | {mean_or_dash(bp_calls)} |"
            )

    step_rows: list[str] = []
    for task in tasks:
        for arm in arms:
            trials = by_task_arm.get((task, arm), [])
            step_names = sorted({s for t in trials for s in t.step_rewards})
            for step_name in step_names:
                step_dicts = [
                    t.step_rewards[step_name] for t in trials if step_name in t.step_rewards
                ]
                passed = sum(1 for d in step_dicts if d.get("tests_passed", 0.0) >= 1.0)
                cog = [d["worst_cognitive"] for d in step_dicts if "worst_cognitive" in d]
                nest = [d["worst_nesting"] for d in step_dicts if "worst_nesting" in d]
                diff_cog = [
                    d["diff_cognitive_delta"] for d in step_dicts if "diff_cognitive_delta" in d
                ]
                step_rows.append(
                    f"| `{task}` | `{arm}` | `{step_name}` | {passed}/{len(step_dicts)} "
                    f"| {mean_or_dash(cog)} | {mean_or_dash(nest)} | {mean_or_dash(diff_cog, '{:+.1f}')} |"
                )

    if step_rows:
        lines.extend(
            [
                "",
                "## Multi-step Checkpoint Progression",
                "",
                "| Task | Arm | Step | Pass | Worst Cog | Worst Nest | Step Diff Cog Δ |",
                "| --- | --- | --- | ---: | ---: | ---: | ---: |",
                *step_rows,
            ]
        )

    return "\n".join(lines) + "\n"


def parse_arm_spec(spec: str) -> tuple[str, Path]:
    if "=" in spec:
        label, path = spec.split("=", 1)
        return label.strip(), Path(path).expanduser()
    path_obj = Path(spec).expanduser()
    return path_obj.name, path_obj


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
        typer.Option(help="Optional path to write structured summary JSON."),
    ] = None,
) -> None:
    arm_specs: list[tuple[str, Path]] = [parse_arm_spec(s) for s in (arm or [])]
    if run_dir is not None and run_dir.is_dir():
        for child in sorted(run_dir.iterdir()):
            if child.is_dir():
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

    if json_out is not None:
        grouped: dict[str, dict[str, Any]] = defaultdict(dict)
        by_task_arm: dict[tuple[str, str], list[TrialSummary]] = defaultdict(list)
        for trial in all_trials:
            by_task_arm[(trial.task, trial.arm)].append(trial)
        for (task, arm_label), trials in sorted(by_task_arm.items()):
            grouped[task][arm_label] = summarize_group(trials).model_dump()
        json_out.parent.mkdir(parents=True, exist_ok=True)
        json_out.write_text(json.dumps(grouped, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    app()
