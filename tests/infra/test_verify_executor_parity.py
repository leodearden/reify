#!/usr/bin/env python3
"""
test_verify_executor_parity.py — B2, the Python executor against bash's, execution half
(S18 ε, task 9101; PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md §5 B2, D10).

Every check runs one scenario through `bash scripts/verify.sh` and
`/usr/bin/python3 -I -B scripts/verify.py` in a shared clone of the tree under
test (executor_harness), and compares exit code, stdout and stderr byte for
byte once both are normalised. Independent scenarios run concurrently. This
module never imports reify_verify.

run_all.sh discovers `test_*.sh` only; the gate runs this file through its
thin wrapper tests/infra/test_verify_executor_parity.sh.
"""

import dataclasses
import os
import signal
import sys
import tempfile
import unittest
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from executor_harness import (  # noqa: E402
    HANG_GUARD_SECS,
    SIDES,
    ExpectedDivergence,
    Scenario,
    apply_overlay,
    await_handshake,
    cargo_knob,
    check_divergence,
    compare,
    discard_farm,
    hold_slot,
    kill_pids,
    last_line,
    launch,
    open_fifo,
    program_knob,
    run_both,
    run_many,
    session_members,
    stubbed,
    tool_knob,
)
from proc_strays import kill_strays  # noqa: E402
from scope_record_harness import Outcome, discard_clone, the_clone  # noqa: E402

ROLES = (None, "merge", "offline", "background")
TYPECHECK_ALL = ("typecheck", "--scope", "all")
TEST_ALL = ("test", "--scope", "all")
LINT_ALL = ("lint", "--scope", "all")
MERGE_ALL = ("all", "--scope", "all", "--profile", "both")


def tearDownModule():
    discard_clone()
    discard_farm()


def _pressure_file(avg10: str):
    """A setup writing a /proc/pressure/cpu-shaped file whose `some` avg10 is `avg10`."""

    def setup(inputs: Path):
        pressure = inputs / "cpu-pressure"
        pressure.write_text(
            f"some avg10={avg10} avg60={avg10} avg300={avg10} total=1\n"
            "full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
            encoding="utf-8",
        )
        return {"REIFY_PSI_GATE_PROC_PATH": str(pressure), "REIFY_COMPILE_GATE_PROC_PATH": str(pressure)}

    return setup


def _missing_pressure(inputs: Path):
    missing = str(inputs / "no-such-pressure-file")
    return {"REIFY_PSI_GATE_PROC_PATH": missing, "REIFY_COMPILE_GATE_PROC_PATH": missing}


def assert_pairs(case: unittest.TestCase, runs, cases):
    """Each pair's bash side exits as its case expects, and both sides compare equal."""
    for (scenario, pair), (_, bash_exit) in zip(runs, cases):
        with case.subTest(scenario=scenario.label):
            case.assertEqual(
                pair.bash.outcome.returncode,
                bash_exit,
                f"premise: bash's exit code\n{pair.bash.outcome.stderr}",
            )
            difference = compare(pair.bash.outcome, pair.py.outcome)
            if difference is not None:
                case.fail(difference)


class TestAdmissionParity(unittest.TestCase):
    """psi-gate and compile-gate make the one cpu_admit call bash makes, with the same _ca_* set (D10 Admission)."""

    GATES = {
        "psi-gate": "REIFY_PSI_GATE",
        "compile-gate": "REIFY_COMPILE_GATE",
    }

    @staticmethod
    def scenario(gate, knob, role, condition, setup, **env):
        role_env = {"DF_VERIFY_ROLE": role} if role is not None else {}
        return Scenario(
            f"{gate} role={role or '<unset>'} {condition}",
            (gate,),
            env={
                f"{knob}_MEM_PROC_PATH": "/nonexistent/executor-parity/memory-pressure",
                **role_env,
                **env,
            },
            setup=setup,
        )

    def scenarios(self):
        """(scenario, bash's expected exit code) for every gate, role and condition."""
        for gate, knob in self.GATES.items():
            for role in ROLES:
                exempt = role == "merge"
                yield self.scenario(gate, knob, role, "disabled", None, **{f"{knob}_DISABLE": "1"}), 0
                enabled = {f"{knob}_DISABLE": None}
                yield self.scenario(gate, knob, role, "fail-open", _missing_pressure, **enabled), 0
                if gate == "psi-gate":
                    pressured = {**enabled, f"{knob}_MAX_WAIT": "0", f"{knob}_POLL": "1"}
                    yield (
                        self.scenario(gate, knob, role, "avg10=99", _pressure_file("99.00"), **pressured),
                        0 if exempt else 75,
                    )
                else:
                    yield self.scenario(gate, knob, role, "avg10=1", _pressure_file("1.00"), **enabled), 0

    def test_gates(self):
        cases = list(self.scenarios())
        assert_pairs(self, run_many(scenario for scenario, _ in cases), cases)


