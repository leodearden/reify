"""journal — the task 7424 instrumentation ledger's per-run journal, kept through scripts/verify-ledger.py (PRD D10).

verify.sh's _vl_* layer, ported exactly. open_journal activates a run only
when its plan has a step, it inherited no REIFY_VERIFY_RUN_ID (a run that
did is nested), python3 is on PATH, the script is present and a ledger dir
resolves: REIFY_VERIFY_LEDGER_DIR, else, unless the run sits beneath reify's
infra harness, <main checkout>/data/verify-logs. Otherwise it returns a
NoJournal, which records nothing.

An active Journal is a `reify-verify-journal.*` dir under TMPDIR holding
plan.nul, every step's render NUL-terminated, and journal.jsonl. Its run id
reaches every step; each step also gets its own REIFY_RUN_ALL_TIMING_OUT. A
step verify-ledger.py's run-begin names is snapshotted at both edges. The
script's stderr goes to the journal's errors.log, except finalize's, which
stays verify's: finalize consumes the journal, which is removed after it.
Every call runs `python3 <script>` with LD_LIBRARY_PATH set to
REIFY_AMBIENT_LD_LIBRARY_PATH; none can change the plan, stdout or the exit
status. Importing this module runs nothing.
"""

import os
import random
import shutil
import subprocess
import tempfile
import time
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

from reify_verify import knobs
from reify_verify.bashcall import ScriptCall
from reify_verify.maincheckout import main_checkout_dir

VERIFY_LEDGER = ScriptCall("scripts/verify-ledger.py")
JOURNAL_PREFIX = "reify-verify-journal."
DEFAULT_LEDGER_DIR = "data/verify-logs"
TIMING_OUT = "REIFY_RUN_ALL_TIMING_OUT"
AMBIENT_LD_LIBRARY_PATH = "REIFY_AMBIENT_LD_LIBRARY_PATH"
SHELL_RANDOM = 32768


@dataclass(frozen=True)
class RunFacts:
    """What run-begin records of the run besides its plan."""

    role: str
    role_raw: str
    action: str
    profile: str
    scope: str
    release_delta_skips: bool
    started_at: float


class NoJournal:
    """A run that keeps no journal: its steps run under the env given, and nothing is recorded."""

    def __init__(self, env: Mapping[str, str]):
        self._env = env

    def step_env(self, _index: int) -> Mapping[str, str]:
        return self._env

    def step_began(self, _index: int) -> None:
        return None

    def step_ended(self, _index: int, _rc: int) -> None:
        return None

    def finalize(self, _exit_code: int, _signal: str) -> None:
        return None


class Journal:
    """An active run's journal: the tool whose env its steps share, its dir, its ledger dir and the steps
    run-begin named for snapshots."""

    def __init__(self, tool: "LedgerTool", directory: Path, ledger_dir: str, snapshots: frozenset[int]):
        self._tool = tool
        self._directory = directory
        self._ledger_dir = ledger_dir
        self._snapshots = snapshots

    def step_env(self, index: int) -> Mapping[str, str]:
        """The env step `index` runs under: the run's, and the step's own run_all timing file."""
        return {**self._tool.env, TIMING_OUT: str(self._directory / f"step-{index}.run-all.jsonl")}

    def step_began(self, index: int) -> None:
        if index in self._snapshots:
            self._boundary(index, "before")
        self._append(f'{{"ev":"step_begin","index":{index},"at":{_epoch(time.time())}}}')

    def step_ended(self, index: int, rc: int) -> None:
        self._append(f'{{"ev":"step_end","index":{index},"at":{_epoch(time.time())},"rc":{rc}}}')
        if index in self._snapshots:
            junit = str(knobs.resolve(knobs.CONFIRM_JUNIT, self._tool.env).value)
            self._boundary(index, "after", "--junit", junit)

    def finalize(self, exit_code: int, signal: str) -> None:
        """Append the run's record, carrying `exit_code` and `signal` (INT, TERM, HUP or ""), then remove the journal."""
        self._tool.call(
            ("finalize", "--journal", str(self._directory), "--ledger-dir", self._ledger_dir,
             "--exit-code", str(exit_code), "--ended-at", _epoch(time.time()), "--signal", signal),
            stdout=subprocess.DEVNULL,
            stderr=None,
        )
        shutil.rmtree(self._directory, ignore_errors=True)

    def _boundary(self, index: int, edge: str, *extra: str) -> None:
        self._tool.call_logged(
            self._directory,
            "boundary", "--journal", str(self._directory), "--index", str(index), "--edge", edge,
            "--at", _epoch(time.time()), "--self-pid", str(os.getpid()), *extra,
        )

    def _append(self, event: str) -> None:
        """Append one event line, spelled as bash's printf spells it."""
        try:
            with open(self._directory / "journal.jsonl", "a", encoding="utf-8") as out:
                out.write(event + "\n")
        except OSError:
            return


