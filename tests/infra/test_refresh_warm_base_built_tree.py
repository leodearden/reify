#!/usr/bin/env python3
"""
test_refresh_warm_base_built_tree.py — stdlib unittest for the BUILT-TREE arm of
scripts/refresh-warm-base.sh's inv.9 provenance guard (task 9765).

A merge-role verify stamps target/reify-verify-attempt.json with the tree the
target was built FROM. The refresh must not label a gen with --landed-commit
unless that recorded tree is the landed commit's tree: a _merge-verify reset to
a landed commit without a rebuild otherwise promotes artifacts built from
another tree under the landed commit's name. A target with no such stamp is
refused too, since nothing then says what it was built from.

PINNED BUILT-AT: on a rebased landing _merge-verify built and verified a
candidate commit, then was reset to the landed commit, whose tree differs.
dark_factory pins that candidate at BUILT_AT_PIN_REF; the refresh then checks
the recorded tree against the pinned commit's tree and stamps the gen with it.
A rebuild re-stamps the landed tree, so a refusal against a stale pin names the
pin's deletion as its remedy instead. --check-build-tree asks the same question
before a build, with no target/ yet (BuildTreeCheck).

GEN PIN: each live gen's stamp stays reachable through a ref under
GEN_PIN_NAMESPACE, which GC removes with its gen; the tests read the namespace,
never a computed ref name.

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered member
is the thin wrapper tests/infra/test_refresh_warm_base_built_tree.sh.

HERMETIC: refresh_warm_base_harness stages the refresh script beside no-op
stubs of every sibling it calls and a `cp` PATH stub that drops
--reflink=always; the lane is a temp git repository on main with an untracked
target/.
WriterParity also reads verify.sh's merge-role --print-plan (a dry run that
executes no plan line) and replays only its attempt-0 stamp line in the lane.
"""

import fcntl
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
import refresh_warm_base_harness as refresh_harness  # noqa: E402
from refresh_warm_base_harness import SIDECAR, env_without, sidecar_body  # noqa: E402

REPO_ROOT = INFRA_DIR.parents[1]
VERIFY = REPO_ROOT / "scripts" / "verify.sh"
ABSENT_OID = "0123456789abcdef0123456789abcdef01234567"
# dark_factory 6696's contract: the commit _merge-verify's target was built and verified at.
BUILT_AT_PIN_REF = "refs/dark-factory/warm-base/merge-verify-built-at"
GEN_PIN_NAMESPACE = "refs/reify/warm-base/"
MERGE_GATE_RESTAMP = "DF_VERIFY_ROLE=merge scripts/verify.sh"


def merge_attempt0_plan():
    env = env_without("GIT_", "DF_", "REIFY_VERIFY_")
    env["DF_VERIFY_ROLE"] = "merge"
    return subprocess.run(["bash", str(VERIFY), "test", "--profile", "debug", "--scope", "all",
                           "--print-plan"],
                          cwd=REPO_ROOT, env=env, capture_output=True, text=True, check=False)


