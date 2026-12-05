"""maincheckout — the main checkout's path, never this worktree's, as lib_main_checkout.sh answers it (PRD D15).

main_checkout_dir is verify.sh's _main_checkout_dir: the lib's
reify_main_checkout, its stderr dropped, and None whenever there is no
answer (a missing lib, a call that failed or never ran, an empty answer).
The run records (sweep, journal) read it for their default ledger paths.
Importing this module runs nothing.
"""

from collections.abc import Mapping
from pathlib import Path

from reify_verify import bashcall
from reify_verify.bashcall import BashCall, NotCalled

MAIN_CHECKOUT = BashCall("scripts/lib_main_checkout.sh", "reify_main_checkout")


def main_checkout_dir(repo_root: Path, env: Mapping[str, str]) -> str | None:
    """The main checkout's path, or None when it cannot be resolved."""
    if not (repo_root / MAIN_CHECKOUT.lib).is_file():
        return None
    answer = bashcall.ask(MAIN_CHECKOUT, (), repo_root, env)
    if isinstance(answer, NotCalled) or answer.returncode != 0:
        return None
    return answer.stdout.rstrip("\n") or None
