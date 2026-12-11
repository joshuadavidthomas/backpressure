#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "pydantic>=2.10",
#   "typer>=0.15",
# ]
# ///
"""Blind A/B review of two eval arms' final code.

This is the eval's primary measure. Every arm passes the tests on these tasks, so
the question is which solution a person would rather review and maintain.

    prepare  Pair one trial from each arm per task and round, label the pair's
             sides A and B at random, and write a review packet to
             `<run-dir>/_review/`. The answer key goes to `_review/key.json`;
             don't open it until you've finished.
    review   Walk the unanswered pairs and record a pick for each (A, B, or tie)
             with an optional note. Safe to stop and resume.
    pick     Record one pair's pick without the prompt.
    reveal   Join the picks with the key: preferences per arm, per task, and an
             exact two-sided sign test (ties excluded).

Each pair directory holds:

    TASK.md      what the agent was asked to do
    start/       the source tree the agent started from
    A/, B/       each side's final source tree
    A.diff       start -> A
    B.diff       start -> B
    A-vs-B.diff  A -> B

Only valid trials are paired (no usage limits or infrastructure errors). A side
that failed its tests is still reviewed; `TASK.md` shows both sides' test status,
since a reviewer would know whether CI is green.
"""

from __future__ import annotations

import importlib.util
import json
import math
import secrets
import shutil
import subprocess
import sys
from collections import defaultdict
from datetime import UTC, datetime
from pathlib import Path
from typing import Annotated, Literal

import typer
from pydantic import BaseModel

SCRIPTS_DIR = Path(__file__).resolve().parent
EVALS_DIR = SCRIPTS_DIR.parent
TASKS_DIR = EVALS_DIR / "tasks"

QUESTION = "Which would you rather review and maintain?"
SCRUB_NAMES = frozenset(
    {
        "__pycache__",
        ".pytest_cache",
        "node_modules",
        ".mypy_cache",
        ".ruff_cache",
        ".bp.toml",
    }
)
# Words in the agent's code that could reveal which arm wrote it. Flagged in the
# key, never shown before the reveal.
CUE_WORDS = (
    "backpressure",
    "cognitive",
    "cyclomatic",
    "npath",
    "nesting depth",
    "complexity",
    "bp diff",
    "bp report",
)

Choice = Literal["A", "B", "tie"]

app = typer.Typer(add_completion=False, no_args_is_help=True, help=__doc__)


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


# --- Models ------------------------------------------------------------------


class Side(BaseModel):
    arm: str
    trial_dir: str
    passed: bool
    cue_files: list[str] = []


class PairKey(BaseModel):
    pair: str
    task: str
    round: str
    A: Side
    B: Side


class Key(BaseModel):
    created_at: str
    run_dir: str
    arms: list[str]
    unpaired: list[str] = []
    pairs: list[PairKey]


class Answer(BaseModel):
    pair: str
    choice: Choice
    note: str = ""
    answered_at: str


class Answers(BaseModel):
    question: str = QUESTION
    answers: dict[str, Answer] = {}


# --- Paths -------------------------------------------------------------------


def review_dir(run_dir: Path) -> Path:
    return run_dir / "_review"


def key_path(run_dir: Path) -> Path:
    return review_dir(run_dir) / "key.json"


def answers_path(run_dir: Path) -> Path:
    return review_dir(run_dir) / "answers.json"


def pair_ids(run_dir: Path) -> list[str]:
    root = review_dir(run_dir)
    return sorted(
        p.name for p in root.iterdir() if p.is_dir() and p.name.startswith("pair-")
    )


def load_answers(run_dir: Path) -> Answers:
    path = answers_path(run_dir)
    return (
        Answers.model_validate_json(path.read_text()) if path.is_file() else Answers()
    )


def save_answers(run_dir: Path, answers: Answers) -> None:
    answers_path(run_dir).write_text(answers.model_dump_json(indent=2) + "\n")


def now() -> str:
    return datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


# --- Prepare -----------------------------------------------------------------


