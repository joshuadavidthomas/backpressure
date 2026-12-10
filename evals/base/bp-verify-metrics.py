#!/usr/bin/env python3
"""Harbor verifier helper: records functional pass/fail and `bp` complexity metrics.

Invokes `/opt/bp/bin/bp` directly (or `$BP_VERIFIER_BIN`) so metrics are captured
identically across all arms, including control arms where `bp` is hidden from the agent.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import subprocess
import sys
from pathlib import Path
from typing import Any


def parse_big_int(value: Any) -> int:
    if value is None:
        return 0
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return int(value) if math.isfinite(value) else 0
    text = str(value).strip()
    if not text:
        return 0
    try:
        return int(text)
    except ValueError:
        return 0


def safe_float(value: Any) -> float:
    if value is None:
        return 0.0
    try:
        num = float(value)
    except (TypeError, ValueError):
        return 0.0
    return num if math.isfinite(num) else 0.0


def safe_log10(n: int) -> float:
    if n <= 0:
        return 0.0
    return round(math.log10(n), 4)


def run_bp(bp_bin: str, args: list[str], cwd: Path) -> dict[str, Any]:
    env = os.environ.copy()
    env.setdefault("BP_LANGS_DIR", "/opt/bp/langs")
    proc = subprocess.run(
        [bp_bin, *args],
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        sys.stderr.write(
            f"bp {' '.join(args)} failed (exit {proc.returncode}): {proc.stderr}\n"
        )
        return {}
    try:
        return json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        sys.stderr.write(f"Failed to parse bp JSON output: {exc}\n")
        return {}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tests-passed",
        type=int,
        required=True,
        choices=(0, 1),
        help="1 if the functional test suite passed, 0 otherwise.",
    )
    parser.add_argument(
        "--src",
        default=".",
        help="Path relative to cwd to analyze with `bp report` and `bp diff`.",
    )
    parser.add_argument(
        "--diff-ref",
        default=None,
        help="Optional git ref for `bp diff <ref>` (for refactor and multi-step tasks).",
    )
    parser.add_argument(
        "--cwd",
        default=".",
        help="Project root directory.",
    )
    parser.add_argument(
        "--out",
        default="/logs/verifier/reward.json",
        help="Path to Harbor reward.json.",
    )
    parser.add_argument(
        "--bp-bin",
        default=os.environ.get("BP_VERIFIER_BIN", "/opt/bp/bin/bp"),
        help="Path to the bp executable.",
    )
    args = parser.parse_args()

    cwd = Path(args.cwd).resolve()
    out_path = Path(args.out)
    out_dir = out_path.parent
    out_dir.mkdir(parents=True, exist_ok=True)

    report = run_bp(
        args.bp_bin,
        ["report", "--functions", "--json", args.src],
        cwd=cwd,
    )
    if report:
        (out_dir / "bp-report.json").write_text(
            json.dumps(report, indent=2) + "\n", encoding="utf-8"
        )

    overview = report.get("overview", {}) if isinstance(report, dict) else {}
    complexity = report.get("complexity", {}) if isinstance(report, dict) else {}

    def metric_max(name: str) -> int:
        return parse_big_int(complexity.get(name, {}).get("max"))

    def metric_avg(name: str) -> float:
        return round(safe_float(complexity.get(name, {}).get("avg")), 4)

    def metric_total(name: str) -> int:
        return parse_big_int(complexity.get(name, {}).get("total"))

    worst_npath = metric_max("npath")

    rewards: dict[str, int | float] = {
        "reward": float(args.tests_passed),
        "tests_passed": int(args.tests_passed),
        "functions": int(overview.get("functions", 0) or 0),
        "code_lines": int(overview.get("lines", 0) or 0),
        "worst_cognitive": metric_max("cognitive"),
        "avg_cognitive": metric_avg("cognitive"),
        "total_cognitive": metric_total("cognitive"),
        "worst_cyclomatic": metric_max("cyclomatic"),
        "avg_cyclomatic": metric_avg("cyclomatic"),
        "worst_nesting": metric_max("nesting"),
        "avg_nesting": metric_avg("nesting"),
        "worst_npath_log10": safe_log10(worst_npath),
        "worst_exits": metric_max("exits"),
        "avg_exits": metric_avg("exits"),
    }

    if args.diff_ref:
        diff = run_bp(
            args.bp_bin,
            ["diff", args.diff_ref, "--json", "--", args.src],
            cwd=cwd,
        )
        if diff:
            (out_dir / "bp-diff.json").write_text(
                json.dumps(diff, indent=2) + "\n", encoding="utf-8"
            )
            summary = diff.get("summary", {})
            touched_fns = diff.get("functions", [])
            net_cognitive = sum(
                int(fn.get("cognitive_delta", 0) or 0) for fn in touched_fns
            )
            net_cyclomatic = sum(
                int(fn.get("cyclomatic_delta", 0) or 0) for fn in touched_fns
            )
            net_nesting = sum(
                int(fn.get("nesting_delta", 0) or 0) for fn in touched_fns
            )
            rewards["diff_touched_functions"] = len(touched_fns)
            rewards["diff_added"] = int(summary.get("added", 0) or 0)
            rewards["diff_modified"] = int(summary.get("modified", 0) or 0)
            rewards["diff_removed"] = int(summary.get("removed", 0) or 0)
            rewards["diff_cognitive_delta"] = net_cognitive
            rewards["diff_cyclomatic_delta"] = net_cyclomatic
            rewards["diff_nesting_delta"] = net_nesting
            rewards["modified"] = 1 if len(touched_fns) > 0 else 0

    out_path.write_text(json.dumps(rewards, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
