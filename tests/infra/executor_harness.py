"""
executor_harness.py — the side-by-side runner B2's executor-parity members drive
(S18 ε, task 9101; PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md
§5 B2, D10).

Not a test module itself (no `test_` prefix): run_all.sh never discovers it,
and the members import it via the sys.path idiom. It builds on
scope_record_harness's shared clone and runner and plan_parity_harness's stub
helpers rather than keeping copies of its own.

Every scenario runs `bash scripts/verify.sh`, then `/usr/bin/python3 -I -B
scripts/verify.py`, in the shared clone. Each side gets its own scratch root,
so a ledger or TMPDIR one side writes is never the other's input: the root
holds a private TMPDIR, semaphore lock, ledger dir, sweep ledger and PSI
dispatch file. Inputs both sides read (a pressure file, say) come from the
scenario's setup, under one directory shared by both sides. Admission stays
off unless a scenario turns it on, both jobserver FIFO knobs point at a
non-FIFO, and the nextest probe never sleeps.

compare() is byte-for-byte on the exit code, stdout and stderr once both
sides are normalised: pids, each side's scratch root, generated temp names
and timestamps are replaced by placeholders.
"""

import os
import re
import sys
import tempfile
from collections.abc import Callable, Mapping
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field, replace
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from plan_parity_harness import JOBSERVER_FIFO_KNOBS  # noqa: E402
from scope_record_harness import Clone, Outcome, base_env, run_command, the_clone  # noqa: E402,F401

PYTHON = "/usr/bin/python3"
CONCURRENT_SCENARIOS = 8
SIDES = ("bash", "py")
ADMISSION_OFF = {"REIFY_PSI_GATE_DISABLE": "1", "REIFY_COMPILE_GATE_DISABLE": "1"}

Setup = Callable[[Path], Mapping[str, str | None] | None]


@dataclass(frozen=True)
class Scenario:
    """One verify invocation both sides execute.

    env: overrides of the scenario env; a None value unsets that variable.
    setup: called with the inputs directory both sides share, before either
    side runs; may return more env overrides (e.g. the path of a file it wrote).
    cwd: the directory both sides run from, relative to the clone root.
    """

    label: str
    argv: tuple[str, ...]
    env: Mapping[str, str | None] = field(default_factory=dict)
    setup: Setup | None = None
    cwd: str | None = None


@dataclass(frozen=True)
class Side:
    """One side's run: its outcome, normalised, and the scratch root it wrote under."""

    outcome: Outcome
    root: Path


@dataclass(frozen=True)
class Pair:
    bash: Side
    py: Side


def scenario_env(root: Path, overrides: Mapping[str, str | None]) -> dict:
    """The env one side runs under: every write path private to `root`, then `overrides`."""
    tmpdir = root / "tmp"
    tmpdir.mkdir(parents=True, exist_ok=True)
    unpinned = root / "no-jobserver-fifo"
    env = base_env(
        TMPDIR=str(tmpdir),
        REIFY_TEST_SEMAPHORE_LOCK=str(root / "test-semaphore.lock"),
        REIFY_VERIFY_LEDGER_DIR=str(root / "verify-ledger"),
        REIFY_BACKGROUND_SWEEP_LEDGER=str(root / "background-sweeps.jsonl"),
        REIFY_PSI_GATE_DISPATCH_FILE=str(root / "psi-dispatch"),
        REIFY_NEXTEST_PROBE_RETRY_SLEEP="0",
        **ADMISSION_OFF,
        **{knob: str(unpinned / knob.lower()) for knob in JOBSERVER_FIFO_KNOBS},
    )
    for name, value in overrides.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    return env


def _command(side: str, clone: Clone, cwd: Path, argv: tuple[str, ...]) -> list[str]:
    """The side's command line, its script named relative to `cwd`."""
    if side == "bash":
        return ["bash", os.path.relpath(clone.root / "scripts" / "verify.sh", cwd), *argv]
    return [PYTHON, "-I", "-B", os.path.relpath(clone.root / "scripts" / "verify.py", cwd), *argv]


def _run_side(clone: Clone, scenario: Scenario, side: str, scratch: Path, overrides) -> Side:
    root = scratch / side
    env = scenario_env(root, overrides)
    cwd = clone.root / scenario.cwd if scenario.cwd else clone.root
    raw = run_command(_command(side, clone, cwd, scenario.argv), env, cwd)
    return Side(normalised(raw, root), root)


def run_both(scenario: Scenario, clone: Clone | None = None, keep: Callable[[Pair], None] | None = None) -> Pair:
    """Run `scenario` through bash verify.sh, then verify.py, in the shared clone.

    Both scratch roots are deleted on return; `keep`, when given, is called
    with the pair first, while each side's files are still on disk.
    """
    clone = the_clone() if clone is None else clone
    with tempfile.TemporaryDirectory(prefix="executor-parity-") as scratch_name:
        scratch = Path(scratch_name)
        inputs = scratch / "inputs"
        inputs.mkdir()
        overrides = dict(scenario.env)
        if scenario.setup is not None:
            overrides.update(scenario.setup(inputs) or {})
        pair = Pair(*(_run_side(clone, scenario, side, scratch, overrides) for side in SIDES))
        if keep is not None:
            keep(pair)
        return pair


