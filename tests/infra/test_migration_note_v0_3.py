#!/usr/bin/env python3
"""
test_migration_note_v0_3.py — keeps the v0.3-alpha migration note
docs/releases/v0.3-alpha.md true (docs/prds/alpha-spine.md D8 / boundary row
B10; introduced by task 9737).

WHAT RUNS THIS: run_all.sh discovers `test_*.sh` only, so the discovered
member is the thin wrapper tests/infra/test_migration_note_v0_3.sh, which
invokes this file.

The note grammar, the checks and their tag lifecycle live in
tests/infra/migration_note.py and docs/prds/alpha-spine.md D8. This note
carries no `Closes:` line: GitHub issues #1-#4, the only ones, closed with
v0.2-alpha.
"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import migration_note as mn  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]
SPEC = mn.NoteSpec(REPO_ROOT, Path("docs/releases/v0.3-alpha.md"), "migration_v0_3_", ())


class NoteStructureTests(mn.NoteStructureChecks, unittest.TestCase):
    SPEC = SPEC

    def test_an_entry_is_fixed_by_reify_fix_imports(self):
        self.assertIn(("fix", "--imports"), [entry.fix_args for entry in self._entries()],
                      "no entry carries `**Automatic fix:** `reify fix --imports <file>``")


class FixtureBehaviourTests(mn.FixtureBehaviourChecks, unittest.TestCase):
    SPEC = SPEC


if __name__ == "__main__":
    unittest.main()
