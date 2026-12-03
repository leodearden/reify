#!/usr/bin/env python3
"""
test_verify_executor_contract.py — B6, the Python executor's contract (S18 ε, task 9101;
PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md §5 B6, D10).

Every check drives a subprocess seam only: `bash scripts/lib_test_semaphore.sh`
and `python3 -I -B scripts/verify.py`. This module never imports reify_verify.
Readiness is always a blocking pipe read, never a sleep; a watchdog kills a
child that outlives HANG_GUARD_SECS so a broken arm fails instead of hanging.

run_all.sh discovers `test_*.sh` only; the gate runs this file through its
thin wrapper tests/infra/test_verify_executor_contract.sh.
"""

import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from verify_ledger_env import hermetic_env  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]
SEMAPHORE_LIB = REPO_ROOT / "scripts" / "lib_test_semaphore.sh"
HANG_GUARD_SECS = 300
BASH = shutil.which("bash") or "/bin/bash"


def base_env(**overrides):
    """hermetic_env() without any REIFY_* or DF_* key, then `overrides`."""
    env = {k: v for k, v in hermetic_env().items() if not k.startswith(("REIFY_", "DF_"))}
    env.update(overrides)
    return env


class Watched:
    """A child process with pipes on fds 0-2, killed if it outlives the hang guard."""

    def __init__(self, argv, env):
        self.proc = subprocess.Popen(
            argv,
            cwd=REPO_ROOT,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
        )
        self._result = None
        self._watchdog = threading.Timer(HANG_GUARD_SECS, self.kill)
        self._watchdog.daemon = True
        self._watchdog.start()

    def kill(self):
        if self.proc.poll() is None:
            self.proc.kill()

    def available_stderr(self):
        """What the child has written to stderr so far, read without blocking."""
        fd = self.proc.stderr.fileno()
        os.set_blocking(fd, False)
        chunks = []
        try:
            while True:
                chunk = os.read(fd, 65536)
                if not chunk:
                    break
                chunks.append(chunk)
        except BlockingIOError:
            pass
        finally:
            os.set_blocking(fd, True)
        return b"".join(chunks)

    def finish(self):
        """Close stdin, drain both streams to EOF, reap. Returns (rc, stdout, stderr); idempotent."""
        if self._result is None:
            self.proc.stdin.close()
            stdout = self.proc.stdout.read()
            stderr = self.proc.stderr.read()
            self._result = (self.proc.wait(), stdout, stderr)
            self._watchdog.cancel()
            self.proc.stdout.close()
            self.proc.stderr.close()
        return self._result


def event_rows(path, verb):
    """The pids of REIFY_SLOT_EVENT_LOG rows (`<ns> <pid> <VERB> [slot-N]`) with `verb`."""
    if not path.exists():
        return []
    rows = [line.split() for line in path.read_text(encoding="utf-8").splitlines()]
    return [int(fields[1]) for fields in rows if len(fields) >= 3 and fields[2] == verb]


class TestSemaphoreHolderArm(unittest.TestCase):
    """`lib_test_semaphore.sh --hold`: one `held` line once the slot is held; EOF on stdin releases."""

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.event_log = self.scratch / "slot-events.log"
        self.env = base_env(
            DF_VERIFY_ROLE="task",
            REIFY_TEST_SEMAPHORE_LOCK=str(self.scratch / "semaphore.lock"),
            REIFY_TEST_SEMAPHORE_WAIT="0",
            REIFY_SLOT_EVENT_LOG=str(self.event_log),
        )

    def hold(self):
        holder = Watched([BASH, str(SEMAPHORE_LIB), "--hold"], self.env)
        self.addCleanup(holder.finish)
        return holder

    def test_held_follows_the_acquired_line(self):
        holder = self.hold()
        self.assertEqual(holder.proc.stdout.readline(), b"held\n")
        self.assertIn(b"acquired test slot", holder.available_stderr())
        rc, rest, _ = holder.finish()
        self.assertEqual(rc, 0)
        self.assertEqual(rest, b"")

    def test_eof_on_stdin_releases(self):
        holder = self.hold()
        self.assertEqual(holder.proc.stdout.readline(), b"held\n")
        self.assertEqual(event_rows(self.event_log, "RELEASE"), [])
        rc, _, stderr = holder.finish()
        self.assertEqual(rc, 0, stderr)
        self.assertEqual(event_rows(self.event_log, "RELEASE"), [holder.proc.pid])

    def test_a_held_slot_refuses_with_tempfail(self):
        contender = self.hold()
        self.assertEqual(contender.proc.stdout.readline(), b"held\n")
        proc = subprocess.run(
            [BASH, str(SEMAPHORE_LIB), "--hold"],
            cwd=REPO_ROOT,
            env=self.env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=HANG_GUARD_SECS,
        )
        self.assertEqual(proc.returncode, 75, proc.stderr)
        self.assertEqual(proc.stdout, b"")


if __name__ == "__main__":
    unittest.main(verbosity=2)
