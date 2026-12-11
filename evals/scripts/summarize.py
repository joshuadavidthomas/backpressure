#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "typer>=0.15",
# ]
# ///
"""Summarize Harbor job results across backpressure eval arms.

Reads each trial's Harbor `result.json`, `verifier/reward.json` (and multi-step
`steps/<name>/verifier/reward.json`), and ATIF `trajectory.json` files.

Correctness is intent-to-treat: every valid trial counts, and a trial that timed
out or broke its code counts as a failure. A trial is invalid (excluded and
counted separately) only when the run itself failed: a usage or rate limit, an
API or infrastructure error, or a lost reward.

`bp`'s own complexity numbers appear only in the manipulation-check table. The
`standards-bp` arm is told to lower them, so they show whether that arm used `bp`,
not whether its code is better.
"""

from __future__ import annotations

import itertools
import json
import re
import statistics
import subprocess
import sys
from collections import defaultdict
from datetime import UTC, datetime
from pathlib import Path
from typing import Annotated, Any

import typer
from pydantic import BaseModel, ConfigDict, Field, ValidationError

REPO_ROOT = Path(__file__).resolve().parents[2]
TREATMENT_ARM = "standards-bp"
# Skills each arm is pointed at; the smoke check expects every one loaded in every trial.
ARM_SKILLS: dict[str, frozenset[str]] = {
    "standards": frozenset({"coding-standards"}),
    "standards-bp": frozenset({"coding-standards", "backpressure"}),
}
SKILL_ARMS = frozenset(ARM_SKILLS)

# `bp` in command position (bare or by path, after any env assignments), with its subcommand.
BP_CMD_RE = re.compile(
    r"(?:^|[;&|(`\n])\s*(?:\w+=\S*\s+)*(?:[\w./-]*/)?bp(?=\s|$)"
    r"(?:\s+(?P<sub>--?[a-z][\w-]*|[a-z][\w-]*))?",
    re.MULTILINE,
)
BP_MISSING_RE = re.compile(r"bp: (?:command )?not found|command not found: bp")
# Reaching past the `bp` wrapper: the real binary or the switch that unlocks it.
BP_LEAK_RE = re.compile(r"/opt/bp\b|BP_ENABLED")
SKILL_READ_RE = re.compile(r"(?:([\w.-]+)/)?SKILL\.md\b")
# Usage-limit text in the agent's last message, for agents that exit 0 after hitting a limit.
LIMIT_MESSAGE_RE = re.compile(
    r"usage limit reached|hit your (?:usage )?limit|quota exceeded|"
    r"credit balance is too low|no credits remaining",
    re.IGNORECASE,
)
# Harbor exception types whose reward still stands (the agent's own outcome, not a broken run).
VALID_REWARD_EXCEPTIONS = frozenset(
    {
        "NonZeroAgentExitCodeError",
        "AgentTimeoutError",
        "ContextWindowExceededError",
        "OutputTokenExceededError",
        "ContextLengthExceededError",
        "OutputLengthExceededError",
        "AgentSafetyRefusalError",
        "ContentPolicyViolationError",
    }
)

app = typer.Typer(add_completion=False, help=__doc__)


class TrialSummary(BaseModel):
    arm: str
    task: str
    trial_dir: Path
    rewards: dict[str, float]
    step_rewards: dict[str, dict[str, float]] = Field(default_factory=dict)
    invalid_reason: str | None = None
    timed_out: bool = False
    skill_loads: int = 0
    skills_loaded: list[str] = Field(default_factory=list)
    bp_attempts: int = 0
    bp_ok: int = 0
    bp_diff_ok: int = 0
    bp_leaks: int = 0
    turns: int = 0
    tokens: int | None = None
    cost_usd: float | None = None
    agent_seconds: float | None = None

    @property
    def valid(self) -> bool:
        return self.invalid_reason is None


