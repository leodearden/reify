#!/usr/bin/env python3
"""
test_verify_ledger_cli.py — stdlib unittest for scripts/verify-ledger.py.

Drives the tool only as a subprocess CLI (never imports its internals), the
same way scripts/verify.sh, tests/infra/run_all.sh and seed-warm-lane.sh
reach it. run_all.sh discovers `test_*.sh` only, so the gate runs this file
through its thin wrapper tests/infra/test_verify_ledger_cli.sh.

Schema and rationale: docs/notes/verify-instrumentation-ledger.md.
"""

import json
import os
import shutil
import stat
import statistics
import subprocess
import sys
import tempfile
import time
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_ledger_env import hermetic_env  # noqa: E402  (imported after sys.path manipulation)

REPO_ROOT = Path(__file__).resolve().parents[2]
TOOL = REPO_ROOT / "scripts" / "verify-ledger.py"

SEMAPHORE_ACQUIRE = "@@SEMAPHORE_ACQUIRE@@"
SEMAPHORE_RELEASE = "@@SEMAPHORE_RELEASE@@"
RELEASE_SKIP_MARKER = "echo 'RELEASE-PASS: skipped (delta-clean)'"

def print_plan(args, role, cwd=REPO_ROOT):
    """Non-comment lines of the REAL verify.sh --print-plan for `args`."""
    proc = subprocess.run(
        ["bash", "scripts/verify.sh", *args, "--print-plan"],
        cwd=str(cwd),
        env=hermetic_env(DF_VERIFY_ROLE=role, REIFY_RELEASE_DELTA_SKIP="0"),
        capture_output=True,
        text=True,
        timeout=300,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"verify.sh {args} --print-plan exited {proc.returncode}: {proc.stderr}"
        )
    return [line for line in proc.stdout.splitlines() if line and not line.startswith("#")]


def run_tool(*args, stdin=None, env=None, cwd=None):
    return subprocess.run(
        [sys.executable, str(TOOL), *args],
        input=stdin,
        env=env if env is not None else hermetic_env(),
        cwd=str(cwd) if cwd else None,
        capture_output=True,
        text=True,
        timeout=120,
    )


def classify(lines):
    proc = run_tool("classify", stdin="".join(line + "\0" for line in lines))
    if proc.returncode != 0:
        raise AssertionError(f"classify exited {proc.returncode}: {proc.stderr}")
    return json.loads(proc.stdout)


def git(cwd, *args):
    subprocess.run(
        ["git", "-c", "user.email=t@example.invalid", "-c", "user.name=t", *args],
        cwd=str(cwd),
        env=hermetic_env(),
        check=True,
        capture_output=True,
        timeout=120,
    )


class ClassifyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.merge_lines = print_plan(
            ["all", "--profile", "both", "--scope", "all"], role="merge"
        ) + [SEMAPHORE_ACQUIRE, SEMAPHORE_RELEASE, RELEASE_SKIP_MARKER]
        cls.merge_entries = classify(cls.merge_lines)

    def _flags_by_phase(self, entries):
        by_phase = {}
        for entry in entries:
            by_phase.setdefault(entry["phase"], set()).add(
                (entry["cargo"], entry["nextest"])
            )
        return by_phase

    def test_one_entry_per_line_in_order(self):
        self.assertEqual(
            [entry["index"] for entry in self.merge_entries],
            list(range(len(self.merge_lines))),
        )

    def test_merge_plan_required_phases_and_flags(self):
        expected = {
            "preflight": (False, False),
            "gui_node_launch": (False, False),
            "gui_node_join": (False, False),
            "clippy": (True, False),
            "gui_feature_check": (True, False),
            "release_prebuild": (True, False),
            "infra_pool": (False, False),
            "psi_gate": (False, False),
            "compile_gate": (False, False),
            "debug_nextest": (True, True),
            "release_nextest": (True, True),
            "gui_feature_nextest": (True, True),
            "test_slot_acquire": (False, False),
            "test_slot_release": (False, False),
            "release_skip_marker": (False, False),
        }
        by_phase = self._flags_by_phase(self.merge_entries)
        for phase, flags in expected.items():
            with self.subTest(phase=phase):
                self.assertIn(phase, by_phase)
                self.assertEqual(by_phase[phase], {flags})

    def test_real_plans_never_fall_back(self):
        # PHASE_RULES re-parses verify.sh's plan text, so a reshaped line must
        # red here rather than degrade silently to a fallback phase.
        plans = {("merge", "all --profile both --scope all"): (self.merge_lines, self.merge_entries)}
        for role, args in (
            ("background", "all --profile both --scope all"),
            ("task", "all --profile both --scope all"),
            ("task", "test --scope all --include-infra"),
            ("task", "lint"),
            ("task", "typecheck"),
        ):
            lines = print_plan(args.split(), role=role)
            plans[(role, args)] = (lines, classify(lines))
        for (role, args), (lines, entries) in plans.items():
            for entry in entries:
                with self.subTest(role=role, args=args, line=lines[entry["index"]][:120]):
                    self.assertNotIn(entry["phase"], ("other", "cargo_other"))

    def test_marker_tokens_classified_exactly(self):
        phases = {
            self.merge_lines[e["index"]]: e["phase"] for e in self.merge_entries
        }
        self.assertEqual(phases[SEMAPHORE_ACQUIRE], "test_slot_acquire")
        self.assertEqual(phases[SEMAPHORE_RELEASE], "test_slot_release")
        self.assertEqual(phases[RELEASE_SKIP_MARKER], "release_skip_marker")

    def test_typecheck_plan_cargo_check(self):
        lines = print_plan(["typecheck"], role="background")
        by_phase = self._flags_by_phase(classify(lines))
        self.assertEqual(by_phase.get("cargo_check"), {(True, False)})

    def test_task_branch_selective_infra_lines(self):
        fixture = Path(tempfile.mkdtemp(prefix="vl-classify-"))
        self.addCleanup(shutil.rmtree, fixture, True)
        shutil.copytree(REPO_ROOT / "scripts", fixture / "scripts", symlinks=True)
        shutil.copytree(REPO_ROOT / ".config", fixture / ".config", symlinks=True)
        git(fixture, "init", "-q", "-b", "main")
        git(fixture, "add", "-A")
        git(fixture, "commit", "-qm", "base")
        git(fixture, "checkout", "-qb", "task")
        with open(fixture / "scripts" / "verify.sh", "a", encoding="utf-8") as fh:
            fh.write("# fixture edit\n")
        git(fixture, "commit", "-qam", "edit verify.sh")

        lines = print_plan(
            ["test", "--scope", "branch", "--include-infra"], role="task", cwd=fixture
        )
        selective = [i for i, line in enumerate(lines) if "for _vt in tests/infra/" in line]
        self.assertTrue(selective, "fixture plan carries no selective infra lines")
        entries = classify(lines)
        for i in selective:
            with self.subTest(line=lines[i][:120]):
                self.assertEqual(entries[i]["phase"], "infra_selective")
                self.assertFalse(entries[i]["cargo"])
                self.assertFalse(entries[i]["nextest"])

    def test_cargo_test_fallback_is_cargo_without_nextest(self):
        lines = [
            "timeout --kill-after=60 60m nice -n 5 cargo test --workspace -- --test-threads=1 9<&-",
            "timeout --kill-after=60 90m nice -n 5 cargo test -p reify-eval --release -- --test-threads=1 9<&-",
            "if test -f gui/src-tauri/Cargo.toml; then ./scripts/ensure-gui-sidecar-placeholder.sh"
            " && timeout --kill-after=60 45m nice -n 5 cargo test -p reify-gui --features gui"
            " -- --test-threads=1; fi 9<&-",
        ]
        entries = classify(lines)
        self.assertEqual(
            [e["phase"] for e in entries],
            ["debug_cargo_test", "release_cargo_test", "gui_feature_cargo_test"],
        )
        for entry in entries:
            self.assertTrue(entry["cargo"])
            self.assertFalse(entry["nextest"])

    def test_unrecognised_line_is_other(self):
        (entry,) = classify(["echo something-new"])
        self.assertEqual(entry, {"index": 0, "phase": "other", "cargo": False, "nextest": False})


