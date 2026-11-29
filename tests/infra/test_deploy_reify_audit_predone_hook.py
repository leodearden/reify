#!/usr/bin/env python3
"""
test_deploy_reify_audit_predone_hook.py — stdlib unittest for how
scripts/deploy-reify-audit-predone-hook.sh installs reify-audit: it delegates
to scripts/reify-audit-reinstall.sh --no-escalate, and a failed install stops
the deploy before it touches the systemd unit or the service.

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered member
is the thin wrapper tests/infra/test_deploy_reify_audit_predone_hook.sh.

HOW IT IS DRIVEN: the REAL deploy script runs as a subprocess from this tree
(REIFY_DEPLOY_MAIN_CHECKOUT names it, so Step 0 passes and Step 1 reads the
real p5_phantom_done.rs), against
  - a temp unit file holding the one pre-deploy Environment line;
  - HOME in the temp dir, so the binary and the installer's cache land there;
  - the committed workspace of tests/infra/reify_audit_closure_fixture.py as
    the installer's main checkout, with an untracked .mcp.json naming a
    StubEscalationServer;
  - a PATH of /usr/bin:/bin behind a stub dir holding that module's StubCargo
    and a `systemctl` that records its argv and reports the unit inactive.
No real build, unit edit, reload, restart or escalation can happen.
"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[1]
DEPLOY = REPO_ROOT / "scripts" / "deploy-reify-audit-predone-hook.sh"

sys.path.insert(0, str(HERE))

from reify_audit_closure_fixture import StubCargo, git_env, make_workspace  # noqa: E402
from stub_escalation_mcp import StubEscalationServer  # noqa: E402

ENV_VAR = "FUSED_MEMORY_PREDONE_HOOK_REIFY"
STUB_SYSTEMCTL = """#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$(dirname "$0")/systemctl.log"
case " $* " in
    *" is-active "*) echo inactive; exit 3 ;;
esac
exit 0
"""
_AMBIENT_KNOBS = (
    "XDG_CACHE_HOME",
    "REIFY_AUDIT_REINSTALL_HOME",
    "REIFY_AUDIT_REINSTALL_NICE",
    "REIFY_AUDIT_INSTALL_TARGET_DIR",
    "REIFY_PREDONE_SERVICE",
    "CARGO_TARGET_DIR",
)


def deploy_repo_root():
    """REPO_ROOT exactly as the deploy script derives it (`cd .. && pwd`)."""
    return subprocess.run(
        ["bash", "-c", 'cd "$1/.." && pwd', "_", str(DEPLOY.parent)],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


class DeployDelegationTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name).resolve()
        self.ws = self.tmp / "ws"
        make_workspace(self.ws)
        self.server = StubEscalationServer()
        self.addCleanup(self.server.close)
        mcp_config = {"mcpServers": {"escalation": {"type": "http", "url": self.server.url}}}
        (self.ws / ".mcp.json").write_text(json.dumps(mcp_config))
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.audit_bin = self.home / ".cargo" / "bin" / "reify-audit"
        self.cache = self.home / ".cache" / "reify-audit-install"
        self.unit_file = self.tmp / "fused-memory.service"
        self.unit_file.write_text(
            "[Service]\n"
            f'Environment="{ENV_VAR}={self.audit_bin} --task {{id}} --pre-done"\n'
        )
        self.cargo = StubCargo(self.tmp / "stub-bin", allowed_root=self.tmp)
        systemctl = self.cargo.bin_dir / "systemctl"
        systemctl.write_text(STUB_SYSTEMCTL)
        systemctl.chmod(0o755)
        self.systemctl_log = self.cargo.bin_dir / "systemctl.log"
        self.env = git_env()
        for name in _AMBIENT_KNOBS:
            self.env.pop(name, None)
        self.env.update(
            HOME=str(self.home),
            PATH=f"{self.cargo.bin_dir}:/usr/bin:/bin",
            REIFY_DEPLOY_MAIN_CHECKOUT=deploy_repo_root(),
            REIFY_PREDONE_UNIT_FILE=str(self.unit_file),
            REIFY_AUDIT_BIN=str(self.audit_bin),
            REIFY_MAIN_CHECKOUT=str(self.ws),
        )

    def run_deploy(self, *args):
        return subprocess.run(
            ["bash", str(DEPLOY), *args],
            env=self.env,
            cwd=self.tmp,
            capture_output=True,
            text=True,
        )

    def systemctl_calls(self):
        return self.systemctl_log.read_text().splitlines() if self.systemctl_log.exists() else []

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
        fatal = [line for line in result.stderr.splitlines() if "FATAL:" in line]
        self.assertTrue(any("reify-audit-reinstall.sh failed" in line for line in fatal), result.stderr)
        self.assertEqual(len(self.cargo.builds()), 1)
        self.assertFalse(self.audit_bin.exists())
        self.assert_service_untouched(unit_before)
        self.assertEqual(self.server.tool_calls(), [])


if __name__ == "__main__":
    unittest.main()
