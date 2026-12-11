#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "pyyaml>=6.0",
#   "typer>=0.15",
# ]
# ///
"""Run the three-arm backpressure eval (control vs. standards vs. standards-bp).

Each arm's template lives in `evals/jobs/<arm>.yaml`; this script patches only the
agent, model, effort, task filter, and extra environment, keeping each arm's
skills, `BP_ENABLED`, `resume_trajectory`, and timeout.

Samples run in rounds. Every round runs each arm once per task, in a random arm
order, so no arm always lands last on an exhausted usage window or a model update
midway through a multi-day run. Output goes to `<jobs-dir>/<arm>/<arm>-r<N>/`.

`--smoke` runs one round of the multi-step task and prints the smoke checklist
(exit 1 on failure): every trial valid, the bp arm ran `bp` and `bp diff`, the
other arms never ran `bp`, and nobody reached past the `bp` wrapper.

A usage limit ends a trial as invalid rather than failed. To rerun those trials
later: `harbor job resume -p <jobs-dir>/<arm>/<arm>-r<N> -f ApiUsageLimitError -f ApiRateLimitError`.
"""

from __future__ import annotations

import json
import os
import random
import shutil
import subprocess
import sys
from datetime import UTC, datetime
from pathlib import Path
from typing import Annotated, Any

import typer
import yaml
from pydantic import BaseModel, ConfigDict, Field

app = typer.Typer(add_completion=False, help=__doc__)

REPO_ROOT = Path(__file__).resolve().parents[2]
JOBS_TEMPLATE_DIR = REPO_ROOT / "evals" / "jobs"
SUMMARIZE = REPO_ROOT / "evals" / "scripts" / "summarize.py"
SMOKE_TASK = "multistep-rule-engine"


class AgentTemplate(BaseModel):
    model_config = ConfigDict(extra="allow")

    name: str
    model_name: str | None = None
    resume_trajectory: bool = False
    skills: list[str] = Field(default_factory=list)
    env: dict[str, str] = Field(default_factory=dict)
    kwargs: dict[str, Any] = Field(default_factory=dict)


class DatasetTemplate(BaseModel):
    model_config = ConfigDict(extra="allow")

    path: str
    task_names: list[str] | None = None


class JobTemplate(BaseModel):
    model_config = ConfigDict(extra="allow")

    schema_version: int = 2
    job_name: str
    jobs_dir: str
    n_samples: int = 1
    n_concurrent_trials: int = 2
    agents: list[AgentTemplate]
    datasets: list[DatasetTemplate]


def load_dotenv(path: Path) -> list[str]:
    """Load KEY=VALUE lines from `path` into os.environ without overriding the shell. Returns keys set."""
    if not path.is_file():
        return []
    loaded = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.removeprefix("export ").partition("=")
        key, value = key.strip(), value.strip().strip("'\"")
        if key and value and key not in os.environ:
            os.environ[key] = value
            loaded.append(key)
    return loaded


def harbor_cmd() -> list[str]:
    return ["harbor"] if shutil.which("harbor") else ["uvx", "harbor"]


def parse_env_pairs(pairs: list[str]) -> dict[str, str]:
    env: dict[str, str] = {}
    for pair in pairs:
        key, sep, value = pair.partition("=")
        if not sep or not key:
            raise typer.BadParameter(f"Expected KEY=VALUE, got {pair!r}")
        env[key] = value
    return env


def resolve_job(
    *,
    arm: str,
    job_name: str,
    jobs_dir: Path,
    agent: str,
    model: str,
    effort: str | None,
    tasks: list[str],
    extra_env: dict[str, str],
    concurrency: int,
) -> dict[str, Any]:
    template_path = JOBS_TEMPLATE_DIR / f"{arm}.yaml"
    if not template_path.is_file():
        raise typer.BadParameter(f"Unknown arm '{arm}': missing {template_path}")
    template = JobTemplate.model_validate(yaml.safe_load(template_path.read_text(encoding="utf-8")))

    agents = []
    for a in template.agents:
        kwargs = dict(a.kwargs)
        if effort:
            kwargs["reasoning_effort"] = effort
        agents.append(
            a.model_copy(
                update={
                    "name": agent,
                    "model_name": model or None,
                    "kwargs": kwargs,
                    "env": {**a.env, **extra_env},
                }
            )
        )
    datasets = [
        d.model_copy(update={"task_names": [f"*{t}" for t in tasks] or None}) for d in template.datasets
    ]
    job = template.model_copy(
        update={
            "job_name": job_name,
            "jobs_dir": str(jobs_dir),
            "n_samples": 1,
            "n_concurrent_trials": concurrency,
            "agents": agents,
            "datasets": datasets,
        }
    )
    return job.model_dump(exclude_none=True)


