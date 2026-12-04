#!/usr/bin/env python3
"""
test_verify_executor_parity_records.py — B2, the Python executor against bash's, run-records half
(S18 ε, task 9101; PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md §5 B2, D10).

Every check runs one scenario through `bash scripts/verify.sh` and
`/usr/bin/python3 -I -B scripts/verify.py` in a shared clone of the tree under
test (executor_harness), on its stub farm, and compares what each side
recorded: the background sweep ledger (REIFY_BACKGROUND_SWEEP_LEDGER) and the
task 7424 instrumentation ledger (REIFY_VERIFY_LEDGER_DIR), each private to
its side. Independent scenarios run concurrently. This module never imports
reify_verify.

It also compares the --confirm-failed runner's streams and exit code, and
the confirm manifest an offline recording run writes.

The divergences asserted positively here are PRD §2.4 defect 3: bash records a
background run whose node lane started as a pass with exit code 0, whatever
the run's status, and python records the run's true exit code; and D8's
confirm entry: bash prints a knob warning on the real stderr before its
confirm path takes fd 2, and python's reaches only the confirm log.

run_all.sh discovers `test_*.sh` only; the gate runs this file through its
thin wrapper tests/infra/test_verify_executor_parity_records.sh.
"""

import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import unittest
from dataclasses import dataclass
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from executor_harness import (  # noqa: E402
    HANG_GUARD_SECS,
    SIDES,
    STILL_FAILING,
    SWEEP_LEDGER,
    Outcome,
    Side,
    apply_overlay,
    await_handshake,
    cargo_knob,
    compare,
    confirm_state,
    discard_farm,
    kill_pids,
    launch,
    nextest_reports_two_failures,
    normalise_text,
    open_fifo,
    program_knob,
    run_many_inspected,
    session_members,
    stubbed,
)
from plan_parity_harness import write_stub  # noqa: E402
from proc_strays import kill_strays  # noqa: E402
from scope_record_harness import discard_clone, the_clone  # noqa: E402

REPO_ROOT = INFRA_DIR.parents[1]
TYPECHECK_ALL = ("typecheck", "--scope", "all")
LINT_ALL = ("lint", "--scope", "all")
BACKGROUND = {"DF_VERIFY_ROLE": "background"}
JOURNAL_GLOB = "reify-verify-journal.*"
MAIN_CHECKOUT = "main-checkout"
RUN_ID = re.compile(r"^[0-9]+-[0-9]+-[0-9]+$")
STEP_ENV_NAMES = "REIFY_VERIFY_RUN_ID REIFY_RUN_ALL_TIMING_OUT"
SCCACHE_STATS = (
    '{"stats":{"requests_not_cacheable":1,"cache_hits":{"counts":{"Rust":101},"adv_counts":{}},'
    '"cache_misses":{"counts":{"Rust":51},"adv_counts":{}}},"version":"stub"}'
)
RECORD_TIMES = ("started_at", "ended_at", "wall_secs")
CONFIRM_DEBUG = ("test", "--profile", "debug", "--confirm-failed")
OFFLINE = {"DF_VERIFY_ROLE": "offline"}
TIMEOUT_WARNING = "verify.sh: WARNING: invalid REIFY_VERIFY_TEST_TIMEOUT=soon; using default 60m"
STEP_TIMES = ("began_at", "ended_at", "wall_secs")


def tearDownModule():
    discard_clone()
    discard_farm()


def _lines(path: Path) -> tuple[str, ...]:
    return tuple(path.read_text(encoding="utf-8").splitlines()) if path.exists() else ()


@dataclass(frozen=True)
class Records:
    """What one side's run recorded, read before its scratch dir is deleted."""

    sweep: tuple[str, ...]
    runs: tuple[dict, ...]
    stub_env: str
    journals: tuple[str, ...]
    main_checkout_ledger: bool


def records(side: Side) -> Records:
    return Records(
        sweep=_lines(side.sweep_ledger),
        runs=tuple(json.loads(line) for line in _lines(side.run_ledger)),
        stub_env="\n".join(_lines(side.stub_env)),
        journals=tuple(sorted(path.name for path in (side.root / "tmp").glob(JOURNAL_GLOB))),
        main_checkout_ledger=(side.inputs / MAIN_CHECKOUT / "data" / "verify-logs").exists(),
    )


