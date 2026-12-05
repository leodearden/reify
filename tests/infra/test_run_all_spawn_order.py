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
RunAllBrokenSpawnOrder gives the same run a spawn_order that doubles one
member and drops another: the pool warns and starts every member once, in
discovered order. Assertions are on order only; the one time bound is a hang
guard.

RealWeightsFile lints the tracked tests/infra/run-all-spawn-weights.manifest
through the same lib functions: it has rows, none is malformed, and every
row names a `pool` member of tests/infra/run-all-classification.manifest.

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
INFRA = REPO_ROOT / "tests" / "infra"
SPAWN_ORDER_LIB = INFRA / "run-all-spawn-order-lib.sh"
CLASSIFICATION_LIB = INFRA / "run-all-classification-lib.sh"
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


def lib_stdout(test, lib, function, *args):
    """call_lib's stdout, after `test` asserts the call exited 0."""
    result = call_lib(lib, function, *args)
    test.assertEqual(result.returncode, 0, result.stdout + result.stderr)
    return result.stdout


class SpawnOrderLib(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="ra-spawn-order-"))
        self.addCleanup(shutil.rmtree, self.dir, True)

    def write_weights(self, *lines):
        (self.dir / WEIGHTS_FILENAME).write_text("".join(f"{line}\n" for line in lines))

    def call(self, function, *args):
        return lib_stdout(self, SPAWN_ORDER_LIB, function, self.dir, *args)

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

    def run(self, label, weights, **env_overrides):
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
            **env_overrides,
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


# A spawn_order that prints the first name twice and drops the last. run_all.sh
# imports it from the environment, and the lib's include guard keeps the lib's
# own definition from replacing it.
BROKEN_SPAWN_ORDER_ENV = {
    "_REIFY_RUN_ALL_SPAWN_ORDER_LIB_SOURCED": "1",
    "BASH_FUNC_spawn_order%%": """() { shift; printf '%s\\n' "$1" "$1" "${@:2:$#-2}"; }""",
}


class RunAllBrokenSpawnOrder(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        fx = RunAllFixture(cls.addClassCleanup)
        cls.result, cls.events = fx.run("broken", ("test_c.sh 300",), **BROKEN_SPAWN_ORDER_ENV)

    def test_the_pool_falls_back_to_discovered_order_and_warns(self):
        self.assertEqual(self.result.returncode, 0, self.result.stdout + self.result.stderr)
        self.assertEqual(first_attempt_starts(self.events), list(DISCOVERED))
        self.assertIn("WARNING: run_all.sh: spawn_order", self.result.stderr)


class RealWeightsFile(unittest.TestCase):
    def weighted_names(self):
        rows = lib_stdout(self, SPAWN_ORDER_LIB, "spawn_weights", INFRA).splitlines()
        return [row.split()[0] for row in rows]

    def test_the_weights_file_has_rows(self):
        self.assertTrue((INFRA / WEIGHTS_FILENAME).is_file(), INFRA / WEIGHTS_FILENAME)
        self.assertNotEqual(self.weighted_names(), [])

    def test_no_row_is_malformed(self):
        malformed = lib_stdout(self, SPAWN_ORDER_LIB, "spawn_weights_malformed", INFRA).splitlines()
        self.assertEqual(malformed, [], f"malformed rows in {WEIGHTS_FILENAME}")

    def test_every_row_names_a_pool_member(self):
        manifest = INFRA / "run-all-classification.manifest"
        pool = set(lib_stdout(self, CLASSIFICATION_LIB, "classification_bucket", "pool", manifest).splitlines())
        not_pool = [name for name in self.weighted_names() if name not in pool]
        self.assertEqual(not_pool, [], f"rows in {WEIGHTS_FILENAME} naming no pool member")


if __name__ == "__main__":
    unittest.main()