class BuiltTreeHarness(unittest.TestCase):
    """Commit A tracks units.md ("v1") and unchanged.txt; commit_units() adds a
    commit changing only units.md. lane/target/ is the advancing dir."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="test-refresh-built-tree-")
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.stub_dir = self.tmp / "stub-bin"
        self.stub_dir.mkdir()
        refresh_harness.install_cp_stub(self.stub_dir)
        self.refresh = refresh_harness.stage_refresh(self.tmp / "scripts")
        self.lane = self.tmp / "lane"
        refresh_harness.init_lane(self.lane)
        (self.lane / "unchanged.txt").write_text("unchanged\n")
        self.a = self.commit_units("v1")
        self.target = self.lane / "target"
        self.artifact = Path("debug") / "libplaceholder.rlib"
        (self.target / self.artifact).parent.mkdir(parents=True)
        (self.target / self.artifact).write_text("placeholder artifact\n")
        self.base = self.tmp / "base"

    def git(self, *args):
        return refresh_harness.git(self.lane, *args)

    def commit(self, *args):
        return refresh_harness.commit(self.lane, *args)

    def commit_units(self, text):
        (self.lane / "units.md").write_text(f"{text}\n")
        self.git("add", "--", "units.md", "unchanged.txt")
        return self.commit("-m", f"fixture: units {text}")

    def commit_paths(self, names):
        for name in names:
            (self.lane / name).parent.mkdir(parents=True, exist_ok=True)
            (self.lane / name).write_text(f"{name}\n")
        self.git("add", "--", *names)
        return self.commit("-m", f"fixture: {len(names)} new paths")

    def commit_same_tree(self):
        return self.commit("--allow-empty", "-m", "fixture: same tree, new commit")

    def tree_of(self, rev):
        return self.git("rev-parse", f"{rev}^{{tree}}")

    def write_sidecar(self, tree_oid):
        self.write_sidecar_body(sidecar_body(tree_oid))

    def write_sidecar_body(self, body):
        (self.target / SIDECAR).write_text(body)

    def run_refresh(self, landed, base=None):
        return refresh_harness.run_refresh(self.refresh, self.stub_dir, self.target,
                                           base or self.base, landed)

    def check_build_tree(self, tree, landed):
        return subprocess.run(["bash", str(self.refresh), "--check-build-tree", tree,
                               "--landed-commit", landed, str(self.target)],
                              capture_output=True, text=True, env=env_without("GIT_"),
                              check=False)

    def gen_entries(self, base=None):
        name = (base or self.base).name
        return sorted(self.tmp.glob(f"{name}.gen.*"))

    def live_gen(self):
        self.assertTrue(self.base.is_symlink(), f"{self.base} is not a symlink")
        return Path(os.readlink(self.base))

    def basecommit_of(self, gen):
        return Path(f"{gen}.basecommit").read_text()


class Refusal(BuiltTreeHarness):
    def setUp(self):
        super().setUp()
        self.b = self.commit_units("v2")
        self.write_sidecar(self.tree_of(self.a))

    def test_a_target_built_from_another_tree_does_not_advance_the_base(self):
        result = self.run_refresh(self.b)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertFalse(os.path.lexists(self.base), "the base advanced over a foreign build")
        self.assertEqual(self.gen_entries(), [])
        self.assertIn(self.tree_of(self.a), result.stderr)
        self.assertIn(self.tree_of(self.b), result.stderr)

    def test_the_refusal_lists_the_paths_the_seed_would_miss(self):
        result = self.run_refresh(self.b)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertIn("units.md", result.stderr)
        self.assertNotIn("unchanged.txt", result.stderr)


class LongPathListing(BuiltTreeHarness):
    def test_the_listing_stops_at_twenty_paths_and_counts_the_rest(self):
        names = [f"many/path-{index:02d}.txt" for index in range(23)]
        landed = self.commit_paths(names)
        self.write_sidecar(self.tree_of(self.a))

        result = self.run_refresh(landed)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        listed = [line for line in result.stderr.splitlines() if "many/path-" in line]
        self.assertEqual(len(listed), 20, result.stderr)
        self.assertRegex(result.stderr, r"(?m)\.\.\. and 3 more$")


class IncidentSequence(BuiltTreeHarness):
    def test_a_refusal_leaves_the_current_gen_and_its_stamp_untouched(self):
        self.write_sidecar(self.tree_of(self.a))
        first = self.run_refresh(self.a)
        self.assertEqual(first.returncode, 0, first.stderr)
        gen = self.live_gen()
        self.assertEqual(self.basecommit_of(gen), self.a)
        entries_before = self.gen_entries()

        b = self.commit_units("v2")
        second = self.run_refresh(b)

        self.assertNotEqual(second.returncode, 0, second.stderr)
        self.assertEqual(self.live_gen(), gen)
        self.assertEqual(self.basecommit_of(gen), self.a)
        self.assertTrue(gen.is_dir(), f"{gen} was removed")
        self.assertEqual(self.gen_entries(), entries_before)


class Promotion(BuiltTreeHarness):
    def test_a_target_built_from_the_landed_tree_advances_the_base(self):
        b = self.commit_units("v2")
        self.write_sidecar(self.tree_of(b))

        result = self.run_refresh(b)

        self.assertEqual(result.returncode, 0, result.stderr)
        gen = self.live_gen()
        self.assertEqual(self.basecommit_of(gen), b)
        self.assertTrue((gen / self.artifact).is_file(), f"{self.artifact} missing from {gen}")

    def test_the_check_compares_trees_not_commits(self):
        b = self.commit_units("v2")
        c = self.commit_same_tree()
        self.assertNotEqual(b, c)
        self.write_sidecar(self.tree_of(b))

        result = self.run_refresh(c)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.basecommit_of(self.live_gen()), c)


class RebasedLanding(BuiltTreeHarness):
    """The rebased-landing shape: x is the candidate _merge-verify built, and the
    lane was then reset onto main and landed a rebase of it, so x is not an
    ancestor of main and its tree differs from the landed commit's."""

    def setUp(self):
        super().setUp()
        self.x = self.commit_units("v2-candidate")
        self.git("reset", "-q", "--hard", self.a)
        self.landed = self.commit_units("v2-landed")
        self.assertNotEqual(self.tree_of(self.x), self.tree_of(self.landed))
        self.git("update-ref", BUILT_AT_PIN_REF, self.x)

    def pin_deletion(self):
        return f'git -C "{self.lane}" update-ref -d {BUILT_AT_PIN_REF}'


