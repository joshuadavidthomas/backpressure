"""Stdlib-only helpers imported by `cog` to render recorded eval runs into Markdown.

Reads `RunRecord` JSON files (schema version 2) from `evals/data/runs/`, written by
`evals/scripts/summarize.py --record-dir evals/data/runs`. Kept free of third-party
dependencies so `uvx --from cogapp==3.6.1 cog` runs deterministically in CI.

Pass rates are intent-to-treat over valid trials. `bp`'s own metrics appear only as
a manipulation check: the `standards-bp` arm is told to lower them.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

ARM_ORDER = ("control", "standards", "standards-bp")
SCHEMA_VERSION = 2


def _load_runs(runs_dir: Path) -> list[tuple[Path, dict[str, Any]]]:
    if not runs_dir.is_dir():
        return []
    loaded: list[tuple[Path, dict[str, Any]]] = []
    for path in sorted(runs_dir.glob("*.json")):
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if (
            isinstance(data, dict)
            and data.get("schema_version") == SCHEMA_VERSION
            and isinstance(data.get("meta"), dict)
            and isinstance(data.get("tasks"), dict)
        ):
            loaded.append((path, data))
    loaded.sort(key=lambda item: (str(item[1]["meta"].get("recorded_at", "")), item[0].name))
    return loaded


def _target_key(record: dict[str, Any]) -> tuple[str, str, str, str]:
    meta = record["meta"]
    return (
        str(meta.get("suite") or "local"),
        str(meta.get("agent") or "unknown"),
        str(meta.get("model") or "unknown"),
        str(meta.get("effort") or "default"),
    )


def _latest_by_target(runs: list[tuple[Path, dict[str, Any]]]) -> list[tuple[Path, dict[str, Any]]]:
    latest: dict[tuple[str, str, str, str], tuple[Path, dict[str, Any]]] = {}
    for item in runs:
        latest[_target_key(item[1])] = item
    return [latest[k] for k in sorted(latest)]


def _ordered_arms(record: dict[str, Any]) -> list[str]:
    declared = [str(a) for a in record.get("arms", [])]
    for task_arms in record.get("tasks", {}).values():
        if isinstance(task_arms, dict):
            declared.extend(str(a) for a in task_arms if str(a) not in declared)
    index = {name: i for i, name in enumerate(ARM_ORDER)}
    return sorted(declared, key=lambda name: (index.get(name, len(ARM_ORDER)), name))


def _short_model(model: str | None) -> str:
    return model.split("/", 1)[-1] if model else "unknown"


def _short_task(task: str) -> str:
    return task.split("/", 1)[-1]


def _num(value: Any) -> float | None:
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else None


def _fmt(value: Any, pattern: str = "{:.1f}") -> str:
    number = _num(value)
    return pattern.format(number) if number is not None else "-"


def _fmt_tokens(value: Any) -> str:
    number = _num(value)
    return f"{number / 1000:.0f}k" if number is not None else "-"


def _fmt_flags(group: dict[str, Any]) -> str:
    reasons = group.get("invalid_reasons") or {}
    flags = [f"{reason} {count}" for reason, count in sorted(reasons.items())]
    if group.get("tests_modified_trials"):
        flags.append(f"tests edited {group['tests_modified_trials']}")
    if group.get("bp_leak_trials"):
        flags.append(f"bp leak {group['bp_leak_trials']}")
    return ", ".join(flags) or "-"


def _arm_groups(record: dict[str, Any], arm: str) -> list[dict[str, Any]]:
    return [
        task_arms[arm]
        for task_arms in record.get("tasks", {}).values()
        if isinstance(task_arms, dict) and isinstance(task_arms.get(arm), dict)
    ]


def _weighted_mean(groups: list[dict[str, Any]], key: str) -> float | None:
    total = weight = 0.0
    for g in groups:
        value, valid = _num(g.get(key)), _num(g.get("valid"))
        if value is not None and valid:
            total += value * valid
            weight += valid
    return total / weight if weight else None


def _target_label(meta: dict[str, Any]) -> str:
    return (
        f"`{_short_model(meta.get('model'))}` (`{meta.get('agent') or 'unknown'}`, "
        f"effort `{meta.get('effort') or 'default'}`, suite `{meta.get('suite') or 'local'}`)"
    )


def render_readme_summary(repo_root: str | Path, suite: str = "local") -> str:
    runs_dir = Path(repo_root) / "evals" / "data" / "runs"
    latest = [item for item in _latest_by_target(_load_runs(runs_dir)) if _target_key(item[1])[0] == suite]
    if not latest:
        return (
            "No eval runs are recorded yet. See [evals/README.md](evals/README.md) for the "
            "three-arm harness (`control` vs. `standards` vs. `standards-bp`) and what each tier "
            "of runs can and cannot tell you."
        )

    lines = [
        "| Model | Agent | Arm | Valid | Pass | Tokens | `bp` ok |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: |",
    ]
    provenance: list[str] = []
    for _path, record in latest:
        meta = record["meta"]
        for arm in _ordered_arms(record):
            groups = _arm_groups(record, arm)
            if not groups:
                continue
            trials = sum(int(g.get("trials", 0)) for g in groups)
            valid = sum(int(g.get("valid", 0)) for g in groups)
            passed = sum(int(g.get("passed", 0)) for g in groups)
            lines.append(
                f"| `{_short_model(meta.get('model'))}` | `{meta.get('agent') or 'unknown'}` | `{arm}` "
                f"| {valid}/{trials} | {passed}/{valid} "
                f"| {_fmt_tokens(_weighted_mean(groups, 'tokens_mean'))} "
                f"| {_fmt(_weighted_mean(groups, 'bp_ok_mean'))} |"
            )
        provenance.append(f"{_target_label(meta)}: {meta.get('date') or '?'} @ `{meta.get('git_sha') or '?'}`")

    lines.extend(
        [
            "",
            "Pass rates are intent-to-treat over valid trials. Latest recorded runs: "
            + "; ".join(provenance)
            + ". See [evals/README.md](evals/README.md) for per-task tables and run history.",
        ]
    )
    return "\n".join(lines)


def _render_run(record: dict[str, Any]) -> list[str]:
    meta = record["meta"]
    arms = _ordered_arms(record)
    tasks = record.get("tasks", {})
    lines = [
        f"### {_target_label(meta)}",
        "",
        (f"Recorded {meta.get('recorded_at') or meta.get('date') or '?'} on commit "
        f"`{meta.get('git_sha') or '?'}` (`bp` v{meta.get('bp_version') or '?'}), k={meta.get('samples') or '-'}."),
        "",
        "| Task | Arm | Valid | Pass | Timeouts | Turns | Tokens | `bp` ok (diff) | Flags |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    check_rows: list[str] = []
    for task in sorted(tasks):
        for arm in arms:
            g = tasks[task].get(arm) if isinstance(tasks[task], dict) else None
            if not isinstance(g, dict):
                continue
            lines.append(
                f"| `{_short_task(task)}` | `{arm}` | {g.get('valid', 0)}/{g.get('trials', 0)} "
                f"| {g.get('passed', 0)}/{g.get('valid', 0)} | {g.get('timeouts', 0)} "
                f"| {_fmt(g.get('turns_mean'))} | {_fmt_tokens(g.get('tokens_mean'))} "
                f"| {_fmt(g.get('bp_ok_mean'))} ({_fmt(g.get('bp_diff_ok_mean'))}) | {_fmt_flags(g)} |"
            )
            check_rows.append(
                f"| `{_short_task(task)}` | `{arm}` "
                f"| {_fmt(g.get('worst_cognitive_all'))} / {_fmt(g.get('worst_cognitive_passing'))} "
                f"| {_fmt(g.get('total_cognitive_all'))} / {_fmt(g.get('total_cognitive_passing'))} "
                f"| {_fmt(g.get('erosion_all'), '{:.3f}')} / {_fmt(g.get('erosion_passing'), '{:.3f}')} |"
            )
    lines.extend(
        [
            "",
            "Manipulation check (`bp`'s own metrics, `all valid / passing only`):",
            "",
            "| Task | Arm | Worst Cog | Total Cog | Erosion |",
            "| --- | --- | ---: | ---: | ---: |",
            *check_rows,
            "",
        ]
    )
    return lines


def render_evals_detail(repo_root: str | Path) -> str:
    runs = _load_runs(Path(repo_root) / "evals" / "data" / "runs")
    if not runs:
        return (
            "No eval runs are checked into `evals/data/runs/` yet. Record a run with "
            "`--record-dir evals/data/runs` (or copy a `recorded/*.json` file from a GitHub Actions "
            "`evals` artifact), then run `just cog` to regenerate this section and the summary in "
            "the root [README.md](../README.md). Record every run, including ones that show no effect."
        )

    lines: list[str] = []
    for _path, record in _latest_by_target(runs):
        lines.extend(_render_run(record))
    lines.extend(
        [
            "### Run history",
            "",
            "| Recorded | Commit | `bp` | Suite | Agent | Model | Effort | k | File |",
            "| --- | --- | --- | --- | --- | --- | --- | ---: | --- |",
        ]
    )
    for path, record in reversed(runs):
        meta = record["meta"]
        lines.append(
            f"| {meta.get('recorded_at') or meta.get('date') or '-'} | `{meta.get('git_sha') or '-'}` "
            f"| `{meta.get('bp_version') or '-'}` | `{meta.get('suite') or 'local'}` "
            f"| `{meta.get('agent') or '-'}` | `{_short_model(meta.get('model'))}` "
            f"| `{meta.get('effort') or 'default'}` | {meta.get('samples') or '-'} "
            f"| [{path.name}](data/runs/{path.name}) |"
        )
    return "\n".join(lines)
