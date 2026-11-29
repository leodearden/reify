#!/usr/bin/env python3
"""
test_reify_audit_build_record.py — stdlib unittest for
scripts/reify_audit_build_record.py: the build record written beside an
installed reify-audit, the source-closure pathspecs it carries (derived from
`cargo metadata`), and the verdict that compares a recorded commit with a later
one over that closure.

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered member
is the thin wrapper tests/infra/test_reify_audit_build_record.sh.

HOW IT IS DRIVEN: the module is exercised both as an imported library
(closure_pathspecs, source_commit, ClosureError) and as the CLI its bash callers
use, against the committed git workspace and the matching `cargo metadata`
document of tests/infra/reify_audit_closure_fixture.py. No cargo runs.
"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]
SCRIPT = REPO_ROOT / "scripts" / "reify_audit_build_record.py"

sys.path.insert(0, str(HERE))
sys.path.insert(0, str(REPO_ROOT / "scripts"))

from reify_audit_closure_fixture import (  # noqa: E402  (imported after sys.path manipulation)
    cargo_metadata,
    commit,
    git_env,
    head,
    make_workspace,
)
from reify_audit_build_record import (  # noqa: E402
    ClosureError,
    closure_pathspecs,
    source_commit,
)

CURRENT, CHANGED, NO_RECORD, BAD_RECORD, UNCOMPARABLE = 0, 1, 2, 3, 4

EXPECTED_CLOSURE = (
    ".cargo/config.toml",
    "Cargo.lock",
    "Cargo.toml",
    "crates/build-helper/Cargo.toml",
    "crates/build-helper/build.rs",
    "crates/build-helper/src",
    "crates/dep-a/Cargo.toml",
    "crates/dep-a/build.rs",
    "crates/dep-a/src",
    "crates/dep-b",
    "crates/reify-audit/Cargo.toml",
    "crates/reify-audit/build.rs",
    "crates/reify-audit/src",
    "rust-toolchain.toml",
)


class BuildRecordTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name)
        self.repo = self.tmp / "ws"
        self.head0 = make_workspace(self.repo)
        self.metadata = cargo_metadata(self.repo)
        self.metadata_file = self.tmp / "metadata.json"
        self.metadata_file.write_text(json.dumps(self.metadata))
        self.install_dir = self.tmp / "bin"
        self.install_dir.mkdir()
        self.bin = self.install_dir / "reify-audit"
        self.bin.write_text("#!/bin/sh\n")
        self.bin.chmod(0o755)
        self.record = Path(str(self.bin) + ".build-record")

    def run_cli(self, *args, env=None):
        child_env = dict(git_env() if env is None else env)
        child_env["GIT_CEILING_DIRECTORIES"] = str(self.tmp)
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args],
            capture_output=True,
            text=True,
            env=child_env,
        )

    def write_record(self, commit_sha, metadata_file=None):
        return self.run_cli(
            "write",
            "--bin",
            str(self.bin),
            "--commit",
            commit_sha,
            "--metadata",
            str(metadata_file or self.metadata_file),
        )

    def check(self, rev="HEAD", repo=None, env=None):
        return self.run_cli("check", "--bin", str(self.bin), "--repo", str(repo or self.repo), "--rev", rev, env=env)

    def touch(self, relpath, message):
        text = (self.repo / relpath).read_text() if (self.repo / relpath).exists() else ""
        return commit(self.repo, relpath, text + f"// {message}\n", message)

    # 1
    def test_closure_follows_normal_and_build_edges_over_path_packages_only(self):
        closure = closure_pathspecs(self.metadata, "reify-audit")
        self.assertEqual(closure, EXPECTED_CLOSURE)
        joined = "\n".join(closure)
        for excluded in ("crates/dev-only", "crates/unrelated", "crates/reify-audit/tests", "baseline.txt", "serde"):
            self.assertNotIn(excluded, joined)

    # 2
    def test_unknown_package_raises_closure_error_naming_it(self):
        with self.assertRaises(ClosureError) as caught:
            closure_pathspecs(self.metadata, "no-such-package")
        self.assertIn("no-such-package", str(caught.exception))

    def test_path_package_outside_workspace_raises_closure_error_naming_it(self):
        for package in self.metadata["packages"]:
            if package["name"] == "dep-a":
                package["manifest_path"] = "/elsewhere/dep-a/Cargo.toml"
        with self.assertRaises(ClosureError) as caught:
            closure_pathspecs(self.metadata, "reify-audit")
        self.assertIn("dep-a", str(caught.exception))

    # 3
    def test_write_creates_the_record_atomically_and_check_finds_it_current(self):
        written = self.write_record(self.head0)
        self.assertEqual(written.returncode, 0, written.stderr)
        self.assertTrue(self.record.is_file())
        self.assertEqual(sorted(p.name for p in self.install_dir.iterdir()), ["reify-audit", "reify-audit.build-record"])
        checked = self.check()
        self.assertEqual(checked.returncode, CURRENT, checked.stdout + checked.stderr)

    def test_check_ignores_an_ambient_repository_redirect(self):
        self.assertEqual(self.write_record(self.head0).returncode, 0)
        env = git_env()
        env["GIT_DIR"] = str(self.tmp / "not-a-repo")
        env["GIT_INDEX_FILE"] = str(self.tmp / "not-an-index")
        checked = self.check(env=env)
        self.assertEqual(checked.returncode, CURRENT, checked.stdout + checked.stderr)

    # 4
    def test_changes_outside_the_closure_stay_current(self):
        self.assertEqual(self.write_record(self.head0).returncode, 0)
        for relpath in (
            "crates/reify-audit/ptodo-baseline.txt",
            "crates/reify-audit/tests/cli.rs",
            "crates/dev-only/src/lib.rs",
            "crates/unrelated/src/lib.rs",
        ):
            self.touch(relpath, f"outside closure: {relpath}")
        checked = self.check()
        self.assertEqual(checked.returncode, CURRENT, checked.stdout + checked.stderr)

    # 5
    def test_a_change_inside_the_closure_is_changed_and_named(self):
        for relpath in (
            "crates/reify-audit/src/lib.rs",
            "crates/reify-audit/Cargo.toml",
            "crates/dep-a/src/lib.rs",
            "crates/dep-b/build.rs",
            "crates/dep-b/grammar.js",
            "crates/build-helper/src/lib.rs",
            "crates/dep-a/build.rs",
            "Cargo.lock",
            "Cargo.toml",
            "rust-toolchain.toml",
            ".cargo/config.toml",
        ):
            with self.subTest(relpath=relpath):
                recorded = head(self.repo)
                self.assertEqual(self.write_record(recorded).returncode, 0)
                self.touch(relpath, f"inside closure: {relpath}")
                checked = self.check()
                self.assertEqual(checked.returncode, CHANGED, checked.stdout + checked.stderr)
                self.assertIn(recorded, checked.stdout)
                self.assertIn(relpath, checked.stdout)

    # 6
    def test_absent_record_is_no_record(self):
        checked = self.check()
        self.assertEqual(checked.returncode, NO_RECORD, checked.stdout + checked.stderr)

    def test_malformed_records_are_bad_record_naming_the_record(self):
        valid = {"format": 1, "package": "reify-audit", "commit": self.head0, "pathspecs": list(EXPECTED_CLOSURE)}
        variants = {
            "not json": "{not json",
            "wrong format": json.dumps(dict(valid, format=2)),
            "non-hex commit": json.dumps(dict(valid, commit="z" * 40)),
            "empty pathspecs": json.dumps(dict(valid, pathspecs=[])),
        }
        for label, text in variants.items():
            with self.subTest(variant=label):
                self.record.write_text(text)
                checked = self.check()
                self.assertEqual(checked.returncode, BAD_RECORD, checked.stdout + checked.stderr)
                self.assertIn(str(self.record), checked.stdout)

    def test_unknown_recorded_commit_is_uncomparable(self):
        record = {"format": 1, "package": "reify-audit", "commit": "a" * 40, "pathspecs": list(EXPECTED_CLOSURE)}
        self.record.write_text(json.dumps(record))
        checked = self.check()
        self.assertEqual(checked.returncode, UNCOMPARABLE, checked.stdout + checked.stderr)

    def test_repo_that_is_not_a_git_repository_is_uncomparable(self):
        self.assertEqual(self.write_record(self.head0).returncode, 0)
        not_a_repo = self.tmp / "plain-dir"
        not_a_repo.mkdir()
        checked = self.check(repo=not_a_repo)
        self.assertEqual(checked.returncode, UNCOMPARABLE, checked.stdout + checked.stderr)

    # 7
    def test_a_failed_write_leaves_the_existing_record_byte_identical(self):
        self.assertEqual(self.write_record(self.head0).returncode, 0)
        before = self.record.read_bytes()
        lacking = dict(self.metadata, packages=[p for p in self.metadata["packages"] if p["name"] != "reify-audit"])
        lacking_file = self.tmp / "lacking.json"
        lacking_file.write_text(json.dumps(lacking))
        for label, metadata_file in (("unreadable", self.tmp / "missing.json"), ("lacks package", lacking_file)):
            with self.subTest(metadata=label):
                written = self.write_record(head(self.repo), metadata_file=metadata_file)
                self.assertNotEqual(written.returncode, 0)
                self.assertEqual(self.record.read_bytes(), before)
                self.assertEqual(
                    sorted(p.name for p in self.install_dir.iterdir()), ["reify-audit", "reify-audit.build-record"]
                )

    # 8
    def test_other_bins_lists_the_crates_other_bin_targets(self):
        listed = self.run_cli("other-bins", "--metadata", str(self.metadata_file))
        self.assertEqual(listed.returncode, 0, listed.stderr)
        names = listed.stdout.split()
        self.assertIn("ptodo-baseline-gen", names)
        self.assertNotIn("reify-audit", names)

    # 9
    def test_source_commit_is_the_newest_commit_touching_the_closure(self):
        self.assertEqual(self.write_record(self.head0).returncode, 0)
        src_commit = self.touch("crates/reify-audit/src/lib.rs", "source change")
        self.touch("crates/reify-audit/ptodo-baseline.txt", "baseline-only change")
        self.assertEqual(source_commit(str(self.repo), str(self.record), "HEAD"), src_commit)


if __name__ == "__main__":
    unittest.main()