def _sccache_stats(inputs: Path):
    """A setup making the farm's sccache print one constant stats object, as test_verify_ledger_e2e.py's stub does."""
    stats = inputs / "sccache-stats"
    write_stub(stats, f"printf '%s\\n' '{SCCACHE_STATS}'\n")
    return {program_knob("sccache", "EXEC"): str(stats)}


def _blocked_ledger(inputs: Path):
    """A setup pointing REIFY_VERIFY_LEDGER_DIR beneath a regular file, so finalize cannot write."""
    blocker = inputs / "not-a-dir"
    blocker.write_text("", encoding="utf-8")
    return {"REIFY_VERIFY_LEDGER_DIR": str(blocker / "ledger")}


def _main_checkout(inputs: Path):
    """A setup leaving REIFY_VERIFY_LEDGER_DIR unset, the main checkout a scratch dir."""
    main = inputs / MAIN_CHECKOUT
    main.mkdir()
    return {"REIFY_VERIFY_LEDGER_DIR": None, "REIFY_MAIN_CHECKOUT": str(main)}


def _premise_one(case: unittest.TestCase, items: tuple, what: str, stderr: str):
    case.assertEqual(len(items), 1, f"{what}\n{stderr}")
    return items[0]


def _as_line(record: dict) -> str:
    """`record` spelled as _record_background_verdict's printf spells a line: compact, keys in order."""
    return json.dumps(record, separators=(",", ":"))


class TestSweepLedgerParity(unittest.TestCase):
    """A background run's one sweep-ledger line, as bash writes it, but carrying the run's true exit code (PRD D10; §2.4 defect 3)."""

    SCENARIOS = {
        "pass": stubbed("background typecheck passes", *TYPECHECK_ALL, **BACKGROUND),
        "fail": stubbed(
            "background cargo check exits 17", *TYPECHECK_ALL, **BACKGROUND, **{cargo_knob("check"): "17"}
        ),
        "lane": stubbed(
            "background clippy exits 9 after the node lane started",
            *LINT_ALL,
            **BACKGROUND,
            **{cargo_knob("clippy"): "9"},
        ),
    }

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([cls.SCENARIOS["pass"], cls.SCENARIOS["lane"]])
        runs = run_many_inspected(cls.SCENARIOS.values(), records)
        cls.runs = dict(zip(cls.SCENARIOS, runs))

    def line(self, name: str, side: str) -> str:
        pair, seen = self.runs[name]
        ran = getattr(pair, side)
        return _premise_one(self, seen[SIDES.index(side)].sweep, f"{side} appends one sweep line", ran.outcome.stderr)

    def test_a_run_appends_the_line_bash_appends(self):
        for name, status in (("pass", 0), ("fail", 17)):
            with self.subTest(scenario=name):
                pair, _ = self.runs[name]
                self.assertEqual(pair.bash.outcome.returncode, status, f"premise: bash's exit code\n{pair.bash.outcome.stderr}")
                self.assertEqual(pair.py.outcome.returncode, status, pair.py.outcome.stderr)
                bash, py = (normalise_text(self.line(name, side)) for side in SIDES)
                self.assertEqual(py, bash)

    def test_a_run_whose_node_lane_started_records_its_true_status(self):
        """Defect 3, an expected divergence asserted both ways: bash records pass/0, python fail/9."""
        pair, _ = self.runs["lane"]
        for side in SIDES:
            outcome = getattr(pair, side).outcome
            self.assertEqual(outcome.returncode, 9, f"{side}'s exit code\n{outcome.stderr}")
        bash = json.loads(self.line("lane", "bash"))
        self.assertEqual(
            (bash["verdict"], bash["exit_code"]),
            ("pass", 0),
            "expected divergence did not occur — bash converged; delete the case (PRD §2.4 defect 3)",
        )
        fixed = _as_line({**bash, "verdict": "fail", "exit_code": 9})
        self.assertEqual(normalise_text(self.line("lane", "py")), normalise_text(fixed))


