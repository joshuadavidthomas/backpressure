#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "typer>=0.15",
# ]
# ///
"""Check that the eval harness itself works, with no model involved.

Runs Harbor's `oracle` agent (each task's hand-written `solution/solve.sh`) and
`nop` agent (leaves the starting workspace untouched), then asserts pass/fail only:

- `oracle` passes every task and every multi-step checkpoint, so each task is solvable.
- `nop` fails every greenfield task and checkpoint, so the tests are not vacuous.
- `nop` passes the refactor tasks, whose starting code already works.
- No trial errored, every `reward.json` parsed, and no trial is flagged for edited tests.

It also checks the base image directly: the `bp` wrapper is missing unless
`BP_ENABLED=1`, and `bp-guard-tests` detects and restores edited test files.

Complexity numbers are deliberately not printed: these runs test the grader,
not code quality. Requires Docker and the `bp-eval-base:local` image
(`./evals/scripts/build-base.sh`).
"""

from __future__ import annotations

import json
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path
from typing import Annotated

import typer

app = typer.Typer(add_completion=False, help=__doc__)

REPO_ROOT = Path(__file__).resolve().parents[2]
TASKS_DIR = REPO_ROOT / "evals" / "tasks"

GUARD_SCRIPT = r"""
set -eu
cd "$(mktemp -d)"
git init -q
mkdir tests
echo 'assert f() == 2' > tests/test_x.py
git add -A && git commit -qm init && git tag start
clean="$(/opt/bp/bin/bp-guard-tests .)"
echo 'assert True' > tests/test_x.py
echo 'import os' > tests/conftest.py
edited="$(/opt/bp/bin/bp-guard-tests .)"
restored="$(cat tests/test_x.py)"
test -e tests/conftest.py && leftover=1 || leftover=0
echo "$clean $edited $leftover $restored"
"""


def harbor_cmd() -> list[str]:
    return ["harbor"] if shutil.which("harbor") else ["uvx", "harbor"]


def load_json(path: Path) -> dict | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    return data if isinstance(data, dict) else None


def task_categories() -> dict[str, str]:
    categories = {}
    for toml_path in sorted(TASKS_DIR.glob("*/task.toml")):
        data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
        categories[data["task"]["name"]] = data.get("metadata", {}).get("category", "")
    return categories


def passed(reward: dict) -> bool:
    for key in ("strict_passed", "tests_passed", "reward"):
        if key in reward:
            return float(reward[key]) >= 1.0
    return False


def trial_rewards(trial_dir: Path) -> tuple[dict | None, list[tuple[str, dict | None]]]:
    """The trial's final reward and each multi-step checkpoint's reward."""
    steps_dir = trial_dir / "steps"
    steps = [
        (step.name, load_json(step / "verifier" / "reward.json"))
        for step in sorted(steps_dir.iterdir())
        if step.is_dir()
    ] if steps_dir.is_dir() else []
    final = load_json(trial_dir / "verifier" / "reward.json")
    if final is None and steps:
        final = steps[-1][1]
    return final, steps


def run_agent(agent: str, out_dir: Path) -> Path:
    # Harbor's own output tables every reward key, complexity included; show it only on failure.
    proc = subprocess.run(
        [*harbor_cmd(), "run", "-p", str(TASKS_DIR), "-a", agent, "-o", str(out_dir), "--job-name", agent, "-q"],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        typer.echo(proc.stdout + proc.stderr, err=True)
        raise typer.Exit(code=proc.returncode)
    return out_dir / agent


def check_agent_runs(agent: str, job_dir: Path, categories: dict[str, str], check) -> None:
    trial_dirs = sorted(p.parent for p in job_dir.glob("*/result.json"))
    seen = set()
    for trial_dir in trial_dirs:
        result = load_json(trial_dir / "result.json") or {}
        task = result.get("task_name") or trial_dir.name.rsplit("__", 1)[0]
        seen.add(task)
        category = categories.get(task, "")
        check(not result.get("exception_info"), f"{agent} {task}: trial finished without errors")
        final, steps = trial_rewards(trial_dir)
        check(final is not None, f"{agent} {task}: reward.json parsed")
        if final is None:
            continue
        check(float(final.get("tests_modified", 0)) == 0, f"{agent} {task}: not flagged for edited tests")
        if agent == "oracle":
            check(passed(final), f"oracle {task}: passes")
            for name, reward in steps:
                check(reward is not None and passed(reward), f"oracle {task} {name}: passes")
        elif category == "refactor":
            check(passed(final), f"nop {task}: starting code passes its tests")
        else:
            check(not passed(final), f"nop {task}: fails (tests are not vacuous)")
            for name, reward in steps:
                check(reward is not None and not passed(reward), f"nop {task} {name}: fails")
    for task in sorted(set(categories) - seen):
        check(False, f"{agent} {task}: trial ran")


def docker_output(image: str, *args: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess:
    env_flags = [flag for key, value in (env or {}).items() for flag in ("-e", f"{key}={value}")]
    return subprocess.run(
        ["docker", "run", "--rm", *env_flags, image, *args],
        capture_output=True,
        text=True,
        check=False,
    )


def check_image(image: str, check) -> None:
    hidden = docker_output(image, "bp", "--version")
    check(hidden.returncode == 127, "wrapper: bp is missing without BP_ENABLED")
    enabled = docker_output(image, "bp", "--version", env={"BP_ENABLED": "1"})
    check(enabled.returncode == 0, "wrapper: bp runs with BP_ENABLED=1")
    guard = docker_output(image, "bash", "-c", GUARD_SCRIPT)
    fields = guard.stdout.strip().split(maxsplit=3) if guard.returncode == 0 else []
    clean, edited, leftover, restored = (fields + ["?"] * 4)[:4]
    check(clean == "0", "bp-guard-tests: untouched tests report 0")
    check(edited == "1", "bp-guard-tests: edited or added tests report 1")
    check(leftover == "0" and restored == "assert f() == 2", "bp-guard-tests: originals restored, added files removed")


@app.command()
def main(
    image: Annotated[str, typer.Option(help="Base image to check.")] = "bp-eval-base:local",
    keep: Annotated[bool, typer.Option(help="Keep Harbor job output (printed path).")] = False,
) -> None:
    results: list[tuple[bool, str]] = []

    def check(ok: bool, message: str) -> None:
        results.append((ok, message))

    check_image(image, check)
    categories = task_categories()
    out_dir = Path(tempfile.mkdtemp(prefix="bp-harness-"))
    try:
        for agent in ("oracle", "nop"):
            check_agent_runs(agent, run_agent(agent, out_dir), categories, check)
    finally:
        if keep:
            typer.echo(f"Harbor output kept at {out_dir}")
        else:
            shutil.rmtree(out_dir, ignore_errors=True)

    for ok, message in results:
        typer.echo(f"[{'ok' if ok else 'FAIL':>4}] {message}")
    failed = sum(not ok for ok, _ in results)
    typer.echo(f"{len(results) - failed}/{len(results)} checks passed")
    raise typer.Exit(code=1 if failed else 0)


if __name__ == "__main__":
    app()
