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
holds a private TMPDIR, semaphore lock, ledger dir, sweep ledger, PSI
dispatch file, stub log, stub env file and every --confirm-failed path (the
log, the JUnit report, each profile's manifest and sidecar). Inputs both sides
read (a pressure file, a recorded manifest) come from the scenario's setup,
under one directory shared by both sides. verify.py alone runs through run_py
the same way; with merged=True a side's two streams are one capture, as
dark-factory's confirm consumer reads them. launch starts one side and
returns the running process, for a test that must signal it or know its pid;
await_handshake reads the `<pid> <sid> <pgid>` a stub blocked on a FIFO wrote,
and session_members finds what is left of a session; await_stderr_line
reads a running side's stderr up to a line it names. Admission stays off unless a scenario turns it on, both jobserver FIFO
knobs point at a non-FIFO, and the nextest probe never sleeps. hold_slot
holds a lock's one test-run slot from outside, for contention.

confirm_state is the setup of a --confirm-failed run: a recorded debug
manifest and its sidecar, and a nextest stub reporting two failures.

compare() is byte-for-byte on the exit code, stdout and stderr once both
sides are normalised: pids, each side's scratch root, generated temp names,
timestamps and the seconds a slot acquire waited are replaced by placeholders.

A scenario that executes steps runs on the stub farm (stubbed()): PATH is a
stub directory, then /usr/bin and /bin, and HOME has no ~/.cargo/env. Every
stub is driven by STUB_* knobs (see _stub_body), and apply_overlay replaces
each repo script an executed step runs with the same kind of stub, so no
executed step does real work or changes the clone another run reads.
"""

import contextlib
import json
import os
import re
import select
import shlex
import signal
import subprocess
import sys
import tempfile
from collections.abc import Callable, Iterator, Mapping
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field, replace
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from plan_parity_harness import JOBSERVER_FIFO_KNOBS, SYSTEM_BIN_DIRS, write_stub  # noqa: E402
from scope_record_harness import (  # noqa: E402,F401
    HANG_GUARD_SECS,
    Clone,
    Outcome,
    base_env,
    run_command,
    the_clone,
)

REPO_ROOT = INFRA_DIR.parents[1]
PYTHON = "/usr/bin/python3"
SEMAPHORE_LIB = "scripts/lib_test_semaphore.sh"
RELEASE_ARTIFACTS = ("target/release/reify-audit",)
CONCURRENT_SCENARIOS = 8
SIDES = ("bash", "py")
PROFILES = ("debug", "release")
ADMISSION_OFF = {"REIFY_PSI_GATE_DISABLE": "1", "REIFY_COMPILE_GATE_DISABLE": "1"}
STUB_PROGRAMS = ("cargo", "npm", "npx", "sccache")
NODE_RUNNER = "scripts/gui-vitest-run.sh"
PLANNING_INPUTS = frozenset(
    {
        "scripts/verify.sh",
        "scripts/gen-nextest-config.sh",
        "scripts/verify-ledger.py",
        "scripts/confirm-failed-manifest.sh",
        "scripts/cpu-admit.sh",
    }
)
_LIB_NAME = re.compile(r"(^lib_.*|.*-lib)\.sh$")
SWEEP_LEDGER = "background-sweeps.jsonl"
LEDGER_DIR = "verify-ledger"
STUB_ENV_FILE = "stub-env.log"
CONFIRM_LOG = "confirm.log"
CONFIRM_JUNIT = "junit/reify-confirm.xml"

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
    """One side's run: its outcome, normalised, the scratch root it wrote under and the shared inputs."""

    outcome: Outcome
    root: Path
    inputs: Path

    @property
    def sweep_ledger(self) -> Path:
        """The REIFY_BACKGROUND_SWEEP_LEDGER this side's run appended to."""
        return self.root / SWEEP_LEDGER

    @property
    def run_ledger(self) -> Path:
        """The verify-runs.jsonl under this side's REIFY_VERIFY_LEDGER_DIR."""
        return self.root / LEDGER_DIR / "verify-runs.jsonl"

    @property
    def stub_env(self) -> Path:
        """The STUB_ENV_FILE this side's stubs append to, unless the scenario names another."""
        return self.root / STUB_ENV_FILE

    @property
    def confirm_log(self) -> Path:
        """The REIFY_VERIFY_CONFIRM_LOG this side's --confirm-failed run wrote."""
        return self.root / CONFIRM_LOG

    def confirm_manifest(self, profile: str) -> Path:
        """The confirm manifest this side's recording run wrote for `profile`, unless the scenario names another."""
        return self.root / f"confirm-manifest-{profile}.txt"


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
        REIFY_VERIFY_LEDGER_DIR=str(root / LEDGER_DIR),
        REIFY_BACKGROUND_SWEEP_LEDGER=str(root / SWEEP_LEDGER),
        REIFY_PSI_GATE_DISPATCH_FILE=str(root / "psi-dispatch"),
        STUB_LOG=str(root / "stub.log"),
        STUB_ENV_FILE=str(root / STUB_ENV_FILE),
        REIFY_NEXTEST_PROBE_RETRY_SLEEP="0",
        REIFY_VERIFY_CONFIRM_LOG=str(root / CONFIRM_LOG),
        REIFY_VERIFY_CONFIRM_JUNIT=str(root / CONFIRM_JUNIT),
        **{f"REIFY_VERIFY_CONFIRM_MANIFEST_{p.upper()}": str(root / f"confirm-manifest-{p}.txt") for p in PROFILES},
        **{f"REIFY_VERIFY_CONFIRM_SIDECAR_{p.upper()}": str(root / f"confirm-sidecar-{p}.json") for p in PROFILES},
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


def _cwd(clone: Clone, scenario: Scenario) -> Path:
    return clone.root / scenario.cwd if scenario.cwd else clone.root


def run_merged(cmd: list[str], env: Mapping[str, str], cwd: Path) -> Outcome:
    """run_command with stderr joined to stdout in one capture: the outcome's stdout, its stderr ''."""
    proc = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=HANG_GUARD_SECS,
    )
    return Outcome(proc.returncode, proc.stdout.decode("utf-8"), "")


