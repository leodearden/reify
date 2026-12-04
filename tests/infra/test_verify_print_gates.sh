#!/usr/bin/env bash
# Infrastructure test for task 9100 (S18 κ): B3, the planner's half —
# `scripts/verify.py --print-gates` lists every step gate path an emitter
# declares and the planner's direct inputs (PRD
# docs/prds/v0_6/verify-structured-plan-and-role-table.md D12, D15).
# The guard's half is test_verify_pipeline_guard.sh.
#
# This wrapper is the member run_all.sh actually discovers (it globs
# `test_*.sh` only); the assertions live in the sibling .py, which drives
# `python3 -I -B scripts/verify.py --print-gates` and the B1 corpus's
# `--print-plan=json` runs as subprocesses in a shared clone of the tree
# under test.
#
# CLASSIFIED `pool`: every run is a print-only query, and the shared clone is
# private to its own tempdir.
#
# Verifies that:
#   1. python3 is on PATH
#   2. tests/infra/test_verify_print_gates.py (stdlib unittest) exits 0

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

[ -f "$SCRIPT_DIR/test_helpers.sh" ] || {
    echo "ERROR: test_helpers.sh not found at $SCRIPT_DIR/test_helpers.sh"
    exit 1
}
source "$SCRIPT_DIR/test_helpers.sh"

echo "=== test_verify_print_gates ==="

assert "python3 is available" command -v python3

assert "tests/infra/test_verify_print_gates.py exits 0" \
    python3 "$SCRIPT_DIR/test_verify_print_gates.py"

test_summary
