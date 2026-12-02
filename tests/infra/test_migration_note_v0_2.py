#!/usr/bin/env python3
"""
test_migration_note_v0_2.py — keeps the v0.2-alpha migration note
docs/releases/v0.2-alpha.md true (docs/prds/alpha-spine.md D8 / boundary row
B10; introduced by task 9734).

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered
member is the thin wrapper tests/infra/test_migration_note_v0_2.sh, which
invokes this file.

The note grammar, the checks and their tag lifecycle live in
tests/infra/migration_note.py and docs/prds/alpha-spine.md D8. This release's
one `Closes:` line names the issues scripts/release-alpha.sh closed with it.
"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import migration_note as mn  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]
SPEC = mn.NoteSpec(REPO_ROOT, Path("docs/releases/v0.2-alpha.md"), "migration_v0_2_",
                   (frozenset({1, 2, 3, 4}),))


class NoteStructureTests(mn.NoteStructureChecks, unittest.TestCase):
    SPEC = SPEC


class FixtureBehaviourTests(mn.FixtureBehaviourChecks, unittest.TestCase):
    SPEC = SPEC


if __name__ == "__main__":
    unittest.main()