PREFLIGHT_LINE = 'export LD_LIBRARY_PATH="${REIFY_AMBIENT_LD_LIBRARY_PATH-}"; ./scripts/check-manifold-deps.sh'
CLIPPY_LINE = "timeout --kill-after=60 45m nice -n 5 cargo clippy --workspace --all-targets -- -D warnings"
PSI_LINE = 'export LD_LIBRARY_PATH="${REIFY_AMBIENT_LD_LIBRARY_PATH-}"; ./scripts/verify.sh psi-gate'
DEBUG_NEXTEST_LINE = (
    "timeout --kill-after=60 60m nice -n 5 cargo nextest run --workspace"
    " --config-file /tmp/reify-nextest-occt.x 9<&-"
)
RELEASE_NEXTEST_LINE = (
    "timeout --kill-after=60 90m nice -n 5 cargo nextest run -p reify-eval --release"
    " --config-file /tmp/reify-nextest-occt.x 9<&-"
)
POSTFLIGHT_LINE = 'export LD_LIBRARY_PATH="${REIFY_AMBIENT_LD_LIBRARY_PATH-}"; ./scripts/tree-sitter-freshness.sh check'

BASE_PLAN = [
    PREFLIGHT_LINE,
    CLIPPY_LINE,
    PSI_LINE,
    SEMAPHORE_ACQUIRE,
    DEBUG_NEXTEST_LINE,
    RELEASE_NEXTEST_LINE,
    SEMAPHORE_RELEASE,
    POSTFLIGHT_LINE,
]
BASE_PLAN_CARGO_INDICES = [1, 4, 5]


def git_out(*args):
    return subprocess.run(
        ["git", *args],
        cwd=str(REPO_ROOT),
        env=hermetic_env(),
        check=True,
        capture_output=True,
        text=True,
        timeout=60,
    ).stdout.strip()


class JournalFixture:
    """A verify run's journal dir, written the way verify.sh writes it."""

    def __init__(self, test, plan, release_delta_skip="0", lane_dir=None):
        self.dir = Path(tempfile.mkdtemp(prefix="vl-journal-"))
        test.addCleanup(shutil.rmtree, self.dir, True)
        self.lane_dir = lane_dir or Path(tempfile.mkdtemp(prefix="vl-lane-"))
        test.addCleanup(shutil.rmtree, self.lane_dir, True)
        self.plan = plan
        self.run_id = f"run-{os.getpid()}-{id(self)}"
        (self.dir / "plan.nul").write_text("".join(line + "\0" for line in plan))
        self.begin = run_tool(
            "run-begin",
            "--journal", str(self.dir),
            "--run-id", self.run_id,
            "--role", "merge",
            "--role-raw", "merge",
            "--action", "test",
            "--profile", "both",
            "--scope", "all",
            "--repo-root", str(REPO_ROOT),
            "--lane-dir", str(self.lane_dir),
            "--release-delta-skip", release_delta_skip,
            "--started-at", "1000.0",
        )

    def event(self, **fields):
        with open(self.dir / "journal.jsonl", "a", encoding="utf-8") as fh:
            fh.write(json.dumps(fields) + "\n")

    def run_steps(self, count, failing_rc=0):
        for i in range(count):
            self.event(ev="step_begin", index=i, at=1000.0 + 10 * i)
            rc = failing_rc if i == count - 1 else 0
            self.event(ev="step_end", index=i, at=1000.0 + 10 * i + 5, rc=rc)

    def finalize(self, ledger_dir, exit_code, *extra):
        return run_tool(
            "finalize",
            "--journal", str(self.dir),
            "--ledger-dir", str(ledger_dir),
            "--exit-code", str(exit_code),
            "--ended-at", "2000.5",
            *extra,
        )


def c2(event, pid=1, **fields):
    """One C2 event-channel record line (tests/infra/README.md "Verify event channel")."""
    return json.dumps({"v": 1, "ts_ns": 1, "pid": pid, "event": event, **fields})


def c2_member_finish(member, attempt, verdict, rc, queued_ns, started_ns, ended_ns, pid=1):
    return c2(
        "member_finish",
        pid=pid,
        member=member,
        attempt=attempt,
        rc=rc,
        verdict=verdict,
        duration_ms=None,
        queued_ns=queued_ns,
        started_ns=started_ns,
        ended_ns=ended_ns,
        fail_detail=[],
        fail_detail_omitted=0,
    )


S = 1_700_000_000_000_000_000


def ledger_records(ledger_dir):
    path = Path(ledger_dir) / "verify-runs.jsonl"
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines()]


