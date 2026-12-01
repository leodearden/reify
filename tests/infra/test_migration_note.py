#!/usr/bin/env python3
"""Tests for the migration-note helper tests/infra/migration_note.py.

The discovered member is the wrapper tests/infra/test_migration_note.sh. The
note grammar and the D8 lifecycle these tests pin are documented in the
helper's own docstring; the per-release members are
tests/infra/test_migration_note_v0_*.py.
"""

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import migration_note as mn  # noqa: E402

TAG = "v9.9-alpha"
NOTE = Path(f"docs/releases/{TAG}.md")
PREFIX = "migration_v9_9_"
FIXTURES = Path("tests/prd-gate/fixtures")
BEFORE = FIXTURES / f"{PREFIX}rule_before.ri"
AFTER = FIXTURES / f"{PREFIX}rule_after.ri"
SPEC = mn.NoteSpec(Path("/nonexistent"), NOTE, PREFIX, ())
FIX_LINE = "**Automatic fix:** `reify fix --imports <file>` turns the old form into the new one.\n"

_SYNTHETIC_NOTE = f"""\
# Title
## Breaking changes since v9.8-alpha
Intro.
### A rule
```text
error: m
```
Before (`{BEFORE}`):
```
old
```
After (`{AFTER}`):
```
new
```
**Fix:** edit.
## Later
```
ignored
```
"""
_WITH_FIX = _SYNTHETIC_NOTE.replace("**Fix:** edit.\n", "**Fix:** edit.\n" + FIX_LINE)


class ErrorLineMatcherTests(unittest.TestCase):
    def test_located_and_bare_error_lines_match(self):
        self.assertEqual(mn.error_lines("x.ri:3:5: error: m\n"), ["error: m"])
        self.assertEqual(mn.error_lines("error: m\n"), ["error: m"])
        self.assertEqual(mn.error_lines("/a b/x.ri: error: m\n"), ["error: m"])

    def test_parse_error_line_is_kept(self):
        line = "Parse error: 4:13: syntax error in trait body"
        self.assertEqual(mn.error_lines(line + "\n"), [line])

    def test_repeated_error_lines_are_all_kept(self):
        self.assertEqual(Counter(mn.error_lines("error: a\nx.ri:2:1: error: a\nerror: b\n")),
                         Counter({"error: a": 2, "error: b": 1}))

    def test_warnings_and_mid_text_errors_are_ignored(self):
        self.assertEqual(mn.error_lines("warning: W_X: error: m\n"), [])
        self.assertEqual(mn.error_lines("note: saw error: m\n"), [])
        self.assertEqual(mn.error_lines("x.ri:1:1: warning: error: m\n"), [])


class NoteGrammarTests(unittest.TestCase):
    def test_closes_lines_are_read_case_insensitively(self):
        self.assertEqual(mn.closes_issue_numbers("closes: #1, #22\n Closes: #3\nCloses: #4"),
                         [{1, 22}, {4}])

    def test_well_formed_entry_parses(self):
        (entry,) = mn.parse_entries(_SYNTHETIC_NOTE, SPEC)
        self.assertEqual(entry, mn.Entry(
            "A rule", "rule", BEFORE, AFTER, "old", "new", ("error: m",), ()))

    def test_malformed_entries_name_the_entry(self):
        after_block = f"After (`{AFTER}`):\n```\nnew\n```\n"
        mutants = {
            "no after snippet": (_SYNTHETIC_NOTE.replace(after_block, ""), "no after snippet"),
            "no expected block": (_SYNTHETIC_NOTE.replace("```text\nerror: m\n```\n", ""),
                                  "no `text` block"),
            "unbacked fence": (_SYNTHETIC_NOTE.replace("**Fix:**", "```\nx\n```\n**Fix:**"),
                               "names no fixture"),
            "slug mismatch": (_SYNTHETIC_NOTE.replace("rule_after", "other_after"), "slug"),
            "another release's fixture": (
                _SYNTHETIC_NOTE.replace(f"{PREFIX}rule_after", "migration_v0_2_rule_after"),
                "names no fixture"),
        }
        for what, (text, reason) in mutants.items():
            with self.subTest(what):
                with self.assertRaisesRegex(ValueError, f"'A rule'.*{re.escape(reason)}"):
                    mn.parse_entries(text, SPEC)


