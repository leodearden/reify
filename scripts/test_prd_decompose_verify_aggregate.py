#!/usr/bin/env python3
"""
test_prd_decompose_verify_aggregate.py — the `aggregate` subcommand of
scripts/prd-decompose-verify.py: the workflow's batch disposition, per-leaf
dispositions, counters, dropped-leaf labels and summary, computed from the
per-leaf results the .mjs collects (PRD
docs/prds/v0_6/prd-probe-gate-typed-outcomes.md §5.4).

Driven through the CLI, the one seam both the workflow's Aggregate role and an
operator re-adjudicating a recorded leaf-results file use.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from _pdv_test_support import PDV_PY, load_pdv
from _schema_test_support import schema_errors

pdv = load_pdv()


def _run_aggregate(path, stdin=None):
    """Run `pdv aggregate <path>`; return (rc, the stdout JSON on exit 0 or 1, else stderr)."""
    proc = subprocess.run(
        [sys.executable, PDV_PY, "aggregate", path],
        input=stdin, capture_output=True, text=True, timeout=60,
    )
    if proc.returncode in (0, 1):
        return proc.returncode, json.loads(proc.stdout)
    return proc.returncode, proc.stderr


def _aggregate_text(text):
    with tempfile.TemporaryDirectory() as tmpdir:
        path = os.path.join(tmpdir, "leaf_results.json")
        with open(path, "w") as fh:
            fh.write(text)
        return _run_aggregate(path)


def _aggregate(batch):
    return _aggregate_text(json.dumps(batch))


def _synthesized(label, blocks=False, blocking=(), executed=1, total=1,
                 malformed=None, fixture_absent=None):
    """A synthesized leaf result; malformed / fixture_absent are omitted when None."""
    verdict = {"blocks": blocks, "blocking": list(blocking),
               "executed": executed, "total": total}
    if malformed is not None:
        verdict["malformed"] = list(malformed)
    if fixture_absent is not None:
        verdict["fixture_absent"] = list(fixture_absent)
    return {"label": label, "status": "synthesized", "verdict": verdict}


def _unenumerated(label):
    return {"label": label, "status": "unenumerated"}


def _failed(label, reason="synthesize agent returned null"):
    return {"label": label, "status": "synthesize_failed", "reason": reason}


def _batch(labels, leaf_results):
    return {"leaves": [{"label": label} for label in labels],
            "leaf_results": list(leaf_results)}


_FIVE = ["l0", "l1", "l2", "l3", "l4"]


class TestAggregateDispositions(unittest.TestCase):
    """One leaf of each kind: its row, the batch disposition and the summary."""

    def test_zero_leaves_pass_vacuously(self):
        rc, verdict = _aggregate(_batch([], []))
        self.assertEqual(rc, 0)
        self.assertEqual(verdict, {
            "disposition": "PASS",
            "blocks": False,
            "blocking": [],
            "summary": "No leaves to verify.",
            "leaf_dispositions": [],
            "leaves_total": 0,
            "leaves_probed": 0,
            "leaves_unenumerated": 0,
            "leaves_not_verified": 0,
            "unenumerated_leaves": [],
            "not_verified_leaves": [],
            "malformed_records": 0,
            "fixture_absent_records": 0,
        })

    def test_a_clean_synthesized_leaf_passes(self):
        rc, verdict = _aggregate(_batch(["a"], [_synthesized("a")]))
        self.assertEqual(rc, 0)
        self.assertEqual(verdict["disposition"], "PASS")
        self.assertEqual(verdict["leaf_dispositions"][0]["disposition"], "VERIFIED")
        self.assertEqual(verdict["summary"], "γ PASS — all 1 leaf(ves) verified (1 probed)")
        self.assertEqual(verdict["leaves_probed"], 1)

    def test_an_unenumerated_leaf_is_incomplete(self):
        rc, verdict = _aggregate(_batch(["never probed"], [_unenumerated("never probed")]))
        self.assertEqual(rc, 0)
        self.assertEqual(verdict["disposition"], "INCOMPLETE")
        self.assertEqual(verdict["leaf_dispositions"][0]["disposition"], "UNENUMERATED")
        self.assertEqual(verdict["unenumerated_leaves"], ["never probed"])
        self.assertEqual(verdict["leaves_unenumerated"], 1)
        self.assertIn("0 of 1", verdict["summary"])
        self.assertIn("Never probed: never probed", verdict["summary"])
        self.assertNotIn("PASS", verdict["summary"])

    def test_a_leaf_that_executed_nothing_is_not_verified(self):
        result = _synthesized("m", executed=0, total=1, malformed=["cap"])
        rc, verdict = _aggregate(_batch(["m"], [result]))
        self.assertEqual(rc, 0)
        self.assertEqual(verdict["leaf_dispositions"][0]["disposition"], "NOT_VERIFIED")
        self.assertEqual(verdict["disposition"], "INCOMPLETE")
        self.assertEqual(verdict["malformed_records"], 1)
        self.assertEqual(verdict["not_verified_leaves"], ["m"])
        self.assertIn(". 1 record(s) had no executed-probe evidence", verdict["summary"])

    def test_an_absent_fixture_leaves_a_verified_leaf_incomplete(self):
        result = _synthesized("f", executed=1, total=2, fixture_absent=["cap"])
        rc, verdict = _aggregate(_batch(["f"], [result]))
        self.assertEqual(rc, 0)
        self.assertEqual(verdict["leaf_dispositions"][0]["disposition"], "VERIFIED")
        self.assertEqual(verdict["disposition"], "INCOMPLETE")
        self.assertEqual(verdict["fixture_absent_records"], 1)
        self.assertIn(". 1 probe(s) could not find their fixture", verdict["summary"])

    def test_a_failed_synthesize_blocks_unprobed(self):
        rc, verdict = _aggregate(_batch(["dead"], [_failed("dead")]))
        self.assertEqual(rc, 1)
        row = verdict["leaf_dispositions"][0]
        self.assertEqual(row["disposition"], "BLOCKS")
        self.assertTrue(row["blocks"])
        self.assertEqual(row["blocking"], ["dead"])
        self.assertEqual(row["executed"], 0)
        self.assertEqual(verdict["disposition"], "BLOCKS")
        self.assertTrue(verdict["blocks"])
        self.assertEqual(verdict["blocking"], ["dead"])
        self.assertEqual(verdict["leaves_probed"], 0)

    def test_leaves_probed_reads_the_counter_not_the_disposition(self):
        result = _synthesized("h", blocks=True, blocking=["h"], executed=0, total=1)
        rc, verdict = _aggregate(_batch(["h"], [result]))
        self.assertEqual(rc, 1)
        self.assertEqual(verdict["leaf_dispositions"][0]["disposition"], "BLOCKS")
        self.assertEqual(verdict["leaves_probed"], 0)

    def test_omitted_record_lists_are_empty_on_the_row(self):
        rc, verdict = _aggregate(_batch(["a"], [_synthesized("a")]))
        self.assertEqual(rc, 0)
        row = verdict["leaf_dispositions"][0]
        self.assertEqual(row["malformed"], [])
        self.assertEqual(row["fixture_absent"], [])


class TestAggregateDroppedLeaves(unittest.TestCase):
    """A null leaf result is a leaf the pipeline dropped; a short leaf_results
    is a pipeline that broke its one-result-per-leaf contract."""

    def _blocking(self, labels, leaf_results):
        rc, verdict = _aggregate(_batch(labels, leaf_results))
        return rc, verdict["blocking"]

    def test_each_null_is_named_at_its_own_index(self):
        ok = _synthesized
        cases = (
            ("head and tail", [None, ok("l1"), ok("l2"), ok("l3"), None],
             ["<dropped-leaf:0:l0>", "<dropped-leaf:4:l4>"]),
            ("mid", [ok("l0"), None, ok("l2"), ok("l3"), ok("l4")], ["<dropped-leaf:1:l1>"]),
            ("tail", [ok("l0"), ok("l1"), ok("l2"), ok("l3"), None], ["<dropped-leaf:4:l4>"]),
        )
        for name, leaf_results, expected in cases:
            with self.subTest(nulls=name):
                rc, blocking = self._blocking(_FIVE, leaf_results)
                self.assertEqual(rc, 1)
                self.assertEqual(blocking, expected)

    def test_no_nulls_names_nothing(self):
        rc, blocking = self._blocking(_FIVE, [_synthesized(label) for label in _FIVE])
        self.assertEqual(rc, 0)
        self.assertEqual(blocking, [])

    def test_the_summary_counts_dropped_leaves(self):
        leaf_results = [None, _synthesized("l1"), _synthesized("l2"), _synthesized("l3"), None]
        rc, verdict = _aggregate(_batch(_FIVE, leaf_results))
        self.assertEqual(rc, 1)
        self.assertEqual(verdict["disposition"], "BLOCKS")
        self.assertIn(" (2 leaf(ves) dropped by pipeline errors)", verdict["summary"])

    def test_a_short_leaf_results_names_the_gap_and_counts_every_leaf_in_it(self):
        cases = (
            ("no null", [_synthesized("l0"), _synthesized("l1"), _synthesized("l2")],
             ["<dropped-leaf:contract-violation:2>"], 2),
            ("a null at 0", [None, _synthesized("l1"), _synthesized("l2")],
             ["<dropped-leaf:0:l0>", "<dropped-leaf:contract-violation:2>"], 3),
        )
        for name, leaf_results, expected, dropped in cases:
            with self.subTest(case=name):
                rc, verdict = _aggregate(_batch(_FIVE, leaf_results))
                self.assertEqual(rc, 1)
                self.assertEqual(verdict["blocking"], expected)
                self.assertIn(f" ({dropped} leaf(ves) dropped by pipeline errors)",
                              verdict["summary"])

    def test_blocking_lists_dropped_leaves_then_blocking_rows(self):
        leaf_results = [
            _synthesized("a", blocks=True, blocking=["cap-a"]),
            None,
            _synthesized("c", blocking=["stray"]),
            _synthesized("d", blocks=True, blocking=["cap-d1", "cap-d2"]),
        ]
        rc, verdict = _aggregate(_batch(["a", "b", "c", "d"], leaf_results))
        self.assertEqual(rc, 1)
        self.assertEqual(verdict["blocking"],
                         ["<dropped-leaf:1:b>", "cap-a", "cap-d1", "cap-d2"])
        self.assertEqual(verdict["summary"],
                         "γ BLOCKS — 4 premise(s)/leaf(ves) failed or dropped "
                         "(1 leaf(ves) dropped by pipeline errors)")
        [row_c] = [row for row in verdict["leaf_dispositions"] if row["label"] == "c"]
        self.assertFalse(row_c["blocks"])
        self.assertEqual(row_c["blocking"], ["stray"])


class TestAggregateLeafDispositions(unittest.TestCase):
    """leaf_dispositions is the .mjs's index into the reports it holds (D7)."""

    _LEAF_RESULTS = [
        _unenumerated("a"),
        None,
        _failed("c"),
        _synthesized("d", blocks=True, blocking=["cap-d"], executed=2, total=3,
                     malformed=["m"], fixture_absent=["f"]),
    ]

    def setUp(self):
        self.rc, self.verdict = _aggregate(_batch(["a", "b", "c", "d"], self._LEAF_RESULTS))
        self.assertEqual(self.rc, 1)

    def test_rows_align_with_the_non_null_leaf_results(self):
        rows = self.verdict["leaf_dispositions"]
        held = [result for result in self._LEAF_RESULTS if result is not None]
        self.assertEqual([row["label"] for row in rows], [result["label"] for result in held])
        self.assertEqual([row["report_kind"] for row in rows],
                         [result["status"] for result in held])

    def test_each_row_carries_its_counters_blocks_and_blocking(self):
        self.assertEqual(self.verdict["leaf_dispositions"][2], {
            "label": "d",
            "disposition": "BLOCKS",
            "blocks": True,
            "blocking": ["cap-d"],
            "executed": 2,
            "total": 3,
            "malformed": ["m"],
            "fixture_absent": ["f"],
            "report_kind": "synthesized",
        })

    def test_stdout_is_the_published_aggregate_member(self):
        schema = pdv.published_schemas()["aggregate"]
        self.assertEqual(schema_errors(self.verdict, schema), [])