class RecordTests(unittest.TestCase):
    def setUp(self):
        self.ledger = Path(tempfile.mkdtemp(prefix="vl-ledger-"))
        self.addCleanup(shutil.rmtree, self.ledger, True)

    def test_run_begin_prints_cargo_indices_and_writes_meta(self):
        journal = JournalFixture(self, BASE_PLAN)
        self.assertEqual(journal.begin.returncode, 0, journal.begin.stderr)
        self.assertEqual(
            [int(tok) for tok in journal.begin.stdout.split()], BASE_PLAN_CARGO_INDICES
        )
        self.assertTrue((journal.dir / "meta.json").is_file())

    def test_failed_run_record(self):
        journal = JournalFixture(self, BASE_PLAN)
        journal.run_steps(5, failing_rc=1)
        with open(journal.dir / "journal.jsonl", "a", encoding="utf-8") as fh:
            fh.write('{"ev":"step_beg')  # a writer killed mid-line
        proc = journal.finalize(self.ledger, 1)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout, "")

        (record,) = ledger_records(self.ledger)
        self.assertEqual(record["schema"], "reify.verify-run/1")
        self.assertEqual(record["run_id"], journal.run_id)
        for key, value in {
            "role": "merge",
            "role_raw": "merge",
            "action": "test",
            "profile": "both",
            "scope": "all",
            "lane": str(journal.lane_dir),
            "exit_code": 1,
            "verdict": "fail",
            "signal": None,
            "started_at": 1000.0,
            "ended_at": 2000.5,
        }.items():
            with self.subTest(key=key):
                self.assertEqual(record[key], value)
        self.assertAlmostEqual(record["wall_secs"], 1000.5)
        self.assertEqual(record["head"], git_out("rev-parse", "HEAD"))
        self.assertEqual(record["tree_oid"], git_out("rev-parse", "HEAD:"))
        self.assertEqual(record["branch"], git_out("rev-parse", "--abbrev-ref", "HEAD"))

        steps = record["steps"]
        self.assertEqual([s["index"] for s in steps], list(range(len(BASE_PLAN))))
        self.assertEqual([s["cmd"] for s in steps], BASE_PLAN)
        self.assertEqual(steps[1]["phase"], "clippy")
        for step in steps[:5]:
            self.assertLessEqual(step["began_at"], step["ended_at"])
            self.assertAlmostEqual(step["wall_secs"], 5.0)
        self.assertEqual([s["rc"] for s in steps[:5]], [0, 0, 0, 0, 1])
        for step in steps[5:]:
            for key in ("began_at", "ended_at", "wall_secs", "rc"):
                self.assertIsNone(step[key])

    def test_release_pass_decision(self):
        cases = (
            (BASE_PLAN, "0", "planned"),
            ([PREFLIGHT_LINE, DEBUG_NEXTEST_LINE, RELEASE_SKIP_MARKER], "1", "skipped-delta-clean"),
            ([PREFLIGHT_LINE, DEBUG_NEXTEST_LINE], "0", "absent"),
        )
        for plan, raw, decision in cases:
            with self.subTest(decision=decision):
                ledger = Path(tempfile.mkdtemp(prefix="vl-ledger-"))
                self.addCleanup(shutil.rmtree, ledger, True)
                journal = JournalFixture(self, plan, release_delta_skip=raw)
                journal.finalize(ledger, 0)
                (record,) = ledger_records(ledger)
                self.assertEqual(
                    record["release_pass"],
                    {"decision": decision, "release_delta_skip_raw": raw},
                )
                self.assertEqual(record["verdict"], "pass")

    def test_signal_recorded(self):
        journal = JournalFixture(self, BASE_PLAN)
        journal.event(ev="step_begin", index=0, at=1000.0)
        journal.finalize(self.ledger, 143, "--signal", "TERM")
        (record,) = ledger_records(self.ledger)
        self.assertEqual(record["signal"], "TERM")
        self.assertEqual(record["steps"][0]["began_at"], 1000.0)
        self.assertIsNone(record["steps"][0]["ended_at"])

    def test_step_file_records_fold_into_the_run_all_block(self):
        journal = JournalFixture(self, BASE_PLAN)
        journal.run_steps(8)
        lines = [
            c2("run_start", run_id="ra-1", scope="all", branch="pool", discovered=3),
            c2("member_start", member="test_a.sh", attempt=1, mode="capture"),
            c2_member_finish("test_a.sh", 1, "PASS", 0, S, S + 500_000_000, S + 2_000_000_000),
            c2("phase_finish", phase="pool", started_ns=S, ended_ns=S + 3_000_000_000),
            c2_member_finish(
                "test_b.sh", 2, "FLAKY_PASS", 0, None, S + 4_000_000_000, S + 4_250_000_000
            ),
            c2_member_finish("test_c.sh", 0, "SKIP", None, None, None, None),
            c2("phase_finish", phase="serial", started_ns=S + 3_000_000_000, ended_ns=S + 3_500_000_000),
            c2(
                "slot_timeout",
                reason="probe",
                slots=1,
                waited=1,
                disposition="soft",
                lock="/tmp/l",
                emitter="run_all_pool",
            ),
            c2("phase_finish", phase="retry", started_ns=S + 3_500_000_000, ended_ns=S + 4_500_000_000),
            c2("run_finish", discovered=3, failures=0, failed=[], flaky=["test_b.sh"],
               skipped=["test_c.sh"], interrupted=False, names_omitted=0),
            '{"v":1,"ev',
            json.dumps({"v": 2, "ts_ns": 1, "pid": 1, "event": "member_finish", "member": "test_z.sh"}),
        ]
        (journal.dir / "step-0.run-all.jsonl").write_text("\n".join(lines) + "\n")
        (journal.dir / "step-2.run-all.jsonl").write_text(
            c2_member_finish("test_d.sh", 1, "PASS", 0, None, S, S) + "\n"
        )
        proc = journal.finalize(self.ledger, 0)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        (record,) = ledger_records(self.ledger)
        steps = record["steps"]
        self.assertEqual(
            steps[0]["run_all"],
            {
                "summary": {
                    "run_id": "ra-1",
                    "branch": "pool",
                    "discovered": 3,
                    "phases": {
                        "pool": {"began_at": 1700000000.0, "ended_at": 1700000003.0},
                        "serial": {"began_at": 1700000003.0, "ended_at": 1700000003.5},
                        "retry": {"began_at": 1700000003.5, "ended_at": 1700000004.5},
                    },
                },
                "members": [
                    {
                        "name": "test_a.sh",
                        "attempt": 1,
                        "verdict": "PASS",
                        "rc": 0,
                        "queued_at": 1700000000.0,
                        "started_at": 1700000000.5,
                        "ended_at": 1700000002.0,
                    },
                    {
                        "name": "test_b.sh",
                        "attempt": 2,
                        "verdict": "FLAKY_PASS",
                        "rc": 0,
                        "queued_at": None,
                        "started_at": 1700000004.0,
                        "ended_at": 1700000004.25,
                    },
                    {
                        "name": "test_c.sh",
                        "attempt": 0,
                        "verdict": "SKIP",
                        "rc": None,
                        "queued_at": None,
                        "started_at": None,
                        "ended_at": None,
                    },
                ],
            },
        )
        self.assertNotIn("run_all", steps[1])
        self.assertIsNone(steps[2]["run_all"]["summary"])
        self.assertEqual([m["name"] for m in steps[2]["run_all"]["members"]], ["test_d.sh"])

    def test_a_step_file_holding_several_runs_folds_only_the_first(self):
        journal = JournalFixture(self, BASE_PLAN)
        journal.run_steps(8)
        first, nested, later = 100, 200, 300

        def phase(name, pid, at_secs):
            started_ns = S + at_secs * 1_000_000_000
            return c2("phase_finish", pid=pid, phase=name, started_ns=started_ns,
                      ended_ns=started_ns + 1_000_000_000)

        def member(name, pid):
            return c2_member_finish(name, 1, "PASS", 0, None, S, S, pid=pid)

        def run_finish(pid):
            return c2("run_finish", pid=pid, discovered=1, failures=0, failed=[], flaky=[],
                      skipped=[], interrupted=False, names_omitted=0)

        lines = [
            c2("run_start", pid=first, run_id="ra-first", scope="all", branch="pool", discovered=2),
            member("test_first_a.sh", first),
            phase("pool", first, 0),
            c2("run_start", pid=nested, run_id="ra-nested", scope="all", branch="serial", discovered=1),
            member("test_nested.sh", nested),
            phase("serial", nested, 10),
            run_finish(nested),
            phase("serial", first, 20),
            member("test_first_b.sh", first),
            run_finish(first),
            c2("run_start", pid=later, run_id="ra-later", scope="all", branch="pool", discovered=1),
            member("test_later.sh", later),
            phase("retry", later, 30),
            c2("run_start", pid=first, run_id="ra-pid-reused", scope="all", branch="pool", discovered=1),
            member("test_pid_reused.sh", first),
            phase("retry", first, 40),
        ]
        (journal.dir / "step-0.run-all.jsonl").write_text("\n".join(lines) + "\n")
        proc = journal.finalize(self.ledger, 0)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        (record,) = ledger_records(self.ledger)
        run_all = record["steps"][0]["run_all"]
        self.assertEqual(run_all["summary"]["run_id"], "ra-first")
        self.assertEqual(
            run_all["summary"]["phases"],
            {
                "pool": {"began_at": 1700000000.0, "ended_at": 1700000001.0},
                "serial": {"began_at": 1700000020.0, "ended_at": 1700000021.0},
            },
        )
        self.assertEqual(
            [m["name"] for m in run_all["members"]], ["test_first_a.sh", "test_first_b.sh"]
        )

    def test_finalize_is_once_only(self):
        journal = JournalFixture(self, BASE_PLAN)
        journal.finalize(self.ledger, 0)
        second = journal.finalize(self.ledger, 0)
        self.assertEqual(second.returncode, 0)
        self.assertEqual(len(ledger_records(self.ledger)), 1)

    def test_errors_log_folded_into_record(self):
        journal = JournalFixture(self, BASE_PLAN)
        (journal.dir / "errors.log").write_text("boom: snapshot failed\n")
        journal.finalize(self.ledger, 0)
        (record,) = ledger_records(self.ledger)
        self.assertIn("boom: snapshot failed", record["instrument_errors"])

    def test_unwritable_ledger_is_fail_open_and_reported_on_stderr(self):
        # verify.sh deletes the journal right after finalize, so stderr is the only
        # place a failed finalize, and the journal errors its record would carry, survive.
        journal = JournalFixture(self, BASE_PLAN)
        (journal.dir / "errors.log").write_text("boundary: OSError: snapshot failed\n")
        blocker = self.ledger / "a-file"
        blocker.write_text("")
        proc = journal.finalize(blocker / "ledger", 1)
        self.assertEqual(proc.returncode, 0)
        self.assertEqual(proc.stdout, "")
        lines = proc.stderr.splitlines()
        self.assertEqual(len(lines), 2, proc.stderr)
        self.assertTrue(lines[0].startswith("verify-ledger.py: finalize: "), lines[0])
        self.assertIn("NotADirectoryError", lines[0])
        self.assertTrue(lines[1].startswith("verify-ledger.py: "), lines[1])
        self.assertTrue(lines[1].endswith("boundary: OSError: snapshot failed"), lines[1])

    def test_finalize_without_meta_reports_on_stderr(self):
        journal = Path(tempfile.mkdtemp(prefix="vl-journal-"))
        self.addCleanup(shutil.rmtree, journal, True)
        proc = run_tool(
            "finalize", "--journal", str(journal), "--ledger-dir", str(self.ledger),
            "--exit-code", "0", "--ended-at", "1.0",
        )
        self.assertEqual(proc.returncode, 0)
        self.assertTrue(proc.stderr.startswith("verify-ledger.py: finalize: "), proc.stderr)
        self.assertIn("FileNotFoundError", proc.stderr)
        self.assertFalse((journal / "errors.log").exists())
        self.assertEqual(ledger_records(self.ledger), [])

    def test_concurrent_finalizes_append_intact_lines(self):
        long_plan = BASE_PLAN + [f"echo {'x' * 400} {i}" for i in range(60)]
        journals = [JournalFixture(self, long_plan) for _ in range(6)]
        for journal in journals:
            journal.run_steps(len(long_plan))
        procs = [
            subprocess.Popen(
                [sys.executable, str(TOOL), "finalize",
                 "--journal", str(journal.dir),
                 "--ledger-dir", str(self.ledger),
                 "--exit-code", "0",
                 "--ended-at", "2000.5"],
                env=hermetic_env(),
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            for journal in journals
        ]
        for proc in procs:
            self.assertEqual(proc.wait(timeout=120), 0)
        records = ledger_records(self.ledger)
        self.assertEqual(
            sorted(r["run_id"] for r in records), sorted(j.run_id for j in journals)
        )
        for record in records:
            self.assertEqual(len(record["steps"]), len(long_plan))



def sccache_stats(call):
    """The `sccache --show-stats --stats-format=json` shape (sccache 0.14), counters keyed by call."""
    return {
        "stats": {
            "compile_requests": 1000 + call,
            "requests_not_cacheable": 300 + call,
            "cache_hits": {"counts": {"Rust": 500 + 7 * call, "C/C++": 40}, "adv_counts": {"rust": 500 + 7 * call}},
            "cache_misses": {"counts": {"Rust": 200 + call}, "adv_counts": {"rust": 200 + call}},
            "cache_errors": {"counts": {}, "adv_counts": {}},
        },
        "cache_location": 'Local disk: "/tmp/sccache"',
        "cache_size": 1234,
        "max_cache_size": 5678,
        "use_preprocessor_cache_mode": True,
        "version": "0.14.0",
        "basedirs": [],
    }


def write_executable(path, text):
    path.write_text(text)
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def make_stub_sccache(test):
    """A stub `sccache` whose Nth call prints sccache_stats(N)."""
    bin_dir = Path(tempfile.mkdtemp(prefix="vl-stubbin-"))
    test.addCleanup(shutil.rmtree, bin_dir, True)
    counter = bin_dir / "calls"
    counter.write_text("0")
    write_executable(
        bin_dir / "sccache",
        f"""#!{sys.executable}
import json, sys
sys.path.insert(0, {str(Path(__file__).resolve().parent)!r})
from test_verify_ledger_cli import sccache_stats
counter = {str(counter)!r}
n = int(open(counter).read()) + 1
open(counter, "w").write(str(n))
assert sys.argv[1:] == ["--show-stats", "--stats-format=json"], sys.argv
print(json.dumps(sccache_stats(n)))
""",
    )
    return bin_dir


class FakeProc:
    """A /proc-shaped tree: <pid>/{cmdline,stat,comm}, loadavg, pressure/cpu."""

    def __init__(self, test):
        self.root = Path(tempfile.mkdtemp(prefix="vl-proc-"))
        test.addCleanup(shutil.rmtree, self.root, True)
        (self.root / "loadavg").write_text("3.52 2.10 1.00 2/1234 5678\n")
        (self.root / "pressure").mkdir()
        (self.root / "pressure" / "cpu").write_text(
            "some avg10=12.34 avg60=8.00 avg300=4.00 total=123456\n"
            "full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
        )
        (self.root / "self").mkdir()

    def add(self, pid, ppid, comm, argv, cwd=None):
        d = self.root / str(pid)
        d.mkdir()
        (d / "cmdline").write_bytes(b"".join(a.encode() + b"\0" for a in argv))
        (d / "stat").write_text(f"{pid} ({comm}) S {ppid} {pid} {pid} 0 -1 4194560 0 0 0 0\n")
        (d / "comm").write_text(comm + "\n")
        if cwd is not None:
            (d / "cwd").symlink_to(cwd)

    def remove(self, pid):
        shutil.rmtree(self.root / str(pid))


SELF_PID = 100
VERIFY_TEST_ARGV = ["bash", "./scripts/verify.sh", "test", "--scope", "all"]


def populated_proc(test):
    proc = FakeProc(test)
    proc.add(1, 0, "systemd", ["/sbin/init"])
    # this run: root, a forked subshell, its cargo (all excluded)
    proc.add(SELF_PID, 1, "bash", VERIFY_TEST_ARGV)
    proc.add(101, SELF_PID, "bash", VERIFY_TEST_ARGV)
    proc.add(102, 101, "cargo", ["cargo", "nextest", "run", "--workspace"])
    proc.add(103, 102, "rustc", ["rustc", "--crate-name", "a"])
    # other run A: root under init, fork, cargo under the fork, a psi-gate child
    proc.add(200, 1, "bash", ["bash", "./scripts/verify.sh", "test", "--scope", "branch"])
    proc.add(201, 200, "bash", ["bash", "./scripts/verify.sh", "test", "--scope", "branch"])
    proc.add(202, 201, "cargo", ["cargo", "build", "--release"])
    proc.add(203, 200, "verify.sh", ["/bin/bash", "./scripts/verify.sh", "psi-gate"])
    # other run B: launched by an orchestrator, absolute path, `all`
    proc.add(50, 1, "python3", ["python3", "-m", "orchestrator"])
    proc.add(300, 50, "bash", ["bash", "/w/lane/scripts/verify.sh", "all", "--profile", "both"])
    proc.add(301, 300, "bash", ["bash", "/w/lane/scripts/verify.sh", "all", "--profile", "both"])
    proc.add(302, 301, "cargo", ["cargo", "clippy", "--workspace"])
    # a --print-plan oracle run is not a run
    proc.add(400, 1, "bash", ["bash", "scripts/verify.sh", "test", "--print-plan"])
    # an agent's cargo, outside any verify
    proc.add(499, 1, "claude", ["claude", "--print"])
    proc.add(500, 499, "cargo", ["cargo", "check"])
    # rustc parented by the sccache daemon, and a comm carrying spaces
    proc.add(600, 1, "sccache", ["sccache"])
    proc.add(601, 600, "rustc", ["rustc", "--crate-name", "b"])
    proc.add(700, 1, "tmux: server", ["tmux"])
    return proc


class HarnessAncestorTests(unittest.TestCase):
    """verify.sh's default (production) ledger refuses a run beneath reify's infra harness."""

    def setUp(self):
        self.proc = FakeProc(self)
        self.proc.add(1, 0, "systemd", ["/sbin/init"])

    def ancestor(self, self_pid):
        run = run_tool(
            "harness-ancestor", "--self-pid", str(self_pid),
            env=hermetic_env(REIFY_VERIFY_LEDGER_PROC_ROOT=str(self.proc.root)),
        )
        self.assertEqual((run.returncode, run.stderr), (0, ""))
        return json.loads(run.stdout) if run.stdout else None

    def test_nearest_harness_ancestor_is_printed(self):
        harnesses = {
            "bash suite": (["/bin/bash", "tests/infra/test_verify_confirm_failed.sh"], "/w/lane"),
            "python suite": (["python3", "/w/lane/tests/infra/test_verify_ledger_e2e.py"], "/"),
            "run_all": (["/bin/bash", "/w/lane/tests/infra/run_all.sh"], "/"),
            "cwd-relative suite": (["/bin/bash", "test_verify_scope.sh"], "/w/lane/tests/infra"),
        }
        for pid, (name, (argv, cwd)) in enumerate(harnesses.items(), start=10):
            with self.subTest(harness=name):
                self.proc.add(pid, 1, "x", argv, cwd=cwd)
                self.proc.add(pid + 100, pid, "bash", ["/bin/bash", "-c", "./scripts/verify.sh test"])
                self.proc.add(pid + 200, pid + 100, "bash", VERIFY_TEST_ARGV, cwd="/w/lane")
                self.assertEqual(self.ancestor(pid + 200), argv)

    def test_production_ancestry_has_none(self):
        self.proc.add(50, 1, "python3", ["python3", "-m", "orchestrator"], cwd="/w/df")
        self.proc.add(51, 50, "bash", ["/bin/bash", "-c", "./scripts/verify.sh test --include-infra"], cwd="/w/lane")
        self.proc.add(52, 51, "bash", VERIFY_TEST_ARGV, cwd="/w/lane")
        self.assertIsNone(self.ancestor(52))

    def test_a_test_script_outside_tests_infra_is_not_the_harness(self):
        self.proc.add(60, 1, "bash", ["bash", "/tmp/ra-fixture/infra/test_pool_a.sh"], cwd="/tmp")
        self.proc.add(61, 60, "bash", VERIFY_TEST_ARGV, cwd="/w/lane")
        self.assertIsNone(self.ancestor(61))

    def test_a_vanished_parent_ends_the_walk(self):
        self.proc.add(71, 70, "bash", VERIFY_TEST_ARGV, cwd="/w/lane")
        self.assertIsNone(self.ancestor(71))


def boundary(journal, index, edge, env, junit=None, at=None):
    args = [
        "boundary",
        "--journal", str(journal.dir),
        "--index", str(index),
        "--edge", edge,
        "--at", str(at if at is not None else time.time()),
        "--self-pid", str(SELF_PID),
    ]
    if junit is not None:
        args += ["--junit", str(junit)]
    proc = run_tool(*args, env=env)
    if proc.returncode != 0 or proc.stdout:
        raise AssertionError(f"boundary rc={proc.returncode} stdout={proc.stdout!r} stderr={proc.stderr}")


def junit_xml(timestamp, secs, tests=12, failures=1):
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        f'<testsuites name="nextest-run" tests="{tests}" failures="{failures}" errors="0" '
        f'uuid="u" timestamp="{timestamp}" time="{secs}">\n'
        '    <testsuite name="a::b" tests="1" disabled="0" errors="0" failures="0">\n'
        '        <testcase name="t" classname="a::b" timestamp="x" time="0.1"></testcase>\n'
        "    </testsuite>\n"
        "</testsuites>\n"
    )