def _run_side(clone: Clone, scenario: Scenario, side: str, scratch: Path, overrides, merged: bool = False) -> Side:
    root = scratch / side
    env = scenario_env(root, overrides)
    cwd = _cwd(clone, scenario)
    capture = run_merged if merged else run_command
    raw = capture(_command(side, clone, cwd, scenario.argv), env, cwd)
    return Side(normalised(raw, root), root, scratch / "inputs")


def _set_up(scenario: Scenario, scratch: Path) -> dict:
    """Create `scratch`'s shared inputs dir, run the scenario's setup in it; the env overrides."""
    inputs = scratch / "inputs"
    inputs.mkdir()
    overrides = dict(scenario.env)
    if scenario.setup is not None:
        overrides.update(scenario.setup(inputs) or {})
    return overrides


def _run_sides(scenario: Scenario, sides: tuple[str, ...], clone: Clone, keep, merged: bool = False) -> tuple[Side, ...]:
    """Run `scenario` once per side, in order, under one scratch dir deleted on return.

    `keep`, when given, is called with the sides first, while their files are
    still on disk. `merged` joins each side's stderr to its stdout.
    """
    with tempfile.TemporaryDirectory(prefix="executor-parity-") as scratch_name:
        scratch = Path(scratch_name)
        overrides = _set_up(scenario, scratch)
        ran = tuple(_run_side(clone, scenario, side, scratch, overrides, merged) for side in sides)
        if keep is not None:
            keep(*ran)
        return ran


def run_both(scenario: Scenario, clone: Clone | None = None, keep: Callable[[Pair], None] | None = None) -> Pair:
    """Run `scenario` through bash verify.sh, then verify.py, in the shared clone.

    Both scratch roots are deleted on return; `keep`, when given, is called
    with the pair first, while each side's files are still on disk.
    """
    clone = the_clone() if clone is None else clone
    on_disk = None if keep is None else (lambda bash, py: keep(Pair(bash, py)))
    return Pair(*_run_sides(scenario, SIDES, clone, on_disk))