@app.command()
def run(
    agent: Annotated[str, typer.Option("-a", "--agent", envvar="AGENT", help="Harbor agent name.")] = "claude-code",
    model: Annotated[
        str, typer.Option("-m", "--model", envvar="MODEL", help="Model identifier.")
    ] = "anthropic/claude-opus-5-5",
    effort: Annotated[
        str | None,
        typer.Option("-e", "--effort", envvar="EFFORT", help="Reasoning effort (e.g. low, medium, high)."),
    ] = None,
    samples: Annotated[
        int, typer.Option("-k", "--samples", envvar="SAMPLES", min=1, help="Rounds: trials per task per arm.")
    ] = 3,
    task: Annotated[
        list[str] | None,
        typer.Option("-t", "--task", help="Only run tasks whose name ends with this. Repeatable."),
    ] = None,
    smoke: Annotated[
        bool,
        typer.Option(help=f"One round of `{SMOKE_TASK}`, then print the smoke checklist instead of tables."),
    ] = False,
    subscription: Annotated[
        bool,
        typer.Option(
            help="Bill Claude Code to the subscription in CLAUDE_CODE_OAUTH_TOKEN (sets CLAUDE_FORCE_OAUTH=1) "
            "even if ANTHROPIC_API_KEY is set."
        ),
    ] = False,
    agent_env: Annotated[
        list[str] | None,
        typer.Option("--agent-env", help="Extra KEY=VALUE for every arm's agent. Repeatable."),
    ] = None,
    concurrency: Annotated[
        int, typer.Option("-n", "--concurrency", envvar="CONCURRENCY", min=1, help="Concurrent trials per job.")
    ] = 2,
    seed: Annotated[int | None, typer.Option(help="Seed for the arm order (default: random, recorded).")] = None,
    jobs_dir: Annotated[
        Path | None,
        typer.Option("-o", "--jobs-dir", envvar="JOBS_DIR", help="Output directory (default: evals/results/<timestamp>)."),
    ] = None,
    record_dir: Annotated[
        Path | None,
        typer.Option("--record-dir", envvar="RECORD_DIR", help="Also save a RunRecord here (e.g. evals/data/runs)."),
    ] = None,
    arms: Annotated[str, typer.Option("--arms", envvar="ARMS", help="Space-separated arms.")] = "control standards standards-bp",
    dry_run: Annotated[bool, typer.Option(help="Write resolved configs and validate them with --print-config.")] = False,
) -> None:
    loaded = load_dotenv(REPO_ROOT / ".env")
    if loaded:
        typer.echo(f"Loaded from .env: {', '.join(sorted(loaded))}")
    if subscription and not os.environ.get("CLAUDE_CODE_OAUTH_TOKEN", "").strip():
        raise typer.BadParameter(
            "--subscription needs CLAUDE_CODE_OAUTH_TOKEN (run `claude setup-token`; put it in .env)."
        )
    selected_arms = arms.split()
    if not selected_arms:
        raise typer.BadParameter("Provide at least one arm in --arms.")
    tasks = list(task or [])
    if smoke:
        tasks, samples = [SMOKE_TASK], 1
    extra_env = parse_env_pairs(agent_env or [])
    if subscription:
        extra_env["CLAUDE_FORCE_OAUTH"] = "1"

    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    out_dir = (jobs_dir or (REPO_ROOT / "evals" / "results" / stamp)).resolve()
    configs_dir = out_dir / "_configs"
    configs_dir.mkdir(parents=True, exist_ok=True)
    seed = seed if seed is not None else random.SystemRandom().randrange(2**32)
    rng = random.Random(seed)

    rounds = [rng.sample(selected_arms, len(selected_arms)) for _ in range(samples)]
    (configs_dir / "order.json").write_text(
        json.dumps({"seed": seed, "rounds": rounds}, indent=2) + "\n", encoding="utf-8"
    )

    failures: list[str] = []
    for round_index, order in enumerate(rounds, start=1):
        for arm in order:
            job_name = f"{arm}-r{round_index}"
            resolved = resolve_job(
                arm=arm,
                job_name=job_name,
                jobs_dir=out_dir / arm,
                agent=agent,
                model=model,
                effort=effort,
                tasks=tasks,
                extra_env=extra_env,
                concurrency=concurrency,
            )
            cfg_path = configs_dir / f"{job_name}.yaml"
            cfg_path.write_text(yaml.safe_dump(resolved, sort_keys=False), encoding="utf-8")
            cmd = [*harbor_cmd(), "run", "--config", str(cfg_path)]
            if dry_run:
                cmd.append("--print-config")
                proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True, check=False)
                status = "ok" if proc.returncode == 0 else f"FAILED\n{proc.stderr}"
                typer.echo(f"=== {cfg_path.name}: {status}")
                if proc.returncode != 0:
                    failures.append(job_name)
                continue
            typer.echo(f"=== Round {round_index}/{samples}: {arm} (agent={agent}, model={model}) ===")
            proc = subprocess.run(cmd, cwd=str(REPO_ROOT), check=False)
            if proc.returncode != 0:
                failures.append(job_name)
                sys.stderr.write(f"Harbor exited {proc.returncode} for {job_name}; continuing.\n")

    if dry_run:
        typer.echo(f"Resolved configs under {configs_dir} (arm order seed {seed})")
        raise typer.Exit(code=1 if failures else 0)

    summary_cmd = [str(SUMMARIZE), "--run-dir", str(out_dir)]
    if smoke:
        summary_cmd.append("--check-smoke")
    else:
        summary_cmd += [
            "--agent", agent, "--model", model, "--samples", str(samples),
            "--suite", "local", "--json-out", str(out_dir / "summary.json"),
        ]
        if effort:
            summary_cmd += ["--effort", effort]
        if record_dir is not None:
            summary_cmd += ["--record-dir", str(record_dir.resolve())]
    proc = subprocess.run(summary_cmd, cwd=str(REPO_ROOT), capture_output=True, text=True, check=False)
    if proc.stdout:
        if not smoke:
            (out_dir / "summary.md").write_text(proc.stdout, encoding="utf-8")
        typer.echo(proc.stdout, nl=False)
    if proc.stderr:
        sys.stderr.write(proc.stderr)
    if failures:
        sys.stderr.write(f"Harbor reported errors for: {', '.join(failures)}\n")
    if proc.returncode != 0 or failures:
        raise typer.Exit(code=proc.returncode or 1)


if __name__ == "__main__":
    app()