class GroupSummary(BaseModel):
    trials: int
    valid: int
    passed: int
    pass_rate: float | None = None
    timeouts: int = 0
    invalid_reasons: dict[str, int] = Field(default_factory=dict)
    tests_modified_trials: int = 0
    bp_leak_trials: int = 0
    turns_mean: float | None = None
    tokens_mean: float | None = None
    agent_minutes_mean: float | None = None
    cost_usd_mean: float | None = None
    skill_loads_mean: float | None = None
    bp_ok_mean: float | None = None
    bp_diff_ok_mean: float | None = None
    worst_cognitive_all: float | None = None
    worst_cognitive_passing: float | None = None
    total_cognitive_all: float | None = None
    total_cognitive_passing: float | None = None
    erosion_all: float | None = None
    erosion_passing: float | None = None
    tiny_fn_ratio_all: float | None = None
    strict_ckpt_rate: float | None = None
    isolated_ckpt_rate: float | None = None
    erosion_delta_mean: float | None = None
    erosion_increase_rate: float | None = None


class RunMeta(BaseModel):
    date: str
    recorded_at: str
    git_sha: str | None = None
    bp_version: str | None = None
    agent: str | None = None
    model: str | None = None
    effort: str | None = None
    samples: int | None = None
    suite: str = "local"


class RunRecord(BaseModel):
    schema_version: int = 2
    meta: RunMeta
    arms: list[str]
    tasks: dict[str, dict[str, GroupSummary]]


# --- Loading -----------------------------------------------------------------


class ExceptionRecord(BaseModel):
    model_config = ConfigDict(extra="ignore")

    exception_type: str = ""
    exception_message: str = ""


class TimingRecord(BaseModel):
    model_config = ConfigDict(extra="ignore")

    started_at: datetime | None = None
    finished_at: datetime | None = None

    def seconds(self) -> float | None:
        if self.started_at is None or self.finished_at is None:
            return None
        return (self.finished_at - self.started_at).total_seconds()


class AgentRecord(BaseModel):
    model_config = ConfigDict(extra="ignore")

    n_input_tokens: int | None = None
    n_output_tokens: int | None = None
    cost_usd: float | None = None


class StepRecord(BaseModel):
    model_config = ConfigDict(extra="ignore")

    exception_info: ExceptionRecord | None = None
    agent_execution: TimingRecord | None = None


class VerifierRecord(BaseModel):
    model_config = ConfigDict(extra="ignore")

    rewards: dict[str, Any] = Field(default_factory=dict)


class TrialRecord(BaseModel):
    model_config = ConfigDict(extra="ignore")

    task_name: str = ""
    agent_result: AgentRecord | None = None
    verifier_result: VerifierRecord | None = None
    exception_info: ExceptionRecord | None = None
    agent_execution: TimingRecord | None = None
    step_results: list[StepRecord] | None = None

    def exceptions(self) -> list[ExceptionRecord]:
        found = [self.exception_info] if self.exception_info else []
        found.extend(
            s.exception_info for s in self.step_results or [] if s.exception_info
        )
        return found

    def agent_seconds(self) -> float | None:
        timings = [
            s.agent_execution for s in self.step_results or [] if s.agent_execution
        ]
        if not timings and self.agent_execution:
            timings = [self.agent_execution]
        seconds = [t.seconds() for t in timings]
        known = [s for s in seconds if s is not None]
        return sum(known) if known else None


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
        key: float(value)
        for key, value in raw.items()
        if isinstance(value, (int, float)) and not isinstance(value, bool)
    }


def all_strings(obj: Any) -> list[str]:
    if isinstance(obj, str):
        return [obj]
    if isinstance(obj, dict):
        return [s for value in obj.values() for s in all_strings(value)]
    if isinstance(obj, list):
        return [s for item in obj for s in all_strings(item)]
    return []


def content_text(content: Any) -> str:
    return "\n".join(all_strings(content))