CLIPPY_INDEX = 1
DEBUG_NEXTEST_INDEX = 4


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        self.ledger = Path(tempfile.mkdtemp(prefix="vl-ledger-"))
        self.addCleanup(shutil.rmtree, self.ledger, True)
        self.proc = populated_proc(self)
        self.journal = JournalFixture(self, BASE_PLAN)

    def env(self, **overrides):
        base = hermetic_env(REIFY_VERIFY_LEDGER_PROC_ROOT=str(self.proc.root))
        base.pop("RUSTC_WRAPPER", None)
        base.update(overrides)
        return base

    def finalized_step(self, index):
        self.journal.finalize(self.ledger, 0)
        (record,) = ledger_records(self.ledger)
        self.assertEqual(record["instrument_errors"], [])
        return record["steps"][index]

    def test_sccache_raw_objects_at_both_edges(self):
        stub = make_stub_sccache(self)
        env = self.env(PATH=f"{stub}{os.pathsep}{os.environ['PATH']}", RUSTC_WRAPPER="sccache")
        self.journal.event(ev="step_begin", index=CLIPPY_INDEX, at=1000.0)
        boundary(self.journal, CLIPPY_INDEX, "before", env)
        self.journal.event(ev="step_end", index=CLIPPY_INDEX, at=1100.0, rc=0)
        boundary(self.journal, CLIPPY_INDEX, "after", env)

        events = load_events(self.journal)
        self.assertEqual([e["ev"] for e in events if e["ev"] == "snapshot"], ["snapshot", "snapshot"])
        step = self.finalized_step(CLIPPY_INDEX)
        self.assertEqual(step["sccache"], {"before": sccache_stats(1), "after": sccache_stats(2)})

    def test_sccache_unavailable_without_sccache_wrapper(self):
        for wrapper in (None, "/usr/bin/ccache"):
            with self.subTest(wrapper=wrapper):
                journal = JournalFixture(self, BASE_PLAN)
                env = self.env() if wrapper is None else self.env(RUSTC_WRAPPER=wrapper)
                boundary(journal, CLIPPY_INDEX, "before", env)
                boundary(journal, CLIPPY_INDEX, "after", env)
                ledger = Path(tempfile.mkdtemp(prefix="vl-ledger-"))
                self.addCleanup(shutil.rmtree, ledger, True)
                journal.finalize(ledger, 0)
                (record,) = ledger_records(ledger)
                step = record["steps"][CLIPPY_INDEX]
                for edge in ("before", "after"):
                    self.assertIs(step["sccache"][edge]["available"], False)
                    self.assertTrue(step["sccache"][edge]["reason"])
                    self.assertEqual(step["concurrency"][edge]["other_verify_runs"], 2)

    def test_concurrency_counts_from_proc_scan(self):
        boundary(self.journal, CLIPPY_INDEX, "before", self.env())
        for pid in (302, 301, 300):
            self.proc.remove(pid)
        boundary(self.journal, CLIPPY_INDEX, "after", self.env())
        step = self.finalized_step(CLIPPY_INDEX)
        host = {"loadavg_1": 3.52, "psi_cpu_some_avg10": 12.34}
        self.assertEqual(
            step["concurrency"]["before"],
            {
                "other_verify_runs": 2,
                "cargo_in_other_verifies": 2,
                "cargo_outside_verifies": 1,
                "rustc_total": 2,
                "host": host,
            },
        )
        self.assertEqual(
            step["concurrency"]["after"],
            {
                "other_verify_runs": 1,
                "cargo_in_other_verifies": 1,
                "cargo_outside_verifies": 1,
                "rustc_total": 2,
                "host": host,
            },
        )

    def test_host_fields_null_when_absent(self):
        (self.proc.root / "pressure" / "cpu").unlink()
        boundary(self.journal, CLIPPY_INDEX, "before", self.env())
        step = self.finalized_step(CLIPPY_INDEX)
        self.assertIsNone(step["concurrency"]["before"]["host"]["psi_cpu_some_avg10"])

    def _nextest_step(self, junit_writer):
        begin = time.time() - 50
        self.journal.event(ev="step_begin", index=DEBUG_NEXTEST_INDEX, at=begin)
        junit = Path(self.journal.dir) / "reify-confirm.xml"
        junit_writer(junit, begin)
        end = begin + 60
        self.journal.event(ev="step_end", index=DEBUG_NEXTEST_INDEX, at=end, rc=0)
        boundary(self.journal, DEBUG_NEXTEST_INDEX, "after", self.env(), junit=junit, at=end)
        return begin, self.finalized_step(DEBUG_NEXTEST_INDEX)["nextest"]

    def test_nextest_split_from_fresh_junit(self):
        def write(path, begin):
            exec_start = datetime.fromtimestamp(begin + 20, timezone(timedelta(hours=1)))
            path.write_text(junit_xml(exec_start.isoformat(timespec="milliseconds"), "34.791"))

        begin, nextest = self._nextest_step(write)
        self.assertAlmostEqual(nextest["exec_started_at"], begin + 20, places=2)
        self.assertAlmostEqual(nextest["exec_secs"], 34.791, places=3)
        self.assertAlmostEqual(nextest["pre_exec_secs"], 20.0, places=2)
        self.assertAlmostEqual(nextest["post_exec_secs"], 60 - 20 - 34.791, places=2)
        self.assertEqual(nextest["tests"], 12)
        self.assertEqual(nextest["failures"], 1)

    def test_nextest_stale_junit(self):
        def write(path, begin):
            path.write_text(junit_xml("2020-01-01T00:00:00.000+00:00", "1.0"))
            os.utime(path, (begin - 100, begin - 100))

        _, nextest = self._nextest_step(write)
        self.assertEqual(nextest, {"available": False, "reason": "stale-junit"})

    def test_nextest_missing_junit(self):
        _, nextest = self._nextest_step(lambda path, begin: None)
        self.assertEqual(nextest, {"available": False, "reason": "no-junit"})


