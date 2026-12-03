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

import sys
import unittest
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from executor_harness import Scenario, compare, run_many  # noqa: E402
from scope_record_harness import discard_clone  # noqa: E402

ROLES = (None, "merge", "offline", "background")


def tearDownModule():
    discard_clone()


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
        runs = run_many(scenario for scenario, _ in cases)
        for (scenario, pair), (_, bash_exit) in zip(runs, cases):
            with self.subTest(scenario=scenario.label):
                self.assertEqual(
                    pair.bash.outcome.returncode,
                    bash_exit,
                    f"premise: bash's exit code\n{pair.bash.outcome.stderr}",
                )
                difference = compare(pair.bash.outcome, pair.py.outcome)
                if difference is not None:
                    self.fail(difference)


if __name__ == "__main__":
    unittest.main(verbosity=2)