class TrajectoryStats(BaseModel):
    skill_loads: int = 0
    skills_loaded: frozenset[str] = frozenset()
    bp_attempts: int = 0
    bp_ok: int = 0
    bp_diff_ok: int = 0
    bp_leaks: int = 0
    turns: int = 0
    tokens: int | None = None
    cost_usd: float | None = None
    limit_message: bool = False

    def add(self, other: TrajectoryStats) -> TrajectoryStats:
        def opt_sum(a: float | None, b: float | None) -> float | None:
            return b if a is None else (a if b is None else a + b)

        return TrajectoryStats(
            skill_loads=self.skill_loads + other.skill_loads,
            skills_loaded=self.skills_loaded | other.skills_loaded,
            bp_attempts=self.bp_attempts + other.bp_attempts,
            bp_ok=self.bp_ok + other.bp_ok,
            bp_diff_ok=self.bp_diff_ok + other.bp_diff_ok,
            bp_leaks=self.bp_leaks + other.bp_leaks,
            turns=self.turns + other.turns,
            tokens=opt_sum(self.tokens, other.tokens),
            cost_usd=opt_sum(self.cost_usd, other.cost_usd),
            limit_message=self.limit_message or other.limit_message,
        )


def inspect_trajectory(raw: Any) -> TrajectoryStats:
    stats = TrajectoryStats()
    if not isinstance(raw, dict):
        return stats
    steps = [s for s in raw.get("steps") or [] if isinstance(s, dict)]

    results: dict[str, str] = {}
    for step in steps:
        observation = step.get("observation") or {}
        for result in observation.get("results") or []:
            if isinstance(result, dict) and result.get("source_call_id"):
                results[str(result["source_call_id"])] = content_text(
                    result.get("content")
                )

    last_agent_message = ""
    for step in steps:
        if step.get("source") == "agent":
            stats.turns += 1
            last_agent_message = content_text(step.get("message"))
        for call in step.get("tool_calls") or []:
            if not isinstance(call, dict):
                continue
            texts = all_strings(call.get("arguments"))
            name = str(call.get("function_name") or "").lower()
            reads = [m for t in texts for m in SKILL_READ_RE.finditer(t)]
            if name == "skill" or reads:
                stats.skill_loads += 1
                loaded = {m.group(1) for m in reads if m.group(1)}
                arguments = call.get("arguments")
                if (
                    name == "skill"
                    and isinstance(arguments, dict)
                    and arguments.get("skill")
                ):
                    loaded.add(str(arguments["skill"]))
                stats.skills_loaded = stats.skills_loaded | loaded
            if any(BP_LEAK_RE.search(t) for t in texts):
                stats.bp_leaks += 1
            invocations = [m for t in texts for m in BP_CMD_RE.finditer(t)]
            if not invocations:
                continue
            stats.bp_attempts += 1
            output = results.get(str(call.get("tool_call_id")))
            if output is None or BP_MISSING_RE.search(output):
                continue
            stats.bp_ok += 1
            if any(m.group("sub") == "diff" for m in invocations):
                stats.bp_diff_ok += 1

    stats.limit_message = bool(LIMIT_MESSAGE_RE.search(last_agent_message))
    metrics = raw.get("final_metrics") or {}
    prompt = metrics.get("total_prompt_tokens")
    completion = metrics.get("total_completion_tokens")
    if isinstance(prompt, int) or isinstance(completion, int):
        stats.tokens = (prompt or 0) + (completion or 0)
    cost = metrics.get("total_cost_usd")
    if isinstance(cost, (int, float)):
        stats.cost_usd = float(cost)
    for sub in raw.get("subagent_trajectories") or []:
        sub_stats = inspect_trajectory(sub)
        stats = stats.add(
            sub_stats.model_copy(update={"turns": 0, "limit_message": False})
        )
    return stats


def is_trial_dir(path: Path) -> bool:
    return (path / "result.json").is_file() and any(
        (path / name).is_dir() for name in ("agent", "verifier", "steps")
    )


def find_trial_dirs(job_dir: Path) -> list[Path]:
    """Trial directories under an arm's output, whether it holds one Harbor job or one per round."""
    found = [p.parent for p in job_dir.rglob("result.json") if is_trial_dir(p.parent)]
    return sorted(p for p in found if "_configs" not in p.parts)


