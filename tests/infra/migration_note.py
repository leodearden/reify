"""
migration_note.py — what keeps a release's migration note true
(docs/prds/alpha-spine.md D8 / boundary row B10).

One member per release consumes this: tests/infra/test_migration_note_v0_*.py
declares a NoteSpec and mixes NoteStructureChecks and FixtureBehaviourChecks
into unittest.TestCase subclasses. This module's own tests are
tests/infra/test_migration_note.py.

The note is the single source of every claim checked here; nothing in a
member restates an expectation. Its grammar, inside the section whose heading
starts `## Breaking changes` (up to the next `## `), is one `### <title>` entry
per breaking change holding:
  * one fenced block with info string `text`: the diagnostic lines `reify
    check` prints for the old form, each starting `error: ` or `Parse error: `
    with no path prefix;
  * a line naming `tests/prd-gate/fixtures/<prefix><slug>_before.ri`, followed
    by a fenced snippet, and the same for `_after.ri`, where <prefix> is the
    spec's fixture_prefix. A fence's subject is the nearest preceding
    non-blank line;
  * a `**Fix:**` paragraph, which is prose and not asserted;
  * optionally, outside any fence, one line
    `**Automatic fix:** `reify <args> <file>`` (prose may follow): running
    `reify <args>` on a copy of the before fixture writes the after fixture.

Always asserted: each snippet equals its fixture file (modulo one trailing
newline), the on-disk <prefix>*.ri set equals the set the note names, and the
note's `Closes:` lines name exactly the spec's issue sets.

While the release tag (the note's file stem) does not exist and
scripts/reify-bin-freshness.sh vouches for a reify binary (REIFY_BIN is
honoured there), each before fixture must fail `reify check` printing exactly
the quoted error lines, each as many times as it is quoted (order is free);
each after fixture must pass printing none; and each automatic fix must turn
a same-basename copy of the before into the after byte for byte. With no
vouched binary those tests skip and print why. Once the tag exists they skip
naming the tag's commit, and the structure checks still hold. That lifecycle,
and what a later release's change does when it reds a member, is
docs/prds/alpha-spine.md D8.
"""

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

FRESHNESS = Path(__file__).resolve().parents[2] / "scripts/reify-bin-freshness.sh"
FIXTURE_DIR = Path("tests/prd-gate/fixtures")
LIFECYCLE_DOC = "docs/prds/alpha-spine.md D8"

REIFY_HANG_GUARD_SECS = 300
ERROR_PREFIXES = ("error: ", "Parse error: ")
EXPECTED_INFO = "text"

SECTION_HEADING = "## Breaking changes"
ENTRY_HEADING = "### "
FENCE_OPEN = re.compile(r"^```(?P<info>\S*)\s*$")
FENCE_CLOSE = re.compile(r"^```\s*$")
FIX_MARKER = "**Automatic fix:**"
FIX_LINE = re.compile(r"^\*\*Automatic fix:\*\* `reify (?P<args>[^`<>]*\S) <file>`(?:\s.*)?$")
LOCATION_PREFIX = re.compile(r"^.*?\.ri(?::\d+:\d+)?: ")
CLOSES_LINE = re.compile(r"^closes:", re.IGNORECASE)
ISSUE_REF = re.compile(r"#([0-9]+)")


@dataclass(frozen=True)
class NoteSpec:
    """One release's note: where it is, which fixtures it owns, which issues it closes."""
    repo_root: Path
    note: Path
    fixture_prefix: str
    expected_closes: tuple

    @property
    def note_path(self):
        return self.repo_root / self.note

    @property
    def release_tag(self):
        return self.note.stem

    @property
    def lifecycle_hint(self):
        return (f"{self.note} documents release {self.release_tag}: read {LIFECYCLE_DOC} "
                f"before editing the note or its {self.fixture_prefix}* fixtures")


@dataclass(frozen=True)
class Entry:
    title: str
    slug: str
    before_path: Path
    after_path: Path
    before_snippet: str
    after_snippet: str
    expected_errors: tuple
    fix_args: tuple


@dataclass(frozen=True)
class _Fence:
    subject: str
    info: str
    body: str


def _breaking_section(lines):
    starts = [i for i, line in enumerate(lines) if line.startswith(SECTION_HEADING)]
    if len(starts) != 1:
        raise ValueError(f"expected one `{SECTION_HEADING}` heading, found {len(starts)}")
    body = lines[starts[0] + 1:]
    for i, line in enumerate(body):
        if line.startswith("## "):
            return body[:i]
    return body


def _split_entries(section):
    entries = []
    for line in section:
        if line.startswith(ENTRY_HEADING):
            entries.append((line[len(ENTRY_HEADING):].strip(), []))
        elif entries:
            entries[-1][1].append(line)
    return entries