def final_src(trial_dir: Path) -> Path | None:
    """The source tree the trial ended with: the last step's artifacts for multi-step tasks."""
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
    job = trial_dir.parent.name
    head, sep, tail = job.rpartition("-r")
    return f"r{tail}" if sep and head and tail.isdigit() else job


def task_dir_of(task: str) -> Path:
    """Harbor names tasks `<dataset>/<task>`; the task's files live under `evals/tasks/<task>`."""
    return TASKS_DIR / task.rsplit("/", 1)[-1]


def task_text(task: str) -> str:
    task_dir = task_dir_of(task)
    single = task_dir / "instruction.md"
    if single.is_file():
        return single.read_text().strip()
    parts = []
    steps = task_dir / "steps"
    if steps.is_dir():
        for step in sorted(
            steps.iterdir(), key=lambda p: summarize.natural_sort_key(p.name)
        ):
            instruction = step / "instruction.md"
            if instruction.is_file():
                parts.append(f"## {step.name}\n\n{instruction.read_text().strip()}")
    return "\n\n".join(parts) or "(no instruction found)"


def scrub_ignore(_dir: str, names: list[str]) -> list[str]:
    return [n for n in names if n in SCRUB_NAMES or n.endswith(".pyc")]


def copy_tree(src: Path, dest: Path) -> None:
    # Plain copies, so file timestamps don't hint at which run wrote what.
    shutil.copytree(src, dest, ignore=scrub_ignore, copy_function=shutil.copyfile)


def cue_files(tree: Path) -> list[str]:
    hits = []
    for path in sorted(p for p in tree.rglob("*") if p.is_file()):
        try:
            text = path.read_text(errors="ignore").lower()
        except OSError:
            continue
        if any(word in text for word in CUE_WORDS):
            hits.append(str(path.relative_to(tree)))
    return hits


def write_diff(cwd: Path, old: str, new: str, out: str) -> None:
    result = subprocess.run(
        ["git", "diff", "--no-index", "--no-color", old, new],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
    )
    (cwd / out).write_text(result.stdout)


def pair_trials(
    trials_by_arm: dict[str, list], first: str, second: str
) -> tuple[list[tuple[str, str, object, object]], list[str]]:
    """Pair trials by (task, round); leftovers within a task pair in order. Returns pairs and unpaired labels."""
    pairs: list[tuple[str, str, object, object]] = []
    unpaired: list[str] = []
    tasks = sorted({t.task for arm in (first, second) for t in trials_by_arm[arm]})
    for task in tasks:
        left = sorted(
            (t for t in trials_by_arm[first] if t.task == task),
            key=lambda t: (round_of(t.trial_dir), str(t.trial_dir)),
        )
        right = sorted(
            (t for t in trials_by_arm[second] if t.task == task),
            key=lambda t: (round_of(t.trial_dir), str(t.trial_dir)),
        )
        right_by_round: dict[str, list] = defaultdict(list)
        for t in right:
            right_by_round[round_of(t.trial_dir)].append(t)
        leftover_left = []
        for t in left:
            match = right_by_round[round_of(t.trial_dir)]
            if match:
                pairs.append((task, round_of(t.trial_dir), t, match.pop(0)))
            else:
                leftover_left.append(t)
        leftover_right = [t for bucket in right_by_round.values() for t in bucket]
        for a, b in zip(leftover_left, leftover_right, strict=False):
            pairs.append(
                (task, f"{round_of(a.trial_dir)}/{round_of(b.trial_dir)}", a, b)
            )
        extra = (
            leftover_left[len(leftover_right) :] + leftover_right[len(leftover_left) :]
        )
        unpaired.extend(f"{task}: {t.arm} {t.trial_dir}" for t in extra)
    return pairs, unpaired


