#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "pyyaml>=6.0",
#   "typer>=0.15",
# ]
# ///
"""Run the 3-arm backpressure Harbor evaluation (control vs. prose-skill vs. bp-skill).

Loads each arm's template YAML from `evals/jobs/<arm>.yaml`, patches only the
agent name, model, job directory, sample count, and concurrency (preserving
arm-specific `skills`, `env`, and `resume_trajectory` settings that Harbor's
`--agent` CLI flag would otherwise replace), runs Harbor, and prints a summary.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Annotated, Any

import typer
import yaml
from pydantic import BaseModel, ConfigDict, Field

app = typer.Typer(add_completion=False, help=__doc__)

REPO_ROOT = Path(__file__).resolve().parents[2]
JOBS_TEMPLATE_DIR = REPO_ROOT / "evals" / "jobs"


class AgentTemplate(BaseModel):
    model_config = ConfigDict(extra="allow")

    name: str
    model_name: str | None = None
    resume_trajectory: bool = True
    skills: list[str] = Field(default_factory=list)
    env: dict[str, str] = Field(default_factory=dict)
    kwargs: dict[str, Any] = Field(default_factory=dict)


class JobTemplate(BaseModel):
    model_config = ConfigDict(extra="allow")

    schema_version: int = 2
    job_name: str
    jobs_dir: str
    n_samples: int = 3
    n_concurrent_trials: int = 4
    agents: list[AgentTemplate]


def harbor_cmd() -> list[str]:
    return ["harbor"] if shutil.which("harbor") else ["uvx", "harbor"]


def patch_arm_config(
    *,
    arm: str,
    jobs_dir: Path,
    agent: str,
    model: str,
    effort: str | None,
    samples: int,
    concurrency: int,
) -> dict[str, Any]:
    template_path = JOBS_TEMPLATE_DIR / f"{arm}.yaml"
    if not template_path.is_file():
        raise typer.BadParameter(f"Unknown arm '{arm}': missing {template_path}")

    raw = yaml.safe_load(template_path.read_text(encoding="utf-8"))
    template = JobTemplate.model_validate(raw)
    if not template.agents:
        raise typer.BadParameter(f"Arm config {template_path} defines no agents")

    normalized_effort = effort.strip() if effort else None
    if normalized_effort in (None, "", "default"):
        normalized_effort = None

    patched_agents: list[AgentTemplate] = []
    for a in template.agents:
        agent_kwargs = dict(a.kwargs)
        if normalized_effort is not None:
            agent_kwargs["reasoning_effort"] = normalized_effort
        patched_agents.append(
            a.model_copy(
                update={
                    "name": agent,
                    "model_name": model or None,
                    "kwargs": agent_kwargs,
                }
            )
        )
    patched = template.model_copy(
        update={
            "job_name": arm,
            "jobs_dir": str(jobs_dir),
            "n_samples": samples,
            "n_concurrent_trials": concurrency,
            "agents": patched_agents,
        }
    )
    return patched.model_dump(exclude_none=True)


@app.command()
def run(
    agent: Annotated[
        str,
        typer.Option("-a", "--agent", envvar="AGENT", help="Harbor agent name."),
    ] = "codex",
    model: Annotated[
        str,
        typer.Option("-m", "--model", envvar="MODEL", help="Model identifier."),
    ] = "openai/gpt-6.1-sol",
    effort: Annotated[
        str | None,
        typer.Option(
            "-e",
            "--effort",
            envvar="EFFORT",
            help="Optional reasoning effort level (e.g. low, medium, high, xhigh).",
        ),
    ] = None,
    samples: Annotated[
        int,
        typer.Option("-k", "--samples", envvar="SAMPLES", min=1, help="Trials per task per arm."),
    ] = 3,
    concurrency: Annotated[
        int,
        typer.Option(
            "-n",
            "--concurrency",
            envvar="CONCURRENCY",
            min=1,
            help="Concurrent Docker trials.",
        ),
    ] = 4,
    jobs_dir: Annotated[
        Path | None,
        typer.Option(
            "-o",
            "--jobs-dir",
            envvar="JOBS_DIR",
            help="Output directory (default: evals/results/<timestamp>).",
        ),
    ] = None,
    record_dir: Annotated[
        Path | None,
        typer.Option(
            "--record-dir",
            envvar="RECORD_DIR",
            help="Optional directory (e.g. evals/data/runs) to also write a dated RunRecord JSON.",
        ),
    ] = None,
    arms: Annotated[
        str,
        typer.Option(
            "--arms",
            envvar="ARMS",
            help="Space-separated arms to run.",
        ),
    ] = "control prose-skill bp-skill",
    dry_run: Annotated[
        bool,
        typer.Option(help="Write resolved per-arm Harbor configs and validate via --print-config."),
    ] = False,
) -> None:
    selected_arms = [a for a in arms.split() if a]
    if not selected_arms:
        raise typer.BadParameter("Provide at least one arm in --arms.")

    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_dir = (jobs_dir or (REPO_ROOT / "evals" / "results" / stamp)).resolve()
    configs_dir = out_dir / "_configs"
    configs_dir.mkdir(parents=True, exist_ok=True)

    cmd_base = harbor_cmd()
    arm_flags: list[str] = []

    for arm in selected_arms:
        resolved = patch_arm_config(
            arm=arm,
            jobs_dir=out_dir,
            agent=agent,
            model=model,
            effort=effort,
            samples=samples,
            concurrency=concurrency,
        )
        cfg_path = configs_dir / f"{arm}.yaml"
        cfg_path.write_text(yaml.safe_dump(resolved, sort_keys=False), encoding="utf-8")

        cmd = [*cmd_base, "run", "--config", str(cfg_path)]
        if dry_run:
            cmd.append("--print-config")
            typer.echo(f"=== Validating arm: {arm} ({cfg_path}) ===")
            proc = subprocess.run(cmd, cwd=str(REPO_ROOT), check=False)
            if proc.returncode != 0:
                raise typer.Exit(code=proc.returncode)
            continue

        effort_note = f", effort={effort}" if effort and effort != "default" else ""
        typer.echo(
            f"=== Running arm: {arm} (agent={agent}, model={model}{effort_note}, k={samples}) ==="
        )
        proc = subprocess.run(cmd, cwd=str(REPO_ROOT), check=False)
        if proc.returncode != 0:
            raise typer.Exit(code=proc.returncode)
        arm_flags.extend(["--arm", f"{arm}={out_dir / arm}"])

    if dry_run:
        typer.echo(f"Validated resolved configs under {configs_dir}")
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
        "local-5",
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
