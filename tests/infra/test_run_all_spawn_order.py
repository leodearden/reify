#!/usr/bin/env python3
"""
test_run_all_spawn_order.py — the order in which run_all.sh's pool starts its
members, and the weights file that order comes from.

SpawnOrderLib drives the public functions of
tests/infra/run-all-spawn-order-lib.sh through bash on a tempdir weights
file: spawn_order starts weighted names heaviest first, keeps ties and
unweighted names in input order and prints each name once; spawn_weights and
spawn_weights_malformed split the file's rows into well-formed and malformed.

RunAllSpawnOrder EXECUTES the real tests/infra/run_all.sh on a tempdir
fixture INFRA_DIR (private classification manifest, pool lock, flaky ledger
and TMPDIR, PSI disabled) at pool concurrency 1, where each worker writes its
member_start record before the next one starts, so the channel's member_start
records are in spawn order. With a weights file the pool starts its members
heaviest first and a weighted intra-run-serial member stays in the serial
phase; without one it starts them in discovered order. Either way every
member runs once and the `--- Running:` replay stays in discovered order.
Assertions are on order only; the one time bound is a hang guard.

run_all.sh discovers `test_*.sh` only; the gate runs this file through its
thin wrapper tests/infra/test_run_all_spawn_order.sh.
"""

import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import verify_events  # noqa: E402  (imported after sys.path manipulation)
from verify_events_lib import read_events  # noqa: E402
from run_all_fixture import run_all_env, write_executable  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]
RUN_ALL = REPO_ROOT / "tests" / "infra" / "run_all.sh"
SPAWN_ORDER_LIB = REPO_ROOT / "tests" / "infra" / "run-all-spawn-order-lib.sh"
WEIGHTS_FILENAME = "run-all-spawn-weights.manifest"

NAMES = ("test_a.sh", "test_b.sh", "test_c.sh", "test_d.sh", "test_e.sh")


def call_lib(lib, function, *args):
    """Source `lib` in a fresh bash and call `function args...`; the CompletedProcess."""
    return subprocess.run(
        ["bash", "-c", 'source "$1"; shift; "$@"', "_", str(lib), function, *map(str, args)],
        capture_output=True,
        text=True,
        timeout=60,
    )


class SpawnOrderLib(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="ra-spawn-order-"))
        self.addCleanup(shutil.rmtree, self.dir, True)

    def write_weights(self, *lines):
        (self.dir / WEIGHTS_FILENAME).write_text("".join(f"{line}\n" for line in lines))

    def call(self, function, *args):
        result = call_lib(SPAWN_ORDER_LIB, function, self.dir, *args)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def lines(self, function, *args):
        return self.call(function, *args).splitlines()

    def test_weighted_names_start_heaviest_first_and_ties_keep_input_order(self):
        self.write_weights("test_c.sh 300", "test_a.sh 50", "test_d.sh 50")
        self.assertEqual(
            self.lines("spawn_order", *NAMES),
            ["test_c.sh", "test_a.sh", "test_d.sh", "test_b.sh", "test_e.sh"],
        )

    def test_without_a_weights_file_the_order_is_the_input_order(self):
        self.assertEqual(self.lines("spawn_order", *NAMES), list(NAMES))

    def test_malformed_and_foreign_rows_are_inert(self):
        malformed = (
            "test_a.sh 12s",
            "test_b.sh 0",
            "test_b.sh 007",
            "test_c.sh 40 extra",
            "test_d.sh 900",
        )
        self.write_weights(
            "# expected durations",
            "",
            malformed[0],
            malformed[1],
            malformed[2],
            malformed[3],
            "test_d.sh 30",
            malformed[4],
            "test_ghost.sh 500",
        )
        self.assertEqual(
            self.lines("spawn_order", *NAMES),
            ["test_d.sh", "test_a.sh", "test_b.sh", "test_c.sh", "test_e.sh"],
        )
        self.assertEqual(self.lines("spawn_weights"), ["test_d.sh 30", "test_ghost.sh 500"])
        self.assertEqual(self.lines("spawn_weights_malformed"), list(malformed))

    def test_no_names_prints_nothing(self):
        self.write_weights("test_c.sh 300")
        self.assertEqual(self.call("spawn_order"), "")