class TestCoreParity(unittest.TestCase):
    """CARGO and TOOL steps on the stub farm: the same echo, stop and exit status as bash (PRD D10).

    A step's own exit status is verify's, signal deaths included: PRD §2.4
    defect 1 is AGREEMENT, since #10313 fixed bash.
    """

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        cls.clone = clone
        apply_overlay([stubbed("typecheck", *TYPECHECK_ALL)])

    def test_steps(self):
        cases = (
            (stubbed("typecheck passes", *TYPECHECK_ALL), 0),
            (stubbed("cargo check exits 124", *TYPECHECK_ALL, **{cargo_knob("check"): "124"}), 124),
            (
                stubbed("a TOOL step exits 7", *TYPECHECK_ALL, **{tool_knob("scripts/check-manifold-deps.sh"): "7"}),
                7,
            ),
            (
                stubbed("cargo check dies of SIGTERM", *TYPECHECK_ALL, **{cargo_knob("check", "SIGNAL"): "TERM"}),
                143,
            ),
        )
        assert_pairs(self, run_many(scenario for scenario, _ in cases), cases)

    def test_merge_head_from_a_foreign_cwd(self):
        merge_head = self.clone.merge_head()
        merge_head.write_text(f"{self.clone.base}\n", encoding="utf-8")
        self.addCleanup(merge_head.unlink, missing_ok=True)
        scenario = stubbed("MERGE_HEAD present, run from scripts/", "typecheck", "--scope", "staged", cwd="scripts")
        failure = check_divergence(
            ExpectedDivergence(
                "merge-head-from-foreign-cwd",
                "PRD D8 listed divergences: the defect 4 fix (§2.4 — the MERGE_HEAD force was "
                "evaluated against the caller's cwd); python prints the MERGE_HEAD notice and runs "
                "scope=all, as bash does only from the repo root",
                scenario,
                reference=dataclasses.replace(scenario, cwd=None),
            )
        )
        if failure is not None:
            self.fail(failure)


class TestRegionParity(unittest.TestCase):
    """The test-run semaphore region: the holder's lines, a region step's status and a refused slot, as bash's (PRD D10 SENTINEL)."""

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([stubbed("test", *TEST_ALL)])

    def test_region(self):
        cases = (
            (stubbed("test passes", *TEST_ALL), 0),
            (stubbed("cargo nextest run exits 124", *TEST_ALL, **{cargo_knob("nextest"): "124"}), 124),
        )
        assert_pairs(self, run_many(scenario for scenario, _ in cases), cases)

    def test_a_held_slot(self):
        with tempfile.TemporaryDirectory(prefix="executor-parity-lock-") as scratch:
            lock = Path(scratch) / "contended.lock"
            scenario = stubbed(
                "slot held by a contender",
                *TEST_ALL,
                REIFY_TEST_SEMAPHORE_LOCK=str(lock),
                REIFY_TEST_SEMAPHORE_WAIT="0",
            )
            with hold_slot(lock):
                pair = run_both(scenario)
        assert_pairs(self, [(scenario, pair)], [(scenario, 75)])


class TestLaneAndBuiltinParity(unittest.TestCase):
    """The node lane's start and join, and a failing BUILTIN, as bash's (PRD D10 MAIN_SHELL, BUILTIN).

    No stub announces itself: the lane's output would interleave with
    clippy's by timing alone.
    """

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([stubbed("lint", *LINT_ALL), stubbed("all", *MERGE_ALL, DF_VERIFY_ROLE="merge")])

    def test_lane_and_builtin(self):
        missing_artifact = stubbed("the #4624 artifact is missing", *MERGE_ALL, DF_VERIFY_ROLE="merge")
        cases = (
            (stubbed("the lane passes", *LINT_ALL), 0),
            (stubbed("the lane's npm exits 3", *LINT_ALL, **{program_knob("npm"): "3"}), 3),
            (missing_artifact, 1),
        )
        runs = run_many(scenario for scenario, _ in cases)
        bash_builtin = runs[-1][1].bash.outcome.stderr
        self.assertIn("reify-audit", last_line(bash_builtin), f"premise: bash fails at the #4624 assertion\n{bash_builtin}")
        assert_pairs(self, runs, cases)


class TestSignalParity(unittest.TestCase):
    """TERM while a `timeout`-wrapped region step blocks: the same exit code and lines as bash's (PRD D10 Signals).

    Survivors are asserted on python's side only: bash's reaper signals the
    step's own process group, which misses the group GNU timeout makes for
    itself and the stub (the hole PRD D10 Teardown names).
    """

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([stubbed("test", *TEST_ALL)])

    def term_mid_step(self, side: str) -> tuple[Outcome, list[int]]:
        """`side`'s outcome when TERM'd while its nextest step blocks, and that step's session members it left."""
        with tempfile.TemporaryDirectory(prefix="executor-parity-signal-") as scratch_name:
            scratch = Path(scratch_name)
            fifo = scratch / "nextest.fifo"
            reader = open_fifo(fifo)
            launched = launch(
                stubbed(
                    "TERM while a region step blocks",
                    *TEST_ALL,
                    REIFY_REAPER_GRACE_SECS="1",
                    **{cargo_knob("nextest", "FIFO"): str(fifo)},
                ),
                scratch,
                side,
            )
            try:
                stub = await_handshake(reader, launched, f"{side}'s nextest step handshake")
                launched.proc.send_signal(signal.SIGTERM)
                launched.proc.wait(timeout=HANG_GUARD_SECS)
                survivors = session_members(stub.sid)
                kill_pids(survivors)
                kill_strays(str(scratch))
                return launched.finish(), survivors
            finally:
                launched.close()
                kill_strays(str(scratch))
                os.close(reader)

    def test_term_mid_step(self):
        (bash, _), (py, py_survivors) = (self.term_mid_step(side) for side in SIDES)
        self.assertEqual(bash.returncode, 143, f"premise: bash's exit code\n{bash.stderr}")
        difference = compare(bash, py)
        if difference is not None:
            self.fail(difference)
        self.assertEqual(py_survivors, [], "python left members of the step's session")


if __name__ == "__main__":
    unittest.main(verbosity=2)