@app.command()
def prepare(
    run_dir: Annotated[
        Path, typer.Argument(help="Run directory with one subdirectory per arm.")
    ],
    arms: Annotated[
        str, typer.Option(help="The two arms to compare, comma-separated.")
    ] = "prose-skill,bp-skill",
    force: Annotated[
        bool, typer.Option(help="Replace an existing review packet and its answers.")
    ] = False,
) -> None:
    """Write a blind review packet to `<run-dir>/_review/`."""
    arm_names = [a.strip() for a in arms.split(",") if a.strip()]
    if len(arm_names) != 2 or arm_names[0] == arm_names[1]:
        raise typer.BadParameter("give exactly two different arms", param_hint="--arms")
    root = review_dir(run_dir)
    if root.exists():
        if not force:
            typer.echo(
                f"{root} already exists. Use --force to replace it (this discards its answers).",
                err=True,
            )
            raise typer.Exit(code=1)
        shutil.rmtree(root)

    trials_by_arm: dict[str, list] = {}
    for arm in arm_names:
        loaded = summarize.load_arm_trials(arm, run_dir / arm)
        valid = [
            t
            for t in loaded
            if t.invalid_reason is None and final_src(t.trial_dir) is not None
        ]
        skipped = len(loaded) - len(valid)
        if skipped:
            typer.echo(
                f"{arm}: skipping {skipped} invalid trial(s) or trial(s) without a saved source tree"
            )
        trials_by_arm[arm] = valid
        if not valid:
            typer.echo(
                f"No valid trials with source artifacts under {run_dir / arm}.",
                err=True,
            )
            raise typer.Exit(code=1)

    matched, unpaired = pair_trials(trials_by_arm, arm_names[0], arm_names[1])
    if not matched:
        typer.echo("No task has a valid trial in both arms.", err=True)
        raise typer.Exit(code=1)

    rng = secrets.SystemRandom()
    rng.shuffle(matched)
    root.mkdir(parents=True)
    keys: list[PairKey] = []
    cue_pairs = 0
    for index, (task, rnd, first, second) in enumerate(matched, start=1):
        pair = f"pair-{index:02d}"
        sides = [first, second]
        rng.shuffle(sides)
        side_a, side_b = sides
        pair_dir = root / pair
        pair_dir.mkdir()
        start = task_dir_of(task) / "environment" / "app" / "src"
        if start.is_dir():
            copy_tree(start, pair_dir / "start")
        else:
            (pair_dir / "start").mkdir()
        copy_tree(final_src(side_a.trial_dir), pair_dir / "A")
        copy_tree(final_src(side_b.trial_dir), pair_dir / "B")
        write_diff(pair_dir, "start", "A", "A.diff")
        write_diff(pair_dir, "start", "B", "B.diff")
        write_diff(pair_dir, "A", "B", "A-vs-B.diff")

        status = {True: "pass", False: "FAIL"}
        a_passed, b_passed = (
            summarize.trial_passed(side_a),
            summarize.trial_passed(side_b),
        )
        (pair_dir / "TASK.md").write_text(
            f"# {pair}: {task}\n\n"
            f"{QUESTION}\n\n"
            f"Tests: A {status[a_passed]}, B {status[b_passed]}\n\n"
            "Read `A.diff` and `B.diff` for what each side changed, or `A/` and `B/` for the\n"
            "whole tree. `start/` is where both began.\n\n"
            f"---\n\n{task_text(task)}\n"
        )
        a_cues, b_cues = cue_files(pair_dir / "A"), cue_files(pair_dir / "B")
        cue_pairs += bool(a_cues or b_cues)
        keys.append(
            PairKey(
                pair=pair,
                task=task,
                round=rnd,
                A=Side(
                    arm=side_a.arm,
                    trial_dir=str(side_a.trial_dir),
                    passed=a_passed,
                    cue_files=a_cues,
                ),
                B=Side(
                    arm=side_b.arm,
                    trial_dir=str(side_b.trial_dir),
                    passed=b_passed,
                    cue_files=b_cues,
                ),
            )
        )

    key = Key(
        created_at=now(),
        run_dir=str(run_dir),
        arms=arm_names,
        unpaired=unpaired,
        pairs=keys,
    )
    key_path(run_dir).write_text(key.model_dump_json(indent=2) + "\n")
    save_answers(run_dir, Answers())

    typer.echo(f"Wrote {len(keys)} pair(s) to {root}")
    if unpaired:
        typer.echo(
            f"{len(unpaired)} trial(s) had no partner and were left out (listed in the key)."
        )
    if cue_pairs:
        typer.echo(
            f"{cue_pairs} pair(s) contain words like 'complexity' in the code, which may hint at an arm. "
            "Reveal lists them."
        )
    typer.echo(
        f"Don't open {key_path(run_dir).name} until you've finished. Next: blind-review.py review {run_dir}"
    )


