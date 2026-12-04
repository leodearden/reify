#!/usr/bin/env python3
"""
test_rust_production_view_lib.py — stdlib unittest for
scripts/lib_rust_production_view.sh, the shared Rust literal/comment lexer.

The lib is driven only through its public surface: source it, then run awk
with one of its two exported programs plus a small driver rule.

  RUST_LEXER_AWK            _strip_line, _lexer_open_state, _lexer_reset
  RUST_PRODUCTION_VIEW_AWK  the lexer + the per-line production rule
                            (test-module skipper) + the END WARN

WHAT RUNS THIS: not the gate directly. run_all.sh discovers `test_*.sh` only,
so the discovered member is the thin wrapper
tests/infra/test_rust_production_view_lib.sh, which invokes this file. A bare
.py here would be silently never run.

Fixture files are written under tempfile dirs; no fixture file is committed.
"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
LIB = REPO_ROOT / "scripts" / "lib_rust_production_view.sh"

# $1 = lib, $2 = driver; the remaining args are awk options. Input on stdin.
_LEXER_SPAWN = (
    'source "$1" && prog="$RUST_LEXER_AWK\n$2" && shift 2 && awk "$@" "$prog"'
)
# $1 = lib, $2 = file, $3 = driver; the remaining args are awk options.
_VIEW_SPAWN = (
    'source "$1" && prog="$RUST_PRODUCTION_VIEW_AWK\n$3" && file="$2" '
    '&& shift 3 && awk "$@" "$prog" "$file"'
)

PRINT_CODE = "{ print _strip_line($0) }"
PRINT_TAIL = "{ _strip_line($0); print comment_tail }"
PRINT_OPEN_STATE = '{ _strip_line($0) } END { print "<" _lexer_open_state() ">" }'

CODE_VIEW_CASES = [
    ("let x = a / b;", "let x = a / b;"),
    ('let s = "a // b"; x {', 'let s = ""; x {'),
    ("a /* x /* y */ z */ b", "a  b"),
    ('let e = "a\\"{"; }', 'let e = ""; }'),
    ('let r = r#"a"{"#; }', 'let r = r#""#; }'),
    (
        'let b1 = b"{"; let b2 = br#"{"#; let c1 = c"{"; let c2 = cr#"a"{"#;',
        'let b1 = b""; let b2 = br#""#; let c1 = c""; let c2 = cr#""#;',
    ),
    (
        "let c = '{'; let q = '\\''; let h = '\\x7b'; let u = '\\u{7b}'; "
        "let bc = b'{';",
        "let c = ''; let q = ''; let h = ''; let u = ''; let bc = b'';",
    ),
    ("fn f<'a>(x: &'a str) -> &'static str {", "fn f<'a>(x: &'a str) -> &'static str {"),
    ("'outer: loop { break 'outer; }", "'outer: loop { break 'outer; }"),
    ("foo(); // trailing {", "foo(); "),
    (
        'assert!(render_error().contains("expected }"));',
        'assert!(render_error().contains(""));',
    ),
    (
        "let end = rest.find([',', '}']).unwrap_or(rest.len());",
        "let end = rest.find(['', '']).unwrap_or(rest.len());",
    ),
    ("a /* } */ b", "a  b"),
    ("struct P<'a, 'b> {", "struct P<'a, 'b> {"),
]

PRODUCTION_VIEW_FIXTURE = """\
pub fn before() {}
#[cfg(test)]
mod tests {
    fn t() { let s = "{"; }
}
pub fn after() {}
#[cfg(test)]
mod more
{
    fn u() {}
}
#[cfg(test)]
fn helper() {}
pub fn last() {}
"""
PRODUCTION_VIEW_VISIBLE = [1, 2, 6, 7, 8, 12, 13, 14]

GATED_MOD_TEMPLATE = "{attr}\nmod gated {{\n    fn inner() {{}}\n}}\npub fn after() {{}}\n"
ARMING_ATTRS = [
    "#[cfg(test)]",
    '#[cfg(any(test, feature = "test-support"))]',
    '#[cfg(any(test, feature = "test-instrumentation", feature="testing"))]',
    "#[cfg(all(test, has_occt))]",
    "#[cfg(all(test, not(has_occt)))]",
    '#[cfg(all(test, feature = "gui"))]',
    "#[cfg(any(test))]",
    "# [ cfg ( test ) ]",
    '#[cfg( any( test , feature = "test-support" ) )]',
    "#[cfg( all( test, has_occt ))]",
]
ARMED_VISIBLE = [1, 5]
NON_ARMING_ATTRS = [
    "#[cfg(not(test))]",
    '#[cfg(not(any(test, feature = "x")))]',
    '#[cfg(any(not(test), feature = "x"))]',
    "#[cfg(all(not(test), unix))]",
    "#[cfg_attr(test, allow(dead_code))]",
    "#[cfg(testing)]",
    '#[cfg(any(testing, feature = "x"))]',
    'let s = "#[cfg(all(test, has_occt))]";',
    'let s = "#[cfg(any(test))]";',
    '#[cfg(any(test, feature = "gui"))]',
    '#[cfg(any(test, target_endian = "big"))]',
    "#[cfg(any(test, debug_assertions))]",
    '#[cfg(any(test, feature = "test-support", feature = "gui"))]',
    '#[cfg(any(test, feature = "gui"))] // feature = "test-support"',
]
UNARMED_VISIBLE = [1, 2, 3, 4, 5]
SPLIT_CFG_MOD = (
    "#[cfg(any(\n"
    "    test,\n"
    '    feature = "test-support"\n'
    "))]\n"
    "mod gated {\n"
    "    fn inner() {}\n"
    "}\n"
)
BARE_ITEM_TEST_GATES = [
    "#[cfg(test)]",
    '#[cfg(any(test, feature = "test-support"))]',
    "#[cfg(all(test, has_occt))]",
]
BARE_ITEM_TEMPLATES = [
    ("{attr}\nuse std::cmp::Ordering;\npub fn after() {{\n    body();\n}}\n", [1, 2, 3, 4, 5]),
    ("{attr} use std::cmp::Ordering;\npub fn after() {{\n    body();\n}}\n", [1, 2, 3, 4]),
]
GATE_SPELLED_IN_STRINGS = """\
pub const SCAFFOLD: [&str; 2] = [
    "#[cfg(test)]",
    "mod tests {",
];