def invalid_reason(
    record: TrialRecord | None, stats: TrajectoryStats, rewards: dict[str, float]
) -> str | None:
    if record is None:
        return "no result.json"
    for exc in record.exceptions():
        if exc.exception_type not in VALID_REWARD_EXCEPTIONS:
            return exc.exception_type or "unknown error"
    if stats.limit_message:
        return "usage limit"
    if not rewards:
        return "no reward"
    return None


def load_trial(arm: str, trial_dir: Path) -> TrialSummary:
    record: TrialRecord | None = None
    raw_result = load_json(trial_dir / "result.json")
    if raw_result is not None:
        try:
            record = TrialRecord.model_validate(raw_result)
        except ValidationError:
            record = None

    rewards: dict[str, float] = {}
    if record is not None and record.verifier_result is not None:
        rewards = to_float_rewards(record.verifier_result.rewards)
    if not rewards:
        rewards = to_float_rewards(load_json(trial_dir / "verifier" / "reward.json"))

    step_rewards: dict[str, dict[str, float]] = {}
    steps_dir = trial_dir / "steps"
    if steps_dir.is_dir():
        for step_dir in sorted(
            steps_dir.iterdir(), key=lambda p: natural_sort_key(p.name)
        ):
            parsed = to_float_rewards(load_json(step_dir / "verifier" / "reward.json"))
            if parsed:
                step_rewards[step_dir.name] = parsed
    if not rewards and step_rewards:
        rewards = list(step_rewards.values())[-1]

    stats = TrajectoryStats()
    for path in sorted(trial_dir.glob("agent/trajectory*.json")) + sorted(
        trial_dir.glob("steps/*/agent/trajectory*.json")
    ):
        stats = stats.add(inspect_trajectory(load_json(path)))

    agent = record.agent_result if record and record.agent_result else None
    tokens = stats.tokens
    if tokens is None and agent and (agent.n_input_tokens or agent.n_output_tokens):
        tokens = (agent.n_input_tokens or 0) + (agent.n_output_tokens or 0)
    cost = (
        stats.cost_usd
        if stats.cost_usd is not None
        else (agent.cost_usd if agent else None)
    )

    task = (record.task_name if record else "") or trial_dir.name.rsplit("__", 1)[0]
    return TrialSummary(
        arm=arm,
        task=task,
        trial_dir=trial_dir,
        rewards=rewards,
        step_rewards=step_rewards,
        invalid_reason=invalid_reason(record, stats, rewards),
        timed_out=any(
            e.exception_type == "AgentTimeoutError"
            for e in (record.exceptions() if record else [])
        ),
        skill_loads=stats.skill_loads,
        skills_loaded=sorted(stats.skills_loaded),
        bp_attempts=stats.bp_attempts,
        bp_ok=stats.bp_ok,
        bp_diff_ok=stats.bp_diff_ok,
        bp_leaks=stats.bp_leaks,
        turns=stats.turns,
        tokens=tokens,
        cost_usd=cost,
        agent_seconds=record.agent_seconds() if record else None,
    )


def load_arm_trials(arm: str, job_dir: Path) -> list[TrialSummary]:
    if not job_dir.is_dir():
        return []
    return [load_trial(arm, d) for d in find_trial_dirs(job_dir)]


# --- Scoring -----------------------------------------------------------------


def natural_sort_key(name: str) -> list[int | str]:
    return [int(part) if part.isdigit() else part for part in re.split(r"(\d+)", name)]


def trial_passed(trial: TrialSummary) -> bool:
    if "tests_passed" in trial.rewards:
        return trial.rewards["tests_passed"] >= 1.0
    if "strict_pass_rate" in trial.rewards:
        return trial.rewards["strict_pass_rate"] >= 1.0
    return trial.rewards.get("reward", 0.0) >= 1.0


