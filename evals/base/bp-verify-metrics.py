#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "typer>=0.15",
# ]
# ///
"""Harbor verifier helper: records functional pass/fail and `bp` complexity metrics.

Invokes `/opt/bp/bin/bp` directly (or `$BP_VERIFIER_BIN`) so metrics are captured
identically across all arms, including control arms where `bp` is hidden from the agent.
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import sys
from pathlib import Path
from typing import Annotated

import typer
from pydantic import BaseModel, ConfigDict, Field, ValidationError

app = typer.Typer(add_completion=False, help=__doc__)


class MetricSummary(BaseModel):
    model_config = ConfigDict(extra="ignore")

    total: int | None = None
    avg: float | None = None
    max: int | str | None = None

    def max_int(self) -> int:
        if self.max is None:
            return 0
        if isinstance(self.max, int):
            return self.max
        text = self.max.strip()
        return int(text) if text.isdigit() else 0

    def avg_float(self) -> float:
        if self.avg is None or not math.isfinite(self.avg):
            return 0.0
        return round(self.avg, 4)

    def total_int(self) -> int:
        return self.total or 0


class Overview(BaseModel):
    model_config = ConfigDict(extra="ignore")

    functions: int = 0
    lines: int = 0


class Complexity(BaseModel):
    model_config = ConfigDict(extra="ignore")

    cognitive: MetricSummary = Field(default_factory=MetricSummary)
    cyclomatic: MetricSummary = Field(default_factory=MetricSummary)
    nesting: MetricSummary = Field(default_factory=MetricSummary)
    npath: MetricSummary = Field(default_factory=MetricSummary)
    exits: MetricSummary = Field(default_factory=MetricSummary)


class BpFunction(BaseModel):
    model_config = ConfigDict(extra="ignore")

    lines: int = 0
    cyclomatic: int = 0
    cognitive: int = 0


class BpReport(BaseModel):
    model_config = ConfigDict(extra="ignore")

    overview: Overview = Field(default_factory=Overview)
    complexity: Complexity = Field(default_factory=Complexity)
    functions: list[BpFunction] = Field(default_factory=list)


class DiffSummary(BaseModel):
    model_config = ConfigDict(extra="ignore")

    added: int = 0
    modified: int = 0
    removed: int = 0


class FunctionDiff(BaseModel):
    model_config = ConfigDict(extra="ignore")

    cognitive_delta: int = 0
    cyclomatic_delta: int = 0
    nesting_delta: int = 0


class BpDiff(BaseModel):
    model_config = ConfigDict(extra="ignore")

    summary: DiffSummary = Field(default_factory=DiffSummary)
    functions: list[FunctionDiff] = Field(default_factory=list)


class RewardPayload(BaseModel):
    reward: float
    tests_passed: int
    tests_modified: int
    strict_passed: int | None = None
    isolated_passed: int | None = None
    functions: int
    code_lines: int
    erosion: float
    tiny_fn_ratio: float
    stray_files: int
    worst_cognitive: int
    avg_cognitive: float
    total_cognitive: int
    worst_cyclomatic: int
    avg_cyclomatic: float
    worst_nesting: int
    avg_nesting: float
    worst_npath_log10: float
    worst_exits: int
    avg_exits: float
    diff_touched_functions: int | None = None
    diff_added: int | None = None
    diff_modified: int | None = None
    diff_removed: int | None = None
    diff_cognitive_delta: int | None = None
    diff_cyclomatic_delta: int | None = None
    diff_nesting_delta: int | None = None
    modified: int | None = None


IGNORED_DIRS = frozenset(
    {
        ".git",
        ".bp",
        ".venv",
        "venv",
        "target",
        "node_modules",
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        "dist",
        "build",
    }
)
IGNORED_FILES = frozenset({"Cargo.lock", "setup.sh", ".DS_Store"})
IGNORED_SUFFIXES = (".pyc", ".pyo", ".tsbuildinfo")


def safe_log10(n: int) -> float:
    return round(math.log10(n), 4) if n > 0 else 0.0


def compute_erosion(functions: list[BpFunction], cc_threshold: int = 10) -> float:
    """SlopCodeBench structural erosion: share of CC * sqrt(SLOC) mass in CC > 10 functions."""
    total_mass = 0.0
    high_mass = 0.0
    for fn in functions:
        mass = float(fn.cyclomatic) * math.sqrt(max(fn.lines, 0))
        total_mass += mass
        if fn.cyclomatic > cc_threshold:
            high_mass += mass
    if total_mass <= 0.0:
        return 0.0
    return round(high_mass / total_mass, 4)


def compute_tiny_fn_ratio(functions: list[BpFunction], max_lines: int = 3) -> float:
    """Share of functions with <= max_lines lines and cyclomatic <= 1 (trivial-wrapper guard)."""
    if not functions:
        return 0.0
    tiny = sum(1 for fn in functions if fn.lines <= max_lines and fn.cyclomatic <= 1)
    return round(tiny / len(functions), 4)


def baseline_git_files(cwd: Path) -> set[str]:
    roots = subprocess.run(
        ["git", "rev-list", "--max-parents=0", "HEAD"],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    if roots.returncode != 0 or not roots.stdout.strip():
        return set()
    root_sha = roots.stdout.strip().splitlines()[0]
    ls = subprocess.run(
        ["git", "ls-tree", "-r", "--name-only", root_sha],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    if ls.returncode != 0:
        return set()
    return {line.strip() for line in ls.stdout.splitlines() if line.strip()}


def count_stray_files(cwd: Path, src: str) -> int:
    """Count extra files left outside src/, tests/, and the initial commit."""
    allowed_roots: set[str] = {"tests"}
    src_rel = Path(src)
    if src_rel.parts and src_rel.parts[0] != ".":
        allowed_roots.add(src_rel.parts[0])
    else:
        return 0

    baseline = baseline_git_files(cwd)
    stray = 0
    for dirpath, dirnames, filenames in os.walk(cwd):
        dirnames[:] = [d for d in dirnames if d not in IGNORED_DIRS]
        rel_dir = Path(dirpath).relative_to(cwd)
        if rel_dir.parts and rel_dir.parts[0] in allowed_roots:
            dirnames[:] = []
            continue
        for filename in filenames:
            if filename in IGNORED_FILES or filename.endswith(IGNORED_SUFFIXES):
                continue
            rel_posix = (rel_dir / filename).as_posix() if rel_dir.parts else filename
            if rel_posix in baseline:
                continue
            stray += 1
    return stray


def run_bp_json(bp_bin: str, args: list[str], cwd: Path) -> str | None:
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
        return None
    return proc.stdout


@app.command()
def verify(
    tests_passed: Annotated[
        int,
        typer.Option(min=0, max=1, help="1 if the functional test suite passed, 0 otherwise."),
    ],
    tests_modified: Annotated[
        int,
        typer.Option(
            min=0,
            max=1,
            help="1 if the agent changed tests/ (restored before the suite ran), 0 otherwise.",
        ),
    ] = 0,
    isolated_passed: Annotated[
        int | None,
        typer.Option(
            min=0,
            max=1,
            help="1 if this checkpoint's own tests passed in isolation (multi-step tasks).",
        ),
    ] = None,
    src: Annotated[
        str,
        typer.Option(help="Path relative to cwd to analyze with `bp report` and `bp diff`."),
    ] = ".",
    diff_ref: Annotated[
        str | None,
        typer.Option(help="Optional git ref for `bp diff <ref>` (refactor and multi-step tasks)."),
    ] = None,
    cwd: Annotated[Path, typer.Option(help="Project root directory.")] = Path("."),
    out: Annotated[
        Path, typer.Option(help="Path to Harbor reward.json.")
    ] = Path("/logs/verifier/reward.json"),
    bp_bin: Annotated[
        str,
        typer.Option(envvar="BP_VERIFIER_BIN", help="Path to the bp executable."),
    ] = "/opt/bp/bin/bp",
) -> None:
    resolved_cwd = cwd.resolve()
    out_dir = out.parent
    out_dir.mkdir(parents=True, exist_ok=True)
    stray_files = count_stray_files(resolved_cwd, src)

    report = BpReport()
    raw_report = run_bp_json(bp_bin, ["report", "--functions", "--json", src], resolved_cwd)
    if raw_report:
        try:
            parsed_raw = json.loads(raw_report)
            (out_dir / "bp-report.json").write_text(
                json.dumps(parsed_raw, indent=2) + "\n", encoding="utf-8"
            )
            report = BpReport.model_validate(parsed_raw)
        except (json.JSONDecodeError, ValidationError) as exc:
            sys.stderr.write(f"Failed to parse bp report JSON: {exc}\n")

    comp = report.complexity
    payload = RewardPayload(
        reward=float(tests_passed),
        tests_passed=tests_passed,
        tests_modified=tests_modified,
        strict_passed=tests_passed if isolated_passed is not None else None,
        isolated_passed=isolated_passed,
        functions=report.overview.functions,
        code_lines=report.overview.lines,
        erosion=compute_erosion(report.functions),
        tiny_fn_ratio=compute_tiny_fn_ratio(report.functions),
        stray_files=stray_files,
        worst_cognitive=comp.cognitive.max_int(),
        avg_cognitive=comp.cognitive.avg_float(),
        total_cognitive=comp.cognitive.total_int(),
        worst_cyclomatic=comp.cyclomatic.max_int(),
        avg_cyclomatic=comp.cyclomatic.avg_float(),
        worst_nesting=comp.nesting.max_int(),
        avg_nesting=comp.nesting.avg_float(),
        worst_npath_log10=safe_log10(comp.npath.max_int()),
        worst_exits=comp.exits.max_int(),
        avg_exits=comp.exits.avg_float(),
    )

    if diff_ref:
        raw_diff = run_bp_json(bp_bin, ["diff", diff_ref, "--json", "--", src], resolved_cwd)
        if raw_diff:
            try:
                parsed_diff_raw = json.loads(raw_diff)
                (out_dir / "bp-diff.json").write_text(
                    json.dumps(parsed_diff_raw, indent=2) + "\n", encoding="utf-8"
                )
                diff = BpDiff.model_validate(parsed_diff_raw)
                payload = payload.model_copy(
                    update={
                        "diff_touched_functions": len(diff.functions),
                        "diff_added": diff.summary.added,
                        "diff_modified": diff.summary.modified,
                        "diff_removed": diff.summary.removed,
                        "diff_cognitive_delta": sum(f.cognitive_delta for f in diff.functions),
                        "diff_cyclomatic_delta": sum(f.cyclomatic_delta for f in diff.functions),
                        "diff_nesting_delta": sum(f.nesting_delta for f in diff.functions),
                        "modified": 1 if diff.functions else 0,
                    }
                )
            except (json.JSONDecodeError, ValidationError) as exc:
                sys.stderr.write(f"Failed to parse bp diff JSON: {exc}\n")

    out.write_text(
        json.dumps(payload.model_dump(exclude_none=True), indent=2) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    app()