class AutomaticFixGrammarTests(unittest.TestCase):
    def test_an_automatic_fix_line_parses_to_its_arguments(self):
        (entry,) = mn.parse_entries(_WITH_FIX, SPEC)
        self.assertEqual(entry.fix_args, ("fix", "--imports"))

    def test_an_automatic_fix_line_without_a_reify_command_names_the_entry(self):
        for malformed in ("**Automatic fix:** run the fixer.\n",
                          "**Automatic fix:** `cargo fix <file>` does it.\n",
                          "**Automatic fix:** `reify fix --imports` does it.\n"):
            with self.subTest(malformed):
                with self.assertRaisesRegex(ValueError, "'A rule'.*automatic fix"):
                    mn.parse_entries(_WITH_FIX.replace(FIX_LINE, malformed), SPEC)

    def test_two_automatic_fix_lines_name_the_entry(self):
        with self.assertRaisesRegex(ValueError, "'A rule'.*automatic fix"):
            mn.parse_entries(_WITH_FIX.replace(FIX_LINE, FIX_LINE + "\n" + FIX_LINE), SPEC)

    def test_the_marker_inside_a_fence_is_snippet_text(self):
        text = _SYNTHETIC_NOTE.replace("```\nnew\n```", "```\nnew\n" + FIX_LINE + "```")
        (entry,) = mn.parse_entries(text, SPEC)
        self.assertEqual(entry.fix_args, ())
        self.assertEqual(entry.after_snippet, "new\n" + FIX_LINE.rstrip("\n"))


