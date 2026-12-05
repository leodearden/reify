"""holder — the test-run slot, held for verify by `lib_test_semaphore.sh --hold` in a process of its own (PRD D10 SENTINEL).

No slot logic lives here (S19 Q1): the lib acquires, records and releases.
spawn starts `bash <lib> --hold --admission-exempt <0|1>` as the leader of its
own session, so a signal aimed at verify's process group never reaches it. Its
stdin and stdout are pipes whose verify ends no child inherits; its stderr is
verify's, so the lib's lines and clock markers stream unchanged. It runs under
the env it is given, the plan's step env (which lacks BASH_ENV and ENV), with
the repo root as cwd.

The lib prints exactly one `held` line once the slot is held, and releases
when its stdin reaches EOF, so a holder whose verify dies still releases.
Importing this module starts nothing.
"""

import os
import signal
import subprocess
from collections.abc import Mapping
from pathlib import Path

from reify_verify import stepproc
from reify_verify.bashcall import ScriptCall

HOLDER = ScriptCall("scripts/lib_test_semaphore.sh")
HELD = b"held\n"
EXITED_WITHOUT_HOLDING = 1


class Holder:
    """One running `--hold` arm: not yet held, held, or done."""

    def __init__(self, proc: subprocess.Popen):
        self._proc = proc
        self._held = False

    @classmethod
    def spawn(cls, exempt: bool, env: Mapping[str, str], repo_root: Path) -> "Holder":
        proc = subprocess.Popen(
            ["bash", str(repo_root / HOLDER.path), "--hold", "--admission-exempt", "1" if exempt else "0"],
            env=dict(env),
            cwd=repo_root,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            close_fds=True,
            start_new_session=True,
        )
        return cls(proc)

    def acquired(self) -> int:
        """0 once the holder prints `held`; else, at EOF, the status it exited with.

        A holder that exits 0 without printing `held` broke the lib's
        protocol and holds nothing, so that status reads as 1.
        """
        if self._proc.stdout.readline() == HELD:
            self._held = True
            return 0
        status = stepproc.shell_status(self._proc.wait())
        self._close_pipes()
        return status or EXITED_WITHOUT_HOLDING

    def release(self):
        """Close its stdin, which releases the slot, and wait for it to exit."""
        self._close_pipes()
        self._proc.wait()
        self._held = False

    def abandon(self):
        """TERM a holder that has not printed `held`, and its session, and wait.

        One still blocked in slot_acquire never reads its stdin, so closing
        that alone would never end it.
        """
        if self._proc.poll() is None:
            try:
                os.killpg(self._proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        self._close_pipes()
        self._proc.wait()

    def finish(self):
        """Release a held slot, or abandon a holder still acquiring: the one call every way out makes."""
        if self._held:
            self.release()
        else:
            self.abandon()

    def _close_pipes(self):
        for pipe in (self._proc.stdin, self._proc.stdout):
            if not pipe.closed:
                pipe.close()