def run_py(
    scenario: Scenario, clone: Clone | None = None, keep: Callable[[Side], None] | None = None, merged: bool = False
) -> Side:
    """Run `scenario` through verify.py alone, in the shared clone; `keep` as run_both's.

    With `merged`, the outcome's stdout is both streams in one capture, and its stderr is ''.
    """
    clone = the_clone() if clone is None else clone
    (side,) = _run_sides(scenario, ("py",), clone, keep, merged)
    return side


def run_many(scenarios, clone: Clone | None = None) -> list[tuple[Scenario, Pair]]:
    """run_both over independent scenarios, concurrently; each has its own scratch roots."""
    scenarios = list(scenarios)
    clone = the_clone() if clone is None else clone
    with ThreadPoolExecutor(max_workers=CONCURRENT_SCENARIOS) as pool:
        pairs = list(pool.map(lambda s: run_both(s, clone), scenarios))
    return list(zip(scenarios, pairs))


def run_many_inspected(
    scenarios, inspect: Callable[[Side], object], clone: Clone | None = None
) -> list[tuple[Pair, tuple[object, object]]]:
    """run_both over independent scenarios, concurrently: each Pair, with what `inspect` read
    from bash's files, then python's, while they were still on disk."""
    scenarios = list(scenarios)
    clone = the_clone() if clone is None else clone

    def one(scenario):
        seen = []
        pair = run_both(scenario, clone, lambda ran: seen.extend((inspect(ran.bash), inspect(ran.py))))
        return pair, tuple(seen)

    with ThreadPoolExecutor(max_workers=CONCURRENT_SCENARIOS) as pool:
        return list(pool.map(one, scenarios))


@dataclass(frozen=True)
class Launched:
    """verify.py started on a scenario and not yet waited for: fds 1-2 are pipes, and it leads its own session."""

    proc: subprocess.Popen
    root: Path
    inputs: Path

    def finish(self) -> Outcome:
        """Drain both streams to EOF and reap; the outcome, normalised."""
        stdout, stderr = self.proc.communicate(timeout=HANG_GUARD_SECS)
        raw = Outcome(self.proc.returncode, stdout.decode("utf-8"), stderr.decode("utf-8"))
        return normalised(raw, self.root)

    def close(self):
        """SIGKILL it if it still runs, reap it and close its pipes, reading neither."""
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait()
        self.proc.stdout.close()
        self.proc.stderr.close()


def launch(
    scenario: Scenario, scratch: Path, side: str = "py", clone: Clone | None = None, stdin=subprocess.DEVNULL
) -> Launched:
    """Start one side on `scenario` as run_both would run it, under `scratch`, which the caller owns.

    `stdin` is verify's stdin: /dev/null unless the caller gives a file or fd.
    """
    clone = the_clone() if clone is None else clone
    overrides = _set_up(scenario, scratch)
    root = scratch / side
    cwd = _cwd(clone, scenario)
    proc = subprocess.Popen(
        _command(side, clone, cwd, scenario.argv),
        cwd=cwd,
        env=scenario_env(root, overrides),
        stdin=stdin,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    )
    return Launched(proc, root, scratch / "inputs")


@dataclass(frozen=True)
class Handshake:
    """What a stub blocked on its FIFO knob wrote: its pid, session and process group."""

    pid: int
    sid: int
    pgid: int


def open_fifo(path: Path) -> int:
    """Make a FIFO at `path`; a non-blocking read end of it, which the caller closes.

    Holding the read end lets a stub's write open without blocking. A stub
    then blocks reopening the FIFO to read until something writes to it.
    """
    os.mkfifo(path)
    return os.open(path, os.O_RDONLY | os.O_NONBLOCK)