pub fn after() {
    body();
}
"""
INTERPOSED_LINE_MODS = [
    (
        '#[cfg(any(test, feature = "test-support"))]\n'
        "// G-allow: fixture\n"
        "pub mod test_support {\n"
        "    fn inner() {}\n"
        "}\n"
        "pub fn after() {}\n"
    ),
    (
        "#[cfg(all(test, has_gmsh))]\n"
        "#[allow(clippy::needless_range_loop)]\n"
        "mod tests {\n"
        "    fn inner() {}\n"
        "}\n"
        "pub fn after() {}\n"
    ),
]
INTERPOSED_LINE_VISIBLE = [1, 2, 6]
EVERY_HOSTILE_SHAPE_IN_ONE_MOD = """\
pub fn nothing() {}

#[cfg(test)]
mod tests {
    #[test]
    fn every_hostile_shape_at_once() {
        assert_eq!(render(), "{ open brace in a string");
        let close = '}';
        let source = r#"pub structure Bolt {
    diameter: 5mm
"#;
        /* } */
        /* { */
        if "// not a comment".starts_with("//") {
            assert!(source.is_empty() || close == '}');
        }
    }
}
pub fn after() {}
"""
EVERY_HOSTILE_SHAPE_VISIBLE = [1, 2, 3, EVERY_HOSTILE_SHAPE_IN_ONE_MOD.count("\n")]
PROD_MOD_BODY ="    fn prod_marker() { x.partial_cmp(&y).unwrap() }\n}\nfn after() {}\n"
SELF_TERMINATING_MOD_CASES = [
    ("#[cfg(test)]\nmod tests;\nmod production_mod {\n" + PROD_MOD_BODY, [1, 2, 3, 4, 5, 6]),
    ("#[cfg(test)]\nmod tests;\n\nmod production_mod {\n" + PROD_MOD_BODY, [1, 2, 3, 4, 5, 6, 7]),
    ("#[cfg(test)]\nmod tests;\npub mod real {\n" + PROD_MOD_BODY, [1, 2, 3, 4, 5, 6]),
    ("#[cfg(test)] mod tests;\nmod production_mod {\n" + PROD_MOD_BODY, [1, 2, 3, 4, 5]),
    ("#[cfg(test)]\n#[allow(dead_code)]\nmod tests;\nmod production_mod {\n" + PROD_MOD_BODY,
     [1, 2, 3, 4, 5, 6, 7]),
]
ARMING_MATRIX = (
    [(attr, ARMED_VISIBLE) for attr in ARMING_ATTRS]
    + [(attr, UNARMED_VISIBLE) for attr in NON_ARMING_ATTRS]
)
SKIPPER_DECISION_CASES = (
    [(text, INTERPOSED_LINE_VISIBLE) for text in INTERPOSED_LINE_MODS]
    + [
        (template.format(attr=attr), expected)
        for template, expected in BARE_ITEM_TEMPLATES
        for attr in BARE_ITEM_TEST_GATES
    ]
    + [(EVERY_HOSTILE_SHAPE_IN_ONE_MOD, EVERY_HOSTILE_SHAPE_VISIBLE)]
)


def run_lexer(driver, text, *awk_args, env=None):
    """RUST_LEXER_AWK + driver over `text` on stdin."""
    return subprocess.run(
        ["bash", "-c", _LEXER_SPAWN, "_", str(LIB), driver, *awk_args],
        input=text, capture_output=True, text=True, env=env,
    )


def run_view(driver, path, *awk_args, env=None):
    """RUST_PRODUCTION_VIEW_AWK + driver over a real FILE (FILENAME is set)."""
    return subprocess.run(
        ["bash", "-c", _VIEW_SPAWN, "_", str(LIB), str(path), driver, *awk_args],
        capture_output=True, text=True, env=env,
    )


def lines_of(result):
    return result.stdout.split("\n")[:-1]


class TempDirCase(unittest.TestCase):

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmpdir = Path(self._tmp.name)
        self.addCleanup(self._tmp.cleanup)

    def write(self, name, text):
        path = self.tmpdir / name
        path.write_text(text)
        return path

    def shadow_awk(self, target=None, script=None):
        """An env whose PATH resolves `awk` to `target` (a symlink) or `script`."""
        shim = self.tmpdir / "awk-shim"
        shim.mkdir()
        awk = shim / "awk"
        if target is not None:
            awk.symlink_to(target)
        else:
            awk.write_text(script)
            awk.chmod(0o755)
        env = dict(os.environ)
        env["PATH"] = f"{shim}{os.pathsep}{env.get('PATH', '')}"
        return env


class TestLexerCodeView(unittest.TestCase):

    def test_each_line_lexes_to_its_production_code(self):
        for raw, expected in CODE_VIEW_CASES:
            with self.subTest(raw=raw):
                result = run_lexer(PRINT_CODE, raw + "\n")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(lines_of(result), [expected])


class TestCommentTail(unittest.TestCase):

    def test_tail_holds_the_dropped_comment_and_never_leaks(self):
        result = run_lexer(
            PRINT_TAIL, 'foo(); // trailing {\nbar();\nlet m = "x // y";\n'
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(lines_of(result), ["// trailing {", "", ""])


class TestCrossLineState(unittest.TestCase):

    def test_block_comment_and_string_state_carry_across_lines(self):
        text = 'x /* a\nstill {\nend */ y\nlet s = "one\ntwo {\nthree";\n'
        result = run_lexer('{ code = _strip_line($0); print carried_in "|" code }', text)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            lines_of(result),
            ["0|x ", "1|", "1| y", '0|let s = "', "1|", '1|";'],
        )

    def test_a_multi_line_raw_string_state_carries_across_lines(self):
        text = 'let source = r#"pub structure Bolt {\n    diameter: 5mm\n"#;\nx {\n'
        result = run_lexer('{ code = _strip_line($0); print carried_in "|" code }', text)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(lines_of(result), ['0|let source = r#"', "1|", '1|"#;', "0|x {"])


class TestOpenState(unittest.TestCase):

    def test_each_unterminated_construct_names_its_state(self):
        cases = [
            ('let s = "open', "<string>"),
            ('let r = r#"open', "<raw_string>"),
            ("x /* open", "<block_comment>"),
            ('let s = "closed"; /* c */ let r = r#"x"#; {}', "<>"),
        ]
        for raw, expected in cases:
            with self.subTest(raw=raw):
                result = run_lexer(PRINT_OPEN_STATE, raw + "\n")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(lines_of(result), [expected])


class TestReset(unittest.TestCase):

    def test_reset_clears_carried_state(self):
        driver = (
            '$0 == "@@reset@@" { _lexer_reset(); next } '
            + PRINT_CODE
            + ' END { print "<" _lexer_open_state() ">" }'
        )
        result = run_lexer(driver, 'let s = "open\n@@reset@@\nlet y = 1; {\n')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(lines_of(result), ['let s = "', "let y = 1; {", "<>"])


class TestProductionView(TempDirCase):

    def test_cfg_test_mod_bodies_are_skipped_and_bare_items_are_not(self):
        path = self.write("view.rs", PRODUCTION_VIEW_FIXTURE)
        result = run_view("{ print FNR }", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([int(n) for n in lines_of(result)], PRODUCTION_VIEW_VISIBLE)
        self.assertEqual(result.stderr, "")

    def test_lines_wholly_inside_a_carried_construct_are_skipped(self):
        path = self.write(
            "carried.rs",
            'fn a() {}\n/* start {\n   inside {\nend */ fn b() {}\n'
            'let s = "one\ntwo\nthree";\n',
        )
        result = run_view("{ print FNR }", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([int(n) for n in lines_of(result)], [1, 2, 4, 5, 7])
        self.assertEqual(result.stderr, "")

    def test_consumer_rule_reads_the_lexed_code(self):
        path = self.write("code.rs", 'let s = "{";\n')
        result = run_view("{ print code }", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(lines_of(result), ['let s = "";'])

    def test_unbalanced_file_warns_at_eof_naming_the_file(self):
        path = self.write("open.rs", "pub fn open() {\n")
        result = run_view("{ }", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("lexer state unbalanced at EOF", result.stderr)
        self.assertIn(str(path), result.stderr)

    def test_quiet_eof_silences_the_warning(self):
        path = self.write("open.rs", "pub fn open() {\n")
        result = run_view("{ }", path, "-v", "quiet_eof=1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")

    def test_balanced_file_does_not_warn(self):
        path = self.write("closed.rs", "pub fn closed() {\n}\n")
        result = run_view("{ }", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")


class TestTestModuleArming(TempDirCase):
    """Which cfg attributes arm the test-module skipper."""

    def visible_lines(self, text):
        path = self.write("arming.rs", text)
        result = run_view("{ print FNR }", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return [int(n) for n in lines_of(result)]

    def test_test_only_cfg_attributes_arm_the_module_skipper(self):
        for attr in ARMING_ATTRS:
            with self.subTest(attr=attr):
                text = GATED_MOD_TEMPLATE.format(attr=attr)
                self.assertEqual(self.visible_lines(text), ARMED_VISIBLE)

    def test_spellings_not_proven_test_only_do_not_arm(self):
        for attr in NON_ARMING_ATTRS:
            with self.subTest(attr=attr):
                text = GATED_MOD_TEMPLATE.format(attr=attr)
                self.assertEqual(self.visible_lines(text), UNARMED_VISIBLE)

    def test_a_cfg_split_across_lines_reads_as_production(self):
        self.assertEqual(self.visible_lines(SPLIT_CFG_MOD), [1, 2, 3, 4, 5, 6, 7])

    def test_a_self_terminating_test_mod_leaves_the_next_production_mod_visible(self):
        for template, expected in SELF_TERMINATING_MOD_CASES:
            with self.subTest(template=template):
                self.assertEqual(self.visible_lines(template), expected)

    def test_a_test_gate_on_a_non_mod_item_does_not_arm(self):
        for template, expected in BARE_ITEM_TEMPLATES:
            for attr in BARE_ITEM_TEST_GATES:
                with self.subTest(template=template, attr=attr):
                    text = template.format(attr=attr)
                    self.assertEqual(self.visible_lines(text), expected)

    def test_a_gate_and_mod_spelled_inside_strings_do_not_arm(self):
        line_count = GATE_SPELLED_IN_STRINGS.count("\n")
        self.assertEqual(
            self.visible_lines(GATE_SPELLED_IN_STRINGS), list(range(1, line_count + 1))
        )

    def test_a_comment_or_attribute_line_before_the_mod_keeps_the_gate_armed(self):
        for text in INTERPOSED_LINE_MODS:
            with self.subTest(text=text):
                self.assertEqual(self.visible_lines(text), INTERPOSED_LINE_VISIBLE)

    def test_every_hostile_shape_inside_one_armed_mod_stays_skipped(self):
        self.assertEqual(
            self.visible_lines(EVERY_HOSTILE_SHAPE_IN_ONE_MOD), EVERY_HOSTILE_SHAPE_VISIBLE
        )


class TestSourcingIsSideEffectFree(TempDirCase):
    """The gates' awk-failure checks rely on awk first failing at SCAN time."""

    def test_sourcing_runs_no_awk_and_defines_both_programs(self):
        env = self.shadow_awk(script="#!/bin/sh\nexit 1\n")
        result = subprocess.run(
            [
                "bash", "-c",
                'set -euo pipefail; source "$1"; '
                '[[ -n "$RUST_LEXER_AWK" && -n "$RUST_PRODUCTION_VIEW_AWK" ]]',
                "_", str(LIB),
            ],
            capture_output=True, text=True, env=env,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "")
        self.assertEqual(result.stderr, "")