class PinnedBuiltAt(RebasedLanding):
    def test_a_rebased_landing_with_the_pin_is_promoted_and_stamped_with_the_pinned_commit(self):
        self.write_sidecar(self.tree_of(self.x))

        result = self.run_refresh(self.landed)

        self.assertEqual(result.returncode, 0, result.stderr)
        gen = self.live_gen()
        self.assertEqual(self.basecommit_of(gen), self.x)
        self.assertTrue((gen / self.artifact).is_file(), f"{self.artifact} missing from {gen}")

    def test_a_pin_whose_tree_is_not_the_built_tree_is_refused(self):
        self.write_sidecar(self.tree_of(self.landed))

        result = self.run_refresh(self.landed)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertFalse(os.path.lexists(self.base), "the base advanced against the pin")
        self.assertEqual(self.gen_entries(), [])
        self.assertIn(self.tree_of(self.x), result.stderr)
        self.assertIn(self.tree_of(self.landed), result.stderr)
        self.assertIn(BUILT_AT_PIN_REF, result.stderr)

    def test_a_stale_pin_is_cured_by_deleting_it_not_by_a_rebuild(self):
        self.write_sidecar(self.tree_of(self.landed))  # what a merge-gate rebuild at L stamps

        refused = self.run_refresh(self.landed)

        self.assertNotEqual(refused.returncode, 0, refused.stderr)
        self.assertIn(self.pin_deletion(), refused.stderr)
        self.assertNotIn(MERGE_GATE_RESTAMP, refused.stderr)
        self.git("update-ref", "-d", BUILT_AT_PIN_REF)
        cured = self.run_refresh(self.landed)
        self.assertEqual(cured.returncode, 0, cured.stderr)
        self.assertEqual(self.basecommit_of(self.live_gen()), self.landed)

    def test_a_pinned_target_with_no_sidecar_names_the_pin_deletion_not_a_rebuild(self):
        result = self.run_refresh(self.landed)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertIn(str(self.target / SIDECAR), result.stderr)
        self.assertIn(self.pin_deletion(), result.stderr)
        self.assertNotIn(MERGE_GATE_RESTAMP, result.stderr)

    def test_without_a_pin_the_stamp_falls_back_to_the_landed_commit(self):
        self.git("update-ref", "-d", BUILT_AT_PIN_REF)
        self.write_sidecar(self.tree_of(self.landed))

        result = self.run_refresh(self.landed)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.basecommit_of(self.live_gen()), self.landed)
        self.assertNotIn("names no commit", result.stderr)

    def test_a_pin_that_names_no_commit_falls_back_to_the_landed_commit(self):
        blob = self.git("hash-object", "-w", "--", "unchanged.txt")
        self.git("update-ref", BUILT_AT_PIN_REF, blob)
        self.assertEqual(self.git("cat-file", "-t", BUILT_AT_PIN_REF), "blob")
        self.write_sidecar(self.tree_of(self.landed))

        result = self.run_refresh(self.landed)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.basecommit_of(self.live_gen()), self.landed)
        self.assertIn(f"{BUILT_AT_PIN_REF} exists but names no commit", result.stderr)

    def test_without_a_pin_a_refusal_offers_the_rebuild(self):
        self.git("update-ref", "-d", BUILT_AT_PIN_REF)
        self.write_sidecar(self.tree_of(self.x))

        result = self.run_refresh(self.landed)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertIn(MERGE_GATE_RESTAMP, result.stderr)
        self.assertNotIn("update-ref -d", result.stderr)

    def test_the_pin_does_not_relax_the_anti_wip_arm(self):
        self.write_sidecar(self.tree_of(self.x))

        result = self.run_refresh(self.x)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertFalse(os.path.lexists(self.base), "the base advanced from an unlanded HEAD")