def await_readable(fd: int, what: str, also: int | None = None):
    """Block until `fd` is readable; fail if `also` (a pidfd) becomes readable first, or after the hang guard."""
    poller = select.poll()
    poller.register(fd, select.POLLIN)
    if also is not None:
        poller.register(also, select.POLLIN)
    ready = dict(poller.poll(HANG_GUARD_SECS * 1000))
    if fd not in ready:
        raise AssertionError(f"{what}: {'the run ended first' if ready else 'hang guard expired'}")


def await_stderr_line(launched: Launched, prefix: str) -> str:
    """The first line of `launched`'s stderr that starts with `prefix`, read as it streams; fails if
    verify's stderr ends first, or after the hang guard. What this reads is not in finish()'s outcome."""
    fd = launched.proc.stderr.fileno()
    read = b""
    while True:
        complete = read.decode("utf-8", errors="replace").split("\n")[:-1]
        found = next((line for line in complete if line.startswith(prefix)), None)
        if found is not None:
            return found
        await_readable(fd, f"a stderr line starting {prefix!r}")
        chunk = os.read(fd, 65536)
        if not chunk:
            raise AssertionError(f"verify's stderr ended before a line starting {prefix!r}:\n{read.decode()}")
        read += chunk


def await_handshake(reader: int, launched: Launched, what: str) -> Handshake:
    """The handshake a stub writes to the FIFO `reader` reads; fails if `launched` ends first."""
    verify = os.pidfd_open(launched.proc.pid)
    try:
        await_readable(reader, what, also=verify)
    finally:
        os.close(verify)
    return Handshake(*map(int, os.read(reader, 4096).split()))


def proc_stat(pid: int) -> tuple[str, int, int, int] | None:
    """(state, ppid, pgrp, session) from /proc/<pid>/stat; None once it is gone.

    The fields are read past comm's last `)`, since comm may hold one.
    """
    try:
        stat = Path("/proc", str(pid), "stat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    state, ppid, pgrp, session = stat[stat.rindex(")") + 2:].split()[:4]
    return state, int(ppid), int(pgrp), int(session)


def session_members(sid: int) -> list[int]:
    """The live (not zombie) pids whose session is `sid`."""
    members = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        stat = proc_stat(int(entry))
        if stat is not None and stat[3] == sid and stat[0] != "Z":
            members.append(int(entry))
    return members


def child_of(ancestor: int, pid: int) -> int:
    """The child of `ancestor` that `pid` descends from (or is)."""
    while True:
        stat = proc_stat(pid)
        if stat is None or stat[1] in (0, 1):
            raise AssertionError(f"premise: {pid} descends from {ancestor}")
        if stat[1] == ancestor:
            return pid
        pid = stat[1]


def kill_pids(pids):
    """SIGKILL each pid; one already gone is skipped."""
    for pid in pids:
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.kill(pid, signal.SIGKILL)


