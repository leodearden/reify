"""teardown — every live process of the given sessions: TERM, a grace, then KILL (PRD D10 Teardown).

Each step and the node lane lead a session of their own (stepproc), so a
session holds everything one of them started, including the process groups
`timeout` makes for itself. tear_down finds each live member through
/proc/<pid>/stat's session field, signals every process group it finds with
TERM, all at once and in the order the sessions are given, then waits up to
REIFY_REAPER_GRACE_SECS, returning early once no member is left. Before KILL
it looks again, so a group made during the grace is caught too. A group that
is already gone, or one it may not signal, is skipped. Under
REIFY_PROC_REAPER_DISABLE=1 nothing is signalled.

Zombies are not members: they have exited and hold nothing. The clock and the
sleep are parameters, so a caller can drive the grace deterministically.
Importing this module signals nothing.
"""

import os
import re
import signal
import time
from collections.abc import Callable, Mapping, Sequence

from reify_verify import knobs

POLL_SECS = 0.05
_SECONDS = re.compile(r"[0-9]+(\.[0-9]*)?|\.[0-9]+", re.ASCII)


def grace_seconds(env: Mapping[str, str]) -> float:
    """REIFY_REAPER_GRACE_SECS as seconds; 0 for a value that is not a number, as bash's `sleep` then fails."""
    text = knobs.resolve(knobs.REAPER_GRACE_SECS, env).value
    return float(text) if _SECONDS.fullmatch(text) else 0.0


def process_groups(sessions: Sequence[int]) -> list[int]:
    """The process group of each live member of `sessions`, each group once, in `sessions` order."""
    wanted = set(sessions)
    found: dict[int, list[int]] = {sid: [] for sid in sessions}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        member = _session_and_group(entry)
        if member is not None and member[0] in wanted and member[1] not in found[member[0]]:
            found[member[0]].append(member[1])
    groups: list[int] = []
    for sid in sessions:
        groups.extend(group for group in found[sid] if group not in groups)
    return groups


def tear_down(
    sessions: Sequence[int],
    env: Mapping[str, str],
    clock: Callable[[], float] = time.monotonic,
    sleep: Callable[[float], None] = time.sleep,
) -> None:
    if not sessions or knobs.resolve(knobs.PROC_REAPER_DISABLE, env).value:
        return
    groups = process_groups(sessions)
    if not groups:
        return
    _signal(groups, signal.SIGTERM)
    deadline = clock() + grace_seconds(env)
    while process_groups(sessions):
        remaining = deadline - clock()
        if remaining <= 0:
            break
        sleep(min(POLL_SECS, remaining))
    _signal(process_groups(sessions), signal.SIGKILL)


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
