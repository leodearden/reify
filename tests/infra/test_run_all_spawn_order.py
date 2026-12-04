#!/usr/bin/env python3
"""
test_run_all_spawn_order.py — the order in which run_all.sh's pool starts its
members, and the weights file that order comes from.

SpawnOrderLib drives the public functions of
tests/infra/run-all-spawn-order-lib.sh through bash on a tempdir weights
file: spawn_order starts weighted names heaviest first, keeps ties and
unweighted names in input order and prints each name once; spawn_weights and
spawn_weights_malformed split the file's rows into well-formed and malformed.

run_all.sh discovers `test_*.sh` only; the gate runs this file through its
thin wrapper tests/infra/test_run_all_spawn_order.sh.
"""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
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


if __name__ == "__main__":
    unittest.main()
