"""sweep — a background run's verdict, appended as one line to the sweep ledger (PRD D10; §2.4 defect 3).

Only a role whose policy sets sweep_ledger records, and only once a plan
exists, empty or not. The ledger is REIFY_BACKGROUND_SWEEP_LEDGER, else
<main checkout>/data/orchestrator/verify-background-sweeps.jsonl. The line
has verify.sh's _record_background_verdict keys, order and spelling, but
carries the exit status it is given, the run's true one: bash records a run
whose node lane started as a pass with exit code 0 (defect 3). Every step
fails open: an unresolvable path, an unwritable directory or a failed git
read writes nothing, or an empty field, and never raises. Importing this
module runs nothing.
"""

import os
import time
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from reify_verify import gitcall, knobs
from reify_verify.maincheckout import main_checkout_dir
from reify_verify.plan import PlanHeader
from reify_verify.policy import ROLE_TABLE

DEFAULT_LEDGER = "data/orchestrator/verify-background-sweeps.jsonl"
LINE = (
    '{{"role":"{role}","action":"{action}","profiles":"{profiles}","scope":"{scope}",'
    '"verdict":"{verdict}","exit_code":{exit_code},"head":"{head}","tree_oid":"{tree_oid}",'
    '"timestamp":"{timestamp}"}}\n'
)


@dataclass(frozen=True)
class BackgroundVerdict:
    """What a background run's verdict line names besides its status, and where to read the rest."""

    header: PlanHeader
    env: Mapping[str, str]
    repo_root: Path

    def record(self, exit_code: int) -> None:
        """Append the run's line, carrying `exit_code`; writes nothing when the ledger cannot be written."""
        ledger = self._ledger()
        if not ledger:
            return
        try:
            os.makedirs(_directory(ledger), exist_ok=True)
            with open(ledger, "a", encoding="utf-8") as out:
                out.write(self._line(exit_code))
        except OSError:
            return

    def _ledger(self) -> str | None:
        explicit = knobs.resolve(knobs.BACKGROUND_SWEEP_LEDGER, self.env).value
        if explicit:
            return explicit
        main = main_checkout_dir(self.repo_root, self.env)
        return None if main is None else f"{main}/{DEFAULT_LEDGER}"

    def _line(self, exit_code: int) -> str:
        return LINE.format(
            role=self.header.role.value,
            action=self.header.action.value,
            profiles=self.header.profile_selection.value,
            scope=self.header.scope.value,
            verdict="pass" if exit_code == 0 else "fail",
            exit_code=exit_code,
            head=self._git("HEAD"),
            tree_oid=self._git("HEAD:"),
            timestamp=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        )

    def _git(self, rev: str) -> str:
        result = gitcall.run(self.repo_root, self.env, "rev-parse", rev)
        return result.stdout.strip() if result.returncode == 0 else ""


def background_verdict(header: PlanHeader, env: Mapping[str, str], repo_root: Path) -> BackgroundVerdict | None:
    """The verdict this run records, or None when its role keeps no sweep ledger."""
    if not ROLE_TABLE[header.role].sweep_ledger:
        return None
    return BackgroundVerdict(header, env, repo_root)


def _directory(ledger: str) -> str:
    """bash's "${ledger%/*}": the text before the last `/`, or the whole path when it has none."""
    head, slash, _ = ledger.rpartition("/")
    return head if slash else ledger
