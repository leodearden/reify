"""bashcall — the gate's seams: the bash library functions and data files verify reads (PRD D1, D15).

Each seam is a typed record: a BashCall for a library function, a BashExport
for a variable a library exports, a DataFile for a data file, a SourcedFile
for a shell file sourced for what it exports, a ScriptCall for a repo script
run as a program. Each is a PlannerInput, whose repo_path names the file it
reads. Each module declares the constants it uses, and --print-gates
(PRD D15) collects them from the modules. run, ask,
read_export and source_delta each fork ONE `bash -c` per call; run_script
forks the script itself. Paths, the function name and its arguments travel as argv
and are never interpolated into the script text. A lib is sourced and called
under the nounset and pipefail a `$(...)` inherits from verify.sh's options.
ask reports a function that never ran as a NotCalled, never as a status.
stream is the one call whose output is not captured: fds 0-2 are verify's, and
it runs under verify.sh's own errexit, nounset and pipefail, as a function
verify.sh calls directly does. Its bash leads a session of its own, and a
TERM, INT or HUP verify receives while it runs is sent to that session, as
the signal would end a function running in verify.sh itself; the call then
reports an Interrupted.

A data file that cannot be read raises DataFileUnreadable whatever the cause.
Each reader turns that into its own conservative value and a stderr warning.
"""

import contextlib
import os
import re
import signal
import subprocess
from abc import ABC, abstractmethod
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from os.path import isfile
from pathlib import Path

from reify_verify import childproc
from reify_verify.childproc import CallResult

_VERIFY_LIB_OPTIONS = "set -uo pipefail; "
_CALLING_RECORD = "@@bashcall:calling@@"
_SOURCE_AND_CALL = (
    _VERIFY_LIB_OPTIONS
    + 'source "$1" || exit; '
    + 'builtin declare -F -- "$2" >/dev/null '
    + '|| { builtin printf "%s: not a function of %s\\n" "$2" "$1" >&2; exit 127; }; '
    + f'builtin printf "\\0{_CALLING_RECORD}\\0" >&2; shift; "$@"'
)
_STREAM_SOURCE_ASSIGN_AND_CALL = (
    "set -euo pipefail; "
    'source "$1" || exit; '
    'builtin declare -F -- "$2" >/dev/null '
    '|| { builtin printf "%s: not a function of %s\\n" "$2" "$1" >&2; exit 127; }; '
    '_bashcall_function="$2"; _bashcall_fd="$3"; _bashcall_count="$4"; shift 4; '
    'while [ "$_bashcall_count" -gt 0 ]; do '
    'builtin declare -g -- "$1"; shift; _bashcall_count=$((_bashcall_count - 1)); done; '
    f'builtin printf "{_CALLING_RECORD}" >&"$_bashcall_fd"; builtin exec {{_bashcall_fd}}>&-; '
    'set -- "$_bashcall_function" "$@"; builtin unset _bashcall_function _bashcall_fd _bashcall_count; '
    '"$@"'
)
_SHELL_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*", re.ASCII)
_SOURCE_AND_PRINT = _VERIFY_LIB_OPTIONS + 'source "$1" || exit; printenv -- "$2" || exit 0'
_ENV_AROUND_SOURCE_END = "@@source_delta:end@@"
_ENV_AROUND_SOURCE = (
    f'env -0 || exit; printf "\\0"; . "$1" >&2 || exit; env -0 || exit; printf "{_ENV_AROUND_SOURCE_END}\\0"'
)
_DROPPED_ENV = ("BASH_ENV", "ENV")
FORWARDED_SIGNALS = (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)


class PlannerInput(ABC):
    """A file the planner reads or runs directly; --print-gates lists each repo_path that is not None."""

    @property
    @abstractmethod
    def repo_path(self) -> str | None:
        """The file relative to the repo root, or None for a file outside the repo."""


@dataclass(frozen=True)
class BashCall(PlannerInput):
    """A function of a bash library, the library path relative to the repo root."""

    lib: str
    function: str

    @property
    def repo_path(self) -> str:
        return self.lib

    def __str__(self) -> str:
        return f"{self.lib}::{self.function}"


@dataclass(frozen=True)
class BashExport(PlannerInput):
    """A variable a bash library exports when sourced, the library path relative to the repo root."""

    lib: str
    name: str

    @property
    def repo_path(self) -> str:
        return self.lib

    def __str__(self) -> str:
        return f"{self.lib}::${self.name}"


@dataclass(frozen=True)
class DataFile(PlannerInput):
    """A data file a module reads, relative to the repo root."""

    path: str

    @property
    def repo_path(self) -> str:
        return self.path

    def is_file(self, repo_root: Path) -> bool:
        """bash's `[ -f ]`: a regular file, after symlinks; False whenever that cannot be told."""
        return isfile(repo_root / self.path)

    def read_text(self, repo_root: Path) -> str:
        """The file as UTF-8 text; any failure to read it raises DataFileUnreadable."""
        try:
            return (repo_root / self.path).read_text(encoding="utf-8")
        except (OSError, ValueError) as err:
            raise DataFileUnreadable(self, str(err)) from err


