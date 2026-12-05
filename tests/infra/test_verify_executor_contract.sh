#!/usr/bin/env bash
# Infrastructure test for task 9101 (S18 ε): B6, the Python executor's
# contract — the semaphore holder arm, step dispatch, signals, teardown and the
# confirm runner (PRD docs/prds/v0_6/verify-structured-plan-and-role-table.md
# §5 B6, D10).
#
# This wrapper is the member run_all.sh actually discovers (it globs
# `test_*.sh` only); the assertions live in the sibling .py, which drives
# `bash scripts/lib_test_semaphore.sh` and `python3 -I -B scripts/verify.py`
# as subprocesses.
#
# CLASSIFIED `pool`: every semaphore lock, event log, TMPDIR and ledger is
# private to the member's own tempdirs, and every executed step is a stub.
#
# Verifies that:
#   1. python3 is on PATH
#   2. tests/infra/test_verify_executor_contract.py (stdlib unittest) exits 0

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || {
    echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"
    exit 1
}
source "$SCRIPT_DIR/test_helpers.sh"

echo "=== test_verify_executor_contract ==="

assert "python3 is available" command -v python3

assert "tests/infra/test_verify_executor_contract.py exits 0" \
    python3 "$SCRIPT_DIR/test_verify_executor_contract.py"

test_summary