class TestAggregateCli(unittest.TestCase):
    def test_dash_reads_the_batch_from_stdin(self):
        rc, verdict = _run_aggregate("-", stdin=json.dumps(_batch(["a"], [_synthesized("a")])))
        self.assertEqual(rc, 0)
        self.assertEqual(verdict["disposition"], "PASS")

    def test_an_unreadable_path_is_a_usage_error(self):
        with tempfile.TemporaryDirectory() as tmpdir:
            missing = os.path.join(tmpdir, "absent.json")
            rc, stderr = _run_aggregate(missing)
        self.assertEqual(rc, 64)
        self.assertIn(missing, stderr)

    def test_invalid_json_is_a_usage_error(self):
        rc, stderr = _aggregate_text("{not json")
        self.assertEqual(rc, 64)
        self.assertIn("JSON", stderr)

    _VALID = _synthesized("a")
    _NO_EXECUTED = {"label": "a", "status": "synthesized",
                    "verdict": {"blocks": False, "blocking": [], "total": 1}}
    _COUNTERS = _VALID["verdict"]

    # (case, batch, words stderr must name)
    _MALFORMED = (
        ("a non-object", [], ("[]",)),
        ("no leaves", {"leaf_results": []}, ("leaves",)),
        ("a leaf without a string label",
         {"leaves": [{"label": "a"}, {"label": 7}], "leaf_results": []},
         ("leaves[1].label", "7")),
        ("an unknown status",
         _batch(["a", "b"], [_VALID, {"label": "b", "status": "skipped"}]),
         ("leaf_results[1].status", "skipped")),
        ("a synthesized result without executed", _batch(["a"], [_NO_EXECUTED]),
         ("leaf_results[0].verdict.executed",)),
        ("executed given as a bool", _batch(["a"], [_synthesized("a", executed=True)]),
         ("leaf_results[0].verdict.executed", "True")),
        ("a synthesize_failed result without a string reason",
         _batch(["a"], [{"label": "a", "status": "synthesize_failed", "reason": None}]),
         ("leaf_results[0].reason",)),
        ("leaf_results longer than leaves",
         _batch(["a"], [_VALID, _VALID, _VALID]),
         ("leaf_results", "leaves", "3", "1")),
        # A result's status decides which of verdict and reason it carries.
        ("a synthesized result without a verdict",
         _batch(["a"], [{"label": "a", "status": "synthesized"}]),
         ("leaf_results[0]", "synthesized", "verdict")),
        ("an unenumerated result carrying a verdict",
         _batch(["a"], [{**_unenumerated("a"), "verdict": _COUNTERS}]),
         ("leaf_results[0]", "unenumerated", "verdict")),
        ("an unenumerated result carrying a reason",
         _batch(["a"], [{**_unenumerated("a"), "reason": "why"}]),
         ("leaf_results[0]", "unenumerated", "reason")),
        # No key is ignored, so no report can ride through unread (PRD D7).
        ("a report on a leaf result",
         _batch(["a"], [{**_VALID, "report": "EVIDENCE"}]),
         ("leaf_results[0].report",)),
        ("a report on a synthesized verdict",
         _batch(["a"], [{**_VALID, "verdict": {**_COUNTERS, "report": "EVIDENCE"}}]),
         ("leaf_results[0].verdict.report",)),
        ("an unknown key on a leaf",
         {"leaves": [{"label": "a", "signal": "s"}], "leaf_results": [_VALID]},
         ("leaves[0].signal",)),
        ("an unknown top-level key",
         {**_batch(["a"], [_VALID]), "stray": 1},
         ("stray",)),
    )

    def test_a_malformed_batch_is_refused_naming_where(self):
        for case, batch, named in self._MALFORMED:
            with self.subTest(case=case):
                rc, stderr = _aggregate(batch)
                self.assertEqual(rc, 64, stderr)
                for word in named:
                    self.assertIn(word, stderr)


if __name__ == "__main__":
    unittest.main()
