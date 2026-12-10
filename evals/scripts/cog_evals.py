"""Stdlib-only helpers imported by `cog` to render recorded eval runs into Markdown.

Reads compact `RunRecord` JSON files from `evals/data/runs/` (written by
`evals/scripts/summarize.py --record-dir evals/data/runs`). Kept free of
third-party dependencies so `uvx --from cogapp==3.6.1 cog` runs deterministically
in CI without extra packages.
"""

from __future__ import annotations

import json
import statistics
from pathlib import Path
from typing import Any

ARM_ORDER = ("control", "prose-skill", "bp-skill")


def _load_runs(runs_dir: Path) -> list[tuple[Path, dict[str, Any]]]:
    if not runs_dir.is_dir():
        return []
    loaded: list[tuple[Path, dict[str, Any]]] = []
    for path in sorted(runs_dir.glob("*.json")):
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if isinstance(data, dict) and isinstance(data.get("meta"), dict) and isinstance(data.get("tasks"), dict):
            loaded.append((path, data))
    loaded.sort(key=lambda item: (str(item[1]["meta"].get("date", "")), item[0].name))
    return loaded


def _target_key(record: dict[str, Any]) -> tuple[str, str, str, str]:
    meta = record["meta"]
    return (
        str(meta.get("suite") or "local-5"),
        str(meta.get("agent") or "unknown"),
        str(meta.get("model") or "unknown"),
        str(meta.get("effort") or "default"),
    )


def _latest_by_target(runs: list[tuple[Path, dict[str, Any]]]) -> list[tuple[Path, dict[str, Any]]]:
    latest: dict[tuple[str, str, str, str], tuple[Path, dict[str, Any]]] = {}
    for item in runs:
        latest[_target_key(item[1])] = item
    return [latest[k] for k in sorted(latest.keys())]


def _ordered_arms(record: dict[str, Any]) -> list[str]:
    declared = [str(a) for a in record.get("arms", [])]
    seen = set(declared)
    for task_arms in record.get("tasks", {}).values():
        if isinstance(task_arms, dict):
            for arm in task_arms:
                if arm not in seen:
                    declared.append(str(arm))
                    seen.add(str(arm))
    order_index = {name: i for i, name in enumerate(ARM_ORDER)}
    return sorted(declared, key=lambda name: (order_index.get(name, len(ARM_ORDER)), name))


def _short_model(model: str | None) -> str:
    if not model:
        return "unknown"
    return model.split("/", 1)[-1]


def _short_task(task: str) -> str:
    return task.split("/", 1)[-1]


def _fmt_opt(value: float | None, fmt: str = "{:.1f}") -> str:
    return fmt.format(value) if isinstance(value, (int, float)) else "-"


def _fmt_mean_std(mean: float | None, std: float | None, fmt: str) -> str:
    if not isinstance(mean, (int, float)):
        return "-"
    if isinstance(std, (int, float)):
        return f"{fmt.format(mean)} ± {fmt.format(std)}"
    return fmt.format(mean)


def _fmt_npath(log10_val: float | None) -> str:
    if not isinstance(log10_val, (int, float)):
        return "-"
    if log10_val <= 0:
        return "1"
    approx = 10.0**log10_val
    return f"{approx:.1e}" if approx >= 1e6 else f"{round(approx):,}"


def _fmt_flags(group: dict) -> str:
    flags = []
    tampered = int(group.get("tests_modified_trials", 0))
    if tampered:
        flags.append(f"tests edited {tampered}")
    leaked = int(group.get("bp_leak_trials", 0))
    if leaked:
        flags.append(f"bp leak {leaked}")
    return ", ".join(flags) or "-"


def _fmt_cost(cost: float | None, total_cost: float, passed: int) -> str:
    if isinstance(cost, (int, float)):
        return f"${cost:.2f}"
    if total_cost > 0 and passed == 0:
        return "inf"
    return "-"


