"""stepproc — one step's process, and the status and report bash gives its exit (PRD D10).

spawn starts a step as argv ["bash", "-c", render], with no shell options, so
the text runs as bash's `eval` of a plan line runs it. The env is the one it
is given and the cwd is the repo root. fds 0-2 are verify's own unless the
caller redirects one, and every other fd is closed. The step leads its own
session, so teardown can find everything it started. Under
REIFY_PROC_REAPER_DISABLE=1 it stays in verify's process group instead, as
bash's break-glass arm evals the line in the main shell, and so does a step
whose caller asks for that: the --confirm-failed runner, which tears nothing
down.

shell_status is bash's `$?` for a returncode: a signal death is 128+N.
signal_report is the line a non-interactive bash prints when a foreground
command dies of a signal it reports: the signal's description.
"""

import signal
import subprocess
from collections.abc import Mapping
from pathlib import Path

from reify_verify import knobs

SIGNALLED = 128
UNREPORTED_SIGNALS = frozenset({signal.SIGINT, signal.SIGPIPE})


def spawn(
    render: str,
    env: Mapping[str, str],
    repo_root: Path,
    stdin: int | None = None,
    own_session: bool = True,
) -> subprocess.Popen:
    return subprocess.Popen(
        ["bash", "-c", render],
        env=dict(env),
        cwd=repo_root,
        stdin=stdin,
        close_fds=True,
        start_new_session=own_session and not knobs.resolve(knobs.PROC_REAPER_DISABLE, env).value,
    )


def shell_status(returncode: int) -> int:
    return SIGNALLED - returncode if returncode < 0 else returncode


def signal_report(returncode: int) -> str | None:
    """bash's report of a step killed by a signal; None for an exit, SIGINT or SIGPIPE.

    For SIGTERM this is byte-identical to bash, which special-cases it. bash
    prefixes any other signal's description with its own script name, line
    number and the child's pid, which no port reproduces; the description
    alone is reported.
    """
    if returncode >= 0 or -returncode in UNREPORTED_SIGNALS:
        return None
    number = -returncode
    return signal.strsignal(number) or f"Unknown signal {number}"