def stats_with(hits, misses, not_cacheable):
    return {
        "stats": {
            "requests_not_cacheable": not_cacheable,
            "cache_hits": {"counts": {"Rust": hits - 1, "C/C++": 1}, "adv_counts": {}},
            "cache_misses": {"counts": {"Rust": misses}, "adv_counts": {}},
        },
        "version": "0.14.0",
    }


def conc(other_runs, agent_cargo=0):
    return {
        "other_verify_runs": other_runs,
        "cargo_in_other_verifies": 0,
        "cargo_outside_verifies": agent_cargo,
        "rustc_total": 0,
        "host": {"loadavg_1": 1.0, "psi_cpu_some_avg10": 0.0},
    }


def sample_step(index, before_runs, after_runs, d_hits, d_misses, d_nc=0, before=None, after=None):
    base_hits, base_misses, base_nc = 1000, 400, 50
    return {
        "index": index,
        "phase": "clippy",
        "sccache": {
            "before": before or stats_with(base_hits, base_misses, base_nc),
            "after": after or stats_with(base_hits + d_hits, base_misses + d_misses, base_nc + d_nc),
        },
        "concurrency": {"before": conc(before_runs), "after": conc(after_runs)},
    }


UNAVAILABLE = {"available": False, "reason": "rustc-wrapper-not-sccache"}


