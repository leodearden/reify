#!/usr/bin/env python3
"""
test_reify_audit_reinstall.py — stdlib unittest for
scripts/reify-audit-reinstall.sh, the idempotent installer of
~/.cargo/bin/reify-audit that hooks/reference-transaction launches whenever
main advances, and for the one deduplicated escalation it files when a build
fails (scripts/reify-audit-reinstall-escalate.py).

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered member
is the thin wrapper tests/infra/test_reify_audit_reinstall.sh.

HOW IT IS DRIVEN: every test runs the REAL installer as a subprocess against
  - the committed fixture workspace of tests/infra/reify_audit_closure_fixture.py
    standing in for the main checkout (REIFY_MAIN_CHECKOUT), with an untracked
    .mcp.json naming a StubEscalationServer — without that file nothing could
    be filed, so no test reaches the live queue by omission;
  - that module's StubCargo, first on a PATH of /usr/bin:/bin, which refuses
    to run outside this test's temp dir;
  - HOME pointed into the temp dir, so the installed binary and the build
    cache land there.

Assertions are on observable outcomes only: the builds the stub cargo recorded,
the installed binary and its build record, and the requests the stub server
received.
"""

import contextlib
import json
import socket
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]
INSTALLER = REPO_ROOT / "scripts" / "reify-audit-reinstall.sh"
BUILD_RECORD = REPO_ROOT / "scripts" / "reify_audit_build_record.py"
FIXTURE = HERE / "reify_audit_closure_fixture.py"

sys.path.insert(0, str(HERE))
sys.path.insert(0, str(REPO_ROOT / "scripts"))

from reify_audit_closure_fixture import StubCargo, commit, git, git_env, make_workspace  # noqa: E402
from reify_audit_build_record import record_path  # noqa: E402
from stub_escalation_mcp import StubEscalationServer  # noqa: E402

FAKE_CANON_RUN = """import os
import sys

with open(os.environ["FAKE_CANON_LOG"], "a") as log:
    log.write(" ".join(sys.argv[1:]) + "\\n")
os.execvp("cargo", ["cargo", *sys.argv[2:]])
"""

_AMBIENT_KNOBS = (
    "XDG_CACHE_HOME",
    "REIFY_AUDIT_BIN",
    "REIFY_AUDIT_REINSTALL_HOME",
    "REIFY_AUDIT_REINSTALL_NICE",
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_TARGET_DIR",
    "CARGO_BUILD_TARGET",
    "RUSTC_WRAPPER",
    "SCCACHE_SERVER_PORT",
    "SCCACHE_SERVER_UDS",
)


def unused_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


@contextlib.contextmanager
def listening_port():
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen()
        yield server.getsockname()[1]


class ReinstallTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name).resolve()
        self.ws = self.tmp / "ws"
        make_workspace(self.ws)
        self.server = StubEscalationServer()
        self.addCleanup(self.server.close)
        self.point_mcp_config_at(self.server)
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.bin_dir = self.home / ".cargo" / "bin"
        self.installed_bin = self.bin_dir / "reify-audit"
        self.record = record_path(self.installed_bin)
        self.cache = self.home / ".cache" / "reify-audit-install"
        self.cargo = StubCargo(self.tmp / "stub-bin", allowed_root=self.tmp)
        self.env = git_env()
        for name in _AMBIENT_KNOBS:
            self.env.pop(name, None)
        self.env.update(
            HOME=str(self.home),
            REIFY_MAIN_CHECKOUT=str(self.ws),
            PATH=f"{self.cargo.bin_dir}:/usr/bin:/bin",
        )

    # ── helpers ──────────────────────────────────────────────────────────────

    def run_installer(self, *args, **extra_env):
        return subprocess.run(
            ["bash", str(INSTALLER), *args],
            env={**self.env, **extra_env},
            cwd=self.tmp,
            capture_output=True,
            text=True,
        )

    def install_ok(self, *args, **extra_env):
        result = self.run_installer(*args, **extra_env)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def main_sha(self):
        return git(self.ws, "rev-parse", "refs/heads/main")

    def touch(self, relpath, message):
        text = (self.ws / relpath).read_text()
        return commit(self.ws, relpath, text + f"// {message}\n", message)

    def record_verdict(self):
        return subprocess.run(
            [sys.executable, str(BUILD_RECORD), "check", "--bin", str(self.installed_bin), "--repo", str(self.ws),
             "--rev", "refs/heads/main"],
            env=git_env(),
            capture_output=True,
            text=True,
        )

    def installed_output(self):
        return subprocess.run([str(self.installed_bin)], capture_output=True, text=True, check=True).stdout.strip()

    def recorded_commit(self):
        return json.loads(self.record.read_text())["commit"]

    def snapshot(self):
        return self.installed_bin.read_bytes(), self.record.read_bytes()

    def escalations(self):
        return self.server.calls_to("escalate_info")

    def stub_sccache(self):
        """An `sccache` beside the stub cargo that only logs that it ran."""
        log = self.tmp / "sccache.log"
        stub = self.cargo.bin_dir / "sccache"
        stub.write_text(f'#!/bin/sh\necho "$*" >>"{log}"\n')
        stub.chmod(0o755)
        return log

    def point_mcp_config_at(self, server):
        mcp_config = {"mcpServers": {"escalation": {"type": "http", "url": server.url}}}
        (self.ws / ".mcp.json").write_text(json.dumps(mcp_config))

    # ── cases ────────────────────────────────────────────────────────────────

    # 1
    def test_first_install_builds_committed_main_in_the_cache_checkout(self):
        self.install_ok()
        builds = self.cargo.builds()
        self.assertEqual(len(builds), 1, builds)
        build = builds[0]
        argv = build["argv"]
        for token in ("build", "--release", "--locked"):
            self.assertIn(token, argv)
        self.assertIn(["-p", "reify-audit"], [argv[i : i + 2] for i in range(len(argv))])
        self.assertIn(["--bin", "reify-audit"], [argv[i : i + 2] for i in range(len(argv))])
        cwd = Path(build["cwd"])
        self.assertNotEqual(cwd, self.ws)
        self.assertIn(self.cache, cwd.parents)
        self.assertEqual(build["head"], self.main_sha())
        self.assertFalse(build["dirty"])
        self.assertEqual(self.installed_output(), f"stub-reify-audit {self.main_sha()}")
        verdict = self.record_verdict()
        self.assertEqual(verdict.returncode, 0, verdict.stdout + verdict.stderr)

    # 2
    def test_a_baseline_only_landing_is_a_no_op(self):
        self.install_ok()
        before = self.snapshot()
        self.touch("crates/reify-audit/ptodo-baseline.txt", "baseline only")
        self.install_ok()
        self.assertEqual(len(self.cargo.builds()), 1)
        self.assertEqual(self.snapshot(), before)

    # 3
    def test_a_source_landing_rebuilds_from_the_new_main(self):
        self.install_ok()
        new_main = self.touch("crates/reify-audit/src/lib.rs", "source change")
        self.install_ok()
        self.assertEqual(len(self.cargo.builds()), 2)
        self.assertEqual(self.installed_output(), f"stub-reify-audit {new_main}")
        self.assertEqual(self.recorded_commit(), new_main)

    # 4
    def test_a_transitive_path_dependency_landing_rebuilds(self):
        self.install_ok()
        self.touch("crates/dep-b/build.rs", "build script change")
        self.install_ok()
        self.assertEqual(len(self.cargo.builds()), 2)

    # 5
    def test_the_main_checkouts_work_in_progress_never_reaches_the_build(self):
        committed = self.touch("crates/reify-audit/src/lib.rs", "committed change")
        wip_file = self.ws / "crates" / "reify-audit" / "src" / "lib.rs"
        wip_text = wip_file.read_text() + "// uncommitted work in progress\n"
        wip_file.write_text(wip_text)
        self.install_ok()
        (build,) = self.cargo.builds()
        self.assertEqual(build["head"], committed)
        self.assertFalse(build["dirty"])
        self.assertEqual(wip_file.read_text(), wip_text)

    # 6
    def test_the_build_goes_through_the_trees_own_canon_run(self):
        commit(self.ws, "scripts/canon_run.py", FAKE_CANON_RUN, "fake canon_run")
        canon_log = self.tmp / "canon.log"
        self.install_ok(FAKE_CANON_LOG=str(canon_log))
        logged = canon_log.read_text().splitlines() if canon_log.exists() else []
        self.assertTrue(any(line.startswith("cargo build") for line in logged), logged)
        self.assertEqual(len(self.cargo.builds()), 1)

    # 7
    def test_only_reify_audit_is_installed_and_the_crates_other_bins_are_pruned(self):
        self.bin_dir.mkdir(parents=True)
        for name in ("ptodo-baseline-gen", "keep-me"):
            (self.bin_dir / name).write_text("#!/bin/sh\n")
            (self.bin_dir / name).chmod(0o755)
        self.install_ok()
        self.assertFalse((self.bin_dir / "ptodo-baseline-gen").exists())
        self.assertTrue((self.bin_dir / "keep-me").exists())
        self.assertTrue(self.installed_bin.is_file())

    # 8, 9
    def test_a_failed_build_keeps_the_old_binary_and_escalates_once_per_source_version(self):
        self.install_ok()
        before = self.snapshot()
        failing_main = self.touch("crates/reify-audit/src/lib.rs", "source change that fails")
        self.cargo.set_fail(True)

        failed = self.run_installer()
        self.assertNotEqual(failed.returncode, 0)
        self.assertEqual(self.snapshot(), before)
        (filed,) = self.escalations()
        self.assertEqual(filed["task_id"], "audit")
        self.assertEqual(filed["category"], "infra_issue")
        self.assertIs(filed["terminal_state_is_the_bug"], True)
        self.assertIn(failing_main[:12], filed["summary"])
        self.assertIn("stub compile failure", filed["detail"])

        self.touch("crates/reify-audit/ptodo-baseline.txt", "baseline only")
        self.assertNotEqual(self.run_installer().returncode, 0)
        self.assertEqual(len(self.escalations()), 1)

        self.touch("crates/reify-audit/src/lib.rs", "a second source version")
        self.assertNotEqual(self.run_installer().returncode, 0)
        self.assertEqual(len(self.escalations()), 2)

    # 10
    def test_a_success_re_arms_the_dedupe(self):
        self.cargo.set_fail(True)
        self.assertNotEqual(self.run_installer().returncode, 0)
        self.assertEqual(len(self.escalations()), 1)
        self.cargo.set_fail(False)
        self.install_ok()
        self.record.unlink()
        self.cargo.set_fail(True)
        self.assertNotEqual(self.run_installer().returncode, 0)
        self.assertEqual(len(self.escalations()), 2)

    # 11
    def test_no_escalate_files_nothing(self):
        self.cargo.set_fail(True)
        result = self.run_installer("--no-escalate")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.server.tool_calls(), [])

    # 12
    def test_main_moving_mid_build_is_picked_up_by_the_same_run(self):
        self.cargo.set_before_first_build(
            [sys.executable, str(FIXTURE), "commit", str(self.ws), "crates/reify-audit/src/lib.rs",
             "pub fn audit() { /* landed mid-build */ }\n", "landed mid-build"]
        )
        self.install_ok()
        self.assertEqual(len(self.cargo.builds()), 2)
        self.assertEqual(self.recorded_commit(), self.main_sha())
        self.assertEqual(self.installed_output(), f"stub-reify-audit {self.main_sha()}")

    # 13
    def test_a_binary_without_a_record_is_rebuilt(self):
        self.bin_dir.mkdir(parents=True)
        self.installed_bin.write_text("#!/bin/sh\necho hand-installed\n")
        self.installed_bin.chmod(0o755)
        self.install_ok()
        self.assertEqual(len(self.cargo.builds()), 1)
        self.assertEqual(self.installed_output(), f"stub-reify-audit {self.main_sha()}")

    # 14
    def test_a_failed_filing_writes_no_dedupe_state_so_the_next_failure_files(self):
        refusing = StubEscalationServer(error_tools=("escalate_info",))
        self.addCleanup(refusing.close)
        self.point_mcp_config_at(refusing)
        self.cargo.set_fail(True)
        failed = self.run_installer()
        self.assertEqual(failed.returncode, 1, failed.stdout + failed.stderr)
        self.assertEqual(len(refusing.calls_to("escalate_info")), 1)
        self.assertIn("could not be escalated", failed.stderr)
        self.assertFalse((self.cache / "escalated").exists())

        self.point_mcp_config_at(self.server)
        self.assertEqual(self.run_installer().returncode, 1)
        self.assertEqual(len(self.escalations()), 1)

    # 15
    def test_a_missing_escalation_endpoint_is_reported_and_only_the_install_fails(self):
        (self.ws / ".mcp.json").unlink()
        self.cargo.set_fail(True)
        failed = self.run_installer()
        self.assertEqual(failed.returncode, 1, failed.stdout + failed.stderr)
        self.assertIn("could not be escalated", failed.stderr)
        self.assertEqual(self.server.tool_calls(), [])

    # 16
    def test_without_a_running_sccache_server_the_build_starts_none_and_runs_uncached(self):
        sccache_log = self.stub_sccache()
        self.install_ok(SCCACHE_SERVER_PORT=str(unused_port()), RUSTC_WRAPPER="sccache")
        (build,) = self.cargo.builds()
        self.assertIsNone(build["rustc_wrapper"])
        self.assertFalse(sccache_log.exists(), sccache_log.read_text() if sccache_log.exists() else "")

    # 17
    def test_a_running_sccache_server_is_used(self):
        self.stub_sccache()
        with listening_port() as port:
            self.install_ok(SCCACHE_SERVER_PORT=str(port))
        (build,) = self.cargo.builds()
        self.assertEqual(build["rustc_wrapper"], "sccache")

    # 18
    def test_a_build_checkout_left_broken_by_an_interrupted_clone_heals(self):
        (self.cache / "src" / ".git").mkdir(parents=True)
        self.install_ok()
        (build,) = self.cargo.builds()
        self.assertEqual(build["head"], self.main_sha())
        self.assertEqual(self.installed_output(), f"stub-reify-audit {self.main_sha()}")

    # 19
    def test_the_build_log_survives_a_run_that_installs_nothing(self):
        self.install_ok()
        log = self.cache / "build.log"
        installed_log = log.read_text()
        self.assertIn("== build", installed_log)
        self.install_ok()
        self.assertEqual(log.read_text(), installed_log)


if __name__ == "__main__":
    unittest.main()