def _fences_and_prose(title, lines):
    """The entry's fenced blocks, and the lines outside every fence."""
    fences, prose, subject, i = [], [], "", 0
    while i < len(lines):
        opening = FENCE_OPEN.match(lines[i])
        if not opening:
            prose.append(lines[i])
            if lines[i].strip():
                subject = lines[i]
            i += 1
            continue
        end = next((j for j in range(i + 1, len(lines)) if FENCE_CLOSE.match(lines[j])), None)
        if end is None:
            raise ValueError(f"entry {title!r}: unclosed fence after {subject!r}")
        fences.append(_Fence(subject, opening.group("info"), "\n".join(lines[i + 1:end])))
        subject, i = "", end + 1
    return fences, prose


def _fix_args(title, prose):
    markers = [line for line in prose if line.startswith(FIX_MARKER)]
    if len(markers) > 1:
        raise ValueError(f"entry {title!r}: more than one automatic fix line")
    if not markers:
        return ()
    command = FIX_LINE.match(markers[0])
    if command is None:
        raise ValueError(
            f"entry {title!r}: automatic fix line names no `reify <args> <file>` command: "
            f"{markers[0]!r}")
    return tuple(command.group("args").split())


def _entry(title, lines, fixture_ref):
    fences, prose = _fences_and_prose(title, lines)
    expected, snippets = None, {}
    for fence in fences:
        if fence.info == EXPECTED_INFO:
            if expected is not None:
                raise ValueError(f"entry {title!r}: more than one `{EXPECTED_INFO}` block")
            expected = tuple(line for line in fence.body.splitlines() if line.strip())
            continue
        ref = fixture_ref.search(fence.subject)
        if ref is None:
            raise ValueError(f"entry {title!r}: fence after {fence.subject!r} names no fixture")
        if ref.group("side") in snippets:
            raise ValueError(f"entry {title!r}: more than one {ref.group('side')} snippet")
        snippets[ref.group("side")] = (ref.group("slug"), ref.group("path"), fence.body)
    for side in ("before", "after"):
        if side not in snippets:
            raise ValueError(f"entry {title!r}: no {side} snippet")
    if not expected:
        raise ValueError(f"entry {title!r}: no `{EXPECTED_INFO}` block of expected errors")
    (before_slug, before_path, before), (after_slug, after_path, after) = (
        snippets["before"], snippets["after"])
    if before_slug != after_slug:
        raise ValueError(f"entry {title!r}: before slug {before_slug!r} != after slug {after_slug!r}")
    return Entry(title, before_slug, Path(before_path), Path(after_path), before, after, expected,
                 _fix_args(title, prose))


def parse_entries(text, spec):
    """The note's breaking-change entries; ValueError names a malformed one."""
    fixture_ref = re.compile(
        rf"(?P<path>{re.escape(FIXTURE_DIR.as_posix())}/{re.escape(spec.fixture_prefix)}"
        r"(?P<slug>[a-z0-9_]+?)_(?P<side>before|after)\.ri)")
    section = _breaking_section(text.splitlines())
    return [_entry(title, lines, fixture_ref) for title, lines in _split_entries(section)]


def error_lines(output):
    """The error lines of `reify check` output, location prefix stripped, repeats kept."""
    found = []
    for raw in output.splitlines():
        line = raw.rstrip()
        if not line.startswith(ERROR_PREFIXES):
            located = LOCATION_PREFIX.match(line)
            line = line[located.end():] if located else ""
        if line.startswith(ERROR_PREFIXES):
            found.append(line)
    return found


def closes_issue_numbers(text):
    """One issue-number set per `Closes:` line, read as scripts/release-alpha.sh does."""
    return [{int(n) for n in ISSUE_REF.findall(line)}
            for line in text.splitlines() if CLOSES_LINE.match(line)]


def _without_git_vars(env, keep=()):
    return {k: v for k, v in env.items() if not k.startswith("GIT_") or k in keep}


def _git_environ():
    return {**_without_git_vars(os.environ, keep=("GIT_CEILING_DIRECTORIES",)), "LC_ALL": "C"}


def release_tag_commit(repo_root, tag):
    """The commit tag `tag` names in repo_root's git, or None while that tag does not exist."""
    proc = subprocess.run(
        ["git", "-C", str(repo_root), "rev-parse", "-q", "--verify", f"refs/tags/{tag}^{{commit}}"],
        env=_git_environ(), capture_output=True, text=True, check=False,
    )
    if proc.returncode == 0:
        return proc.stdout.strip()
    if proc.returncode == 1:
        return None
    raise RuntimeError(
        f"cannot read tag {tag!r} in {repo_root}: git rev-parse exited {proc.returncode}: "
        f"{proc.stderr.strip()}")


def _without_one_trailing_newline(text):
    return text[:-1] if text.endswith("\n") else text