@contextlib.contextmanager
def hold_slot(lock: Path) -> Iterator[subprocess.Popen]:
    """A contender `bash scripts/lib_test_semaphore.sh --hold`, of the real tree, holding `lock`'s one slot.

    Entered once the contender prints `held`; it is SIGKILLed on exit.
    """
    env = base_env(DF_VERIFY_ROLE="task", REIFY_TEST_SEMAPHORE_LOCK=str(lock))
    contender = subprocess.Popen(
        ["bash", str(REPO_ROOT / SEMAPHORE_LIB), "--hold"],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    try:
        if contender.stdout.readline() != b"held\n":
            raise AssertionError(f"premise: the contender holds {lock}")
        yield contender
    finally:
        contender.kill()
        contender.wait()
        contender.stdin.close()
        contender.stdout.close()


def plant_release_artifacts(clone: Clone | None = None):
    """Create, empty, each release artifact a plan asserts after its (stubbed) pre-build; clone.reset() removes them."""
    clone = the_clone() if clone is None else clone
    for path in RELEASE_ARTIFACTS:
        (clone.root / path).parent.mkdir(parents=True, exist_ok=True)
        (clone.root / path).touch()


def run_many_py(
    scenarios, inspect: Callable[[Side], object], clone: Clone | None = None, merged: bool = False
) -> list[tuple[Side, object]]:
    """run_py over independent scenarios, concurrently: each Side, with what `inspect` read
    from its files while they were still on disk; `merged` as run_py's."""
    scenarios = list(scenarios)
    clone = the_clone() if clone is None else clone

    def one(scenario):
        seen = []
        side = run_py(scenario, clone, lambda ran: seen.append(inspect(ran)), merged)
        return side, seen[0]

    with ThreadPoolExecutor(max_workers=CONCURRENT_SCENARIOS) as pool:
        return list(pool.map(one, scenarios))


_PID = re.compile(r"\bpid=[0-9]+")
_EVENT_ROW = re.compile(r"^[0-9]+ [0-9]+ (ACQUIRE|RELEASE)\b", re.MULTILINE)
_TEMP_NAMES = (
    (re.compile(r"reify-nextest-occt\.[A-Za-z0-9_]+"), "reify-nextest-occt.<tmp>"),
    (re.compile(r"reify-verify-journal\.[A-Za-z0-9_]+"), "reify-verify-journal.<tmp>"),
)
_ISO_TIME = re.compile(r"\b[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:?[0-9]{2})?")
_EPOCH = re.compile(r"\b1[0-9]{9}(?:[0-9]{9}|\.[0-9]+)?\b")
_SLOT_WAIT = re.compile(r"(acquired test slot \(slot [0-9]+/[0-9]+\) after )[0-9]+s")


def normalise_text(text: str, root: Path | None = None) -> str:
    """`text` with pids, `root`, generated temp names, timestamps and slot waits replaced by placeholders."""
    if root is not None:
        text = text.replace(str(root), "<scratch>")
    text = _PID.sub("pid=<pid>", text)
    text = _EVENT_ROW.sub(lambda m: f"<ns> <pid> {m.group(1)}", text)
    for pattern, placeholder in _TEMP_NAMES:
        text = pattern.sub(placeholder, text)
    text = _ISO_TIME.sub("<iso-time>", text)
    text = _SLOT_WAIT.sub(r"\g<1><secs>s", text)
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


def _stub_body(label: str, key: str) -> str:
    """A stub that logs, then exits as its STUB_<key>_* knobs say.

    STUB_LOG: append `<label> <argv>` to this file.
    STUB_ANNOUNCE: write `stub: <label> <argv>` to stderr.
    STUB_ENV_FILE / STUB_ENV_NAMES: append `<label> NAME=value` (or
    `<label> NAME unset`) for each name.
    STUB_<key>_EXEC: exec this program with the stub's argv, before the
    knobs below.
    STUB_<key>_STDIN_FILE: read one line of stdin, then append `<label>
    stdin=data` or `<label> stdin=eof` to this file.
    STUB_<key>_IGNORE_TERM: ignore SIGTERM from here on, so only a KILL ends a
    stub blocked below.
    STUB_<key>_FIFO: write `<pid> <sid> <pgid>` to this FIFO, then block
    reading a line back from it.
    STUB_<key>_SIGNAL: kill itself with this signal.
    STUB_<key>_RC: exit with this status (default 0).
    `key` is shell text, so a stub can compute it from its argv.
    """
    return (
        f"label={shlex.quote(label)}\n"
        f"key={key}\n"
        '[ -z "${STUB_LOG:-}" ] || printf \'%s %s\\n\' "$label" "$*" >> "$STUB_LOG"\n'
        '[ -z "${STUB_ANNOUNCE:-}" ] || printf \'stub: %s %s\\n\' "$label" "$*" >&2\n'
        'if [ -n "${STUB_ENV_FILE:-}" ]; then\n'
        "    for _name in ${STUB_ENV_NAMES:-}; do\n"
        '        if _value=$(printenv "$_name"); then\n'
        '            printf \'%s %s=%s\\n\' "$label" "$_name" "$_value" >> "$STUB_ENV_FILE"\n'
        "        else\n"
        '            printf \'%s %s unset\\n\' "$label" "$_name" >> "$STUB_ENV_FILE"\n'
        "        fi\n"
        "    done\n"
        "fi\n"
        'eval "_exec=\\${STUB_${key}_EXEC:-}"\n'
        '[ -z "$_exec" ] || exec "$_exec" "$@"\n'
        'eval "_stdin_file=\\${STUB_${key}_STDIN_FILE:-}"\n'
        'if [ -n "$_stdin_file" ]; then\n'
        "    if IFS= read -r _line; then _seen=data; else _seen=eof; fi\n"
        '    printf \'%s stdin=%s\\n\' "$label" "$_seen" >> "$_stdin_file"\n'
        "fi\n"
        'eval "_ignore_term=\\${STUB_${key}_IGNORE_TERM:-}"\n'
        "[ -z \"$_ignore_term\" ] || trap '' TERM\n"
        'eval "_fifo=\\${STUB_${key}_FIFO:-}"\n'
        'if [ -n "$_fifo" ]; then\n'
        "    set -- $(sed 's/^.*) //' /proc/$$/stat)\n"
        '    printf \'%s %s %s\\n\' "$$" "$4" "$3" > "$_fifo"\n'
        '    read -r _ < "$_fifo" || true\n'
        "fi\n"
        'eval "_signal=\\${STUB_${key}_SIGNAL:-}"\n'
        '[ -z "$_signal" ] || kill -s "$_signal" $$\n'
        'eval "exit \\${STUB_${key}_RC:-0}"\n'
    )


_CARGO_PROBE = 'if [ "${1:-}" = nextest ] && [ "${2:-}" = --version ]; then exit 0; fi\n'
_CARGO_KEY = "CARGO_$(printf '%s' \"${1:-}\" | tr 'a-z-' 'A-Z_')"


def _knob_word(text: str) -> str:
    return re.sub(r"[^A-Z0-9]", "_", text.upper())


def cargo_knob(subcommand: str, what: str = "RC") -> str:
    """The knob of the cargo stub's `subcommand` (RC, SIGNAL, FIFO, IGNORE_TERM, EXEC or STDIN_FILE)."""
    return f"STUB_CARGO_{_knob_word(subcommand)}_{what}"


def _tool_key(path: str) -> str:
    return f"TOOL_{_knob_word(Path(path).stem)}"


def tool_knob(path: str, what: str = "RC") -> str:
    """The knob of the overlay stub replacing the repo script `path` (RC, SIGNAL or FIFO)."""
    return f"STUB_{_tool_key(path)}_{what}"


def program_knob(program: str, what: str = "RC") -> str:
    """The knob of a STUB_PROGRAMS stub other than cargo, or of a write_program_stub stub (RC, SIGNAL or FIFO)."""
    return f"STUB_{_knob_word(program)}_{what}"


def write_program_stub(path: Path, program: str):
    """A stub at `path`, labelled by its file name and driven by program_knob(program, ...)."""
    write_stub(path, _stub_body(path.name, _knob_word(program)))


@dataclass(frozen=True)
class StubFarm:
    """A PATH directory of STUB_PROGRAMS stubs, and a HOME holding no ~/.cargo/env."""

    bin: Path
    home: Path

    @property
    def env(self) -> dict[str, str]:
        return {"PATH": os.pathsep.join((str(self.bin), *map(str, SYSTEM_BIN_DIRS))), "HOME": str(self.home)}

    @classmethod
    def build(cls, dest: Path) -> "StubFarm":
        farm = cls(dest / "bin", dest / "home")
        farm.bin.mkdir(parents=True)
        farm.home.mkdir()
        write_stub(farm.bin / "cargo", _CARGO_PROBE + _stub_body("cargo", _CARGO_KEY))
        for program in STUB_PROGRAMS[1:]:
            write_stub(farm.bin / program, _stub_body(program, _knob_word(program)))
        return farm


_FARM_SCRATCH = None
_FARM = None


def the_farm() -> StubFarm:
    """The process's one stub farm, built on first use."""
    global _FARM_SCRATCH, _FARM
    if _FARM is None:
        _FARM_SCRATCH = tempfile.TemporaryDirectory(prefix="executor-stub-farm-")
        _FARM = StubFarm.build(Path(_FARM_SCRATCH.name))
    return _FARM


def discard_farm():
    global _FARM_SCRATCH, _FARM
    if _FARM_SCRATCH is not None:
        _FARM_SCRATCH.cleanup()
    _FARM_SCRATCH = None
    _FARM = None


def stubbed(label: str, *argv: str, setup: Setup | None = None, cwd: str | None = None, **env: str | None) -> Scenario:
    """A scenario run on the stub farm, `env` over the farm's PATH and HOME."""
    return Scenario(label, argv, env={**the_farm().env, **env}, setup=setup, cwd=cwd)


def json_plan(scenario: Scenario, clone: Clone | None = None) -> list[dict]:
    """verify.py's --print-plan=json records for `scenario`, planned as run_py would run it."""
    side = run_py(replace(scenario, argv=(*scenario.argv, "--print-plan=json")), clone)
    if side.outcome.returncode != 0:
        raise AssertionError(f"premise: {scenario.label} plans\n{side.outcome.stderr}")
    return [json.loads(line) for line in side.outcome.stdout.splitlines()]


def plan_steps(records: list[dict]) -> list[dict]:
    return [record for record in records if record["record"] == "step"]


def executed_steps(records: list[dict]) -> list[dict]:
    """The steps the executor echoes and runs through bash: those whose `executes` is `render`, in plan order."""
    return [step for step in plan_steps(records) if step["executes"] == "render"]


def executed_renders(records: list[dict]) -> list[str]:
    """The render of each step the executor echoes and runs, in plan order."""
    return [step["render"] for step in executed_steps(records)]


def _script_paths(command) -> Iterator[str]:
    match command:
        case {"type": "Script", "path": str() as path}:
            yield path
        case dict():
            for value in command.values():
                yield from _script_paths(value)
        case list():
            for item in command:
                yield from _script_paths(item)


def _planning_input(path: str) -> bool:
    return path in PLANNING_INPUTS or _LIB_NAME.match(Path(path).name) is not None


def overlay_paths(records: list[dict]) -> set[str]:
    """Every repo script an executed step runs, and NODE_RUNNER, less the planning inputs."""
    named = {
        path
        for step in executed_steps(records)
        for path in _script_paths(step["command"])
    }
    return {path for path in named | {NODE_RUNNER} if not _planning_input(path)}


def apply_overlay(scenarios, clone: Clone | None = None) -> tuple[str, ...]:
    """Replace, in the clone, every overlay path of `scenarios`' plans by a stub; clone.reset() undoes it.

    Only a file that exists is replaced, since a guarded step tests its
    file's existence. Returns the replaced paths, sorted.
    """
    clone = the_clone() if clone is None else clone
    paths = set()
    for scenario in scenarios:
        paths |= overlay_paths(json_plan(scenario, clone))
    replaced = sorted(path for path in paths if (clone.root / path).is_file())
    for path in replaced:
        write_stub(clone.root / path, _stub_body(path, _tool_key(path)))
    return tuple(replaced)


def last_line(text: str) -> str:
    lines = text.splitlines()
    return lines[-1] if lines else ""


D8_FORBIDDEN = (
    re.compile(r"^FAILED "),
    re.compile(r" FAILED$"),
    re.compile(r"^error: could not find"),
    re.compile(r"^flock:"),
    re.compile(r"tree-sitter generate"),
)


def forbidden_lines(outcome: Outcome) -> list[str]:
    """The lines of either stream matching one of PRD D8's forbidden patterns."""
    lines = (*outcome.stdout.splitlines(), *outcome.stderr.splitlines())
    return [line for line in lines if any(pattern.search(line) for pattern in D8_FORBIDDEN)]


STILL_FAILING = ("tests::probe_fail_three", "tests::probe_fail_two")
NOW_PASSES = "tests::probe_now_passes"
RECORDED = (STILL_FAILING[1], NOW_PASSES, STILL_FAILING[0])
CONFIRM_SUMMARY = "     Summary [   0.031s] 3 tests run: 1 passed, 2 failed, 0 skipped"
_FAILING_CASE = """        <testcase name="{name}" classname="junitprobe" timestamp="2026-09-18T06:40:07.302+01:00" time="0.011">
            <failure message="thread &apos;{name}&apos; (3375278) panicked at src/lib.rs:8:29" type="test failure with exit code 101">deliberate probe failure</failure>
            <system-out>
running 1 test
test {name} ... FAILED

failures:
    {name}

</system-out>
        </testcase>
"""
TWO_FAILURES_JUNIT = (
    '<?xml version="1.0" encoding="UTF-8"?>\n'
    '<testsuites name="nextest-run" tests="3" failures="2" errors="0" '
    'uuid="00000000-0000-0000-0000-000000000001" timestamp="2026-09-18T06:40:07.301+01:00" time="0.031">\n'
    '    <testsuite name="junitprobe" tests="3" disabled="0" errors="0" failures="2">\n'
    + _FAILING_CASE.format(name=STILL_FAILING[1])
    + f'        <testcase name="{NOW_PASSES}" classname="junitprobe" '
    'timestamp="2026-09-18T06:40:07.302+01:00" time="0.010">\n'
    "        </testcase>\n"
    + _FAILING_CASE.format(name=STILL_FAILING[0])
    + "    </testsuite>\n</testsuites>\n"
)


def nextest_reports_two_failures(inputs: Path) -> dict[str, str]:
    """A setup making the farm's `cargo nextest run` print per-test and Summary lines on both
    streams, plant TWO_FAILURES_JUNIT at REIFY_VERIFY_CONFIRM_JUNIT, and exit 100."""
    report = inputs / "two-failures.xml"
    report.write_text(TWO_FAILURES_JUNIT, encoding="utf-8")
    lines = (
        f"        PASS [   0.010s] junitprobe {NOW_PASSES}",
        *(f"        FAIL [   0.011s] junitprobe {name}" for name in STILL_FAILING),
        CONFIRM_SUMMARY,
    )
    printed = "".join(f"printf '%s\\n' {shlex.quote(line)}\nprintf '%s\\n' {shlex.quote(line)} >&2\n" for line in lines)
    stub = inputs / "nextest-run"
    write_stub(
        stub,
        printed
        + 'mkdir -p "$(dirname "$REIFY_VERIFY_CONFIRM_JUNIT")"\n'
        + f'cp {shlex.quote(str(report))} "$REIFY_VERIFY_CONFIRM_JUNIT"\n'
        + "exit 100\n",
    )
    return {cargo_knob("nextest", "EXEC"): str(stub)}


def head_tree(clone: Clone | None = None) -> str:
    """`git rev-parse HEAD:` in the clone: the tree a confirm run pins its manifest to."""
    return (the_clone() if clone is None else clone).git("rev-parse", "HEAD:")


def confirm_state(manifest: tuple[str, ...] | None = RECORDED, tree_oid: str | None = None) -> Setup:
    """The setup of a --confirm-failed run: nextest_reports_two_failures, and unless `manifest` is
    None a recorded debug manifest of its ids whose sidecar pins `tree_oid` (default: head_tree())."""

    def setup(inputs: Path) -> dict[str, str]:
        env = nextest_reports_two_failures(inputs)
        if manifest is None:
            return env
        recorded = inputs / "recorded-debug.txt"
        recorded.write_text("".join(f"{name}\n" for name in manifest), encoding="utf-8")
        sidecar = inputs / "recorded-debug.json"
        stamp = {"tree_oid": tree_oid or head_tree(), "profiles": "debug", "timestamp": "2026-09-18T00:00:00Z"}
        sidecar.write_text(json.dumps(stamp, separators=(",", ":")) + "\n", encoding="utf-8")
        return {**env, "REIFY_VERIFY_CONFIRM_MANIFEST_DEBUG": str(recorded), "REIFY_VERIFY_CONFIRM_SIDECAR_DEBUG": str(sidecar)}

    return setup
