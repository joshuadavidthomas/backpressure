#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "typer>=0.15",
# ]
# ///
"""Show what each arm wrote, as a patch from the task's starting code.

    patches.py evals/results/<run>                          # write every patch, list them
    patches.py evals/results/<run> --task rule-engine       # open that task's patches in delta
    patches.py evals/results/<run> --task rule-engine --arm standards-bp

Patches go to `<run>/patches/<task>/<arm>-<round>.patch`. `--task` and `--arm`
match by substring. Patches open in `delta` when it's installed, otherwise in
`less`. Each patch starts with a `commit` line naming its arm, round, and test result,
which delta shows as a header.
"""

from __future__ import annotations

import importlib.util
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Annotated

import typer

SCRIPTS_DIR = Path(__file__).resolve().parent
TASKS_DIR = SCRIPTS_DIR.parent / "tasks"
SKIP_NAMES = frozenset(
    {"__pycache__", ".pytest_cache", "node_modules", ".mypy_cache", ".ruff_cache"}
)

app = typer.Typer(add_completion=False)


def _load_summarize():
    spec = importlib.util.spec_from_file_location(
        "summarize", SCRIPTS_DIR / "summarize.py"
    )
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load summarize.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules["summarize"] = module
    spec.loader.exec_module(module)
    return module


summarize = _load_summarize()


def final_src(trial_dir: Path) -> Path | None:
    """The source tree the trial ended with: the last step's for multi-step tasks."""
    steps = trial_dir / "steps"
    if steps.is_dir():
        for step in sorted(
            steps.iterdir(),
            key=lambda p: summarize.natural_sort_key(p.name),
            reverse=True,
        ):
            src = step / "artifacts" / "app" / "src"
            if src.is_dir():
                return src
    src = trial_dir / "artifacts" / "app" / "src"
    return src if src.is_dir() else None


def round_of(trial_dir: Path) -> str:
    """`r2` for a trial under `<arm>-r2/`; the job directory name otherwise."""
    head, sep, tail = trial_dir.parent.name.rpartition("-r")
    return f"r{tail}" if sep and head and tail.isdigit() else trial_dir.parent.name


def task_name(task: str) -> str:
    """Harbor names tasks `<dataset>/<task>`; the files live under `evals/tasks/<task>`."""
    return task.rsplit("/", 1)[-1]


def make_patch(start: Path, final: Path) -> str:
    ignore = shutil.ignore_patterns(*SKIP_NAMES, "*.pyc")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "a").mkdir()
        (root / "b").mkdir()
        if start.is_dir():
            shutil.copytree(start, root / "a" / "src", ignore=ignore)
        else:
            (root / "a" / "src").mkdir()
        shutil.copytree(final, root / "b" / "src", ignore=ignore)
        # Directories named a/ and b/ plus --no-prefix give ordinary `a/src/...` paths.
        result = subprocess.run(
            [
                "git",
                "diff",
                "--no-index",
                "--no-prefix",
                "--no-color",
                "a/src",
                "b/src",
            ],
            cwd=root,
            capture_output=True,
            text=True,
            check=False,
        )
    return result.stdout


@app.command()
def main(
    run_dir: Annotated[
        Path, typer.Argument(help="Run directory with one subdirectory per arm.")
    ],
    task: Annotated[
        str | None, typer.Option(help="Open this task's patches (substring match).")
    ] = None,
    arm: Annotated[
        str | None, typer.Option(help="Only this arm (substring match).")
    ] = None,
) -> None:
    arm_dirs = sorted(
        p
        for p in run_dir.iterdir()
        if p.is_dir() and not p.name.startswith("_") and p.name != "patches"
    )
    written: list[tuple[str, Path, str]] = []
    for arm_dir in arm_dirs:
        for trial in summarize.load_arm_trials(arm_dir.name, arm_dir):
            src = final_src(trial.trial_dir)
            if src is None:
                continue
            name = task_name(trial.task)
            status = (
                "invalid: " + trial.invalid_reason
                if trial.invalid_reason
                else ("tests pass" if summarize.trial_passed(trial) else "tests FAIL")
            )
            header = f"commit {trial.arm} {round_of(trial.trial_dir)}: {name}, {status}\n\n"
            out = (
                run_dir
                / "patches"
                / name
                / f"{trial.arm}-{round_of(trial.trial_dir)}.patch"
            )
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_text(
                header
                + make_patch(TASKS_DIR / name / "environment" / "app" / "src", src)
            )
            written.append((name, out, trial.arm))

    if not written:
        typer.echo(f"No trials with saved source under {run_dir}.", err=True)
        raise typer.Exit(code=1)

    if task is None and arm is None:
        for _, path, _ in sorted(written):
            typer.echo(path)
        typer.echo("\nOpen a task's patches with --task <name>.")
        return

    chosen = [
        path
        for name, path, arm_name in sorted(written)
        if (task is None or task in name) and (arm is None or arm in arm_name)
    ]
    if not chosen:
        typer.echo("No patches match.", err=True)
        raise typer.Exit(code=1)
    text = "".join(p.read_text() + "\n" for p in chosen)
    viewer = ["delta"] if shutil.which("delta") else ["less", "-R"]
    if not sys.stdout.isatty() and viewer[0] == "less":
        sys.stdout.write(text)
        return
    subprocess.run(viewer, input=text, text=True, check=False)


if __name__ == "__main__":
    app()