@dataclass(frozen=True)
class ScriptCall(PlannerInput):
    """A repo script run as a program, the path relative to the repo root."""

    path: str

    @property
    def repo_path(self) -> str:
        return self.path

    def __str__(self) -> str:
        return self.path


@dataclass(frozen=True)
class SourcedFile(PlannerInput):
    """A shell file sourced for the environment it exports, relative to $HOME."""

    home_relative: str

    @property
    def repo_path(self) -> None:
        """None: the file lives outside the repo, so it is never a --print-gates path."""
        return None

    def path(self, env: Mapping[str, str]) -> str:
        """bash's "$HOME/<file>"."""
        return f"{env.get('HOME', '')}/{self.home_relative}"

    def __str__(self) -> str:
        return f"$HOME/{self.home_relative}"


@dataclass(frozen=True)
class EnvDelta:
    """What sourcing a file changed in the exported environment."""

    assigned: tuple[tuple[str, str], ...]
    removed: tuple[str, ...]

    def applied_to(self, env: Mapping[str, str]) -> dict[str, str]:
        adopted = {name: value for name, value in env.items() if name not in self.removed}
        adopted.update(self.assigned)
        return adopted


@dataclass(frozen=True)
class NotCalled:
    """The function never ran: bash did not start, its lib did not finish sourcing, or the lib does not define it.

    `result` is the shell's status and stderr, never the function's answer.
    """

    result: CallResult


@dataclass(frozen=True)
class Interrupted:
    """verify received `signum` while a streamed call ran; its session was sent the signal, and its bash has exited."""

    signum: int


class DataFileUnreadable(Exception):
    def __init__(self, file: DataFile, reason: str):
        super().__init__(f"{file.path} is unreadable ({reason})")
        self.file = file


class BashCallError(Exception):
    """A seam's bash failed: it exited non-zero, or `reason` says what its output lacked."""

    def __init__(
        self, call: "BashCall | BashExport | SourcedFile", result: CallResult, reason: str | None = None
    ):
        summary = result.exit_summary(str(call))
        super().__init__(f"{summary}: {reason}" if reason else summary)
        self.call = call
        self.result = result


def run(call: BashCall, args: Sequence[str], repo_root: Path, env: Mapping[str, str]) -> CallResult:
    """The call's stdout and stderr lines; a non-zero exit raises BashCallError, as does a
    function that never ran.

    cwd is repo_root, as under verify.sh's `cd "$REPO_ROOT"`, and stderr is
    captured so the caller returns it in bash's stderr order.
    """
    answer = ask(call, args, repo_root, env)
    if isinstance(answer, NotCalled):
        raise BashCallError(call, answer.result, "the function never ran")
    if answer.returncode != 0:
        raise BashCallError(call, answer)
    return answer


def ask(call: BashCall, args: Sequence[str], repo_root: Path, env: Mapping[str, str]) -> CallResult | NotCalled:
    """The function's result, whatever its status: for a function whose exit status is its answer.

    Once the lib is sourced and defines the function, the shell writes a
    NUL-wrapped record to stderr and calls it. Without that record the
    function never ran, which is a NotCalled, so a returned CallResult's
    status is the function's own. The record is removed, so the stderr is
    the lib's and the function's, byte for byte. A lib that redirects the
    shell's stderr while it loads, or defines a function named `builtin`,
    loses the record: its function reads as a NotCalled even when it ran.
    """
    result = childproc.run(
        ["bash", "-c", _SOURCE_AND_CALL, "bashcall", str(repo_root / call.lib), call.function, *args],
        repo_root,
        _seam_env(env),
    )
    before, calling, after = result.stderr.partition(f"\0{_CALLING_RECORD}\0")
    if not calling:
        return NotCalled(result)
    return CallResult(result.returncode, result.stdout, before + after)


