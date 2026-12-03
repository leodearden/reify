"""teardown — every live process of the given sessions: TERM, a grace, then KILL (PRD D10 Teardown).

Each step and the node lane lead a session of their own (stepproc), so a
session holds everything one of them started, including the process groups
`timeout` makes for itself. tear_down finds each live member through
/proc/<pid>/stat's session field, signals every process group it finds with
TERM, all at once and in the order the sessions are given, then waits up to
REIFY_REAPER_GRACE_SECS, returning early once every member it signalled is
gone. The grace re-reads only those members' own stat files, since a scan of
all of /proc costs far more than a poll interval on a busy host. Before KILL
it scans all of /proc again, so a group made during the grace is caught too.
A group that is already gone, or one it may not signal, is skipped. Under
REIFY_PROC_REAPER_DISABLE=1 nothing is signalled.

Zombies are not members: they have exited and hold nothing. Importing this
module signals nothing.
"""

import os
import re
import signal
import time
from collections.abc import Mapping, Sequence

from reify_verify import knobs

POLL_SECS = 0.05
_SECONDS = re.compile(r"[0-9]+(\.[0-9]*)?|\.[0-9]+", re.ASCII)


def grace_seconds(env: Mapping[str, str]) -> float:
    """REIFY_REAPER_GRACE_SECS as seconds; 0 for a value that is not a number, as bash's `sleep` then fails."""
    text = knobs.resolve(knobs.REAPER_GRACE_SECS, env).value
    return float(text) if _SECONDS.fullmatch(text) else 0.0


def process_groups(sessions: Sequence[int]) -> list[int]:
    """The process group of each live member of `sessions`, each group once, in `sessions` order."""
    return _groups(_members(sessions), sessions)


def tear_down(sessions: Sequence[int], env: Mapping[str, str]) -> None:
    if not sessions or knobs.resolve(knobs.PROC_REAPER_DISABLE, env).value:
        return
    members = _members(sessions)
    if not members:
        return
    _signal(_groups(members, sessions), signal.SIGTERM)
    deadline = time.monotonic() + grace_seconds(env)
    while _any_still_member(members, sessions):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        time.sleep(min(POLL_SECS, remaining))
    _signal(process_groups(sessions), signal.SIGKILL)


def _members(sessions: Sequence[int]) -> dict[int, tuple[int, int]]:
    """Each live member of `sessions`, found by scanning /proc: its pid, mapped to (session, process group)."""
    wanted = set(sessions)
    found: dict[int, tuple[int, int]] = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        member = _session_and_group(entry)
        if member is not None and member[0] in wanted:
            found[int(entry)] = member
    return found


def _groups(members: Mapping[int, tuple[int, int]], sessions: Sequence[int]) -> list[int]:
    """The members' process groups, each once, in `sessions` order."""
    groups: list[int] = []
    for sid in sessions:
        groups.extend(
            group for session, group in members.values() if session == sid and group not in groups
        )
    return groups


def _any_still_member(members: Mapping[int, tuple[int, int]], sessions: Sequence[int]) -> bool:
    """Whether any of `members` is still alive in one of `sessions`; reads only the members' own stat files."""
    wanted = set(sessions)
    for pid in members:
        member = _session_and_group(str(pid))
        if member is not None and member[0] in wanted:
            return True
    return False


def _session_and_group(pid: str) -> tuple[int, int] | None:
    """(session, process group) of a live process; None for a zombie or a process already gone.

    The fields after comm are read past its last `)`, since comm may hold one.
    """
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8", errors="replace") as stat:
            text = stat.read()
    except OSError:
        return None
    fields = text[text.rfind(")") + 2:].split()
    if len(fields) < 4 or fields[0] == "Z":
        return None
    return int(fields[3]), int(fields[2])


def _signal(groups: Sequence[int], signum: int) -> None:
    for group in groups:
        try:
            os.killpg(group, signum)
        except (ProcessLookupError, PermissionError):
            pass
