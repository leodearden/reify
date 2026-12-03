#!/usr/bin/env python3
"""
test_verify_executor_contract.py — B6, the Python executor's contract (S18 ε, task 9101;
PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md §5 B6, D10).

Every check drives a subprocess seam only: `bash scripts/lib_test_semaphore.sh`
and `python3 -I -B scripts/verify.py`. This module never imports reify_verify.
Readiness is always a blocking pipe read, never a sleep; a watchdog kills a
child that outlives HANG_GUARD_SECS so a broken arm fails instead of hanging.
The executor's cases run verify.py in executor_harness's shared clone, on its
stub farm, so every executed step is a stub.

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
from dataclasses import dataclass
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from executor_harness import (  # noqa: E402
    EXECUTED_KINDS,
    apply_overlay,
    cargo_knob,
    discard_farm,
    executed_renders,
    forbidden_lines,
    json_plan,
    last_line,
    plan_steps,
    run_many_py,
    stubbed,
    tool_knob,
)
from scope_record_harness import discard_clone, the_clone  # noqa: E402
from verify_ledger_env import hermetic_env  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]
SEMAPHORE_LIB = REPO_ROOT / "scripts" / "lib_test_semaphore.sh"
HANG_GUARD_SECS = 300
BASH = shutil.which("bash") or "/bin/bash"
TYPECHECK_ALL = ("typecheck", "--scope", "all")
EMPTY_PLAN = ("typecheck", "--scope", "staged")
FAILING_TOOL = "scripts/check-manifold-deps.sh"
LAST_STEP_TOOL = "scripts/tree-sitter-freshness.sh check"
EVENT_LOG = "events.log"


def tearDownModule():
    discard_clone()
    discard_farm()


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
        self.assertEqual(proc.returncode, 75)
        self.assertEqual(proc.stdout, b"")


@dataclass(frozen=True)
class Seen:
    """What a run left on disk, read before its scratch dir is deleted."""

    stub_log: str
    env_record: str
    event_log: str
    bash_env_ran: bool
    generated_configs: tuple[str, ...]


def _read(path: Path) -> str:
    return path.read_text(encoding="utf-8") if path.exists() else ""


def _seen(side) -> Seen:
    return Seen(
        stub_log=_read(side.root / "stub.log"),
        env_record=_read(side.inputs / "env-record"),
        event_log=str(side.inputs / EVENT_LOG),
        bash_env_ran=(side.inputs / "bash-env-ran").exists(),
        generated_configs=tuple(sorted(p.name for p in (side.root / "tmp").glob("reify-nextest-occt.*"))),
    )


def _bash_env(inputs: Path):
    script = inputs / "bash-env.sh"
    script.write_text(f"touch {inputs / 'bash-env-ran'}\n", encoding="utf-8")
    return {"BASH_ENV": str(script)}


def _event_log(inputs: Path):
    return {
        "REIFY_VERIFY_EVENT_LOG": str(inputs / EVENT_LOG),
        "STUB_ENV_FILE": str(inputs / "env-record"),
        "STUB_ENV_NAMES": "REIFY_VERIFY_EVENT_LOG",
    }


class TestExecutorCore(unittest.TestCase):
    """verify.py executes a plan's CARGO and TOOL steps: echo, run, stop on the first failure (PRD D10)."""

    SCENARIOS = {
        "pass": stubbed("typecheck passes", *TYPECHECK_ALL, STUB_ANNOUNCE="1"),
        "cargo 124": stubbed("cargo check exits 124", *TYPECHECK_ALL, **{cargo_knob("check"): "124"}),
        "tool 7": stubbed("a TOOL step exits 7", *TYPECHECK_ALL, **{tool_knob(FAILING_TOOL): "7"}),
        "signal": stubbed("cargo check dies of SIGTERM", *TYPECHECK_ALL, **{cargo_knob("check", "SIGNAL"): "TERM"}),
        "bash env": stubbed("BASH_ENV set", *TYPECHECK_ALL, setup=_bash_env),
        "event log": stubbed("REIFY_VERIFY_EVENT_LOG set", *TYPECHECK_ALL, setup=_event_log),
        "empty": stubbed("an empty plan", *EMPTY_PLAN),
    }

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        cls.stubbed_paths = apply_overlay([cls.SCENARIOS["pass"]])
        records = json_plan(cls.SCENARIOS["pass"])
        cls.steps = [step for step in plan_steps(records) if step["kind"] in EXECUTED_KINDS]
        cls.renders = executed_renders(records)
        cls.cargo_check = next(step["render"] for step in cls.steps if step["kind"] == "cargo")
        cls.failing_tool = next(
            step["render"] for step in cls.steps if step["command"].get("path") == FAILING_TOOL
        )
        cls.empty_plan_steps = plan_steps(json_plan(cls.SCENARIOS["empty"]))
        runs = run_many_py(cls.SCENARIOS.values(), _seen)
        cls.runs = dict(zip(cls.SCENARIOS, runs))

    def outcome(self, name):
        return self.runs[name][0].outcome

    def seen(self, name) -> Seen:
        return self.runs[name][1]

    def stub_label(self, step) -> str | None:
        """The label the stub a step runs announces itself by; None for a step no stub replaces."""
        if step["kind"] == "cargo":
            return "cargo"
        path = step["command"].get("path")
        return path if path in self.stubbed_paths else None

    def test_a_passing_run_ends_with_all_checks_passed(self):
        outcome = self.outcome("pass")
        self.assertEqual(outcome.returncode, 0, outcome.stderr)
        self.assertEqual(
            last_line(outcome.stderr),
            "verify.sh: all checks passed (action=typecheck profile=debug scope=all).",
        )

    def test_each_executed_step_follows_its_echo(self):
        lines = self.outcome("pass").stderr.splitlines()
        echoes = [n for n, line in enumerate(lines) if line.startswith("verify.sh: + ")]
        self.assertEqual([lines[n] for n in echoes], [f"verify.sh: + {render}" for render in self.renders])
        for n, step in zip(echoes, self.steps):
            label = self.stub_label(step)
            if label is not None:
                self.assertTrue(lines[n + 1].startswith(f"stub: {label} "), (lines[n], lines[n + 1]))

    def test_a_failing_cargo_step_exits_with_its_status(self):
        outcome = self.outcome("cargo 124")
        self.assertEqual(outcome.returncode, 124, outcome.stderr)
        self.assertEqual(last_line(outcome.stderr), f"verify.sh: FAILED (exit 124): {self.cargo_check}")
        self.assertNotIn(LAST_STEP_TOOL, self.seen("cargo 124").stub_log)

    def test_a_failing_tool_step_exits_with_its_status(self):
        outcome = self.outcome("tool 7")
        self.assertEqual(outcome.returncode, 7, outcome.stderr)
        self.assertEqual(last_line(outcome.stderr), f"verify.sh: FAILED (exit 7): {self.failing_tool}")
        self.assertNotIn("cargo check", self.seen("tool 7").stub_log)

    def test_a_signal_killed_step_exits_128_plus_its_signal(self):
        outcome = self.outcome("signal")
        self.assertEqual(outcome.returncode, 143, outcome.stderr)
        self.assertEqual(
            outcome.stderr.splitlines()[-2:],
            ["Terminated", f"verify.sh: FAILED (exit 143): {self.cargo_check}"],
        )

    def test_bash_env_is_never_read(self):
        self.assertEqual(self.outcome("bash env").returncode, 0, self.outcome("bash env").stderr)
        self.assertFalse(self.seen("bash env").bash_env_ran)

    def test_a_step_inherits_the_event_log(self):
        self.assertEqual(self.outcome("event log").returncode, 0, self.outcome("event log").stderr)
        seen = self.seen("event log")
        self.assertIn(f"cargo REIFY_VERIFY_EVENT_LOG={seen.event_log}", seen.env_record.splitlines())

    def test_no_line_matches_a_d8_forbidden_pattern(self):
        for name in self.SCENARIOS:
            with self.subTest(scenario=name):
                self.assertEqual(forbidden_lines(self.outcome(name)), [])

    def test_no_generated_nextest_config_is_left(self):
        for name in self.SCENARIOS:
            with self.subTest(scenario=name):
                self.assertEqual(self.seen(name).generated_configs, ())

    def test_an_empty_plan_has_nothing_to_verify(self):
        self.assertEqual(self.empty_plan_steps, [], "premise: the plan is empty")
        outcome = self.outcome("empty")
        self.assertEqual(outcome.returncode, 0, outcome.stderr)
        self.assertEqual(
            last_line(outcome.stderr),
            "verify.sh: nothing to verify (action=typecheck scope=staged) — no commands in plan.",
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