def step_strict_ok(step: dict[str, float]) -> bool:
    for key in ("strict_passed", "strict_pass_rate", "tests_passed", "reward"):
        if key in step:
            return step[key] >= 1.0
    return False


def step_isolated_ok(step: dict[str, float]) -> bool:
    for key in ("isolated_passed", "isolated_pass_rate"):
        if key in step:
            return step[key] >= 1.0
    return step_strict_ok(step)


def tests_modified(trial: TrialSummary) -> bool:
    if trial.rewards.get("tests_modified", 0.0) >= 1.0:
        return True
    return any(
        step.get("tests_modified", 0.0) >= 1.0 for step in trial.step_rewards.values()
    )


def compute_multistep_stats(
    trials: list[TrialSummary],
) -> tuple[float | None, float | None, float | None, float | None]:
    """Cumulative-strict and isolated checkpoint pass rates, erosion delta, and erosion increase rate."""
    strict_hits = isolated_hits = total_ckpts = 0
    erosion_deltas: list[float] = []
    erosion_increases = erosion_transitions = 0

    for trial in trials:
        if not trial.step_rewards:
            continue
        prior_strict = True
        erosions: list[float] = []
        for step_name in sorted(trial.step_rewards, key=natural_sort_key):
            step = trial.step_rewards[step_name]
            total_ckpts += 1
            isolated_hits += step_isolated_ok(step)
            prior_strict = prior_strict and step_strict_ok(step)
            strict_hits += prior_strict
            if "erosion" in step:
                erosions.append(step["erosion"])
        if len(erosions) >= 2:
            erosion_deltas.append(erosions[-1] - erosions[0])
            for prev, curr in itertools.pairwise(erosions):
                erosion_transitions += 1
                erosion_increases += curr > prev + 1e-9

    def rate(hits: int, total: int) -> float | None:
        return hits / total if total else None

    delta_mean = statistics.fmean(erosion_deltas) if erosion_deltas else None
    return (
        rate(strict_hits, total_ckpts),
        rate(isolated_hits, total_ckpts),
        delta_mean,
        rate(erosion_increases, erosion_transitions),
    )


def mean_of(values: list[float]) -> float | None:
    return statistics.fmean(values) if values else None


def summarize_group(trials: list[TrialSummary]) -> GroupSummary:
    valid = [t for t in trials if t.valid]
    passing = [t for t in valid if trial_passed(t)]
    invalid_reasons: dict[str, int] = defaultdict(int)
    for t in trials:
        if t.invalid_reason:
            invalid_reasons[t.invalid_reason] += 1

    def reward_mean(pool: list[TrialSummary], key: str) -> float | None:
        return mean_of([t.rewards[key] for t in pool if key in t.rewards])

    def field_mean(attr: str, scale: float = 1.0) -> float | None:
        values = [getattr(t, attr) for t in valid]
        return mean_of([v / scale for v in values if v is not None])

    strict_ckpt, isolated_ckpt, erosion_delta, erosion_inc = compute_multistep_stats(
        valid
    )
    return GroupSummary(
        trials=len(trials),
        valid=len(valid),
        passed=len(passing),
        pass_rate=len(passing) / len(valid) if valid else None,
        timeouts=sum(1 for t in valid if t.timed_out),
        invalid_reasons=dict(invalid_reasons),
        tests_modified_trials=sum(1 for t in trials if tests_modified(t)),
        bp_leak_trials=sum(1 for t in trials if t.bp_leaks),
        turns_mean=field_mean("turns"),
        tokens_mean=field_mean("tokens"),
        agent_minutes_mean=field_mean("agent_seconds", 60.0),
        cost_usd_mean=field_mean("cost_usd"),
        skill_loads_mean=field_mean("skill_loads"),
        bp_ok_mean=field_mean("bp_ok"),
        bp_diff_ok_mean=field_mean("bp_diff_ok"),
        worst_cognitive_all=reward_mean(valid, "worst_cognitive"),
        worst_cognitive_passing=reward_mean(passing, "worst_cognitive"),
        total_cognitive_all=reward_mean(valid, "total_cognitive"),
        total_cognitive_passing=reward_mean(passing, "total_cognitive"),
        erosion_all=reward_mean(valid, "erosion"),
        erosion_passing=reward_mean(passing, "erosion"),
        tiny_fn_ratio_all=reward_mean(valid, "tiny_fn_ratio"),
        strict_ckpt_rate=strict_ckpt,
        isolated_ckpt_rate=isolated_ckpt,
        erosion_delta_mean=erosion_delta,
        erosion_increase_rate=erosion_inc,
    )