# --- Review ------------------------------------------------------------------


def parse_choice(raw: str) -> Choice | None:
    value = raw.strip().lower()
    return {"a": "A", "b": "B", "t": "tie", "tie": "tie", "=": "tie"}.get(value)


def record(run_dir: Path, pair: str, choice: Choice, note: str) -> None:
    answers = load_answers(run_dir)
    answers.answers[pair] = Answer(
        pair=pair, choice=choice, note=note, answered_at=now()
    )
    save_answers(run_dir, answers)


def require_packet(run_dir: Path) -> list[str]:
    if not review_dir(run_dir).is_dir():
        typer.echo(
            f"No review packet in {run_dir}. Run: blind-review.py prepare {run_dir}",
            err=True,
        )
        raise typer.Exit(code=1)
    return pair_ids(run_dir)


@app.command()
def review(
    run_dir: Annotated[Path, typer.Argument(help="Run directory holding `_review/`.")],
    redo: Annotated[
        bool, typer.Option(help="Also revisit pairs you've already answered.")
    ] = False,
) -> None:
    """Record a pick for each unanswered pair. Enter q to stop; progress is saved after every pick."""
    pairs = require_packet(run_dir)
    answers = load_answers(run_dir)
    todo = [p for p in pairs if redo or p not in answers.answers]
    if not todo:
        typer.echo(
            f"All {len(pairs)} pair(s) answered. Next: blind-review.py reveal {run_dir}"
        )
        return
    typer.echo(QUESTION)
    for pair in todo:
        pair_dir = review_dir(run_dir) / pair
        typer.echo("")
        typer.echo(f"{pair} ({pairs.index(pair) + 1}/{len(pairs)}): {pair_dir}")
        tests = next(
            (
                l
                for l in (pair_dir / "TASK.md").read_text().splitlines()
                if l.startswith("Tests:")
            ),
            "",
        )
        typer.echo(f"  {tests}")
        typer.echo(f"  Diffs: {pair_dir / 'A.diff'}  {pair_dir / 'B.diff'}")
        previous = answers.answers.get(pair)
        if previous:
            typer.echo(f"  Previous pick: {previous.choice}")
        while True:
            raw = typer.prompt(
                "  Pick [a/b/tie, s=skip, q=quit]", default="", show_default=False
            )
            if raw.strip().lower() in {"q", "quit"}:
                typer.echo("Saved. Run review again to continue.")
                return
            if raw.strip().lower() in {"s", "skip"}:
                break
            choice = parse_choice(raw)
            if choice is None:
                typer.echo("  Enter a, b, tie, s or q.")
                continue
            note = typer.prompt("  Note (optional)", default="", show_default=False)
            record(run_dir, pair, choice, note)
            break
    remaining = [p for p in pairs if p not in load_answers(run_dir).answers]
    if remaining:
        typer.echo(f"\n{len(remaining)} pair(s) still unanswered.")
    else:
        typer.echo(f"\nAll pairs answered. Next: blind-review.py reveal {run_dir}")


@app.command()
def pick(
    run_dir: Annotated[Path, typer.Argument(help="Run directory holding `_review/`.")],
    pair: Annotated[str, typer.Argument(help="Pair name, e.g. pair-03.")],
    choice: Annotated[str, typer.Argument(help="a, b, or tie.")],
    note: Annotated[str, typer.Option(help="Why you picked it.")] = "",
) -> None:
    """Record one pair's pick."""
    pairs = require_packet(run_dir)
    if pair not in pairs:
        raise typer.BadParameter(
            f"unknown pair; have {', '.join(pairs)}", param_hint="PAIR"
        )
    parsed = parse_choice(choice)
    if parsed is None:
        raise typer.BadParameter("use a, b, or tie", param_hint="CHOICE")
    record(run_dir, pair, parsed, note)
    typer.echo(f"{pair}: {parsed}")