@unittest.skipUnless(shutil.which("mawk"), "mawk is not on PATH on this host")
class TestPortability(TempDirCase):
    """POSIX-awk-only: mawk must agree with the default awk."""

    def setUp(self):
        super().setUp()
        self.mawk_env = self.shadow_awk(target=shutil.which("mawk"))

    def test_code_view_agrees_under_mawk(self):
        for raw, expected in CODE_VIEW_CASES:
            with self.subTest(raw=raw):
                default = run_lexer(PRINT_CODE, raw + "\n")
                mawk = run_lexer(PRINT_CODE, raw + "\n", env=self.mawk_env)
                self.assertEqual(mawk.returncode, 0, mawk.stderr)
                self.assertEqual(mawk.stdout, default.stdout)
                self.assertEqual(lines_of(mawk), [expected])

    def test_production_view_agrees_under_mawk(self):
        path = self.write("view.rs", PRODUCTION_VIEW_FIXTURE)
        default = run_view("{ print FNR }", path)
        mawk = run_view("{ print FNR }", path, env=self.mawk_env)
        self.assertEqual(mawk.returncode, 0, mawk.stderr)
        self.assertEqual(mawk.stdout, default.stdout)
        self.assertEqual([int(n) for n in lines_of(mawk)], PRODUCTION_VIEW_VISIBLE)

    def assert_view_agrees_under_mawk(self, text, expected):
        path = self.write("portability.rs", text)
        default = run_view("{ print FNR }", path)
        mawk = run_view("{ print FNR }", path, env=self.mawk_env)
        self.assertEqual(mawk.returncode, 0, mawk.stderr)
        self.assertEqual(mawk.stdout, default.stdout)
        self.assertEqual([int(n) for n in lines_of(mawk)], expected)

    def test_arming_matrix_agrees_under_mawk(self):
        for attr, expected in ARMING_MATRIX:
            with self.subTest(attr=attr):
                self.assert_view_agrees_under_mawk(
                    GATED_MOD_TEMPLATE.format(attr=attr), expected
                )

    def test_keep_armed_and_disarm_decisions_agree_under_mawk(self):
        for text, expected in SKIPPER_DECISION_CASES:
            with self.subTest(text=text):
                self.assert_view_agrees_under_mawk(text, expected)

    def test_the_shim_really_selects_mawk(self):
        result = subprocess.run(
            ["bash", "-c", "awk -W version 2>&1"],
            capture_output=True, text=True, env=self.mawk_env,
        )
        self.assertIn("mawk", result.stdout)


if __name__ == "__main__":
    unittest.main()