class BuildTreeCheck(RebasedLanding):
    """--check-build-tree answers, before a build, whether a target built from a
    tree would pass the built-tree check, with the same pin rule."""

    def setUp(self):
        super().setUp()
        shutil.rmtree(self.target)

    def assert_nothing_refreshed(self):
        self.assertFalse(os.path.lexists(self.base), "the check advanced the base")
        self.assertEqual(self.gen_entries(), [])
        self.assertEqual(self.git("for-each-ref", "--format=%(refname)", GEN_PIN_NAMESPACE), "")

    def test_the_pinned_commits_tree_passes_with_no_target_dir(self):
        result = self.check_build_tree(self.tree_of(self.x), self.landed)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_nothing_refreshed()

    def test_the_landed_tree_is_refused_against_a_stale_pin(self):
        result = self.check_build_tree(self.tree_of(self.landed), self.landed)

        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(self.tree_of(self.x), result.stderr)
        self.assertIn(self.pin_deletion(), result.stderr)
        self.assertNotIn(MERGE_GATE_RESTAMP, result.stderr)
        self.assert_nothing_refreshed()

    def test_without_a_pin_the_landed_tree_passes(self):
        self.git("update-ref", "-d", BUILT_AT_PIN_REF)

        result = self.check_build_tree(self.tree_of(self.landed), self.landed)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_nothing_refreshed()

    def test_the_check_needs_a_landed_commit(self):
        result = subprocess.run(["bash", str(self.refresh), "--check-build-tree",
                                 self.tree_of(self.x), str(self.target)],
                                capture_output=True, text=True, env=env_without("GIT_"),
                                check=False)

        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("--landed-commit", result.stderr)