def _fixture_git(repo, *args):
    env = {**{k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
           "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    return subprocess.run(
        ["git", "-C", str(repo), "-c", "user.name=fixture", "-c", "user.email=fixture@example.test",
         "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args],
        env=env, capture_output=True, text=True, check=True,
    ).stdout.strip()


def _fixture_repo(root):
    _fixture_git(root, "init", "-q")
    _fixture_git(root, "add", "-A")
    _fixture_git(root, "commit", "-q", "--allow-empty", "-m", "x")
    return _fixture_git(root, "rev-parse", "HEAD")


class ReleaseTagTests(unittest.TestCase):
    def test_an_untagged_repository_has_no_release_commit(self):
        with tempfile.TemporaryDirectory() as repo:
            _fixture_repo(repo)
            self.assertIsNone(mn.release_tag_commit(repo, TAG))

    def test_a_lightweight_tag_names_its_commit(self):
        with tempfile.TemporaryDirectory() as repo:
            head = _fixture_repo(repo)
            _fixture_git(repo, "tag", TAG)
            self.assertEqual(mn.release_tag_commit(repo, TAG), head)

    def test_an_annotated_tag_is_peeled_to_its_commit(self):
        with tempfile.TemporaryDirectory() as repo:
            head = _fixture_repo(repo)
            _fixture_git(repo, "tag", "-a", "-m", "m", TAG)
            tag_object = _fixture_git(repo, "rev-parse", f"refs/tags/{TAG}")
            self.assertNotEqual(tag_object, head)
            self.assertEqual(mn.release_tag_commit(repo, TAG), head)

    def test_near_miss_refs_are_not_the_release(self):
        with tempfile.TemporaryDirectory() as repo:
            _fixture_repo(repo)
            _fixture_git(repo, "tag", f"{TAG}.1")
            _fixture_git(repo, "tag", f"{TAG}-rc1")
            _fixture_git(repo, "branch", TAG)
            self.assertIsNone(mn.release_tag_commit(repo, TAG))

    def test_an_exported_git_dir_does_not_decide(self):
        with tempfile.TemporaryDirectory() as root:
            tagged, untagged = Path(root, "tagged"), Path(root, "untagged")
            tagged.mkdir()
            untagged.mkdir()
            tagged_head = _fixture_repo(tagged)
            _fixture_git(tagged, "tag", TAG)
            _fixture_repo(untagged)
            with mock.patch.dict(os.environ, {"GIT_DIR": str(tagged / ".git")}):
                self.assertIsNone(mn.release_tag_commit(untagged, TAG))
            with mock.patch.dict(os.environ, {"GIT_DIR": str(untagged / ".git")}):
                self.assertEqual(mn.release_tag_commit(tagged, TAG), tagged_head)

    def test_a_directory_outside_any_repository_is_an_error(self):
        with tempfile.TemporaryDirectory() as root:
            plain = Path(root, "plain")
            plain.mkdir()
            with mock.patch.dict(os.environ, {"GIT_CEILING_DIRECTORIES": root}):
                with self.assertRaisesRegex(RuntimeError, re.escape(str(plain))):
                    mn.release_tag_commit(plain, TAG)


_FAKE_REIFY = """\
import json
import sys
from pathlib import Path

behaviour = json.loads(Path(__file__).with_name("behaviour.json").read_text())
verb, *rest = sys.argv[1:]
if verb == "check" and len(rest) == 1:
    case = behaviour["check"][Path(rest[0]).name]
    for line in case["lines"]:
        print(f"{rest[0]}:1:1: {line}")
    sys.exit(case["rc"])
if verb == "fix" and len(rest) == 2 and rest[0] == "--imports":
    fix, target = behaviour["fix"], Path(rest[1])
    if target.name != fix["input_name"] or target.read_bytes() != fix["input_text"].encode():
        sys.exit(65)
    target.write_bytes(fix["output_text"].encode())
    sys.exit(fix["rc"])
sys.exit(64)
"""

_FAITHFUL = {
    "check": {BEFORE.name: {"rc": 1, "lines": ["error: m"]},
              AFTER.name: {"rc": 0, "lines": []}},
    "fix": {"input_name": BEFORE.name, "input_text": "old\n", "output_text": "new\n", "rc": 0},
}


def _with_check(name, rc, lines):
    return {**_FAITHFUL, "check": {**_FAITHFUL["check"], name: {"rc": rc, "lines": lines}}}


def _with_fix(**changes):
    return {**_FAITHFUL, "fix": {**_FAITHFUL["fix"], **changes}}

BEHAVIOUR_TESTS = ("test_before_fixtures_fail_with_the_quoted_errors",
                   "test_after_fixtures_pass_without_errors",
                   "test_automatic_fixes_turn_the_before_into_the_after")


class FixtureBehaviourLifecycleTests(unittest.TestCase):
    """FixtureBehaviourChecks run in-process against a throwaway repository."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo, self.tools = Path(tmp.name, "repo"), Path(tmp.name, "tools")
        for rel, text in ((NOTE, _WITH_FIX), (BEFORE, "old\n"), (AFTER, "new\n")):
            (self.repo / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.repo / rel).write_text(text, encoding="utf-8")
        self.head = _fixture_repo(self.repo)
        self.tools.mkdir()
        self.fake = self.tools / "reify"
        self.fake.write_text(f"#!{sys.executable}\n{_FAKE_REIFY}", encoding="utf-8")
        self.fake.chmod(0o755)

    def _behave(self, behaviour):
        (self.tools / "behaviour.json").write_text(json.dumps(behaviour), encoding="utf-8")

    def _run(self, reify_bin=None):
        cls = type("T", (mn.FixtureBehaviourChecks, unittest.TestCase),
                   {"SPEC": mn.NoteSpec(self.repo, NOTE, PREFIX, ())})
        env = {k: v for k, v in os.environ.items() if k != "REIFY_BIN"}
        if reify_bin is not None:
            env["REIFY_BIN"] = str(reify_bin)
        result = unittest.TestResult()
        with mock.patch.dict(os.environ, env, clear=True):
            unittest.defaultTestLoader.loadTestsFromTestCase(cls).run(result)
        self.assertEqual(result.errors, [])
        return result

    @staticmethod
    def _failed(result):
        return sorted(name for name in BEHAVIOUR_TESTS
                      if any(name in test.id() for test, _ in result.failures))

    def test_a_tagged_repository_skips_naming_the_tag_commit(self):
        _fixture_git(self.repo, "tag", "-a", "-m", "m", TAG)
        result = self._run()
        self.assertEqual(result.failures, [])
        self.assertEqual(len(result.skipped), 1, result.skipped)
        self.assertIn(self.head, result.skipped[0][1])

    def test_no_built_binary_skips_with_the_freshness_reason(self):
        env = {k: v for k, v in os.environ.items() if k != "REIFY_BIN"}
        verdict = subprocess.run(["bash", str(mn.FRESHNESS), "resolve", str(self.repo)],
                                 env=env, capture_output=True, text=True, check=False)
        self.assertEqual(verdict.returncode, 2, verdict)
        result = self._run()
        self.assertEqual(result.failures, [])
        self.assertEqual(len(result.skipped), 1, result.skipped)
        self.assertEqual(result.skipped[0][1], verdict.stdout.strip())

    def test_a_faithful_binary_passes_and_leaves_the_before_fixture_alone(self):
        self._behave(_FAITHFUL)
        result = self._run(self.fake)
        self.assertEqual((result.failures, result.skipped), ([], []))
        self.assertEqual(result.testsRun, len(BEHAVIOUR_TESTS))
        self.assertEqual((self.repo / BEFORE).read_bytes(), b"old\n")

    def _assert_only_failure(self, behaviour, test_name):
        self._behave(behaviour)
        self.assertEqual(self._failed(self._run(self.fake)), [test_name])
        self.assertEqual((self.repo / BEFORE).read_bytes(), b"old\n")

    def test_a_fix_that_writes_other_bytes_fails_the_automatic_fix_test(self):
        self._assert_only_failure(_with_fix(output_text="new \n"),
                                  "test_automatic_fixes_turn_the_before_into_the_after")

    def test_a_fix_that_exits_non_zero_fails_the_automatic_fix_test(self):
        self._assert_only_failure(_with_fix(rc=1),
                                  "test_automatic_fixes_turn_the_before_into_the_after")

    def test_a_fix_run_on_anything_but_a_same_named_copy_of_the_before_fails(self):
        for what, behaviour in (("renamed copy", _with_fix(input_name="other.ri")),
                                ("copy of the after", _with_fix(input_text="new\n"))):
            with self.subTest(what):
                self._assert_only_failure(behaviour,
                                          "test_automatic_fixes_turn_the_before_into_the_after")

    def test_a_check_that_accepts_the_before_fails_the_before_test(self):
        self._assert_only_failure(_with_check(BEFORE.name, 0, []),
                                  "test_before_fixtures_fail_with_the_quoted_errors")

    def test_a_before_that_prints_other_or_repeated_errors_fails_the_before_test(self):
        for lines in (["error: other"], ["error: m", "error: m"]):
            with self.subTest(lines=lines):
                self._assert_only_failure(_with_check(BEFORE.name, 1, lines),
                                          "test_before_fixtures_fail_with_the_quoted_errors")

    def test_an_after_that_prints_an_error_fails_the_after_test(self):
        self._assert_only_failure(_with_check(AFTER.name, 0, ["error: m"]),
                                  "test_after_fixtures_pass_without_errors")

    def test_an_after_that_exits_non_zero_silently_fails_the_after_test(self):
        self._assert_only_failure(_with_check(AFTER.name, 1, []),
                                  "test_after_fixtures_pass_without_errors")


class NoteStructureLifecycleTests(unittest.TestCase):
    """NoteStructureChecks run in-process against a throwaway note."""

    def _run(self, note_text):
        with tempfile.TemporaryDirectory() as root:
            repo = Path(root)
            for rel, text in ((NOTE, note_text), (BEFORE, "old\n"), (AFTER, "new\n")):
                (repo / rel).parent.mkdir(parents=True, exist_ok=True)
                (repo / rel).write_text(text, encoding="utf-8")
            cls = type("T", (mn.NoteStructureChecks, unittest.TestCase),
                       {"SPEC": mn.NoteSpec(repo, NOTE, PREFIX, ())})
            result = unittest.TestResult()
            unittest.defaultTestLoader.loadTestsFromTestCase(cls).run(result)
        self.assertEqual(result.errors, [])
        return result

    def test_a_true_note_passes(self):
        self.assertEqual(self._run(_WITH_FIX).failures, [])

    def test_an_empty_expected_closes_forbids_a_closes_line(self):
        failures = self._run(_WITH_FIX + "\nCloses: #1\n").failures
        self.assertEqual([test.id().rsplit(".", 1)[-1] for test, _ in failures],
                         ["test_closes_lines_name_the_expected_issues"])


if __name__ == "__main__":
    unittest.main()