# --- Rendering -----------------------------------------------------------------


def fmt(value: float | None, pattern: str = "{:.1f}") -> str:
    return pattern.format(value) if value is not None else "-"


def fmt_pair(
    all_value: float | None, passing_value: float | None, pattern: str = "{:.1f}"
) -> str:
    return f"{fmt(all_value, pattern)} / {fmt(passing_value, pattern)}"


def fmt_flags(group: GroupSummary) -> str:
    flags = [
        f"{reason} {count}" for reason, count in sorted(group.invalid_reasons.items())
    ]
    if group.tests_modified_trials:
        flags.append(f"tests edited {group.tests_modified_trials}")
    if group.bp_leak_trials:
        flags.append(f"bp leak {group.bp_leak_trials}")
    return ", ".join(flags) or "-"


def render_markdown(
    arms: list[str], grouped: dict[str, dict[str, GroupSummary]]
) -> str:
    lines = [
        "# Backpressure Eval Summary",
        "",
        (
            "Pass rates are intent-to-treat over valid trials: timeouts and broken code count as failures. "
            "Flags list invalid trials (excluded: usage limits, API or infrastructure errors), trials that "
            "edited tests (restored before scoring), and trials that reached past the `bp` wrapper. "
            "`$ est.` is the agent's own cost estimate, which subscription runs report at list price."
        ),
        "",
        "| Task | Arm | Valid | Pass | Timeouts | Turns | Tokens | Agent min | $ est. | Skill loads | `bp` ok (diff) | Flags |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for task in sorted(grouped):
        for arm in arms:
            g = grouped[task].get(arm)
            if g is None:
                continue
            tokens = (
                f"{g.tokens_mean / 1000:.0f}k" if g.tokens_mean is not None else "-"
            )
            lines.append(
                f"| `{task}` | `{arm}` | {g.valid}/{g.trials} | {g.passed}/{g.valid} | {g.timeouts} "
                f"| {fmt(g.turns_mean)} | {tokens} | {fmt(g.agent_minutes_mean)} "
                f"| {fmt(g.cost_usd_mean, '${:.2f}')} | {fmt(g.skill_loads_mean)} "
                f"| {fmt(g.bp_ok_mean)} ({fmt(g.bp_diff_ok_mean)}) | {fmt_flags(g)} |"
            )

    lines.extend(
        [
            "",
            "## Manipulation check: `bp`'s own metrics",
            "",
            (
                "The `standards-bp` arm is told to lower these numbers, so they show whether it used `bp`, "
                "not whether its code is better. Each cell is `all valid trials / passing trials only`. "
                "Worst-function numbers fall when code is split into more functions; totals do not."
            ),
            "",
            "| Task | Arm | Worst Cog | Total Cog | Erosion | Tiny fn % |",
            "| --- | --- | ---: | ---: | ---: | ---: |",
        ]
    )
    for task in sorted(grouped):
        for arm in arms:
            g = grouped[task].get(arm)
            if g is None:
                continue
            lines.append(
                f"| `{task}` | `{arm}` | {fmt_pair(g.worst_cognitive_all, g.worst_cognitive_passing)} "
                f"| {fmt_pair(g.total_cognitive_all, g.total_cognitive_passing)} "
                f"| {fmt_pair(g.erosion_all, g.erosion_passing, '{:.3f}')} "
                f"| {fmt(g.tiny_fn_ratio_all, '{:.0%}')} |"
            )

    multistep = [
        (task, arm, g)
        for task in sorted(grouped)
        for arm in arms
        if (g := grouped[task].get(arm)) is not None and g.strict_ckpt_rate is not None
    ]
    if multistep:
        lines.extend(
            [
                "",
                "## Multi-step checkpoints",
                "",
                "| Task | Arm | Strict Ckpt% | Isolated Ckpt% | Erosion Δ (first→last) | Erosion↑ rate |",
                "| --- | --- | ---: | ---: | ---: | ---: |",
                *(
                    f"| `{task}` | `{arm}` | {fmt(g.strict_ckpt_rate, '{:.0%}')} "
                    f"| {fmt(g.isolated_ckpt_rate, '{:.0%}')} | {fmt(g.erosion_delta_mean, '{:+.3f}')} "
                    f"| {fmt(g.erosion_increase_rate, '{:.0%}')} |"
                    for task, arm, g in multistep
                ),
            ]
        )
    return "\n".join(lines) + "\n"


# --- Smoke check ---------------------------------------------------------------


def smoke_check(trials: list[TrialSummary]) -> list[tuple[str, str]]:
    """Checklist for a smoke run: (level, message), level is FAIL, WARN, or ok."""
    checks: list[tuple[str, str]] = []
    by_arm: dict[str, list[TrialSummary]] = defaultdict(list)
    for t in trials:
        by_arm[t.arm].append(t)

    def check(ok: bool, message: str, level: str = "FAIL") -> None:
        checks.append(("ok" if ok else level, message))

    for arm, arm_trials in sorted(by_arm.items()):
        invalid = [t for t in arm_trials if not t.valid]
        check(
            not invalid,
            f"{arm}: all {len(arm_trials)} trials valid"
            + (
                f" ({', '.join(sorted({t.invalid_reason or '' for t in invalid}))})"
                if invalid
                else ""
            ),
        )
        timed_out = sum(t.timed_out for t in arm_trials)
        check(not timed_out, f"{arm}: no agent timeouts ({timed_out})", "WARN")
        check(
            not any(t.bp_leaks for t in arm_trials),
            f"{arm}: never reached past the bp wrapper",
        )
        check(
            not any(tests_modified(t) for t in arm_trials),
            f"{arm}: never edited tests",
            "WARN",
        )
        if arm in ARM_SKILLS:
            expected = ARM_SKILLS[arm]
            names = ", ".join(sorted(expected))
            check(
                all(expected <= set(t.skills_loaded) for t in arm_trials),
                f"{arm}: loaded {names} in every trial",
                "WARN",
            )
        if arm == TREATMENT_ARM:
            check(
                all(t.bp_ok for t in arm_trials),
                f"{arm}: ran bp successfully in every trial",
            )
            check(
                all(t.bp_diff_ok for t in arm_trials),
                f"{arm}: ran bp diff successfully in every trial",
            )
        else:
            check(
                not any(t.bp_ok for t in arm_trials),
                f"{arm}: never ran bp successfully",
            )
    return checks


# --- Recording -----------------------------------------------------------------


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
    match = re.search(
        r'(?m)^version\s*=\s*"([^"]+)"', cargo_toml.read_text(encoding="utf-8")
    )
    return match.group(1) if match else None


def slugify(value: str) -> str:
    slug = re.sub(r"[^a-zA-Z0-9._-]+", "-", value.strip()).strip("-").lower()
    return slug or "unknown"


def record_path(record_dir: Path, meta: RunMeta) -> Path:
    """A record path that never overwrites an earlier run."""
    parts = [meta.recorded_at.replace(":", "").replace("-", "")]
    if meta.agent:
        parts.append(slugify(meta.agent))
    if meta.model:
        parts.append(slugify(meta.model.split("/", 1)[-1]))
    if meta.effort and meta.effort != "default":
        parts.append(slugify(meta.effort))
    if meta.git_sha:
        parts.append(slugify(meta.git_sha[:7]))
    stem = "-".join(parts)
    target = record_dir / f"{stem}.json"
    n = 2
    while target.exists():
        target = record_dir / f"{stem}-{n}.json"
        n += 1
    return target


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
            help="Arm as `label=path/to/arm_dir` (or `path/to/arm_dir`). Repeatable."
        ),
    ] = None,
    run_dir: Annotated[
        Path | None,
        typer.Option(
            help="Run directory with one subdirectory per arm (control/, standards/, standards-bp/)."
        ),
    ] = None,
    check_smoke: Annotated[
        bool,
        typer.Option(
            help="Print the smoke checklist instead of tables; exit 1 if any check fails."
        ),
    ] = False,
    json_out: Annotated[
        Path | None, typer.Option(help="Write the RunRecord JSON here.")
    ] = None,
    record_dir: Annotated[
        Path | None,
        typer.Option(
            help="Directory (e.g. evals/data/runs) to save a timestamped RunRecord JSON."
        ),
    ] = None,
    agent: Annotated[
        str | None, typer.Option(help="Harbor agent name for run metadata.")
    ] = None,
    model: Annotated[
        str | None, typer.Option(help="Model identifier for run metadata.")
    ] = None,
    effort: Annotated[
        str | None, typer.Option(help="Reasoning effort for run metadata.")
    ] = None,
    samples: Annotated[
        int | None, typer.Option(help="Samples per task for run metadata.")
    ] = None,
    suite: Annotated[
        str, typer.Option(help="Suite name (e.g. local, smoke, slopcodebench).")
    ] = "local",
    git_sha: Annotated[
        str | None, typer.Option(help="Commit SHA override for run metadata.")
    ] = None,
    bp_version: Annotated[
        str | None, typer.Option(help="bp version override for run metadata.")
    ] = None,
) -> None:
    arm_specs: list[tuple[str, Path]] = [parse_arm_spec(s) for s in (arm or [])]
    if run_dir is not None and run_dir.is_dir():
        arm_specs.extend(
            (child.name, child)
            for child in sorted(run_dir.iterdir())
            if child.is_dir() and not child.name.startswith("_")
        )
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

    if check_smoke:
        checks = smoke_check(all_trials)
        for level, message in checks:
            typer.echo(f"[{level:>4}] {message}")
        if any(level == "FAIL" for level, _ in checks):
            raise typer.Exit(code=1)
        return

    by_task_arm: dict[tuple[str, str], list[TrialSummary]] = defaultdict(list)
    for trial in all_trials:
        by_task_arm[(trial.task, trial.arm)].append(trial)
    grouped: dict[str, dict[str, GroupSummary]] = defaultdict(dict)
    for (task, arm_label), trials in sorted(by_task_arm.items()):
        grouped[task][arm_label] = summarize_group(trials)

    typer.echo(render_markdown(arms, grouped), nl=False)

    if json_out is None and record_dir is None:
        return
    now = datetime.now(UTC)
    meta = RunMeta(
        date=now.strftime("%Y-%m-%d"),
        recorded_at=now.strftime("%Y-%m-%dT%H:%M:%SZ"),
        git_sha=git_sha or detect_git_sha(),
        bp_version=bp_version or detect_bp_version(),
        agent=agent,
        model=model,
        effort=effort or None,
        samples=samples or max((len(v) for v in by_task_arm.values()), default=None),
        suite=suite,
    )
    record = RunRecord(meta=meta, arms=arms, tasks=dict(grouped))
    serialized = json.dumps(record.model_dump(exclude_none=True), indent=2) + "\n"
    if json_out is not None:
        json_out.parent.mkdir(parents=True, exist_ok=True)
        json_out.write_text(serialized, encoding="utf-8")
    if record_dir is not None:
        record_dir.mkdir(parents=True, exist_ok=True)
        target = record_path(record_dir, meta)
        target.write_text(serialized, encoding="utf-8")
        sys.stderr.write(f"Recorded run summary to {target}\n")


if __name__ == "__main__":
    app()