class SccacheReportTests(unittest.TestCase):
    def setUp(self):
        self.ledger = Path(tempfile.mkdtemp(prefix="vl-ledger-"))
        self.addCleanup(shutil.rmtree, self.ledger, True)
        records = [
            {"schema": "reify.verify-run/1", "run_id": "a", "steps": [
                sample_step(0, 0, 0, 10, 0, d_nc=3),
                sample_step(1, 0, 0, 5, 5),
                {"index": 2, "phase": "preflight"},
                sample_step(3, 1, 2, 4, 4, d_nc=1),
            ]},
            {"schema": "reify.verify-run/1", "run_id": "b", "steps": [
                sample_step(0, 0, 0, 0, 0),
                sample_step(1, 1, 1, 0, 0),
                sample_step(2, 2, 0, 1, 3),
                sample_step(3, 0, 0, 0, 0, before=UNAVAILABLE),
                sample_step(4, 0, 0, 0, 0, after=UNAVAILABLE),
                sample_step(5, 0, 0, -5, 2),
            ]},
        ]
        lines = [json.dumps(r) for r in records] + ['{"schema": "reify.verify-run/1", "run_id": "trunc']
        self.ledger_file = self.ledger / "verify-runs.jsonl"
        self.ledger_file.write_text("\n".join(lines) + "\n")

    def report(self, *extra):
        before = self.ledger_file.read_bytes()
        proc = run_tool("sccache-report", "--ledger-dir", str(self.ledger), *extra)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(self.ledger_file.read_bytes(), before)
        self.assertEqual(sorted(p.name for p in self.ledger.iterdir()), ["verify-runs.jsonl"])
        return json.loads(proc.stdout)

    def test_buckets_zero_first_with_deltas(self):
        report = self.report()
        self.assertEqual(report["min_samples"], 10)
        self.assertEqual(
            report["buckets"],
            [
                {"concurrency": 0, "samples": 3, "hits": 15, "misses": 5, "not_cacheable": 3,
                 "hit_rate": 0.75, "conclusive": False},
                {"concurrency": 1, "samples": 1, "hits": 0, "misses": 0, "not_cacheable": 0,
                 "hit_rate": None, "conclusive": False},
                {"concurrency": 2, "samples": 2, "hits": 5, "misses": 7, "not_cacheable": 1,
                 "hit_rate": 5 / 12, "conclusive": False},
            ],
        )

    def test_discarded_pairs_are_counted(self):
        self.assertEqual(
            self.report()["discarded"],
            {"sccache-unavailable": 2, "counter-reset": 1, "malformed-record": 1},
        )

    def test_min_samples_sets_conclusive(self):
        buckets = self.report("--min-samples", "2")["buckets"]
        self.assertEqual([b["conclusive"] for b in buckets], [True, False, True])

    def test_malformed_steps_fail_loudly(self):
        self.ledger_file.write_text(json.dumps({"schema": "reify.verify-run/1", "run_id": "c", "steps": 5}) + "\n")
        proc = run_tool("sccache-report", "--ledger-dir", str(self.ledger))
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(proc.stdout, "")
        self.assertIn("TypeError", proc.stderr)

    def test_empty_ledger(self):
        empty = Path(tempfile.mkdtemp(prefix="vl-ledger-"))
        self.addCleanup(shutil.rmtree, empty, True)
        proc = run_tool("sccache-report", "--ledger-dir", str(empty))
        self.assertEqual(json.loads(proc.stdout), {"min_samples": 10, "buckets": [], "discarded": {}})


def phase_step(phase, wall, runs=None, cargo=(0, 0), nextest=None):
    """One record step; `runs` / `cargo` are (before, after) concurrency counts."""
    step = {"phase": phase, "wall_secs": wall}
    if runs is not None:
        step["concurrency"] = {"before": conc(runs[0], cargo[0]), "after": conc(runs[1], cargo[1])}
    if nextest is not None:
        step["nextest"] = nextest
    return step


def nextest_split_of(pre_exec, exec_secs):
    return {"exec_started_at": 0.0, "exec_secs": exec_secs, "pre_exec_secs": pre_exec, "post_exec_secs": 1.0}


def run_record(started_at, wall, steps, role="merge", action="test", verdict="pass"):
    return {
        "schema": "reify.verify-run/1",
        "run_id": f"{role}-{action}-{verdict}-{started_at}",
        "role": role,
        "action": action,
        "profile": "both",
        "scope": "all",
        "started_at": started_at,
        "wall_secs": wall,
        "verdict": verdict,
        "steps": steps,
    }


def iso_week(epoch):
    year, week, _ = datetime.fromtimestamp(epoch, timezone.utc).isocalendar()
    return f"{year}-W{week:02d}"


def at_utc(*fields):
    return datetime(*fields, tzinfo=timezone.utc).timestamp()