class NoteStructureChecks:
    """Mixin for unittest.TestCase: the note's shape and its fixtures. Set SPEC."""

    SPEC = None

    def _note_text(self):
        self.assertTrue(self.SPEC.note_path.is_file(), f"{self.SPEC.note} does not exist")
        return self.SPEC.note_path.read_text(encoding="utf-8")

    def _entries(self):
        return parse_entries(self._note_text(), self.SPEC)

    def test_note_exists(self):
        self._note_text()

    def test_note_has_entries(self):
        self.assertTrue(self._entries(), "no `### ` entry under breaking changes")

    def test_closes_lines_name_the_expected_issues(self):
        self.assertEqual(closes_issue_numbers(self._note_text()),
                         [set(issues) for issues in self.SPEC.expected_closes])

    def test_expected_lines_are_error_lines(self):
        for entry in self._entries():
            for line in entry.expected_errors:
                with self.subTest(entry=entry.title, line=line):
                    self.assertTrue(line.startswith(ERROR_PREFIXES), line)

    def test_snippets_equal_their_fixtures(self):
        for entry in self._entries():
            for path, snippet in ((entry.before_path, entry.before_snippet),
                                  (entry.after_path, entry.after_snippet)):
                with self.subTest(fixture=str(path)):
                    fixture = self.SPEC.repo_root / path
                    self.assertTrue(fixture.is_file(), f"{path} does not exist")
                    self.assertEqual(
                        snippet, _without_one_trailing_newline(fixture.read_text(encoding="utf-8")),
                        f"\n{self.SPEC.lifecycle_hint}")

    def test_fixture_set_equals_the_named_set(self):
        root = self.SPEC.repo_root
        named = {root / path for entry in self._entries()
                 for path in (entry.before_path, entry.after_path)}
        on_disk = set((root / FIXTURE_DIR).glob(f"{self.SPEC.fixture_prefix}*.ri"))
        self.assertEqual(sorted(map(str, on_disk - named)), [],
                         f"fixtures the note does not name\n{self.SPEC.lifecycle_hint}")
        self.assertEqual(sorted(map(str, named - on_disk)), [],
                         f"named fixtures missing on disk\n{self.SPEC.lifecycle_hint}")

    def test_slugs_are_unique(self):
        slugs = [entry.slug for entry in self._entries()]
        self.assertEqual(sorted({s for s in slugs if slugs.count(s) > 1}), [])


class FixtureBehaviourChecks:
    """Mixin for unittest.TestCase: the fixtures against a vouched reify binary. Set SPEC."""

    SPEC = None

    @classmethod
    def setUpClass(cls):
        spec = cls.SPEC
        tagged = release_tag_commit(spec.repo_root, spec.release_tag)
        if tagged is not None:
            raise unittest.SkipTest(
                f"{spec.release_tag} is tagged at {tagged}: the note is that release's record "
                f"and is no longer checked against HEAD's binary ({LIFECYCLE_DOC})")
        proc = subprocess.run(
            ["bash", str(FRESHNESS), "resolve", str(spec.repo_root)],
            capture_output=True, text=True, check=False,
        )
        if proc.returncode in (1, 2):
            raise unittest.SkipTest(proc.stdout.strip())
        if proc.returncode != 0:
            raise RuntimeError(f"{FRESHNESS} resolve exited {proc.returncode}: {proc.stderr}")
        cls.reify = proc.stdout.strip()

    def _entries(self):
        return parse_entries(self.SPEC.note_path.read_text(encoding="utf-8"), self.SPEC)

    def _reify(self, args, subject):
        try:
            proc = subprocess.run(
                [self.reify, *args], capture_output=True, text=True,
                timeout=REIFY_HANG_GUARD_SECS, cwd=self.SPEC.repo_root, check=False,
            )
        except subprocess.TimeoutExpired:
            self.fail(f"{subject}: reify {args[0]} exceeded the {REIFY_HANG_GUARD_SECS}s hang guard")
        output = "\n".join((proc.stdout, proc.stderr))
        return proc.returncode, output, (
            f"{subject} rc={proc.returncode}\n{output}\n{self.SPEC.lifecycle_hint}")

    def _check(self, path):
        rc, output, context = self._reify(["check", str(self.SPEC.repo_root / path)], path)
        return rc, error_lines(output), context

    def test_before_fixtures_fail_with_the_quoted_errors(self):
        for entry in self._entries():
            with self.subTest(fixture=str(entry.before_path)):
                rc, errors, context = self._check(entry.before_path)
                self.assertNotEqual(rc, 0, context)
                self.assertEqual(Counter(errors), Counter(entry.expected_errors), context)

    def test_after_fixtures_pass_without_errors(self):
        for entry in self._entries():
            with self.subTest(fixture=str(entry.after_path)):
                rc, errors, context = self._check(entry.after_path)
                self.assertEqual(rc, 0, context)
                self.assertEqual(errors, [], context)

    def test_automatic_fixes_turn_the_before_into_the_after(self):
        root = self.SPEC.repo_root
        for entry in (e for e in self._entries() if e.fix_args):
            with self.subTest(fixture=str(entry.before_path), fix=entry.fix_args):
                with tempfile.TemporaryDirectory() as scratch:
                    copy = Path(scratch, entry.before_path.name)
                    shutil.copyfile(root / entry.before_path, copy)
                    rc, _, context = self._reify([*entry.fix_args, str(copy)], entry.before_path)
                    self.assertEqual(rc, 0, context)
                    self.assertEqual(copy.read_bytes().decode("utf-8"),
                                     (root / entry.after_path).read_bytes().decode("utf-8"),
                                     context)