class TestSweepLedgerSignalled(unittest.TestCase):
    """A background run TERM'd mid-step records exit code 143 (PRD D10 Signals; §2.4 defect 3)."""

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([stubbed("background typecheck", *TYPECHECK_ALL, **BACKGROUND)])

    def term_mid_step(self, side: str) -> tuple[int, tuple[str, ...], str]:
        """`side`'s exit code and sweep lines when TERM'd while its cargo check step blocks, and its stderr."""
        with tempfile.TemporaryDirectory(prefix="executor-parity-records-") as scratch_name:
            scratch = Path(scratch_name)
            fifo = scratch / "check.fifo"
            reader = open_fifo(fifo)
            launched = launch(
                stubbed(
                    "TERM while background cargo check blocks",
                    *TYPECHECK_ALL,
                    **BACKGROUND,
                    REIFY_REAPER_GRACE_SECS="1",
                    **{cargo_knob("check", "FIFO"): str(fifo)},
                ),
                scratch,
                side,
            )
            try:
                stub = await_handshake(reader, launched, f"{side}'s cargo check handshake")
                launched.proc.send_signal(signal.SIGTERM)
                launched.proc.wait(timeout=HANG_GUARD_SECS)
                kill_pids(session_members(stub.sid))
                kill_strays(str(scratch))
                outcome = launched.finish()
                return outcome.returncode, _lines(launched.root / SWEEP_LEDGER), outcome.stderr
            finally:
                launched.close()
                kill_strays(str(scratch))
                os.close(reader)

    def test_a_termed_run_records_143(self):
        (bash_rc, bash_lines, bash_err), (py_rc, py_lines, py_err) = (self.term_mid_step(side) for side in SIDES)
        self.assertEqual(bash_rc, 143, f"premise: bash's exit code\n{bash_err}")
        self.assertEqual(py_rc, 143, py_err)
        bash = json.loads(_premise_one(self, bash_lines, "premise: bash appends one sweep line", bash_err))
        py_line = _premise_one(self, py_lines, "python appends one sweep line", py_err)
        self.assertEqual((json.loads(py_line)["verdict"], json.loads(py_line)["exit_code"]), ("fail", 143))
        fixed = _as_line({**bash, "verdict": "fail", "exit_code": 143})
        self.assertEqual(
            normalise_text(py_line),
            normalise_text(fixed),
            "python's line differs from bash's beyond the verdict and exit code defect 3 fixes",
        )


def _step_shape(step: dict) -> dict:
    shaped = {name: value for name, value in step.items() if name not in (*STEP_TIMES, "concurrency")}
    shaped["began"] = step["began_at"] is not None
    shaped["ended"] = step["ended_at"] is not None
    if "concurrency" in step:
        shaped["concurrency"] = sorted(step["concurrency"])
    return shaped


def run_shape(record: dict, root: Path | None = None) -> dict:
    """`record` with its run id, times, durations and concurrency samples normalised away."""
    shaped = {name: value for name, value in record.items() if name not in ("run_id", *RECORD_TIMES)}
    shaped["steps"] = [_step_shape(step) for step in record["steps"]]
    return json.loads(normalise_text(json.dumps(shaped), root))


def _instrumented(label: str, *argv: str, setup=_sccache_stats, **env: str | None):
    return stubbed(label, *argv, setup=setup, STUB_ENV_NAMES=STEP_ENV_NAMES, **env)


def _with_sccache(setup):
    def both(inputs: Path):
        return {**_sccache_stats(inputs), **(setup(inputs) or {})}

    return both


