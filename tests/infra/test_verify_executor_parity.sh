#!/usr/bin/env bash
# Infrastructure test for task 9101 (S18 ε): B2, the execution half — the
# Python executor's exit code, stdout and stderr against bash's, scenario by
# scenario (PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md §5 B2,
# D10). Its sibling test_verify_executor_parity_records.sh covers the run
# records and --confirm-failed.
#
# This wrapper is the member run_all.sh actually discovers (it globs
# `test_*.sh` only); the assertions live in the sibling .py, which drives
# `bash scripts/verify.sh` and `python3 -I -B scripts/verify.py` as
# subprocesses in a shared clone of the tree under test.
#
# CLASSIFIED `pool`: every TMPDIR, semaphore lock, ledger, PSI pressure and
# dispatch file is private to the member's own tempdirs, and the shared clone
# is private to its own tempdir.
#
# Verifies that:
#   1. python3 is on PATH
#   2. tests/infra/test_verify_executor_parity.py (stdlib unittest) exits 0

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || {
    echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"
    exit 1
}
source "$SCRIPT_DIR/test_helpers.sh"

echo "=== test_verify_executor_parity ==="

assert "python3 is available" command -v python3

assert "tests/infra/test_verify_executor_parity.py exits 0" \
    python3 "$SCRIPT_DIR/test_verify_executor_parity.py"

test_summary