class PhaseReportTests(unittest.TestCase):
    WEEK1 = at_utc(2026, 11, 18, 12)
    WEEK2 = WEEK1 + 7 * 86400
    DEFAULT_FILTER = {"role": "merge", "action": "test", "verdict": "pass"}

    def setUp(self):
        self.ledger = Path(tempfile.mkdtemp(prefix="vl-phase-"))
        self.addCleanup(shutil.rmtree, self.ledger, True)

    def write_ledger(self, records, extra_lines=()):
        lines = [json.dumps(record) for record in records] + list(extra_lines)
        (self.ledger / "verify-runs.jsonl").write_text("".join(line + "\n" for line in lines))

    def standard_ledger(self):
        week1, week2 = self.WEEK1, self.WEEK2
        self.write_ledger(
            [
                run_record(week2, 2500, [
                    phase_step("release_nextest", 350, runs=(0, 0)),
                    phase_step("debug_nextest", 1100, runs=(2, 1),
                               nextest={"available": False, "reason": "stale-junit"}),
                    phase_step("infra_pool", 600),
                ]),
                run_record(week1 + 3600, 3000, [
                    phase_step("test_slot_acquire", 1),
                    phase_step("debug_nextest", 1400, runs=(1, 2), nextest=nextest_split_of(500, 800)),
                    phase_step("test_slot_acquire", 3),
                    phase_step("infra_pool", 700),
                ]),
                run_record(week1, 2000, [
                    phase_step("preflight", None),
                    phase_step("debug_nextest", 1000, runs=(0, 0), nextest=nextest_split_of(300, 600)),
                    phase_step("infra_pool", 500),
                    phase_step("test_slot_acquire", 2),
                ]),
                run_record(week1 + 7200, 2600, [
                    phase_step("debug_nextest", 1200, runs=(0, 0), nextest=nextest_split_of(400, 700)),
                    phase_step("release_nextest", 300, runs=(0, 0),
                               nextest={"available": False, "reason": "no-junit"}),
                    phase_step("infra_pool", 900),
                ]),
                run_record(week1, 240, [phase_step("clippy", 200, runs=(0, 0))], action="lint"),
                run_record(week1, 900, [phase_step("debug_nextest", 800, runs=(0, 0))], role="task"),
                run_record(week1, 1500, [phase_step("debug_nextest", 1500, runs=(0, 0))], verdict="fail"),
                run_record(week1, 1700, [phase_step("infra_pool", 1600)]),
            ],
            extra_lines=['{"schema": "reify.verify-run/1", "run_id": "trunc'],
        )

    def report(self, *extra, env=None):
        before = {path.name: path.read_bytes() for path in self.ledger.iterdir()}
        proc = run_tool("phase-report", "--ledger-dir", str(self.ledger), *extra, env=env)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stderr, "")
        self.assertEqual({path.name: path.read_bytes() for path in self.ledger.iterdir()}, before)
        return json.loads(proc.stdout)

    def test_weekly_groups_and_strata(self):
        self.standard_ledger()
        report = self.report()
        self.assertEqual(report["filter"], self.DEFAULT_FILTER)
        self.assertEqual(report["stratify"], "verify-runs")
        self.assertEqual(report["min_samples"], 10)
        self.assertEqual(
            report["groups"],
            [
                {"group": iso_week(self.WEEK1), "strata": [
                    {"stratum": 0, "samples": 2, "conclusive": False,
                     "wall_secs": {"median": 2300, "p90": 2600},
                     "phases": {
                         "debug_nextest": {"samples": 2, "median": 1100, "p90": 1200},
                         "infra_pool": {"samples": 2, "median": 700, "p90": 900},
                         "test_slot_acquire": {"samples": 1, "median": 2, "p90": 2},
                         "release_nextest": {"samples": 1, "median": 300, "p90": 300},
                     },
                     "debug_nextest_split": {"samples": 2, "pre_exec_secs": 350, "exec_secs": 650}},
                    {"stratum": 2, "samples": 1, "conclusive": False,
                     "wall_secs": {"median": 3000, "p90": 3000},
                     "phases": {
                         "test_slot_acquire": {"samples": 1, "median": 4, "p90": 4},
                         "debug_nextest": {"samples": 1, "median": 1400, "p90": 1400},
                         "infra_pool": {"samples": 1, "median": 700, "p90": 700},
                     },
                     "debug_nextest_split": {"samples": 1, "pre_exec_secs": 500, "exec_secs": 800}},
                ]},
                {"group": iso_week(self.WEEK2), "strata": [
                    {"stratum": 2, "samples": 1, "conclusive": False,
                     "wall_secs": {"median": 2500, "p90": 2500},
                     "phases": {
                         "release_nextest": {"samples": 1, "median": 350, "p90": 350},
                         "debug_nextest": {"samples": 1, "median": 1100, "p90": 1100},
                         "infra_pool": {"samples": 1, "median": 600, "p90": 600},
                     },
                     "debug_nextest_split": {"samples": 0, "pre_exec_secs": None, "exec_secs": None}},
                ]},
            ],
        )
        self.assertNotEqual(iso_week(self.WEEK1), iso_week(self.WEEK2))

    def test_discarded_out_of_population_records_are_not_counted(self):
        self.standard_ledger()
        self.assertEqual(self.report()["discarded"], {"no-concurrency": 1, "malformed-record": 1})

    def test_p90_is_nearest_rank_over_many_records(self):
        walls = [100 * k for k in range(1, 13)]
        self.write_ledger([
            run_record(self.WEEK1 + k, wall, [phase_step("debug_nextest", wall, runs=(1, 1))])
            for k, wall in enumerate(walls)
        ])
        stratum = self.report()["groups"][0]["strata"][0]
        self.assertEqual(stratum["samples"], 12)
        self.assertTrue(stratum["conclusive"])
        self.assertEqual(stratum["wall_secs"], {"median": 650, "p90": 1100})

    def test_min_samples_sets_conclusive(self):
        self.standard_ledger()
        groups = self.report("--min-samples", "2")["groups"]
        self.assertEqual(
            [[s["conclusive"] for s in group["strata"]] for group in groups],
            [[True, False], [False]],
        )

    def test_action_selects_the_lint_leg(self):
        self.standard_ledger()
        report = self.report("--action", "lint")
        self.assertEqual(report["filter"], {**self.DEFAULT_FILTER, "action": "lint"})
        self.assertEqual(
            report["groups"],
            [{"group": iso_week(self.WEEK1), "strata": [
                {"stratum": 0, "samples": 1, "conclusive": False,
                 "wall_secs": {"median": 240, "p90": 240},
                 "phases": {"clippy": {"samples": 1, "median": 200, "p90": 200}},
                 "debug_nextest_split": {"samples": 0, "pre_exec_secs": None, "exec_secs": None}},
            ]}],
        )
        self.assertEqual(report["discarded"], {"malformed-record": 1})

    def test_untimed_record_is_discarded(self):
        self.write_ledger([
            run_record(None, 2000, [phase_step("debug_nextest", 1000, runs=(0, 0))]),
            run_record(self.WEEK1, None, [phase_step("debug_nextest", 1000, runs=(0, 0))]),
        ])
        report = self.report()
        self.assertEqual(report["groups"], [])
        self.assertEqual(report["discarded"], {"untimed": 2})

    def test_empty_ledger(self):
        report = self.report()
        self.assertEqual(report["groups"], [])
        self.assertEqual(report["discarded"], {})

    def test_week_label_is_the_utc_iso_year_and_week(self):
        labels = {
            at_utc(2027, 1, 1, 0, 30): "2026-W53",
            at_utc(2026, 11, 22, 23, 30): "2026-W47",
            at_utc(2026, 11, 23, 0, 30): "2026-W48",
        }
        walls = {label: 1000 + k for k, label in enumerate(labels.values())}
        self.write_ledger([
            run_record(epoch, walls[label], [phase_step("debug_nextest", 900, runs=(0, 0))])
            for epoch, label in labels.items()
        ])
        for tz in ("UTC0", "XST-14", "XWT+12"):
            with self.subTest(tz=tz):
                report = self.report(env=hermetic_env(TZ=tz))
                self.assertEqual(
                    {group["group"]: group["strata"][0]["wall_secs"]["median"] for group in report["groups"]},
                    walls,
                )

    def test_malformed_steps_fail_loudly(self):
        self.write_ledger([run_record(self.WEEK1, 2000, 5)])
        proc = run_tool("phase-report", "--ledger-dir", str(self.ledger))
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(proc.stdout, "")
        self.assertIn("TypeError", proc.stderr)

    def window_ledger(self):
        t0, t1, t2 = at_utc(2026, 11, 16), at_utc(2026, 11, 23), at_utc(2026, 11, 30)
        self.write_ledger([
            run_record(t0 + 3600, 1000, [phase_step("debug_nextest", 900, runs=(0, 0))]),
            run_record(t1, 2000, [phase_step("debug_nextest", 1900, runs=(0, 0))]),
            run_record(t1 + 3 * 86400, 2400, [phase_step("debug_nextest", 2300, runs=(0, 0))]),
            run_record(t2, 3000, [phase_step("debug_nextest", 2900, runs=(0, 0))]),
            run_record(t0 - 1, 4000, [phase_step("debug_nextest", 3900, runs=(0, 0))]),
        ])

    def test_windows_group_by_start_in_cli_order(self):
        self.window_ledger()
        report = self.report(
            "--window", "late=2026-11-23T02:00:00+02:00/2026-11-30T00:00:00",
            "--window", "early=2026-11-16T00:00:00/2026-11-23T00:00:00",
            "--window", "idle=2026-12-01T00:00:00/2026-12-02T00:00:00",
        )
        self.assertEqual([group["group"] for group in report["groups"]], ["late", "early", "idle"])
        late, early, idle = report["groups"]
        self.assertEqual(
            [(s["stratum"], s["samples"], s["wall_secs"]["median"]) for s in late["strata"]], [(0, 2, 2200)]
        )
        self.assertEqual(
            [(s["stratum"], s["samples"], s["wall_secs"]["median"]) for s in early["strata"]], [(0, 1, 1000)]
        )
        self.assertEqual(idle["strata"], [])
        self.assertEqual(report["discarded"], {"outside-windows": 2})
        self.assertNotIn("comparison", report)

    def assert_usage_error(self, *args, mentions=()):
        proc = run_tool("phase-report", "--ledger-dir", str(self.ledger), *args)
        self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
        self.assertEqual(proc.stdout, "")
        self.assertNotIn("unrecognized arguments", proc.stderr)
        for needle in mentions:
            self.assertIn(needle, proc.stderr)
        return proc.stderr

    def test_overlapping_windows_name_both_labels_and_ranges(self):
        self.standard_ledger()
        self.assert_usage_error(
            "--window", "alpha=2026-11-01T00:00:00/2026-11-10T00:00:00",
            "--window", "beta=2026-11-05T00:00:00/2026-11-15T00:00:00",
            mentions=("overlap", "alpha", "beta", "2026-11-01", "2026-11-10", "2026-11-05", "2026-11-15"),
        )

    def test_malformed_window_specs_exit_2(self):
        self.standard_ledger()
        for spec in (
            "2026-11-01T00:00:00/2026-11-10T00:00:00",
            "a=2026-11-01T00:00:00",
            "a=notadate/2026-11-10T00:00:00",
            "a=2026-11-01T00:00:00/never",
            "=2026-11-01T00:00:00/2026-11-10T00:00:00",
            "a=2026-11-10T00:00:00/2026-11-01T00:00:00",
        ):
            with self.subTest(spec=spec):
                self.assert_usage_error("--window", spec, mentions=(spec,))

    def test_duplicate_window_label_exits_2(self):
        self.standard_ledger()
        self.assert_usage_error(
            "--window", "same=2026-11-01T00:00:00/2026-11-05T00:00:00",
            "--window", "same=2026-11-10T00:00:00/2026-11-15T00:00:00",
            mentions=("duplicate", "same"),
        )

    def test_agent_cargo_stratum_is_independent_of_verify_runs(self):
        self.write_ledger([
            run_record(self.WEEK1, 3000, [
                phase_step("debug_nextest", 2000, runs=(1, 1), cargo=(0, 3)),
                phase_step("release_nextest", 800, runs=(2, 0), cargo=(1, 1)),
            ]),
            run_record(self.WEEK1 + 60, 1000, [phase_step("debug_nextest", 900, runs=(0, 0), cargo=(1, 0))]),
        ])

        def strata(report):
            return [(s["stratum"], s["wall_secs"]["median"]) for s in report["groups"][0]["strata"]]

        by_runs = self.report()
        self.assertEqual(by_runs["stratify"], "verify-runs")
        self.assertEqual(strata(by_runs), [(0, 1000), (2, 3000)])
        by_cargo = self.report("--stratify", "agent-cargo")
        self.assertEqual(by_cargo["stratify"], "agent-cargo")
        self.assertEqual(strata(by_cargo), [(1, 1000), (3, 3000)])

    ARM_A, ARM_B = at_utc(2026, 11, 2), at_utc(2026, 11, 9)
    AB_WINDOWS = (
        "--window", "w100=2026-11-02T00:00:00/2026-11-09T00:00:00",
        "--window", "w300=2026-11-09T00:00:00/2026-11-16T00:00:00",
    )

    @staticmethod
    def arm(start, stratum, walls, release_in=None):
        """Records in stratum `stratum`: debug_nextest = wall - 600; release_nextest in the first `release_in`."""
        records = []
        for k, wall in enumerate(walls):
            steps = [phase_step("debug_nextest", wall - 600, runs=(stratum, stratum))]
            if release_in is not None and k < release_in:
                steps.append(phase_step("release_nextest", 300 + k))
            records.append(run_record(start + 3600 * stratum + 60 * k, wall, steps))
        return records

    def compare(self, *extra):
        return self.report(*self.AB_WINDOWS, "--compare", "w100", "w300", *extra)["comparison"]

    def test_compare_constant_arms_give_an_exact_interval(self):
        self.write_ledger(self.arm(self.ARM_A, 1, [3600] * 3) + self.arm(self.ARM_B, 1, [3000] * 3))
        comparison = self.compare("--min-samples", "3", "--bootstrap-reps", "200", "--seed", "5")
        exact = {"median_diff": -600, "low": -600, "high": -600}
        self.assertEqual(
            comparison,
            {"a": "w100", "b": "w300", "bootstrap": {"reps": 200, "seed": 5, "level": 0.95}, "strata": [
                {"stratum": 1, "samples": {"a": 3, "b": 3}, "conclusive": True,
                 "wall_secs": exact, "phases": {"debug_nextest": exact}},
            ]},
        )

    def test_compare_identical_arms_give_zero(self):
        self.write_ledger(self.arm(self.ARM_A, 2, [3600] * 4) + self.arm(self.ARM_B, 2, [3600] * 4))
        (stratum,) = self.compare("--min-samples", "4")["strata"]
        self.assertEqual(stratum["wall_secs"], {"median_diff": 0, "low": 0, "high": 0})

    def test_compare_defaults_and_same_seed_is_deterministic(self):
        self.write_ledger(
            self.arm(self.ARM_A, 1, [3000, 3300, 3600, 4000, 4200])
            + self.arm(self.ARM_B, 1, [2800, 2900, 3500, 3700, 3900])
        )
        args = ("phase-report", "--ledger-dir", str(self.ledger), *self.AB_WINDOWS,
                "--compare", "w100", "w300", "--min-samples", "5")
        first, second = run_tool(*args), run_tool(*args)
        self.assertEqual((first.returncode, second.returncode), (0, 0), first.stderr + second.stderr)
        self.assertEqual(first.stdout, second.stdout)
        comparison = json.loads(first.stdout)["comparison"]
        self.assertEqual(comparison["bootstrap"], {"reps": 2000, "seed": 0, "level": 0.95})
        wall = comparison["strata"][0]["wall_secs"]
        self.assertEqual(wall["median_diff"], 3500 - 3600)
        self.assertLessEqual(wall["low"], wall["high"])

    def test_compare_thin_or_one_sided_stratum_is_null(self):
        self.write_ledger(
            self.arm(self.ARM_A, 1, [3600] * 3) + self.arm(self.ARM_B, 1, [3000] * 3)
            + self.arm(self.ARM_A, 2, [4000] * 3) + self.arm(self.ARM_B, 2, [3900])
            + self.arm(self.ARM_B, 3, [5000, 5100])
        )
        strata = self.compare("--min-samples", "3")["strata"]
        self.assertEqual([s["stratum"] for s in strata], [1, 2, 3])
        self.assertTrue(strata[0]["conclusive"])
        self.assertEqual(
            strata[1:],
            [
                {"stratum": 2, "samples": {"a": 3, "b": 1}, "conclusive": False,
                 "wall_secs": None, "phases": {"debug_nextest": None}},
                {"stratum": 3, "samples": {"a": 0, "b": 2}, "conclusive": False,
                 "wall_secs": None, "phases": {"debug_nextest": None}},
            ],
        )

    def test_compare_thin_phase_is_null_while_wall_is_filled(self):
        self.write_ledger(
            self.arm(self.ARM_A, 1, [3600] * 3, release_in=3) + self.arm(self.ARM_B, 1, [3000] * 3, release_in=2)
        )
        (stratum,) = self.compare("--min-samples", "3")["strata"]
        self.assertTrue(stratum["conclusive"])
        self.assertEqual(stratum["wall_secs"]["median_diff"], -600)
        self.assertEqual(stratum["phases"]["debug_nextest"]["median_diff"], -600)
        self.assertIsNone(stratum["phases"]["release_nextest"])

    SPREAD_A = (3000, 3150, 3300, 3450, 3600, 3750, 3900, 4050, 4200, 4350, 4500)
    SPREAD_B = (2000, 2080, 2160, 2240, 2320, 2400, 2480, 2560, 2640, 2720)

    def spread_wall(self, *extra, compare=("w100", "w300")):
        self.write_ledger(self.arm(self.ARM_A, 2, self.SPREAD_A) + self.arm(self.ARM_B, 2, self.SPREAD_B))
        report = self.report(*self.AB_WINDOWS, "--compare", *compare, "--min-samples", "5", *extra)
        (stratum,) = report["comparison"]["strata"]
        return stratum["wall_secs"]

    def test_compare_interval_lies_strictly_inside_the_span_of_differences(self):
        wall = self.spread_wall()
        self.assertEqual(wall["median_diff"], statistics.median(self.SPREAD_B) - statistics.median(self.SPREAD_A))
        self.assertLess(wall["low"], wall["high"])
        self.assertLessEqual(min(self.SPREAD_B) - max(self.SPREAD_A), wall["low"])
        self.assertLessEqual(wall["high"], max(self.SPREAD_B) - min(self.SPREAD_A))
        self.assertLess(wall["high"], 0)

    def test_compare_seed_moves_the_interval_but_not_the_estimate(self):
        walls = [self.spread_wall("--seed", str(seed)) for seed in range(5)]
        self.assertEqual({wall["median_diff"] for wall in walls}, {walls[0]["median_diff"]})
        self.assertGreater(len({(wall["low"], wall["high"]) for wall in walls}), 1)

    def test_compare_reversed_negates_the_estimate(self):
        forward = self.spread_wall()
        backward = self.spread_wall(compare=("w300", "w100"))
        self.assertEqual(backward["median_diff"], -forward["median_diff"])
        self.assertLess(0, backward["low"])

    def test_compare_bootstrap_reps_below_one_exits_2(self):
        self.standard_ledger()
        self.assert_usage_error(
            *self.AB_WINDOWS, "--compare", "w100", "w300", "--bootstrap-reps", "0", mentions=("--bootstrap-reps",)
        )

    def test_every_conflict_is_reported_at_once(self):
        self.standard_ledger()
        self.assert_usage_error(
            "--window", "same=2026-11-01T00:00:00/2026-11-05T00:00:00",
            "--window", "same=2026-11-10T00:00:00/2026-11-15T00:00:00",
            "--compare", "same", "other", "--bootstrap-reps", "0",
            mentions=("duplicate window label 'same'", "'other'", "--bootstrap-reps"),
        )

    def test_compare_undefined_label_exits_2(self):
        self.standard_ledger()
        self.assert_usage_error(*self.AB_WINDOWS, "--compare", "w100", "w999", mentions=("w999",))

    def test_compare_without_windows_exits_2(self):
        self.standard_ledger()
        self.assert_usage_error("--compare", "w100", "w300", mentions=("--window",))


def load_events(journal):
    path = Path(journal.dir) / "journal.jsonl"
    return [json.loads(line) for line in path.read_text().splitlines()]


if __name__ == "__main__":
    unittest.main()
