#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "pyyaml>=6.0",
#   "typer>=0.15",
# ]
# ///
"""Run the 3 backpressure eval arms against a slice of SlopCodeBench in Harbor.

Mounts the compiled `bp` binary and Tree-sitter packs from `bp-eval-base:local`
into unmodified `gabeorlanski/slopcodebench` containers (with `BP_ENABLED`
toggling `/usr/local/bin/bp` per arm) and summarizes the resulting trials.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
from datetime import UTC, datetime
from pathlib import Path
from typing import Annotated, Any, Literal

import typer
import yaml
from pydantic import BaseModel, Field

app = typer.Typer(add_completion=False, help=__doc__)

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_TASKS = ("code_search", "file_merger", "env_manager")
DEFAULT_ARMS = ("control", "standards", "standards-bp")

ARM_PROFILES: dict[str, tuple[list[str], str, list[str]]] = {
    "control": ([], "0", []),
    "standards": (
        ["evals/skills/coding-standards"],
        "0",
        ["Use the `coding-standards` skill on this task."],
    ),
    "standards-bp": (
        ["evals/skills/coding-standards", "skills/backpressure"],
        "1",
        ["Use the `coding-standards` and `backpressure` skills on this task."],
    ),
}


class ImageSubpath(BaseModel):
    subpath: str


class MountConfig(BaseModel):
    type: Literal["image", "bind"]
    source: str
    target: str
    read_only: bool = True
    image: ImageSubpath | None = None


class EnvironmentSpec(BaseModel):
    type: str = "docker"
    force_build: bool = False
    delete: bool = True
    env: dict[str, str] = Field(default_factory=dict)
    mounts: list[MountConfig] = Field(default_factory=list)


class AgentSpec(BaseModel):
    name: str
    model_name: str | None = None
    resume_trajectory: bool = False
    skills: list[str] = Field(default_factory=list)
    env: dict[str, str] = Field(default_factory=dict)
    kwargs: dict[str, Any] = Field(default_factory=dict)


class DatasetSpec(BaseModel):
    name: str = "gabeorlanski/slopcodebench"
    task_names: list[str] | None = None
    n_tasks: int | None = None


class HarborJobConfig(BaseModel):
    schema_version: int = 2
    job_name: str
    jobs_dir: str
    n_samples: int
    n_concurrent_trials: int
    environment: EnvironmentSpec
    agents: list[AgentSpec]
    extra_instructions: list[str] = Field(default_factory=list)
    datasets: list[DatasetSpec]


def harbor_cmd() -> list[str]:
    return ["harbor"] if shutil.which("harbor") else ["uvx", "harbor"]


def normalize_task_name(name: str) -> str:
    if "/" in name or "*" in name or "?" in name:
        return name
    return f"gabeorlanski/{name}"


def build_arm_config(
    *,
    arm: str,
    jobs_dir: Path,
    agent: str,
    model: str | None,
    effort: str | None,
    samples: int,
    concurrency: int,
    base_image: str,
    task_names: list[str] | None,
    n_tasks: int | None,
) -> HarborJobConfig:
    if arm not in ARM_PROFILES:
        valid = ", ".join(ARM_PROFILES)
        raise typer.BadParameter(f"Unknown arm '{arm}'. Expected one of: {valid}")

    skills, bp_enabled, extra_instructions = ARM_PROFILES[arm]
    wrapper_path = (REPO_ROOT / "evals" / "base" / "bp-wrapper.sh").resolve()
    if not wrapper_path.is_file():
        raise typer.BadParameter(f"Missing bp wrapper script at {wrapper_path}")

    normalized_tasks = (
        [normalize_task_name(t) for t in task_names] if task_names else None
    )
    agent_kwargs: dict[str, Any] = {}
    if effort and effort != "default":
        agent_kwargs["reasoning_effort"] = effort

    return HarborJobConfig(
        job_name=arm,
        jobs_dir=str(jobs_dir),
        n_samples=samples,
        n_concurrent_trials=concurrency,
        environment=EnvironmentSpec(
            env={"BP_LANGS_DIR": "/opt/bp/langs"},
            mounts=[
                MountConfig(
                    type="image",
                    source=base_image,
                    target="/opt/bp",
                    read_only=True,
                    image=ImageSubpath(subpath="opt/bp"),
                ),
                MountConfig(
                    type="bind",
                    source=str(wrapper_path),
                    target="/usr/local/bin/bp",
                    read_only=True,
                ),
            ],
        ),
        agents=[
            AgentSpec(
                name=agent,
                model_name=model or None,
                skills=[str((REPO_ROOT / s).resolve()) for s in skills],
                env={"BP_ENABLED": "1"} if bp_enabled == "1" else {},
                kwargs=agent_kwargs,
            )
        ],
        extra_instructions=extra_instructions,
        datasets=[DatasetSpec(task_names=normalized_tasks, n_tasks=n_tasks)],
    )


def write_yaml(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(yaml.safe_dump(payload, sort_keys=False), encoding="utf-8")


@app.command()
def run(
    agent: Annotated[
        str, typer.Option("-a", "--agent", help="Harbor agent name.")
    ] = "claude-code",
    model: Annotated[
        str, typer.Option("-m", "--model", help="Model identifier.")
    ] = "anthropic/claude-opus-5-5",
    effort: Annotated[
        str | None,
        typer.Option("-e", "--effort", help="Optional reasoning effort level."),
    ] = None,
    samples: Annotated[int, typer.Option("-k", "--samples", min=1)] = 1,
    concurrency: Annotated[int, typer.Option("-n", "--concurrency", min=1)] = 3,
    tasks: Annotated[
        list[str] | None,
        typer.Option(
            "-t",
            "--task",
            help="SlopCodeBench task name (repeatable). Defaults to a 3-task slice.",
        ),
    ] = None,
    n_tasks: Annotated[
        int | None,
        typer.Option(min=1, help="Cap total tasks from dataset after filtering."),
    ] = None,
    arms: Annotated[
        list[str] | None,
        typer.Option(help="Arm names to run (repeatable). Defaults to all 3 arms."),
    ] = None,
    jobs_dir: Annotated[
        Path | None,
        typer.Option("-o", "--jobs-dir", help="Output directory for job results."),
    ] = None,
    record_dir: Annotated[
        Path | None,
        typer.Option(
            "--record-dir", help="Optional directory to save a dated RunRecord JSON."
        ),
    ] = None,
    base_image: Annotated[
        str,
        typer.Option(
            help="Local base image providing /opt/bp/bin/bp and /opt/bp/langs."
        ),
    ] = "bp-eval-base:local",
    dry_run: Annotated[
        bool,
        typer.Option(
            help="Write generated Harbor configs and validate them without running."
        ),
    ] = False,
) -> None:
    selected_arms = arms if arms else list(DEFAULT_ARMS)
    selected_tasks = tasks if tasks else (None if n_tasks else list(DEFAULT_TASKS))
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    out_dir = (jobs_dir or (REPO_ROOT / "evals" / "results" / f"scb-{stamp}")).resolve()
    configs_dir = out_dir / "_configs"
    out_dir.mkdir(parents=True, exist_ok=True)

    cmd_base = harbor_cmd()
    arm_flags: list[str] = []

    for arm in selected_arms:
        cfg = build_arm_config(
            arm=arm,
            jobs_dir=out_dir,
            agent=agent,
            model=model,
            effort=effort,
            samples=samples,
            concurrency=concurrency,
            base_image=base_image,
            task_names=selected_tasks,
            n_tasks=n_tasks,
        )
        cfg_path = configs_dir / f"{arm}.yaml"
        write_yaml(cfg_path, cfg.model_dump(exclude_none=True))

        cmd = [*cmd_base, "run", "--config", str(cfg_path)]
        if dry_run:
            cmd.append("--print-config")
            typer.echo(f"=== Validating SlopCodeBench config: {arm} ({cfg_path}) ===")
            proc = subprocess.run(cmd, cwd=str(REPO_ROOT), check=False)
            if proc.returncode != 0:
                raise typer.Exit(code=proc.returncode)
            continue

        typer.echo(
            f"=== Running SlopCodeBench arm: {arm} (agent={agent}, model={model}) ==="
        )
        proc = subprocess.run(cmd, cwd=str(REPO_ROOT), check=False)
        if proc.returncode != 0:
            raise typer.Exit(code=proc.returncode)
        arm_flags.extend(["--arm", f"{arm}={out_dir / arm}"])

    if dry_run:
        typer.echo(f"Validated configs written under {configs_dir}")
        return

    summary_cmd = [
        str(REPO_ROOT / "evals" / "scripts" / "summarize.py"),
        *arm_flags,
        "--agent",
        agent,
        "--model",
        model,
        "--samples",
        str(samples),
        "--suite",
        "slopcodebench",
        "--json-out",
        str(out_dir / "summary.json"),
    ]
    if effort and effort != "default":
        summary_cmd.extend(["--effort", effort])
    if record_dir is not None:
        summary_cmd.extend(["--record-dir", str(record_dir.resolve())])
    proc = subprocess.run(
        summary_cmd,
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.stdout:
        (out_dir / "summary.md").write_text(proc.stdout, encoding="utf-8")
        typer.echo(proc.stdout, nl=False)
    if proc.stderr:
        sys.stderr.write(proc.stderr)
    if proc.returncode != 0:
        raise typer.Exit(code=proc.returncode)


if __name__ == "__main__":
    app()