def run_many(scenarios, clone: Clone | None = None) -> list[tuple[Scenario, Pair]]:
    """run_both over independent scenarios, concurrently; each has its own scratch roots."""
    scenarios = list(scenarios)
    clone = the_clone() if clone is None else clone
    with ThreadPoolExecutor(max_workers=CONCURRENT_SCENARIOS) as pool:
        pairs = list(pool.map(lambda s: run_both(s, clone), scenarios))
    return list(zip(scenarios, pairs))


_PID = re.compile(r"\bpid=[0-9]+")
_EVENT_ROW = re.compile(r"^[0-9]+ [0-9]+ (ACQUIRE|RELEASE)\b", re.MULTILINE)
_TEMP_NAMES = (
    (re.compile(r"reify-nextest-occt\.[A-Za-z0-9_]+"), "reify-nextest-occt.<tmp>"),
    (re.compile(r"reify-verify-journal\.[A-Za-z0-9_]+"), "reify-verify-journal.<tmp>"),
)
_ISO_TIME = re.compile(r"\b[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:?[0-9]{2})?")
_EPOCH = re.compile(r"\b1[0-9]{9}(?:[0-9]{9}|\.[0-9]+)?\b")


def normalise_text(text: str, root: Path | None = None) -> str:
    """`text` with pids, `root`, generated temp names and timestamps replaced by placeholders."""
    if root is not None:
        text = text.replace(str(root), "<scratch>")
    text = _PID.sub("pid=<pid>", text)
    text = _EVENT_ROW.sub(lambda m: f"<ns> <pid> {m.group(1)}", text)
    for pattern, placeholder in _TEMP_NAMES:
        text = pattern.sub(placeholder, text)
    text = _ISO_TIME.sub("<iso-time>", text)
    return _EPOCH.sub("<epoch>", text)


def normalised(outcome: Outcome, root: Path | None = None) -> Outcome:
    return Outcome(
        outcome.returncode, normalise_text(outcome.stdout, root), normalise_text(outcome.stderr, root)
    )


def _first_difference(stream: str, bash_text: str, py_text: str) -> str:
    bash_lines, py_lines = bash_text.splitlines(), py_text.splitlines()
    for n in range(max(len(bash_lines), len(py_lines))):
        bash_line = bash_lines[n] if n < len(bash_lines) else "<no line>"
        py_line = py_lines[n] if n < len(py_lines) else "<no line>"
        if bash_line != py_line:
            return f"{stream} line {n + 1} differs:\n  bash: {bash_line!r}\n  py:   {py_line!r}"
    return f"{stream} differs in its line endings:\n  bash: {bash_text!r}\n  py:   {py_text!r}"


def compare(bash: Outcome, py: Outcome) -> str | None:
    """None when the two normalised outcomes are byte-identical, else what differs first."""
    if bash.returncode != py.returncode:
        return (
            f"exit code differs: bash {bash.returncode}, py {py.returncode}\n"
            f"bash stderr:\n{bash.stderr}\npy stderr:\n{py.stderr}"
        )
    for stream in ("stdout", "stderr"):
        bash_text, py_text = getattr(bash, stream), getattr(py, stream)
        if bash_text != py_text:
            return _first_difference(stream, bash_text, py_text)
    return None


@dataclass(frozen=True)
class ExpectedDivergence:
    """One of PRD D8's listed executor-side divergences, asserted positively both ways.

    python's outcome on `scenario` equals transform(bash's outcome on
    `reference`), and bash's outcome on `scenario` differs from python's.
    `reference` defaults to `scenario`; it is another invocation only where
    bash reaches python's outcome by a different route.
    """

    name: str
    citation: str
    scenario: Scenario
    transform: Callable[[Outcome], Outcome] = lambda outcome: outcome
    reference: Scenario | None = None


def check_divergence(expected: ExpectedDivergence, clone: Clone | None = None) -> str | None:
    """None when `expected` holds both ways, else the failure message."""
    pair = run_both(expected.scenario, clone)
    if compare(pair.bash.outcome, pair.py.outcome) is None:
        return (
            f"[{expected.name}] expected divergence did not occur — bash converged; "
            f"delete the entry ({expected.citation})"
        )
    reference = pair.bash if expected.reference is None else run_both(expected.reference, clone).bash
    difference = compare(expected.transform(reference.outcome), pair.py.outcome)
    if difference is not None:
        return (
            f"[{expected.name}] python is not bash's outcome transformed as {expected.citation} "
            f"lists (the 'bash' side below is the transformed one)\n{difference}"
        )
    return None


def with_env(scenario: Scenario, **env: str | None) -> Scenario:
    return replace(scenario, env={**scenario.env, **env})