class TestInstrumentationLedgerParity(unittest.TestCase):
    """The task 7424 instrumentation ledger: one record per top-level executed run, as bash's (PRD D10)."""

    SCENARIOS = {
        "pass": _instrumented("typecheck passes", *TYPECHECK_ALL),
        "fail": _instrumented("cargo check exits 124", *TYPECHECK_ALL, **{cargo_knob("check"): "124"}),
        "nested": _instrumented("a nested run", *TYPECHECK_ALL, REIFY_VERIFY_RUN_ID="outer-id"),
        "unwritable": _instrumented("an unwritable ledger dir", *TYPECHECK_ALL, setup=_with_sccache(_blocked_ledger)),
        "harness": _instrumented(
            "the default ledger beneath an infra harness", *TYPECHECK_ALL, setup=_with_sccache(_main_checkout)
        ),
    }

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([cls.SCENARIOS["pass"]])
        runs = run_many_inspected(cls.SCENARIOS.values(), records)
        cls.runs = dict(zip(cls.SCENARIOS, runs))

    def pair(self, name: str):
        return self.runs[name][0]

    def seen(self, name: str, side: str) -> Records:
        return self.runs[name][1][SIDES.index(side)]

    def record(self, name: str, side: str) -> dict:
        outcome = getattr(self.pair(name), side).outcome
        return _premise_one(self, self.seen(name, side).runs, f"{side} appends one ledger record", outcome.stderr)

    def test_a_run_appends_one_record_shaped_as_bashs(self):
        for name, status in (("pass", 0), ("fail", 124)):
            with self.subTest(scenario=name):
                pair = self.pair(name)
                self.assertEqual(pair.bash.outcome.returncode, status, f"premise: bash's exit code\n{pair.bash.outcome.stderr}")
                self.assertEqual(pair.py.outcome.returncode, status, pair.py.outcome.stderr)
                bash, py = (self.record(name, side) for side in SIDES)
                self.assertEqual((py["exit_code"], py["verdict"]), (status, "pass" if status == 0 else "fail"))
                self.assertEqual(run_shape(py, pair.py.root), run_shape(bash, pair.bash.root))

    def test_steps_see_the_run_id_and_their_own_timing_file(self):
        for name in ("pass", "fail"):
            with self.subTest(scenario=name):
                seen = {}
                for side in SIDES:
                    run_id = self.record(name, side)["run_id"]
                    self.assertRegex(run_id, RUN_ID, f"{side}'s run id")
                    stub_env = self.seen(name, side).stub_env.replace(run_id, "<run-id>")
                    seen[side] = normalise_text(stub_env, getattr(self.pair(name), side).root)
                self.assertIn("cargo REIFY_VERIFY_RUN_ID=<run-id>", seen["bash"].splitlines(), "premise: bash's cargo stub")
                self.assertEqual(seen["py"], seen["bash"])

    def test_a_nested_run_records_nothing(self):
        for side in SIDES:
            with self.subTest(side=side):
                outcome = getattr(self.pair("nested"), side).outcome
                self.assertEqual(outcome.returncode, 0, outcome.stderr)
                self.assertEqual(self.seen("nested", side).runs, ())
                self.assertIn("cargo REIFY_VERIFY_RUN_ID=outer-id", self.seen("nested", side).stub_env.splitlines())

    def test_an_unwritable_ledger_keeps_the_exit_code_and_reports_on_stderr(self):
        pair = self.pair("unwritable")
        for side in SIDES:
            with self.subTest(side=side):
                outcome = getattr(pair, side).outcome
                self.assertEqual(outcome.returncode, 0, outcome.stderr)
                reported = [line for line in outcome.stderr.splitlines() if line.startswith("verify-ledger.py: ")]
                self.assertEqual(len(reported), 1, outcome.stderr)
                self.assertTrue(reported[0].startswith("verify-ledger.py: finalize: "), reported[0])
        difference = compare(pair.bash.outcome, pair.py.outcome)
        if difference is not None:
            self.fail(difference)

    def test_the_default_ledger_refuses_a_run_beneath_an_infra_harness(self):
        harness = subprocess.run(
            ["/usr/bin/python3", str(REPO_ROOT / "scripts" / "verify-ledger.py"), "harness-ancestor", "--self-pid", str(os.getpid())],
            capture_output=True,
            text=True,
            timeout=HANG_GUARD_SECS,
        )
        self.assertTrue(harness.stdout.strip(), "premise: this suite runs as an infra harness (python3 tests/infra/test_*.py)")
        pair = self.pair("harness")
        for side in SIDES:
            with self.subTest(side=side):
                outcome = getattr(pair, side).outcome
                self.assertEqual(outcome.returncode, 0, outcome.stderr)
        self.assertFalse(
            self.seen("harness", "py").main_checkout_ledger,
            "a side wrote the default ledger: both share the main checkout, so read either side's stderr",
        )

    def test_the_journal_is_removed(self):
        for name in self.SCENARIOS:
            for side in SIDES:
                with self.subTest(scenario=name, side=side):
                    self.assertEqual(self.seen(name, side).journals, ())


@dataclass(frozen=True)
class ConfirmRecords:
    """What one side's confirm or recording run left, read before its scratch dir is deleted."""

    log: tuple[str, ...]
    release_manifest: tuple[str, ...]


def confirm_records(side: Side) -> ConfirmRecords:
    return ConfirmRecords(_lines(side.confirm_log), _lines(side.confirm_manifest("release")))