class GenPin(BuiltTreeHarness):
    def pinned_commits(self):
        return sorted(self.git("for-each-ref", "--format=%(objectname)",
                               GEN_PIN_NAMESPACE).splitlines())

    def promote(self, commit):
        self.write_sidecar(self.tree_of(commit))
        result = self.run_refresh(commit)
        self.assertEqual(result.returncode, 0, result.stderr)
        return self.live_gen()

    def object_exists(self, rev):
        return subprocess.run(["git", "-C", str(self.lane), "cat-file", "-e", rev],
                              env=env_without("GIT_"), capture_output=True).returncode == 0

    def test_the_stamp_outlives_the_dark_factory_pin_and_the_reflog(self):
        x = self.commit_units("v2-candidate")
        self.git("reset", "-q", "--hard", self.a)
        y = self.commit_units("v2-unpinned-candidate")
        self.git("reset", "-q", "--hard", self.a)
        landed = self.commit_units("v2-landed")
        self.git("update-ref", BUILT_AT_PIN_REF, x)
        self.write_sidecar(self.tree_of(x))
        result = self.run_refresh(landed)
        self.assertEqual(result.returncode, 0, result.stderr)

        self.git("update-ref", "-d", BUILT_AT_PIN_REF)
        self.git("reflog", "expire", "--expire=now", "--expire-unreachable=now", "--all")
        self.git("gc", "--prune=now", "-q")

        self.assertFalse(self.object_exists(f"{y}^{{commit}}"),
                         "the gc kept an unpinned dangling commit, so it proves nothing")
        self.assertTrue(self.object_exists(f"{x}^{{commit}}"),
                        "the live gen's stamp was garbage-collected")

    def test_each_live_gen_pins_its_stamp(self):
        gen = self.promote(self.a)

        self.assertEqual(self.pinned_commits(), [self.basecommit_of(gen)])

    def test_a_reaped_gen_takes_its_pin_with_it(self):
        first = self.promote(self.a)
        b = self.commit_units("v2")

        self.promote(b)

        self.assertFalse(first.exists(), f"{first} was not reaped")
        self.assertEqual(self.pinned_commits(), [b])

    def test_a_gen_kept_for_a_reader_keeps_its_pin(self):
        first = self.promote(self.a)
        reader = open(f"{first}.lock", "a")
        self.addCleanup(reader.close)
        fcntl.flock(reader, fcntl.LOCK_SH)
        b = self.commit_units("v2")

        self.promote(b)

        self.assertTrue(first.is_dir(), f"{first} was reaped under a reader")
        self.assertEqual(self.pinned_commits(), sorted([self.a, b]))


class WriterParity(BuiltTreeHarness):
    """The sidecar verify.sh's merge-role attempt-0 writes, at the path and in the
    bytes it really writes, is the one the guard reads."""

    @classmethod
    def setUpClass(cls):
        cls.plan = merge_attempt0_plan()

    def stamp_like_verify_sh(self):
        stamps = [line for line in self.plan.stdout.splitlines()
                  if "tree_oid" in line and not line.lstrip().startswith("#")]
        self.assertEqual(len(stamps), 1,
                         f"rc={self.plan.returncode}\n{self.plan.stdout}\n{self.plan.stderr}")
        subprocess.run(["bash", "-c", stamps[0]], cwd=self.lane, env=env_without("GIT_"),
                       check=True, capture_output=True, text=True)
        self.assertTrue((self.target / SIDECAR).is_file(),
                        f"verify.sh's attempt-0 stamp did not write target/{SIDECAR}: {stamps[0]}")

    def test_the_writers_stamp_of_the_landed_tree_advances_the_base(self):
        landed = self.commit_units("v2")
        self.stamp_like_verify_sh()

        result = self.run_refresh(landed)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.basecommit_of(self.live_gen()), landed)
        self.assertNotIn("[warn]", result.stderr)

    def test_the_writers_stamp_of_another_tree_is_refused(self):
        self.stamp_like_verify_sh()
        landed = self.commit_units("v2")

        result = self.run_refresh(landed)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertFalse(os.path.lexists(self.base), "the base advanced over a foreign build")
        self.assertIn(self.tree_of(self.a), result.stderr)


class UnusableClaim(BuiltTreeHarness):
    def test_a_target_with_no_sidecar_is_refused(self):
        b = self.commit_units("v2")

        result = self.run_refresh(b)

        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertFalse(os.path.lexists(self.base), "the base advanced over an unstamped build")
        self.assertEqual(self.gen_entries(), [])
        self.assertIn(str(self.target / SIDECAR), result.stderr)

    def test_a_sidecar_naming_no_usable_tree_is_refused(self):
        bodies = {
            "unknown": sidecar_body("unknown"),
            "no tree_oid key": '{"profiles":"debug"}\n',
            "empty file": "",
            "absent oid": sidecar_body(ABSENT_OID),
        }
        for index, (label, body) in enumerate(bodies.items()):
            with self.subTest(label):
                base = self.tmp / f"base-{index}"
                self.write_sidecar_body(body)

                result = self.run_refresh(self.a, base=base)

                self.assertNotEqual(result.returncode, 0, result.stderr)
                self.assertFalse(os.path.lexists(base), f"{label}: the base advanced")
                self.assertEqual(self.gen_entries(base), [])


if __name__ == "__main__":
    unittest.main()