# --- Reveal ------------------------------------------------------------------


def sign_test_p(wins: int, losses: int) -> float | None:
    """Exact two-sided binomial sign test at p=0.5, ties excluded."""
    n = wins + losses
    if n == 0:
        return None
    k = min(wins, losses)
    tail = sum(math.comb(n, i) for i in range(k + 1)) / 2**n
    return min(1.0, 2 * tail)


@app.command()
def reveal(
    run_dir: Annotated[Path, typer.Argument(help="Run directory holding `_review/`.")],
    partial: Annotated[
        bool, typer.Option(help="Reveal even if some pairs are unanswered.")
    ] = False,
) -> None:
    """Unblind the picks and print each arm's preference count with a sign test."""
    pairs = require_packet(run_dir)
    key = Key.model_validate_json(key_path(run_dir).read_text())
    answers = load_answers(run_dir).answers
    missing = [p for p in pairs if p not in answers]
    if missing and not partial:
        typer.echo(
            f"{len(missing)} pair(s) unanswered: {', '.join(missing)}. Finish them or pass --partial.",
            err=True,
        )
        raise typer.Exit(code=1)

    first, second = key.arms
    wins: dict[str, int] = defaultdict(int)
    by_task: dict[str, dict[str, int]] = defaultdict(lambda: defaultdict(int))
    lines = [
        "| Pair | Task | Round | Pick | Preferred arm | Tests (A/B) | Cue words | Note |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for entry in sorted(key.pairs, key=lambda k: k.pair):
        answer = answers.get(entry.pair)
        if answer is None:
            continue
        preferred = (
            "tie" if answer.choice == "tie" else getattr(entry, answer.choice).arm
        )
        wins[preferred] += 1
        by_task[entry.task][preferred] += 1
        tests = f"{'pass' if entry.A.passed else 'FAIL'}/{'pass' if entry.B.passed else 'FAIL'}"
        cues = ", ".join(
            f"{side}: {', '.join(getattr(entry, side).cue_files)}"
            for side in ("A", "B")
            if getattr(entry, side).cue_files
        )
        note = answer.note.replace("|", "\\|")
        lines.append(
            f"| {entry.pair} | {entry.task} | {entry.round} | {answer.choice} | {preferred} | {tests} | {cues} | {note} |"
        )

    typer.echo(f"{QUESTION}\n")
    typer.echo("\n".join(lines))
    typer.echo(f"\n| Task | {first} | {second} | tie |")
    typer.echo("|---|---|---|---|")
    for task in sorted(by_task):
        counts = by_task[task]
        typer.echo(f"| {task} | {counts[first]} | {counts[second]} | {counts['tie']} |")
    total = wins[first] + wins[second] + wins["tie"]
    typer.echo(f"| **all** | {wins[first]} | {wins[second]} | {wins['tie']} |")

    p_value = sign_test_p(wins[second], wins[first])
    typer.echo("")
    typer.echo(
        f"{total} pick(s): {second} preferred {wins[second]}, {first} preferred {wins[first]}, ties {wins['tie']}."
    )
    if p_value is not None:
        typer.echo(f"Two-sided sign test (ties excluded): p = {p_value:.3g}.")
    if key.unpaired:
        typer.echo(f"{len(key.unpaired)} trial(s) had no partner and weren't reviewed.")
    if missing:
        typer.echo(f"{len(missing)} pair(s) unanswered and left out.")

    result = {
        "revealed_at": now(),
        "question": QUESTION,
        "arms": key.arms,
        "counts": {first: wins[first], second: wins[second], "tie": wins["tie"]},
        "sign_test_p": p_value,
        "unanswered": missing,
        "pairs": [
            {
                **entry.model_dump(),
                "choice": answers[entry.pair].choice,
                "note": answers[entry.pair].note,
            }
            for entry in key.pairs
            if entry.pair in answers
        ],
    }
    (review_dir(run_dir) / "revealed.json").write_text(
        json.dumps(result, indent=2) + "\n"
    )


if __name__ == "__main__":
    app()