@dataclass(frozen=True)
class LedgerTool:
    """`python3 scripts/verify-ledger.py`, run under one env with LD_LIBRARY_PATH the ambient one."""

    repo_root: Path
    env: Mapping[str, str]

    def call(self, args: Sequence[str], stdout, stderr) -> str:
        """The script's stdout when `stdout` is PIPE, else ""; a script that cannot start returns ""."""
        env = {**self.env, "LD_LIBRARY_PATH": self.env.get(AMBIENT_LD_LIBRARY_PATH, "")}
        try:
            done = subprocess.run(
                ["python3", str(self.repo_root / VERIFY_LEDGER.path), *args],
                env=env,
                cwd=self.repo_root,
                stdin=subprocess.DEVNULL,
                stdout=stdout,
                stderr=stderr,
            )
        except OSError:
            return ""
        return done.stdout.decode("utf-8", "surrogateescape") if stdout == subprocess.PIPE else ""

    def call_logged(self, directory: Path, *args: str) -> str:
        """call, its stdout captured and its stderr appended to the journal's errors.log."""
        try:
            with open(directory / "errors.log", "ab") as errors:
                return self.call(args, subprocess.PIPE, errors)
        except OSError:
            return ""


def open_journal(
    renders: Sequence[str], facts: RunFacts, env: Mapping[str, str], repo_root: Path
) -> Journal | NoJournal:
    """The run's journal, begun, or a NoJournal when the run keeps none; `env` is the env its steps share."""
    if not renders or knobs.resolve(knobs.RUN_ID, env).value:
        return NoJournal(env)
    if shutil.which("python3", path=env.get("PATH", os.defpath)) is None:
        return NoJournal(env)
    if not (repo_root / VERIFY_LEDGER.path).is_file():
        return NoJournal(env)
    ledger_dir = _ledger_dir(LedgerTool(repo_root, env), env, repo_root)
    if not ledger_dir:
        return NoJournal(env)
    directory = _journal_dir(renders, env)
    if directory is None:
        return NoJournal(env)
    tool = LedgerTool(repo_root, {**env, knobs.RUN_ID.name: _run_id()})
    return Journal(tool, directory, ledger_dir, _run_begin(tool, directory, facts))


def _run_begin(tool: LedgerTool, directory: Path, facts: RunFacts) -> frozenset[int]:
    """run-begin: the run's meta written into `directory`; the indices of the steps it snapshots."""
    answer = tool.call_logged(
        directory,
        "run-begin", "--journal", str(directory), "--run-id", tool.env[knobs.RUN_ID.name],
        "--role", facts.role, "--role-raw", facts.role_raw, "--action", facts.action,
        "--profile", facts.profile, "--scope", facts.scope, "--repo-root", str(tool.repo_root),
        "--lane-dir", knobs.resolve(knobs.LEDGER_LANE_DIR, tool.env).value or str(tool.repo_root),
        "--release-delta-skip", "1" if facts.release_delta_skips else "0",
        "--started-at", _epoch(facts.started_at),
    )
    return frozenset(int(line) for line in answer.splitlines() if line.isdigit())


def _ledger_dir(tool: LedgerTool, env: Mapping[str, str], repo_root: Path) -> str | None:
    """REIFY_VERIFY_LEDGER_DIR; else None beneath an infra harness; else the main checkout's default."""
    explicit = knobs.resolve(knobs.LEDGER_DIR, env).value
    if explicit:
        return explicit
    harness = tool.call(("harness-ancestor", "--self-pid", str(os.getpid())), subprocess.PIPE, subprocess.DEVNULL)
    if harness:
        return None
    main = main_checkout_dir(repo_root, env)
    return None if main is None else f"{main}/{DEFAULT_LEDGER_DIR}"


def _journal_dir(renders: Sequence[str], env: Mapping[str, str]) -> Path | None:
    """A fresh journal dir under TMPDIR holding plan.nul; None when either cannot be written."""
    try:
        directory = Path(tempfile.mkdtemp(prefix=JOURNAL_PREFIX, dir=env.get("TMPDIR") or "/tmp"))
    except OSError:
        return None
    try:
        (directory / "plan.nul").write_text("".join(f"{render}\0" for render in renders), encoding="utf-8")
    except OSError:
        shutil.rmtree(directory, ignore_errors=True)
        return None
    return directory


def _run_id() -> str:
    """bash's `${EPOCHSECONDS}-$$-${RANDOM}${RANDOM}`."""
    return f"{int(time.time())}-{os.getpid()}-{random.randrange(SHELL_RANDOM)}{random.randrange(SHELL_RANDOM)}"


def _epoch(at: float) -> str:
    """bash's `${EPOCHREALTIME/,/.}`: seconds since the epoch, six decimals."""
    return f"{at:.6f}"