POOL_MEMBERS = ("test_a.sh", "test_b.sh", "test_c.sh", "test_d.sh")
SERIAL_MEMBER = "test_s.sh"
DISCOVERED = (*POOL_MEMBERS, SERIAL_MEMBER)

PASSING_MEMBER = """#!/usr/bin/env bash
echo "member $(basename "$0") ok"
exit 0
"""

RUNNING_HEADER = re.compile(r"^--- Running: (.+) ---$", re.MULTILINE)


class RunAllFixture:
    def __init__(self, add_cleanup):
        self.root = Path(tempfile.mkdtemp(prefix="ra-spawn-order-"))
        add_cleanup(shutil.rmtree, self.root, True)
        self.infra = self.root / "infra"
        self.tmp = self.root / "tmp"
        for directory in (self.infra, self.tmp):
            directory.mkdir()
        for name in DISCOVERED:
            write_executable(self.infra / name, PASSING_MEMBER)
        self.manifest = self.root / "classification.manifest"
        self.manifest.write_text(
            "".join(f"{name} pool\n" for name in POOL_MEMBERS) + f"{SERIAL_MEMBER} intra-run-serial\n"
        )

    def run(self, label, weights):
        """Run run_all.sh on the fixture with `weights` rows (None: no weights file)."""
        weights_file = self.infra / WEIGHTS_FILENAME
        weights_file.unlink(missing_ok=True)
        if weights is not None:
            weights_file.write_text("".join(f"{row}\n" for row in weights))
        channel = self.root / f"channel-{label}.jsonl"
        env = run_all_env(
            self.root,
            self.manifest,
            REIFY_RUN_ALL_POOL_CONCURRENCY="1",
            TMPDIR=str(self.tmp),
            REIFY_VERIFY_EVENT_LOG=str(channel),
        )
        result = subprocess.run(
            ["bash", str(RUN_ALL), str(self.infra)],
            env=env,
            capture_output=True,
            text=True,
            timeout=600,
        )
        return result, read_events(channel)


def first_attempt_starts(events):
    return [r["member"] for r in verify_events.select(events, event="member_start", where={"attempt": "1"})]


class RunAllSpawnOrder(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        fx = RunAllFixture(cls.addClassCleanup)
        cls.weighted, cls.weighted_events = fx.run(
            "weighted", ("test_c.sh 300", "test_a.sh 50", "test_d.sh 50", "test_s.sh 900")
        )
        cls.unweighted, cls.unweighted_events = fx.run("unweighted", None)

    def assert_passed(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_the_pool_starts_weighted_members_heaviest_first(self):
        self.assert_passed(self.weighted)
        self.assertEqual(
            first_attempt_starts(self.weighted_events),
            ["test_c.sh", "test_a.sh", "test_d.sh", "test_b.sh", SERIAL_MEMBER],
        )

    def test_the_replay_keeps_discovered_order(self):
        self.assertEqual(RUNNING_HEADER.findall(self.weighted.stdout), list(DISCOVERED))

    def test_every_member_runs_once_and_passes(self):
        starts = first_attempt_starts(self.weighted_events)
        finishes = verify_events.select(self.weighted_events, event="member_finish")
        for name in DISCOVERED:
            with self.subTest(member=name):
                self.assertEqual(starts.count(name), 1, starts)
                verdicts = [r["verdict"] for r in finishes if r["member"] == name]
                self.assertEqual(verdicts, ["PASS"])

    def test_without_a_weights_file_the_pool_starts_in_discovered_order(self):
        self.assert_passed(self.unweighted)
        self.assertEqual(first_attempt_starts(self.unweighted_events), list(DISCOVERED))


if __name__ == "__main__":
    unittest.main()