def _without_line(line: str):
    """The transform of bash's outcome that drops every stderr line equal to `line`."""

    def transform(outcome: Outcome) -> Outcome:
        kept = [kept for kept in outcome.stderr.splitlines(keepends=True) if kept.rstrip("\n") != line]
        return Outcome(outcome.returncode, outcome.stdout, "".join(kept))

    return transform


class TestConfirmParity(unittest.TestCase):
    """--confirm-failed prints what bash's prints, and a recording run writes the manifest bash's writes (PRD D10 Confirm, D8)."""

    CONFIRM = {
        "confirmed": (stubbed("two of three recorded ids still fail", *CONFIRM_DEBUG, **OFFLINE, setup=confirm_state()), 100),
        "tree drift": (
            stubbed("a sidecar recorded for another tree", *CONFIRM_DEBUG, **OFFLINE, setup=confirm_state(tree_oid="1" * 40)),
            64,
        ),
        "no manifest": (stubbed("nothing recorded", *CONFIRM_DEBUG, **OFFLINE, setup=confirm_state(manifest=None)), 0),
        "generator refuses": (
            stubbed(
                "--test-threads above the derived pool",
                *CONFIRM_DEBUG,
                "--test-threads=3",
                **OFFLINE,
                REIFY_NEXTEST_TEST_THREADS="2",
                setup=confirm_state(),
            ),
            64,
        ),
    }
    RECORDING = stubbed(
        "an offline recording run whose nextest exits 100", "test", "--scope", "all", **OFFLINE, setup=nextest_reports_two_failures
    )
    BAD_TIMEOUT = stubbed(
        "a malformed REIFY_VERIFY_TEST_TIMEOUT", *CONFIRM_DEBUG, **OFFLINE, REIFY_VERIFY_TEST_TIMEOUT="soon", setup=confirm_state()
    )

    @classmethod
    def setUpClass(cls):
        clone = the_clone()
        cls.addClassCleanup(clone.reset)
        apply_overlay([cls.RECORDING])
        scenarios = {name: scenario for name, (scenario, _) in cls.CONFIRM.items()}
        scenarios.update(recording=cls.RECORDING, bad_timeout=cls.BAD_TIMEOUT)
        runs = run_many_inspected(scenarios.values(), confirm_records)
        cls.runs = dict(zip(scenarios, runs))

    def test_a_confirm_run_prints_what_bashs_prints(self):
        for name, (_, status) in self.CONFIRM.items():
            with self.subTest(scenario=name):
                pair, _ = self.runs[name]
                self.assertEqual(pair.bash.outcome.returncode, status, f"premise: bash's exit code\n{pair.bash.outcome.stderr}")
                difference = compare(pair.bash.outcome, pair.py.outcome)
                if difference is not None:
                    self.fail(difference)

    def test_a_recording_run_writes_the_manifest_bashs_writes(self):
        """Defect 2 as agreement (#10313): the recorder sees nextest's own exit status on both sides."""
        pair, (bash, py) = self.runs["recording"]
        for side in SIDES:
            outcome = getattr(pair, side).outcome
            self.assertEqual(outcome.returncode, 100, f"{side}'s exit code\n{outcome.stderr}")
        self.assertEqual(sorted(bash.release_manifest), sorted(STILL_FAILING), "premise: bash records both failing ids")
        self.assertEqual(py.release_manifest, bash.release_manifest)

    def test_a_knob_warning_reaches_only_pythons_log(self):
        """D8, an expected divergence asserted both ways: bash warns on the real stderr, python only in the log."""
        pair, (_, py) = self.runs["bad_timeout"]
        self.assertIn(TIMEOUT_WARNING, pair.bash.outcome.stderr.splitlines(), "premise: bash warns before its confirm path takes fd 2")
        if compare(pair.bash.outcome, pair.py.outcome) is None:
            self.fail("expected divergence did not occur — bash converged; delete the case (PRD D8)")
        difference = compare(_without_line(TIMEOUT_WARNING)(pair.bash.outcome), pair.py.outcome)
        if difference is not None:
            self.fail(f"python is not bash's outcome less the warning (the 'bash' side is transformed)\n{difference}")
        self.assertIn(TIMEOUT_WARNING, py.log)


if __name__ == "__main__":
    unittest.main(verbosity=2)
