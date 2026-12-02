#!/usr/bin/env python3
"""
test_deploy_reify_audit_predone_hook.py — stdlib unittest for
scripts/deploy-reify-audit-predone-hook.sh: it delegates its install to
scripts/reify-audit-reinstall.sh --no-escalate, a failed install stops the
deploy before it touches the systemd unit or the service, and its step-6
end-to-end probe of the wrapper fails the deploy when the binary the wrapper
judges after the restart is missing or stale.

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered member
is the thin wrapper tests/infra/test_deploy_reify_audit_predone_hook.sh.

HOW IT IS DRIVEN: each test builds the committed workspace of
tests/infra/reify_audit_closure_fixture.py and places in it, untracked, a copy
of every tracked file under this tree's scripts/ plus a
crates/reify-audit/src/p5_phantom_done.rs without the vacuous bail. The deploy
copy in that workspace then runs as a subprocess, so its REPO_ROOT, the
expected main checkout (REIFY_DEPLOY_MAIN_CHECKOUT) and the installer's main
checkout (REIFY_MAIN_CHECKOUT) are all the workspace, against
  - a temp unit file holding the one pre-deploy Environment line;
  - HOME in the temp dir, so the binary and the installer's cache land there;
  - an untracked .mcp.json naming a StubEscalationServer;
  - a PATH of /usr/bin:/bin behind a stub dir holding that module's StubCargo,
    a `logger` that only records its argv (so no advisory reaches the real
    journal), and a `systemctl` that records its argv, reports the unit
    active, serves the unit file's Environment line, and on `restart` runs an
    optional per-test `on-restart` hook that changes the world the probe sees.
The installer builds a shared clone of committed main, so the untracked
scripts/ copies never reach its build. No real build, journal write, unit
edit, reload, restart or escalation can happen.
"""

import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]
FIXTURE_MODULE = HERE / "reify_audit_closure_fixture.py"

sys.path.insert(0, str(HERE))

from reify_audit_closure_fixture import StubCargo, git_env, make_workspace  # noqa: E402
from stub_escalation_mcp import StubEscalationServer  # noqa: E402

ENV_VAR = "FUSED_MEMORY_PREDONE_HOOK_REIFY"
SERVICE = "fused-memory.service"
PROBE_TASK_ID = "7192"
STUB_SYSTEMCTL = """#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$(dirname "$0")/systemctl.log"
case " $* " in
    *" is-active "*) echo active; exit 0 ;;
    *" show "*) grep '^Environment=' "$REIFY_PREDONE_UNIT_FILE"; exit 0 ;;
    *" restart "*)
        hook="$(dirname "$0")/on-restart"
        if [ -x "$hook" ]; then "$hook"; fi
        exit 0
        ;;
esac
exit 0
"""
STUB_LOGGER = """#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$(dirname "$0")/logger.log"
"""
P5_FIXED_SOURCE = "// fixture: #6345's P5 vacuity fix is present\n"
_AMBIENT_KNOBS = (
    "XDG_CACHE_HOME",
    "REIFY_AUDIT_REINSTALL_HOME",
    "REIFY_AUDIT_REINSTALL_NICE",
    "REIFY_AUDIT_INSTALL_TARGET_DIR",
    "REIFY_PREDONE_SERVICE",
    "CARGO_TARGET_DIR",
    "REIFY_AUDIT_FRESHNESS_STRICT",
    "REIFY_AUDIT_RUNS_DB",
    "REIFY_DEPLOY_ACTIVE_WAIT_SECS",
    "FUSED_MEMORY_URL",
)


def copy_tracked_scripts(source_tree, dest_tree):
    """Copy every file git tracks under `source_tree`/scripts to the same path in `dest_tree`."""
    listed = subprocess.run(
        ["git", "-C", str(source_tree), "ls-files", "-z", "--", "scripts"],
        env=git_env(),
        capture_output=True,
        check=True,
    ).stdout
    for raw in filter(None, listed.split(b"\0")):
        relpath = os.fsdecode(raw)
        dest = Path(dest_tree) / relpath
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(Path(source_tree) / relpath, dest)


def write_executable(path, text):
    path.write_text(text)
    path.chmod(0o755)


class DeployTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name).resolve()
        self.ws = self.tmp / "ws"
        make_workspace(self.ws)
        copy_tracked_scripts(REPO_ROOT, self.ws)
        (self.ws / "crates" / "reify-audit" / "src" / "p5_phantom_done.rs").write_text(P5_FIXED_SOURCE)
        self.deploy = self.ws / "scripts" / "deploy-reify-audit-predone-hook.sh"
        self.wrapper = self.ws / "scripts" / "reify-audit-predone-wrapper.sh"
        self.server = StubEscalationServer()
        self.addCleanup(self.server.close)
        mcp_config = {"mcpServers": {"escalation": {"type": "http", "url": self.server.url}}}
        (self.ws / ".mcp.json").write_text(json.dumps(mcp_config))
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.audit_bin = self.home / ".cargo" / "bin" / "reify-audit"
        self.cache = self.home / ".cache" / "reify-audit-install"
        self.unit_file = self.tmp / SERVICE
        self.unit_file.write_text(
            "[Service]\n"
            f'Environment="{ENV_VAR}={self.audit_bin} --task {{id}} --pre-done"\n'
        )
        self.cargo = StubCargo(self.tmp / "stub-bin", allowed_root=self.tmp)
        write_executable(self.cargo.bin_dir / "systemctl", STUB_SYSTEMCTL)
        write_executable(self.cargo.bin_dir / "logger", STUB_LOGGER)
        self.systemctl_log = self.cargo.bin_dir / "systemctl.log"
        self.on_restart = self.cargo.bin_dir / "on-restart"
        self.advisory_sentinel = self.tmp / "advisory-sentinel"
        self.env = git_env()
        for name in _AMBIENT_KNOBS:
            self.env.pop(name, None)
        self.env.update(
            HOME=str(self.home),
            PATH=f"{self.cargo.bin_dir}:/usr/bin:/bin",
            REIFY_DEPLOY_MAIN_CHECKOUT=str(self.ws),
            REIFY_PREDONE_UNIT_FILE=str(self.unit_file),
            REIFY_AUDIT_BIN=str(self.audit_bin),
            REIFY_MAIN_CHECKOUT=str(self.ws),
            REIFY_AUDIT_ADVISORY_SENTINEL=str(self.advisory_sentinel),
            REIFY_DEPLOY_PROBE_RETRIES="2",
        )

    def run_deploy(self, *args):
        return subprocess.run(
            ["bash", str(self.deploy), *args],
            env=self.env,
            cwd=self.tmp,
            capture_output=True,
            text=True,
        )

    def set_on_restart(self, command):
        write_executable(self.on_restart, f"#!/usr/bin/env bash\n{command}\n")

    def systemctl_calls(self):
        return self.systemctl_log.read_text().splitlines() if self.systemctl_log.exists() else []

    def fatal_lines(self, result):
        return [line for line in result.stderr.splitlines() if "FATAL:" in line]

    def assert_service_untouched(self, unit_before):
        self.assertEqual(self.unit_file.read_bytes(), unit_before)
        for call in self.systemctl_calls():
            self.assertNotIn("daemon-reload", call)
            self.assertNotIn("restart", call)

    def test_dry_run_plans_the_installer_and_runs_nothing(self):
        unit_before = self.unit_file.read_bytes()
        result = self.run_deploy("--dry-run")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        planned = [line for line in result.stdout.splitlines() if "[dry-run] would run:" in line]
        self.assertTrue(any("scripts/reify-audit-reinstall.sh" in line for line in planned), result.stdout)
        self.assertFalse(any("cargo install" in line for line in result.stdout.splitlines()), result.stdout)
        self.assertEqual(self.cargo.builds(), [])
        self.assertFalse(self.cache.exists())
        self.assertFalse(self.audit_bin.exists())
        self.assert_service_untouched(unit_before)

    def test_a_failed_install_stops_the_deploy_before_the_unit_and_files_nothing(self):
        unit_before = self.unit_file.read_bytes()
        self.cargo.set_fail(True)
        result = self.run_deploy()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertTrue(
            any("reify-audit-reinstall.sh failed" in line for line in self.fatal_lines(result)), result.stderr
        )
        self.assertEqual(len(self.cargo.builds()), 1)
        self.assertFalse(self.audit_bin.exists())
        self.assert_service_untouched(unit_before)
        self.assertEqual(self.server.tool_calls(), [])

    def test_a_fresh_binary_after_the_restart_completes_the_deploy(self):
        result = self.run_deploy(PROBE_TASK_ID)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("probe exit 0", result.stdout)
        self.assertIn("Deploy complete", result.stdout)
        unit_lines = [line for line in self.unit_file.read_text().splitlines() if line.startswith("Environment=")]
        self.assertEqual(len(unit_lines), 1, unit_lines)
        self.assertIn(str(self.wrapper), unit_lines[0])
        calls = self.systemctl_calls()
        self.assertEqual(calls.count("--user daemon-reload"), 1, calls)
        self.assertEqual(calls.count(f"--user restart {SERVICE}"), 1, calls)
        self.assertFalse(self.advisory_sentinel.exists())

    def test_a_binary_removed_after_the_restart_fails_the_deploy_on_the_first_probe(self):
        self.set_on_restart('rm -f "$REIFY_AUDIT_BIN"')
        result = self.run_deploy(PROBE_TASK_ID)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertTrue(
            any("finds no runnable reify-audit" in line for line in self.fatal_lines(result)), result.stderr
        )
        self.assertNotIn("probe attempt", result.stdout)

    def test_a_source_change_after_the_restart_fails_the_deploy(self):
        self.set_on_restart(
            shlex.join(
                [
                    "python3",
                    str(FIXTURE_MODULE),
                    "commit",
                    str(self.ws),
                    "crates/reify-audit/src/lib.rs",
                    "pub fn audit() { /* changed after the deploy */ }\n",
                    "post-deploy source change",
                ]
            )
        )
        result = self.run_deploy(PROBE_TASK_ID)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertTrue(any("STALE after the deploy" in line for line in self.fatal_lines(result)), result.stderr)


if __name__ == "__main__":
    unittest.main()