def stream(
    call: BashCall,
    params: Mapping[str, str],
    args: Sequence[str],
    repo_root: Path,
    env: Mapping[str, str],
) -> int | NotCalled | Interrupted:
    """The function's returncode, its stdin, stdout and stderr verify's own, so its lines stream live.

    After the lib is sourced, each of `params` is assigned as a global, so a
    lib's own load-time assignment cannot shadow it; names must be shell
    identifiers and values travel as argv. The calling record goes to a pipe
    of its own, closed before the call, so a function that never ran is still
    a NotCalled, whose result carries the shell's status and no output. A
    TERM, INT or HUP verify receives meanwhile ends the call as an
    Interrupted, whether or not the function had started; verify's own
    handlers are back once it returns.
    """
    bad = [name for name in params if not _SHELL_NAME.fullmatch(name)]
    if bad:
        raise ValueError(f"{call}: not shell identifiers: {', '.join(bad)}")
    record_read, record_write = os.pipe()
    argv = [
        "bash", "-c", _STREAM_SOURCE_ASSIGN_AND_CALL, "bashcall",
        str(repo_root / call.lib), call.function, str(record_write), str(len(params)),
        *(f"{name}={value}" for name, value in params.items()),
        *args,
    ]
    try:
        with _forwarding() as forwarder:
            try:
                proc = subprocess.Popen(
                    argv, cwd=repo_root, env=_seam_env(env), pass_fds=(record_write,), start_new_session=True
                )
            except OSError as err:
                os.close(record_write)
                return NotCalled(childproc.CallResult(childproc.NOT_FOUND, "", f"cannot run bash: {err}\n"))
            os.close(record_write)
            forwarder.attach(proc.pid)
            status = proc.wait()
        with os.fdopen(record_read, "rb", closefd=False) as record:
            called = record.read() == _CALLING_RECORD.encode("ascii")
    finally:
        os.close(record_read)
    if forwarder.received is not None:
        return Interrupted(forwarder.received)
    return status if called else NotCalled(childproc.CallResult(status, "", ""))


class _Forwarder:
    """The handler that sends each FORWARDED_SIGNALS signal verify receives to the session of the attached pid.

    A signal that arrives before a session is attached is sent once one is.
    """

    def __init__(self):
        self.received: int | None = None
        self._session: int | None = None

    def __call__(self, signum: int, _frame) -> None:
        if self.received is None:
            self.received = signum
        self._send(signum)

    def attach(self, session: int) -> None:
        self._session = session
        if self.received is not None:
            self._send(self.received)

    def _send(self, signum: int) -> None:
        if self._session is not None:
            with contextlib.suppress(ProcessLookupError, PermissionError):
                os.killpg(self._session, signum)


@contextlib.contextmanager
def _forwarding():
    """A _Forwarder installed for FORWARDED_SIGNALS; the previous handlers come back on exit."""
    forwarder = _Forwarder()
    previous = {signum: signal.signal(signum, forwarder) for signum in FORWARDED_SIGNALS}
    try:
        yield forwarder
    finally:
        for signum, handler in previous.items():
            signal.signal(signum, handler)


def run_script(call: ScriptCall, args: Sequence[str], repo_root: Path, env: Mapping[str, str]) -> CallResult:
    """The script's result, whatever its status: what a non-zero status means is the caller's.

    cwd is repo_root and stderr is captured, as for run.
    """
    return childproc.run([str(repo_root / call.path), *args], repo_root, _seam_env(env))


def read_export(export: BashExport, repo_root: Path, env: Mapping[str, str]) -> str:
    """The value `export.lib` exports as `export.name` when sourced under `env`, "" when it exports none.

    bash's `${NAME:-}` reads an unset variable as empty, so this does too. A
    failed `source` raises BashCallError.
    """
    result = childproc.run(
        ["bash", "-c", _SOURCE_AND_PRINT, "bashcall", str(repo_root / export.lib), export.name],
        repo_root,
        _seam_env(env),
    )
    if result.returncode != 0:
        raise BashCallError(export, result)
    return result.stdout.removesuffix("\n")


def source_delta(file: SourcedFile, repo_root: Path, env: Mapping[str, str]) -> EnvDelta:
    """Every exported name `file` sets, changes or removes when sourced under `env`.

    One fork prints `env -0` before and after the `.`, split by an empty NUL
    record (no NAME=VALUE record is empty), then an end record. The file's own
    stdout goes to stderr, so it cannot fuse into a record. A failed `.`
    raises BashCallError, as does output without the end record: a file that
    ends the shell would otherwise read as removing every name. The end
    record, a builtin's output, also keeps bash from exec'ing the last `env`,
    which would lower its SHLVL into the delta.
    """
    result = childproc.run(
        ["bash", "-c", _ENV_AROUND_SOURCE, "bashcall", file.path(env)],
        repo_root,
        _seam_env(env),
    )
    if result.returncode != 0:
        raise BashCallError(file, result)
    body, ended, rest = result.stdout.rpartition(f"\0{_ENV_AROUND_SOURCE_END}\0")
    if not ended or rest:
        raise BashCallError(file, result, "the shell ended before the environment after the source was printed")
    records = f"{body}\0".split("\0")
    boundary = records.index("")
    before = _environ(records[:boundary])
    after = _environ(records[boundary + 1:])
    return EnvDelta(
        assigned=tuple((name, value) for name, value in after.items() if before.get(name) != value),
        removed=tuple(name for name in before if name not in after),
    )


def _environ(records: list[str]) -> dict[str, str]:
    return {name: value for name, _, value in (record.partition("=") for record in records if record)}


def _seam_env(env: Mapping[str, str]) -> dict[str, str]:
    """`env` without the names that make a non-interactive bash source a file first."""
    return {name: value for name, value in env.items() if name not in _DROPPED_ENV}