def render_readme_summary(repo_root: str | Path, suite: str = "local-5") -> str:
    runs_dir = Path(repo_root) / "evals" / "data" / "runs"
    latest = [
        item for item in _latest_by_target(_load_runs(runs_dir)) if _target_key(item[1])[0] == suite
    ]
    if not latest:
        return (
            "No multi-sample (`k >= 3`) eval runs are recorded yet. "
            "See [evals/README.md](evals/README.md) for the 3-arm Harbor harness "
            "(`control` vs. `prose-skill` vs. `bp-skill`), or save recorded run JSON files "
            "under `evals/data/runs/` and run `just cog` to populate this table."
        )

    lines = [
        "| Model | Effort | Arm | k | Pass | Mean Erosion | Mean Worst Cog | Multi-step Erosion Δ | $/Pass | Skill | `bp` Calls |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    provenance: list[str] = []

    for _path, record in latest:
        meta = record["meta"]
        model_label = _short_model(meta.get("model"))
        effort_label = str(meta.get("effort") or "default")
        k_val = meta.get("samples")
        k_str = str(k_val) if k_val is not None else "-"
        tasks = record.get("tasks", {})

        for arm in _ordered_arms(record):
            groups = [
                task_arms[arm]
                for task_arms in tasks.values()
                if isinstance(task_arms, dict) and isinstance(task_arms.get(arm), dict)
            ]
            if not groups:
                continue

            total_trials = sum(int(g.get("trials", 0)) for g in groups)
            total_passed = sum(int(g.get("passed", 0)) for g in groups)
            erosions = [float(g["erosion_mean"]) for g in groups if isinstance(g.get("erosion_mean"), (int, float))]
            cogs = [
                float(g["worst_cognitive_mean"])
                for g in groups
                if isinstance(g.get("worst_cognitive_mean"), (int, float))
            ]
            ms_deltas = [
                float(g["erosion_delta_mean"])
                for g in groups
                if isinstance(g.get("erosion_delta_mean"), (int, float))
            ]
            skills = [float(g.get("skill_loads_mean", 0.0)) for g in groups]
            bp_calls = [float(g.get("bp_calls_mean", 0.0)) for g in groups]

            total_cost = 0.0
            has_cost = False
            for g in groups:
                c = g.get("cost_usd_mean")
                if isinstance(c, (int, float)):
                    has_cost = True
                    total_cost += float(c) * int(g.get("trials", 0))
            agg_cost_per_pass = (total_cost / total_passed) if (has_cost and total_passed > 0) else None

            lines.append(
                f"| `{model_label}` | `{effort_label}` | `{arm}` | {k_str} "
                f"| {total_passed}/{total_trials} "
                f"| {_fmt_opt(statistics.fmean(erosions) if erosions else None, '{:.3f}')} "
                f"| {_fmt_opt(statistics.fmean(cogs) if cogs else None)} "
                f"| {_fmt_opt(statistics.fmean(ms_deltas) if ms_deltas else None, '{:+.3f}')} "
                f"| {_fmt_cost(agg_cost_per_pass, total_cost if has_cost else 0.0, total_passed)} "
                f"| {_fmt_opt(statistics.fmean(skills) if skills else None)} "
                f"| {_fmt_opt(statistics.fmean(bp_calls) if bp_calls else None)} |"
            )

        sha = meta.get("git_sha") or "unknown"
        date = meta.get("date") or "unknown"
        agent = meta.get("agent") or "unknown"
        provenance.append(f"`{model_label}` ({agent}, effort `{effort_label}`): {date} @ `{sha}`")

    lines.append("")
    lines.append(
        "Latest recorded runs ("
        + "; ".join(provenance)
        + "). See [evals/README.md](evals/README.md) for per-task breakdowns and run history."
    )
    return "\n".join(lines)


def render_evals_detail(repo_root: str | Path) -> str:
    runs_dir = Path(repo_root) / "evals" / "data" / "runs"
    runs = _load_runs(runs_dir)
    if not runs:
        return (
            "No eval runs are checked into `evals/data/runs/` yet. "
            "After running `./evals/scripts/run-comparison.py --samples 3 --record-dir evals/data/runs` "
            "(or copying a `recorded/*.json` file from a GitHub Actions `evals` artifact into "
            "`evals/data/runs/`), run `just cog` to regenerate this section and the summary table "
            "in the root [README.md](../README.md)."
        )

    lines: list[str] = []
    for _path, record in _latest_by_target(runs):
        meta = record["meta"]
        model_label = _short_model(meta.get("model"))
        agent = meta.get("agent") or "unknown"
        effort = meta.get("effort") or "default"
        suite = meta.get("suite") or "local-5"
        k_val = meta.get("samples") or "-"
        date = meta.get("date") or "unknown"
        sha = meta.get("git_sha") or "unknown"
        bp_ver = meta.get("bp_version") or "unknown"

        lines.extend(
            [
                f"### `{model_label}` (`{agent}`, effort `{effort}`, suite `{suite}`, `k={k_val}`)",
                "",
                f"Recorded {date} on commit `{sha}` (`bp` v{bp_ver}).",
                "",
                "| Task | Arm | Pass | Erosion | Worst Cog | Avg Cog | Med NPath | Fns | Tiny% | Diff Cog Δ | $/Pass | Skill | `bp` Calls | Flags |",
                "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
            ]
        )

        tasks = record.get("tasks", {})
        arms = _ordered_arms(record)
        ms_rows: list[str] = []

        for task in sorted(tasks.keys()):
            task_arms = tasks[task]
            if not isinstance(task_arms, dict):
                continue
            for arm in arms:
                g = task_arms.get(arm)
                if not isinstance(g, dict):
                    continue
                trials = int(g.get("trials", 0))
                passed = int(g.get("passed", 0))
                total_cost = (
                    float(g["cost_usd_mean"]) * trials
                    if isinstance(g.get("cost_usd_mean"), (int, float))
                    else 0.0
                )
                lines.append(
                    f"| `{_short_task(task)}` | `{arm}` | {passed}/{trials} "
                    f"| {_fmt_mean_std(g.get('erosion_mean'), g.get('erosion_std'), '{:.3f}')} "
                    f"| {_fmt_mean_std(g.get('worst_cognitive_mean'), g.get('worst_cognitive_std'), '{:.1f}')} "
                    f"| {_fmt_opt(g.get('avg_cognitive_mean'), '{:.2f}')} "
                    f"| {_fmt_npath(g.get('worst_npath_log10_median'))} "
                    f"| {_fmt_opt(g.get('functions_mean'))} "
                    f"| {_fmt_opt(g.get('tiny_fn_ratio_mean'), '{:.0%}')} "
                    f"| {_fmt_opt(g.get('diff_cognitive_delta_mean'), '{:+.1f}')} "
                    f"| {_fmt_cost(g.get('cost_per_pass'), total_cost, passed)} "
                    f"| {_fmt_opt(g.get('skill_loads_mean'))} "
                    f"| {_fmt_opt(g.get('bp_calls_mean'))} "
                    f"| {_fmt_flags(g)} |"
                )

                if g.get("strict_ckpt_rate") is not None or g.get("erosion_delta_mean") is not None:
                    ms_rows.append(
                        f"| `{_short_task(task)}` | `{arm}` "
                        f"| {_fmt_opt(g.get('strict_ckpt_rate'), '{:.0%}')} "
                        f"| {_fmt_opt(g.get('isolated_ckpt_rate'), '{:.0%}')} "
                        f"| {_fmt_opt(g.get('erosion_delta_mean'), '{:+.3f}')} "
                        f"| {_fmt_opt(g.get('erosion_increase_rate'), '{:.0%}')} |"
                    )

        if ms_rows:
            lines.extend(
                [
                    "",
                    "| Multi-step Task | Arm | Strict Ckpt% | Isolated Ckpt% | Erosion Δ | Erosion↑ Rate |",
                    "| --- | --- | ---: | ---: | ---: | ---: |",
                    *ms_rows,
                ]
            )
        lines.append("")

    lines.extend(
        [
            "### Run history",
            "",
            "| Date | Commit | `bp` | Suite | Agent | Model | Effort | k | File |",
            "| --- | --- | --- | --- | --- | --- | --- | ---: | --- |",
        ]
    )
    for path, record in reversed(runs):
        meta = record["meta"]
        lines.append(
            f"| {meta.get('date') or '-'} | `{meta.get('git_sha') or '-'}` "
            f"| `{meta.get('bp_version') or '-'}` | `{meta.get('suite') or 'local-5'}` "
            f"| `{meta.get('agent') or '-'}` | `{_short_model(meta.get('model'))}` "
            f"| `{meta.get('effort') or 'default'}` | {meta.get('samples') or '-'} "
            f"| [{path.name}](data/runs/{path.name}) |"
        )
    return "\n".join(lines)
