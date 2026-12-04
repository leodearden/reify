#!/usr/bin/env python3
"""
test_prd_decompose_verify_ratchet.py — the INV-5 adoption ratchet for η
(docs/prds/v0_6/prd-probe-gate-typed-outcomes.md D13, §8 η).  No pdv test drives
scripts/prd-decompose-verify.mjs by slicing its source: none cuts the script at
its workflow-IIFE anchor, and none evaluates a slice through the Function
constructor.  Every test reaches the .mjs through the whole-script scenario
harness instead.

The count is over the JavaScript a test file hands node: every string constant
in its AST, the literal parts of f-strings included, docstrings excluded.  A
comment is invisible to the AST, so prose that names the patterns counts
nothing.  The count is syntactic and best-effort: a pattern split across a
placeholder or a runtime concatenation is not seen.  Runner:
tests/infra/test_prd_decompose_verify.sh.

Not a tests/infra/adoption-ratchet.manifest row: that engine searches line by
line and skips only lines led by '#', so a docstring naming a pattern would
count, and a harness string spreading one across lines would not.
"""

import ast
import glob
import os
import re
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from _pdv_test_support import PDV_PY

_SCRIPTS_DIR = os.path.dirname(PDV_PY)
_SCOPE_GLOB = "test_prd_decompose_verify*.py"

_PATTERNS = {
    "the workflow-IIFE anchor": re.compile(r"const\s+_wfResult\s*=\s*await"),
    "the Function constructor": re.compile(r"\bnew\s+Function\s*\("),
}


def _scoped_files():
    return sorted(glob.glob(os.path.join(_SCRIPTS_DIR, _SCOPE_GLOB)))


def _docstrings(tree):
    """The docstring Constant of the module and of each class and function."""
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            first = node.body[0] if node.body else None
            if (isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant)
                    and isinstance(first.value.value, str)):
                yield first.value


def _harness_strings(tree):
    """Every str constant that is not a docstring, f-string literal parts included."""
    docstrings = {id(node) for node in _docstrings(tree)}
    for node in ast.walk(tree):
        if (isinstance(node, ast.Constant) and isinstance(node.value, str)
                and id(node) not in docstrings):
            yield node.value


def _pattern_counts(source):
    """{pattern name: matches in source's harness strings}."""
    strings = list(_harness_strings(ast.parse(source)))
    return {name: sum(len(pattern.findall(text)) for text in strings)
            for name, pattern in _PATTERNS.items()}


# Each pattern's text, assembled at run time so that no constant in this file
# holds it and this file never counts itself.
_PATTERN_TEXTS = {
    "the workflow-IIFE anchor": " ".join(("const", "_wfResult", "=", "await")),
    "the Function constructor": " ".join(("new", "Function(")),
}


def _samples(text):
    """(case, source, count) for each place `text` can sit in a test file."""
    spread = text.replace(" ", "\n    ")
    return (
        ("a harness string", f"HARNESS = {text + ' (x)'!r}\n", 1),
        ("an f-string's literal part", f"HARNESS = f'{{head}} {text} {{tail}}'\n", 1),
        ("whitespace spread across lines", f"HARNESS = {spread!r}\n", 1),
        ("a harness string in a method",
         f"class T:\n    def m(self):\n        return {text!r}\n", 1),
        ("the module docstring", f"{text!r}\nX = 1\n", 0),
        ("a class docstring", f"class T:\n    {text!r}\n", 0),
        ("a function docstring", f"def f():\n    {text!r}\n", 0),
        ("an async function docstring", f"async def f():\n    {text!r}\n", 0),
        ("a comment", f"# {text}\nX = 1\n", 0),
    )


class TestRatchetCountsHarnessText(unittest.TestCase):
    """The counter finds each pattern in harness text, and never in prose."""

    def test_each_pattern_counts_where_a_harness_holds_it(self):
        for name, text in _PATTERN_TEXTS.items():
            for case, source, count in _samples(text):
                with self.subTest(pattern=name, case=case):
                    expected = {other: 0 for other in _PATTERNS}
                    expected[name] = count
                    self.assertEqual(_pattern_counts(source), expected)


class TestNoPdvTestSlicesMjsSource(unittest.TestCase):
    def test_the_scope_is_every_pdv_partition(self):
        names = {os.path.basename(path) for path in _scoped_files()}
        self.assertIn("test_prd_decompose_verify_mjs.py", names)
        self.assertIn(os.path.basename(__file__), names)

    def test_no_partition_slices_the_mjs(self):
        found = []
        for path in _scoped_files():
            with open(path, encoding="utf-8") as fh:
                counts = _pattern_counts(fh.read())
            found += [f"{os.path.basename(path)}: {count} × {name}"
                      for name, count in counts.items() if count]
        self.assertEqual(found, [], "\n".join(found))


if __name__ == "__main__":
    unittest.main()
