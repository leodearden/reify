#!/usr/bin/env python3
"""
prd-decompose-verify.py — deterministic harness library + CLI for γ decompose-phase
verification (PRD §4 D3 / §11 γ).

This module is the testable core of the Workflow-based decompose verification γ.
It handles:

  - Binding premise records to α probe-set dicts  (negative-assertion mandate)
  - Synthesizing α result records into a batch verdict
    (blocking on FAIL / UNPROVABLE / HARNESS_ERROR)
  - Aggregating the workflow's per-leaf results into its batch verdict
    (the .mjs relays this; it computes no disposition itself)

CLI subcommands:
    print-schema                  — emit the JSON schemas pdv publishes:
                                    {premises, results, verdict,
                                     aggregate_input, aggregate} (exit 0)
    bind      <premises.json>     — emit probe-set JSON to stdout (exit 0)
    synthesize <results.json>     — emit BatchVerdict JSON
                                    {blocks, blocking, report, malformed,
                                     fixture_absent, executed, total};
                                    exit 0 (nothing blocks) or 1 (blocks)

                                    Exit 0 is NOT by itself a clean pass:
                                    malformed / fixture-absent records do not
                                    block, so a batch can exit 0 having
                                    verified nothing.  Read `executed` against
                                    `total` before trusting it.
    aggregate <leaf_results.json | -> — emit the workflow's WorkflowVerdict
                                    from its per-leaf results (PRD §5.4):
                                    every disposition, counter, dropped-leaf
                                    label and the summary; exit 0 (nothing
                                    blocks), 1 (blocks) or 64 (bad input).
                                    Exit 0 is not a pass: read `disposition`.

Reuses α (`prd-capability-check.py`) in-process via importlib — the same loader
pattern used by `_pcc_test_support.py` — and imports α's vocabulary through that
handle (pcc.Verdict, pcc.ProbeKind, pcc.Observation) rather than re-spelling it.

Design decisions:
  D1: negative-assertion mandate — a `rejection` premise binds probe_kind="check"
      with expected.observation="present" (NOT "absent").  The polarity is
      deterministic and unit-tested, NOT left to the LLM Enumerator.
  D2: `synthesize_batch` unions Prover + Adversary results; blocks on any
      FAIL / UNPROVABLE / HARNESS_ERROR; Adversary can only ADD blocking
      signals (net-positive recall, PRD decision 5).  A FAIL/UNPROVABLE only
      counts when the record carries executed-probe evidence (a non-empty
      command AND a non-None exit_code) — PRD §6 decision 4 makes captured
      output mandatory on every verdict, so an evidence-free verdict is an
      unexecuted promise (a harness defect) and is reported as MALFORMED
      rather than tabulated as a premise falsification.  HARNESS_ERROR is
      exempt and always blocks: it is the verdict that reports "nothing could
      be run at all", so absent evidence is its message, not a defect in it.
      A record α measured as having no fixture (`fixture_present: false`) is
      set aside as fixture-absent rather than blocking.  A record that cannot
      be adjudicated — a verdict outside α's Verdict, or (HARNESS_ERROR aside)
      a fixture_present that is not α's boolean — is MALFORMED: set aside, and
      its evidence is not counted as executed, so it never reads as verified.
      classify_record states the order (PRD §5.2 as amended by R14).
  D3: reuse α's exact output shape via importlib — no re-implementation.
"""

from __future__ import annotations

import argparse
import copy
import dataclasses
import importlib.util
import json
import os
import sys
from dataclasses import dataclass, field
from enum import StrEnum
from types import MappingProxyType
from typing import Any, Dict, List, Mapping, Optional, Tuple

# ---------------------------------------------------------------------------
# Load α (prd-capability-check.py) via importlib
# ---------------------------------------------------------------------------
# Mirror the loader pattern in _pcc_test_support.py so α, and the vocabulary it
# publishes, is reused in-process.

_SCRIPTS_DIR = os.path.dirname(os.path.abspath(__file__))
_ALPHA_PATH = os.path.join(_SCRIPTS_DIR, "prd-capability-check.py")

_alpha_spec = importlib.util.spec_from_file_location("prd_capability_check", _ALPHA_PATH)
pcc = importlib.util.module_from_spec(_alpha_spec)
# Register before exec_module so @dataclass and typing annotations in α resolve.
if "prd_capability_check" not in sys.modules:
    sys.modules["prd_capability_check"] = pcc
_alpha_spec.loader.exec_module(pcc)


# ---------------------------------------------------------------------------
# Premise — input record from the Enumerator / leaf fixture
# ---------------------------------------------------------------------------

class AssertionKind(StrEnum):
    """What a premise asserts; each kind is one row of _ASSERTION_KIND_MAP."""
    REJECTION = "rejection"
    PARSES = "parses"
    RESOLVES = "resolves"
    PRODUCES = "produces"
    IR = "ir"
    VALUE = "value"


@dataclass
class Premise:
    """A single premise asserted by a decompose-leaf signal.

    Fields:
        text            — human-readable assertion statement
        assertion_kind  — an AssertionKind value
        fixture         — repo-relative path to the .ri fixture file
        match           — the premise's own match keys for α's probe (stderr_contains, …);
                          premise_to_probe adds the ones its assertion kind requires
        capability      — optional human name; falls back to text if None
    """
    text: str
    assertion_kind: str
    fixture: str
    match: Dict[str, Any]
    capability: Optional[str] = None


# ---------------------------------------------------------------------------
# Assertion-kind → binding table
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class AssertionBinding:
    """How every premise of one assertion kind becomes an α probe.

    probe_kind and observation name the probe.  required_match holds the match
    keys every premise of the kind probes, whatever the premise wrote: the row's
    own statement of what makes it non-vacuous.  It is read-only, so no probe
    handed to a caller can rewrite the row.
    """
    probe_kind: pcc.ProbeKind
    observation: pcc.Observation
    required_match: Mapping[str, Any]


_NO_REQUIRED_MATCH: Mapping[str, Any] = MappingProxyType({})

# Deterministic binding table (PRD D1 / D4).  α's load_probe_set holds the rest
# of each probe's non-vacuity, by the rules tests/prd-gate/README.md states.
_PRESENT = pcc.Observation.PRESENT
_ABSENT = pcc.Observation.ABSENT

_ASSERTION_KIND_MAP: Mapping[AssertionKind, AssertionBinding] = MappingProxyType({
    # The rejection FIRES → exit 1 → match satisfied → PRESENT → PASS; reify
    # accepting silently (exit 0) misses it → ABSENT → expected present → FAIL.
    # Negative-assertion mandate: "present", NOT "absent" (see premise_to_probe).
    AssertionKind.REJECTION: AssertionBinding(
        pcc.ProbeKind.CHECK, _PRESENT, MappingProxyType({"exit_code": 1})
    ),
    # reify check exits 0 → match satisfied → PRESENT.
    AssertionKind.RESOLVES: AssertionBinding(
        pcc.ProbeKind.CHECK, _PRESENT, MappingProxyType({"exit_code": 0})
    ),
    # tree-sitter exits 0 (no parse errors) → PRESENT → PASS.
    AssertionKind.PARSES: AssertionBinding(pcc.ProbeKind.GRAMMAR, _PRESENT, _NO_REQUIRED_MATCH),
    # reify eval exits ≠ 0 with the premise's stderr signature → PRESENT → PASS.
    # No fixed key: the signature is the premise's own, and α refuses its lack.
    AssertionKind.PRODUCES: AssertionBinding(pcc.ProbeKind.IR, _PRESENT, _NO_REQUIRED_MATCH),
    # reify eval exits 0 (clean) → ABSENT → expected absent → PASS.
    AssertionKind.IR: AssertionBinding(pcc.ProbeKind.IR, _ABSENT, _NO_REQUIRED_MATCH),
    # reify eval exits 0 AND the stdout capture satisfies the numeric
    # constraint → PRESENT → PASS; exits 0 and a capture was read but is wrong
    # or undef → ABSENT → FAIL; exits ≠ 0, or the pattern located nothing →
    # INDETERMINATE → UNPROVABLE (ABSENT is reserved for a value actually read:
    # a mis-aimed pattern is a broken probe, not a negative finding).  α's value
    # predicate rules are what make this row non-vacuous.
    AssertionKind.VALUE: AssertionBinding(pcc.ProbeKind.VALUE, _PRESENT, _NO_REQUIRED_MATCH),
})

_KINDS_WITHOUT_BINDING = sorted(set(AssertionKind) - set(_ASSERTION_KIND_MAP))
if _KINDS_WITHOUT_BINDING:
    raise RuntimeError(f"_ASSERTION_KIND_MAP has no row for {_KINDS_WITHOUT_BINDING}")


def premise_to_probe(premise: Premise) -> Dict[str, Any]:
    """Bind a Premise record to an α probe dict.

    The binding is deterministic — assertion_kind → the AssertionBinding row in
    _ASSERTION_KIND_MAP.  The emitted match is a new dict: the row's required_match
    united with the premise's match (required ∪ premise).  A premise that sets a
    required key to a different value is mis-kinded and refused rather than
    honoured: `resolves` with exit_code 1 would otherwise silently become a
    rejection.

    Negative-assertion mandate (D1): a "rejection" premise binds observation="present"
    (NOT "absent").  A "revolute rejects a non-axis arg" assertion must probe that the
    rejection FIRES (exit_code:1 → match satisfied → PRESENT → PASS).  If reify silently
    accepts (exit 0), the match is not satisfied → ABSENT → expected "present" → FAIL.
    This is the exact W1 polarity guard: a human or LLM would naturally write "absent"
    (the rejection is absent), which inverts the test sense and masks the 4575 bug.

    Choosing "value" over "ir": a premise whose text asserts anything about the
    printed VALUE — finite, nonzero, in range, equals X — must bind "value".
    "ir" is exit-code-only on the clean branch: it answers ABSENT on exit 0
    without consulting the match dict at all, so such a premise bound as
    ir/absent verifies only "eval did not crash" and is vacuous with respect to
    the value half.

    Args:
        premise: A Premise record from the Enumerator or a leaf fixture.

    Returns:
        A dict in α's committed-probe-set shape, accepted by pcc.load_probe_set.

    Raises:
        ValueError: if the assertion_kind is unknown, the premise's match is not
                    an object, or it contradicts the row's required_match.
    """
    kind = premise.assertion_kind
    if not isinstance(kind, str) or kind not in _ASSERTION_KIND_MAP:
        raise ValueError(
            f"unknown assertion_kind {kind!r}; "
            f"must be one of {[k.value for k in AssertionKind]}"
        )
    binding = _ASSERTION_KIND_MAP[kind]

    if not isinstance(premise.match, Mapping):
        raise ValueError(
            f"{kind} premise {premise.text!r} has a match of type "
            f"{type(premise.match).__name__}; match must be an object"
        )
    for key, required in binding.required_match.items():
        if key in premise.match and premise.match[key] != required:
            raise ValueError(
                f"{kind} premise {premise.text!r} sets match.{key} = "
                f"{premise.match[key]!r}, but every {kind} premise binds "
                f"{key} = {required!r}.  The premise is mis-kinded: change its "
                f"assertion_kind, or drop match.{key}"
            )

    capability = premise.capability if premise.capability is not None else premise.text

    return {
        "capability": capability,
        "probe_kind": binding.probe_kind,
        "fixture": premise.fixture,
        "expected": {
            "observation": binding.observation,
            "match": {**premise.match, **binding.required_match},
        },
    }


# ---------------------------------------------------------------------------
# bind_premises() — list of Premise → α probe-set dict
# ---------------------------------------------------------------------------

def bind_premises(premises: List[Premise]) -> Dict[str, Any]:
    """Bind a list of Premise records to an α committed-probe-set dict.

    Maps each premise through premise_to_probe and assembles the result into
    the α probe-set format accepted by pcc.load_probe_set:
        {"probes": [probe_dict, ...]}

    Negative-assertion enforcement:
        Each binding row in _ASSERTION_KIND_MAP writes the match its kind
        requires (a rejection always probes exit_code 1), so a premise cannot
        bind a probe that a silent accept would pass.

    Validation:
        The assembled probe-set goes through pcc.load_probe_set, and that is
        the only validation, so a probe α refuses (tests/prd-gate/README.md
        states the rules) surfaces here rather than at probe-run time.

    Args:
        premises: List of Premise records (may be empty → empty probe-set).

    Returns:
        A dict {"probes": [...]}.  Round-trips through pcc.load_probe_set.

    Raises:
        ValueError: if premise_to_probe refuses a premise, or if α's
                    validation rejects the assembled probe set.
    """
    probes = [premise_to_probe(premise) for premise in premises]
    probe_set = {"probes": probes}

    # Validate through α so binding errors surface here, not at probe-run time.
    if probes:
        pcc.load_probe_set(json.dumps(probe_set))  # raises ValueError on invalid shape

    return probe_set


# ---------------------------------------------------------------------------
# normalize_command() — coerce a captured `command` field to a token list
# ---------------------------------------------------------------------------

def normalize_command(value: Any) -> List[str]:
    """Coerce an α result record's `command` field to a list of string tokens.

    α always emits `command` as a list of argv tokens, but a record can reach
    this harness from an LLM agent (Prover / Adversary) that returned a
    ready-to-paste shell STRING instead.  Rendering that with `" ".join(...)`
    joins it CHARACTER-by-character:

        " ".join("reify eval f.ri")  ->  "r e i f y   e v a l   f . r i"

    which destroys the captured evidence a human is meant to re-run (PRD §6
    decision 4).  Normalization rules:

        list / tuple  ->  [str(item) for item in value]   (argv tokens)
        str           ->  [value]                          (ONE token)
        anything else ->  []                               (no evidence)

    A string becomes a SINGLE-element list precisely so that `" ".join(...)`
    reproduces it verbatim.  `shlex.split` is deliberately NOT used: splitting
    would rewrite captured evidence into a re-quoted form that is no longer
    byte-identical to what was recorded, and a malformed quote would raise
    mid-report.  Captured evidence is reported, never re-derived.

    Args:
        value: The raw `command` field as received (any JSON-decoded type).

    Returns:
        A list of string tokens; empty when the value carries no command.
    """
    if isinstance(value, str):
        return [value]
    if isinstance(value, (list, tuple)):
        return [str(item) for item in value]
    return []


# ---------------------------------------------------------------------------
# BatchVerdict — output of synthesize_batch
# ---------------------------------------------------------------------------

class RecordCategory(StrEnum):
    """How synthesize_batch treats one result record (task #7257 ARM 1).

    RECORD categories, not verdicts: α's Verdict is the verdict vocabulary and
    this harness does not extend it.
    """
    NON_BLOCKING = "NON_BLOCKING"      # counts toward a clean leaf
    MALFORMED = "MALFORMED"            # cannot be adjudicated: set aside, reported
    FIXTURE_ABSENT = "FIXTURE_ABSENT"  # the probe ran but its fixture did not exist
    BLOCKING = "BLOCKING"              # an evidence-backed falsification, or HARNESS_ERROR


def has_probe_evidence(rec: Dict[str, Any]) -> bool:
    """True iff the record carries evidence that a probe process actually ran.

    PRD §6 decision 4 makes captured output mandatory on every verdict: "Every
    D1 result carries the exact command + stdout/stderr + exit code, so a human
    (or D4) can re-derive the verdict without re-running."  The minimum
    re-derivable evidence is therefore BOTH:

      - a non-empty command (what was run), and
      - a non-None exit_code (that a process produced an outcome).

    `exit_code` is tested with `is not None`, NOT truthiness — exit_code 0 is a
    real, and very common, process outcome.

    Args:
        rec: An α --json result record (or anything shaped like one).

    Returns:
        True when both command and exit_code evidence are present.
    """
    if not normalize_command(rec.get("command")):
        return False
    return rec.get("exit_code") is not None


def classify_record(rec: Dict[str, Any]) -> RecordCategory:
    """Classify a result record into its RecordCategory.

    PRD docs/prds/v0_6/prd-probe-gate-typed-outcomes.md §5.2 as amended by R14,
    first match wins:

      1. NON_BLOCKING   — PASS on a fixture α saw (`fixture_present is True`).
      2. BLOCKING       — HARNESS_ERROR: the machinery could not run, so absent
                          evidence is its message rather than a defect in it
                          (the Prover's no-process fallback carries none).
      3. MALFORMED      — the verdict is not one of α's, or fixture_present is
                          not α's boolean: the record adjudicates nothing.
      4. MALFORMED      — no executed-probe evidence: an unexecuted promise.
      5. FIXTURE_ABSENT — α measured the fixture absent when the probe launched,
                          whatever the remaining verdict, PASS included.
      6. BLOCKING       — an evidence-backed falsification.

    Rule 3's out-of-vocabulary arm is the fail-closed reading of a corner §5.2
    leaves unstated (esc-8651-1).  No stderr text is consulted.

    Args:
        rec: An α --json result record.

    Returns:
        The record's RecordCategory.
    """
    verdict = rec.get("verdict")
    fixture_present = rec.get("fixture_present")
    if verdict == pcc.Verdict.PASS and fixture_present is True:
        return RecordCategory.NON_BLOCKING
    if verdict == pcc.Verdict.HARNESS_ERROR:
        return RecordCategory.BLOCKING
    is_verdict = isinstance(verdict, str) and verdict in set(pcc.Verdict)
    if not is_verdict or not isinstance(fixture_present, bool):
        return RecordCategory.MALFORMED
    if not has_probe_evidence(rec):
        return RecordCategory.MALFORMED
    if fixture_present is False:
        return RecordCategory.FIXTURE_ABSENT
    return RecordCategory.BLOCKING


@dataclass
class BatchVerdict:
    """Result of synthesizing Prover + Adversary α result records.

    Fields:
        blocks         — True iff any evidence-backed FAIL / UNPROVABLE /
                         HARNESS_ERROR was found
        blocking       — capability strings for evidence-backed blocking probes
        report         — human/machine-readable string.  Line 1 is always a
                         machine-readable counts header stating total /
                         executed / blocking / malformed / fixture-absent;
                         labelled sections below it embed the captured evidence
                         (command, exit_code, stdout, stderr) per record
        malformed      — capability strings for records classify_record
                         finds MALFORMED: no executed-probe evidence, a verdict
                         outside α's, or a fixture_present that is not α's
                         boolean.  A harness defect, not a falsification:
                         these do NOT set `blocks`, but they mean the batch was
                         not actually verified.  HARNESS_ERROR is never routed
                         here — it always blocks.
        fixture_absent — capability strings whose probe ran without its
                         fixture: α measured it absent at launch.  Not a
                         falsification, so these do NOT set `blocks`.
        executed       — number of records carrying executed-probe evidence,
                         MALFORMED records excluded: evidence on a record that
                         adjudicates nothing verifies nothing (PRD §5.2, B5′)
        total          — total number of records synthesized

    `malformed` and `fixture_absent` default to empty and `executed`/`total` to
    0 so the historical 3-argument construction stays valid.

    NOTE for consumers: `blocks == False` alone is NOT a clean pass.  A batch
    with malformed or fixture-absent records was not verified; read `executed`
    against `total` before treating the batch as evidence of anything.
    """
    blocks: bool
    blocking: List[str]
    report: str
    malformed: List[str] = field(default_factory=list)
    fixture_absent: List[str] = field(default_factory=list)
    executed: int = 0
    total: int = 0


# ---------------------------------------------------------------------------
# Workflow verdict — the per-leaf and batch dispositions (PRD §5.4)
# ---------------------------------------------------------------------------

class LeafDisposition(StrEnum):
    BLOCKS = "BLOCKS"              # an evidence-backed falsification
    NOT_VERIFIED = "NOT_VERIFIED"  # nothing blocked, and no probe executed
    VERIFIED = "VERIFIED"          # a probe executed and nothing blocked
    UNENUMERATED = "UNENUMERATED"  # the Enumerator produced no premises


class BatchDisposition(StrEnum):
    BLOCKS = "BLOCKS"              # some leaf blocks, or a leaf was dropped
    INCOMPLETE = "INCOMPLETE"      # nothing blocks, but something went unverified
    PASS = "PASS"                  # every leaf verified


class LeafResultStatus(StrEnum):
    """What the workflow's stage 3 returns for one leaf (PRD D6)."""
    SYNTHESIZED = "synthesized"
    UNENUMERATED = "unenumerated"
    SYNTHESIZE_FAILED = "synthesize_failed"


@dataclass(frozen=True)
class LeafDispositionRow:
    """One leaf's disposition and counters; never its report (PRD D7).

    report_kind is the status of the leaf result the row was computed from.  It
    names which report the .mjs zips back onto the row, so the .mjs can check
    the row belongs to the result it holds at that index; the report itself
    never crosses the Aggregate relay.
    """
    label: str
    disposition: LeafDisposition
    blocks: bool
    blocking: Tuple[str, ...]
    executed: int
    total: int
    malformed: Tuple[str, ...]
    fixture_absent: Tuple[str, ...]
    report_kind: LeafResultStatus


@dataclass(frozen=True)
class WorkflowVerdict:
    """The workflow's batch verdict: PRD §5.4's aggregate stdout."""
    disposition: BatchDisposition
    blocks: bool
    blocking: Tuple[str, ...]
    summary: str
    leaf_dispositions: Tuple[LeafDispositionRow, ...]
    leaves_total: int
    leaves_probed: int
    leaves_unenumerated: int
    leaves_not_verified: int
    unenumerated_leaves: Tuple[str, ...]
    not_verified_leaves: Tuple[str, ...]
    malformed_records: int
    fixture_absent_records: int


@dataclass(frozen=True)
class LeafVerdictCounters:
    """A synthesized leaf's BatchVerdict without its report (PRD D7)."""
    blocks: bool
    blocking: Tuple[str, ...]
    executed: int
    total: int
    malformed: Tuple[str, ...]
    fixture_absent: Tuple[str, ...]


@dataclass(frozen=True)
class LeafResult:
    """One leaf's stage-3 result: a verdict iff synthesized, a reason iff
    its Synthesize agent failed (PRD D6)."""
    label: str
    status: LeafResultStatus
    verdict: Optional[LeafVerdictCounters]
    reason: Optional[str]

    def __post_init__(self):
        _require_iff(self.status, "verdict", self.verdict,
                     self.status is LeafResultStatus.SYNTHESIZED)
        _require_iff(self.status, "reason", self.reason,
                     self.status is LeafResultStatus.SYNTHESIZE_FAILED)


def _require_iff(status: LeafResultStatus, name: str, value: Any, required: bool) -> None:
    if required and value is None:
        raise ValueError(f"a leaf result with status {status.value} needs a {name}")
    if not required and value is not None:
        raise ValueError(
            f"a leaf result with status {status.value} carries no {name}, got {value!r}")


@dataclass(frozen=True)
class AggregateInput:
    """PRD §5.4's aggregate input: the submitted leaves' labels, in order, and
    one result per leaf the pipeline returned, None where it dropped one.

    A result has no label of its own to be named by when it is dropped, so a
    result with no submitted leaf is refused rather than labelled here: label
    rules have one home, the .mjs's leafLabelFor.
    """
    leaf_labels: Tuple[str, ...]
    leaf_results: Tuple[Optional[LeafResult], ...]

    def __post_init__(self):
        if len(self.leaf_results) > len(self.leaf_labels):
            raise ValueError(
                f"leaf_results has {len(self.leaf_results)} entries but leaves has "
                f"{len(self.leaf_labels)}: a result with no submitted leaf has no label")


# ---------------------------------------------------------------------------
# synthesize_batch() — union Prover + Adversary → BatchVerdict
# ---------------------------------------------------------------------------

def _evidence_block(verdict: str, capability: str, role: str, cmd_str: str,
                    exit_code: Any, stdout: str, stderr: str) -> str:
    """Render ONE record's captured evidence for the report.

    Single builder for all three report sections (BLOCKING, MALFORMED,
    FIXTURE ABSENT) on purpose: they are the same artifact under three labels,
    and three hand-maintained copies drifted within one task — the
    fixture-absent copy silently dropped `stdout`, contradicting PRD §6
    decision 4's "exact command + stdout/stderr + exit code".  A reader
    comparing sections must be comparing like with like.

    Empty stdout/stderr lines are omitted (not rendered as `stdout:` with
    nothing after it) so an evidence block never pads a report with lines that
    carry no information.  The line format is asserted byte-for-byte by the
    pre-existing report tests — do not reflow it.

    Args:
        verdict:    the record's verdict string, as received.
        capability: the capability the record is about.
        role:       "prover" / "adversary" / "unknown".
        cmd_str:    the command, already normalized for rendering.
        exit_code:  the exit code as received (may be the "?" placeholder).
        stdout:     captured stdout (omitted when empty).
        stderr:     captured stderr (omitted when empty).

    Returns:
        A newline-joined evidence block, with no trailing newline.
    """
    parts = [
        f"[{verdict}] {capability} (role: {role})",
        f"  command:   {cmd_str}",
        f"  exit_code: {exit_code}",
    ]
    if stdout:
        parts.append(f"  stdout:    {stdout}")
    if stderr:
        parts.append(f"  stderr:    {stderr}")
    return "\n".join(parts)

def synthesize_batch(role_results: Dict[str, List[Dict[str, Any]]]) -> BatchVerdict:
    """Synthesize Prover + Adversary α result records into a BatchVerdict.

    Consumes α's --json result records (shape:
        {capability, probe_kind, verdict, command, exit_code, stdout, stderr,
         fixture, fixture_present, harness_failure}
    ) keyed by role ("prover" / "adversary").

    Union semantics (PRD decision 5):
        - Block on any FAIL / UNPROVABLE / HARNESS_ERROR from either role.
        - Adversary can only ADD blocking signals; it never clears a Prover FAIL.
        - An all-PASS Adversary does NOT clear a Prover FAIL.

    Evidence gate (PRD §6 decision 4, task #7257 ARM 1):
        A FAIL / UNPROVABLE is only tabulated as `blocking` when the record
        carries executed-probe evidence (see has_probe_evidence).  Such a
        verdict with no evidence is an UNEXECUTED PROMISE — a harness defect —
        and is routed to `malformed` instead, where it is reported but does not
        set `blocks`.  Without this, one real falsification was buried among N
        vacuous ones and a human reading the report could not tell them apart.
        A record whose verdict or fixture_present is not α's is MALFORMED too
        (PRD §5.2 as amended by R14), and no MALFORMED record counts toward
        `executed`, so it can never make a leaf read as verified.

        HARNESS_ERROR is exempt from BOTH downgrades and always blocks: it is
        the verdict that *reports* "nothing could be run", so absent evidence is
        its message rather than a defect in its message.  See classify_record.

    Fixture-absent carve-out (PRD §5.2 / D3):
        A probe whose fixture did not exist has falsified nothing — during
        decompose the fixture is very often the leaf's own deliverable.  α
        measures that when the probe launches; a record it marks
        `fixture_present: false` is routed to `fixture_absent`, reported under
        its own label, and does NOT set `blocks`.  A HARNESS_ERROR is never
        routed here: the machinery failing is the louder fact.  See
        classify_record for the full precedence.

    Args:
        role_results: dict with "prover" and "adversary" keys, each mapping to
                      a list of α --json result records.  Both keys are optional
                      (default to empty list).

    Returns:
        A BatchVerdict with blocks, blocking / malformed / fixture_absent
        capability lists, executed / total counters, and a report string
        embedding captured evidence for each non-passing probe.
    """
    prover_records = role_results.get("prover", [])
    adversary_records = role_results.get("adversary", [])

    # Union all records; track role for the report.
    all_records: List[Dict[str, Any]] = []
    for rec in prover_records:
        all_records.append(dict(rec, _role="prover"))
    for rec in adversary_records:
        all_records.append(dict(rec, _role="adversary"))

    blocking: List[str] = []
    malformed: List[str] = []
    fixture_absent: List[str] = []
    report_parts: List[str] = []
    malformed_parts: List[str] = []
    fixture_absent_parts: List[str] = []
    executed = 0

    for rec in all_records:
        verdict = rec.get("verdict", "")
        capability = rec.get("capability", "<unknown>")
        role = rec.get("_role", "unknown")

        category = classify_record(rec)
        if category != RecordCategory.MALFORMED and has_probe_evidence(rec):
            executed += 1

        if category == RecordCategory.NON_BLOCKING:
            continue

        # Captured evidence, normalized for rendering only — never rewritten.
        cmd_str = " ".join(normalize_command(rec.get("command")))
        exit_code = rec.get("exit_code", "?")
        stdout = rec.get("stdout", "")
        stderr = rec.get("stderr", "")

        # One builder for all three sections — see _evidence_block for why.
        block = _evidence_block(verdict, capability, role, cmd_str,
                                exit_code, stdout, stderr)

        if category == RecordCategory.MALFORMED:
            malformed.append(capability)
            malformed_parts.append(block)
            continue

        if category == RecordCategory.FIXTURE_ABSENT:
            fixture_absent.append(capability)
            fixture_absent_parts.append(block)
            continue

        blocking.append(capability)
        report_parts.append(block)

    blocks = len(blocking) > 0

    # Machine-readable counts header, always first and always emitted — an
    # all-clear report must state the basis of its all-clear too.  Without it a
    # reader has to count report sections by hand to learn how much of the batch
    # was actually probed, which is how a report of N blocking capabilities got
    # read as N falsifications when only one had been executed.
    sections: List[str] = [
        f"records: {len(all_records)} total, {executed} with executed-probe evidence, "
        f"{len(blocking)} blocking, {len(malformed)} malformed, "
        f"{len(fixture_absent)} fixture-absent"
    ]
    if report_parts:
        sections.append("\n\n".join(report_parts))
    if malformed_parts:
        sections.append(
            "MALFORMED (no executed-probe evidence — harness defect, not a "
            "falsification):\n\n" + "\n\n".join(malformed_parts)
        )
    if fixture_absent_parts:
        sections.append(
            "FIXTURE ABSENT (the probe ran, but its fixture did not exist — "
            "typically the leaf's own deliverable; not a falsification):\n\n"
            + "\n\n".join(fixture_absent_parts)
        )
    report = "\n\n".join(sections)

    return BatchVerdict(
        blocks=blocks,
        blocking=blocking,
        report=report,
        malformed=malformed,
        fixture_absent=fixture_absent,
        executed=executed,
        total=len(all_records),
    )


# ---------------------------------------------------------------------------
# parse_aggregate_input() — the aggregate input JSON → AggregateInput
# ---------------------------------------------------------------------------
#
# Every refusal names the JSON path and the value it found there, e.g.
# `leaf_results[1].verdict.executed must be an integer, got True`.  No key is
# ignored: each object refuses one it does not read, so nothing (a report, say:
# PRD D7) rides through the aggregate input unread.

_AGGREGATE_INPUT_FIELDS = ("leaves", "leaf_results")
_LEAF_FIELDS = ("label",)

def _is_integer(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _expect(value: Any, path: str, is_kind, kind: str) -> Any:
    if not is_kind(value):
        raise ValueError(f"{path} must be {kind}, got {value!r}")
    return value


def _field_names(dataclass_type: type) -> Tuple[str, ...]:
    return tuple(field.name for field in dataclasses.fields(dataclass_type))


def _member_path(path: str, key: str) -> str:
    return f"{path}.{key}" if path else key


def _member(obj: Dict[str, Any], key: str, path: str) -> Tuple[Any, str]:
    """obj[key] and its JSON path, refusing its absence."""
    member_path = _member_path(path, key)
    if key not in obj:
        raise ValueError(f"{member_path} is missing")
    return obj[key], member_path


def _elements(value: Any, path: str):
    """(path, element) for each element of the JSON array `value`."""
    _expect(value, path, lambda v: isinstance(v, list), "an array")
    return [(f"{path}[{index}]", element) for index, element in enumerate(value)]


def _object(value: Any, path: str) -> Dict[str, Any]:
    return _expect(value, path, lambda v: isinstance(v, dict), "an object")


def _closed(obj: Dict[str, Any], path: str, fields: Tuple[str, ...]) -> Dict[str, Any]:
    """obj, refusing a key outside `fields`."""
    for key in obj:
        if key not in fields:
            raise ValueError(f"{_member_path(path, key)} is not a field here; "
                             f"the fields are {', '.join(fields)}")
    return obj


def _string_field(obj: Dict[str, Any], key: str, path: str) -> str:
    return _expect(*_member(obj, key, path), lambda v: isinstance(v, str), "a string")


def _integer_field(obj: Dict[str, Any], key: str, path: str) -> int:
    return _expect(*_member(obj, key, path), _is_integer, "an integer")


def _boolean_field(obj: Dict[str, Any], key: str, path: str) -> bool:
    return _expect(*_member(obj, key, path), lambda v: isinstance(v, bool), "a boolean")


def _strings_field(obj: Dict[str, Any], key: str, path: str, *,
                   optional: bool = False) -> Tuple[str, ...]:
    """A list of strings; an optional one that is absent is empty."""
    if optional and key not in obj:
        return ()
    return tuple(_expect(element, element_path, lambda v: isinstance(v, str), "a string")
                 for element_path, element in _elements(*_member(obj, key, path)))


def _status_field(obj: Dict[str, Any], path: str) -> LeafResultStatus:
    value, status_path = _member(obj, "status", path)
    statuses = [status.value for status in LeafResultStatus]
    return LeafResultStatus(_expect(value, status_path, lambda v: v in statuses,
                                    f"one of {statuses}"))


def _leaf_verdict_counters(value: Any, path: str) -> LeafVerdictCounters:
    verdict = _closed(_object(value, path), path, _field_names(LeafVerdictCounters))
    return LeafVerdictCounters(
        blocks=_boolean_field(verdict, "blocks", path),
        blocking=_strings_field(verdict, "blocking", path),
        executed=_integer_field(verdict, "executed", path),
        total=_integer_field(verdict, "total", path),
        malformed=_strings_field(verdict, "malformed", path, optional=True),
        fixture_absent=_strings_field(verdict, "fixture_absent", path, optional=True),
    )


def _leaf_result(value: Any, path: str) -> Optional[LeafResult]:
    if value is None:
        return None
    result = _closed(_expect(value, path, lambda v: isinstance(v, dict), "an object or null"),
                     path, _field_names(LeafResult))
    label = _string_field(result, "label", path)
    status = _status_field(result, path)
    verdict = (_leaf_verdict_counters(*_member(result, "verdict", path))
               if "verdict" in result else None)
    reason = _string_field(result, "reason", path) if "reason" in result else None
    try:
        return LeafResult(label=label, status=status, verdict=verdict, reason=reason)
    except ValueError as exc:
        raise ValueError(f"{path}: {exc}") from exc


def parse_aggregate_input(data: Any) -> AggregateInput:
    """PRD §5.4's aggregate input as typed values.

    Raises ValueError naming the offending JSON path and value, or the path of
    a key outside its object's fields.
    """
    batch = _closed(_object(data, "the aggregate input"), "", _AGGREGATE_INPUT_FIELDS)
    leaves = _elements(*_member(batch, "leaves", ""))
    results = _elements(*_member(batch, "leaf_results", ""))
    return AggregateInput(
        leaf_labels=tuple(
            _string_field(_closed(_object(leaf, leaf_path), leaf_path, _LEAF_FIELDS),
                          "label", leaf_path)
            for leaf_path, leaf in leaves),
        leaf_results=tuple(_leaf_result(result, result_path)
                           for result_path, result in results),
    )


# ---------------------------------------------------------------------------
# aggregate() — per-leaf results → WorkflowVerdict (PRD §5.4)
# ---------------------------------------------------------------------------

def _dropped_leaf_labels(batch: AggregateInput) -> Tuple[str, ...]:
    """A label for each leaf the pipeline dropped, in index order.

    A null result is a leaf dropped at its own index, so the label carries that
    index: two dropped leaves can share a label.  A leaf_results shorter than
    the batch is a pipeline that broke its one-result-per-leaf contract; the
    leaves past its end have no hole to name, so the gap is named as a count.
    """
    labels = [f"<dropped-leaf:{index}:{batch.leaf_labels[index]}>"
              for index, result in enumerate(batch.leaf_results) if result is None]
    missing = len(batch.leaf_labels) - len(batch.leaf_results)
    if missing > 0:
        labels.append(f"<dropped-leaf:contract-violation:{missing}>")
    return tuple(labels)


def _leaf_disposition_row(result: LeafResult) -> LeafDispositionRow:
    """`blocks: False` is not verified: a synthesized leaf that executed no probe
    is NOT_VERIFIED.  A failed Synthesize blocks, with nothing executed."""
    if result.status is LeafResultStatus.UNENUMERATED:
        counters = LeafVerdictCounters(blocks=False, blocking=(), executed=0, total=0,
                                       malformed=(), fixture_absent=())
        disposition = LeafDisposition.UNENUMERATED
    elif result.status is LeafResultStatus.SYNTHESIZE_FAILED:
        counters = LeafVerdictCounters(blocks=True, blocking=(result.label,), executed=0,
                                       total=0, malformed=(), fixture_absent=())
        disposition = LeafDisposition.BLOCKS
    else:
        counters = result.verdict
        disposition = (LeafDisposition.BLOCKS if counters.blocks
                       else LeafDisposition.NOT_VERIFIED if counters.executed == 0
                       else LeafDisposition.VERIFIED)
    return LeafDispositionRow(
        label=result.label, disposition=disposition, blocks=counters.blocks,
        blocking=counters.blocking, executed=counters.executed, total=counters.total,
        malformed=counters.malformed, fixture_absent=counters.fixture_absent,
        report_kind=result.status,
    )


def _labels_with(rows: Tuple[LeafDispositionRow, ...],
                 disposition: LeafDisposition) -> Tuple[str, ...]:
    return tuple(row.label for row in rows if row.disposition is disposition)


def _summary(verdict: WorkflowVerdict) -> str:
    """The one-line summary.  Even a PASS states how many leaves were probed.

    Every leaf with no row was dropped, whether at its own index or past the
    end of a short leaf_results.
    """
    if verdict.leaves_total == 0:
        return "No leaves to verify."
    if verdict.disposition is BatchDisposition.BLOCKS:
        dropped = verdict.leaves_total - len(verdict.leaf_dispositions)
        return (f"γ BLOCKS — {len(verdict.blocking)} premise(s)/leaf(ves) failed or dropped"
                + (f" ({dropped} leaf(ves) dropped by pipeline errors)" if dropped > 0 else ""))
    if verdict.disposition is BatchDisposition.INCOMPLETE:
        unprobed = verdict.unenumerated_leaves + verdict.not_verified_leaves
        return (f"γ INCOMPLETE — {verdict.leaves_probed} of {verdict.leaves_total} leaf(ves) "
                "had a probe executed; nothing was falsified, but the unprobed remainder is "
                "NOT verified and this is NOT a pass"
                + (f". Never probed: {', '.join(unprobed)}" if unprobed else "")
                + (f". {verdict.malformed_records} record(s) had no executed-probe evidence"
                   if verdict.malformed_records > 0 else "")
                + (f". {verdict.fixture_absent_records} probe(s) could not find their fixture"
                   if verdict.fixture_absent_records > 0 else ""))
    return (f"γ PASS — all {verdict.leaves_total} leaf(ves) verified "
            f"({verdict.leaves_probed} probed)")


def aggregate(batch: AggregateInput) -> WorkflowVerdict:
    """The workflow's batch verdict (PRD §5.4).

    Three outcomes, not two: INCOMPLETE sits between BLOCKS and PASS — nothing
    was falsified, but something went unverified, so it is not a pass.  A leaf
    counts as probed only when a probe executed: BLOCKS does not imply
    evidence.  leaves_total is the submitted batch size, dropped leaves
    included.  Zero leaves pass vacuously.
    """
    dropped = _dropped_leaf_labels(batch)
    rows = tuple(_leaf_disposition_row(result)
                 for result in batch.leaf_results if result is not None)
    blocks = bool(dropped) or any(row.blocks for row in rows)
    unenumerated = _labels_with(rows, LeafDisposition.UNENUMERATED)
    not_verified = _labels_with(rows, LeafDisposition.NOT_VERIFIED)
    malformed_records = sum(len(row.malformed) for row in rows)
    fixture_absent_records = sum(len(row.fixture_absent) for row in rows)
    unverified = unenumerated or not_verified or malformed_records or fixture_absent_records
    counted = WorkflowVerdict(
        disposition=(BatchDisposition.BLOCKS if blocks
                     else BatchDisposition.INCOMPLETE if unverified
                     else BatchDisposition.PASS),
        blocks=blocks,
        blocking=dropped + tuple(text for row in rows if row.blocks for text in row.blocking),
        summary="",
        leaf_dispositions=rows,
        leaves_total=len(batch.leaf_labels),
        leaves_probed=sum(1 for row in rows if row.executed > 0),
        leaves_unenumerated=len(unenumerated),
        leaves_not_verified=len(not_verified),
        unenumerated_leaves=unenumerated,
        not_verified_leaves=not_verified,
        malformed_records=malformed_records,
        fixture_absent_records=fixture_absent_records,
    )
    return dataclasses.replace(counted, summary=_summary(counted))


# ---------------------------------------------------------------------------
# published_schemas() — the JSON schemas `print-schema` emits
# ---------------------------------------------------------------------------

_RELAY_REQUIRED = ["capability", "verdict", "command", "exit_code", "fixture_present"]
_VERDICT_REQUIRED = ["blocks", "blocking", "report", "executed", "total"]


def _string_list() -> Dict[str, Any]:
    return {"type": "array", "items": {"type": "string"}}


def _premises_schema() -> Dict[str, Any]:
    premise = {
        "type": "object",
        "required": ["text", "assertion_kind", "fixture", "match"],
        "properties": {
            "text": {"type": "string"},
            "assertion_kind": pcc.enum_schema(AssertionKind),
            "fixture": {"type": "string"},
            "match": {"type": "object"},
            "capability": {"type": "string"},
        },
    }
    return {
        "type": "object",
        "required": ["premises"],
        "properties": {"premises": {"type": "array", "items": premise}},
    }


def _relay_record_schema() -> Dict[str, Any]:
    """α's result_record as an agent relays it.

    The property shapes are α's.  pdv authors the widening: fixture_present may
    be null, but only beside HARNESS_ERROR — the Prover's own record of a run no
    α process produced.  exit_code −1 for that record is already an integer.
    """
    properties = copy.deepcopy(pcc.published_schemas()["result_record"]["properties"])
    properties["fixture_present"] = {"type": ["boolean", "null"]}
    return {
        "type": "object",
        "required": list(_RELAY_REQUIRED),
        "properties": properties,
        "if": {"properties": {"verdict": {"not": {"const": pcc.Verdict.HARNESS_ERROR.value}}}},
        "then": {"properties": {"fixture_present": {"type": "boolean"}}},
    }


def _results_schema() -> Dict[str, Any]:
    return {
        "type": "object",
        "required": ["prover"],
        "properties": {
            "prover": {"type": "array", "items": _relay_record_schema()},
            "adversary": {"type": "array", "items": _relay_record_schema()},
        },
    }


def _batch_verdict_properties() -> Dict[str, Any]:
    return {
        "blocks": {"type": "boolean"},
        "blocking": _string_list(),
        "report": {"type": "string"},
        "malformed": _string_list(),
        "fixture_absent": _string_list(),
        "executed": {"type": "integer"},
        "total": {"type": "integer"},
    }


def _verdict_schema() -> Dict[str, Any]:
    return {
        "type": "object",
        "required": list(_VERDICT_REQUIRED),
        "properties": _batch_verdict_properties(),
    }


def _leaf_result_schema(status: LeafResultStatus, **properties: Any) -> Dict[str, Any]:
    return {
        "type": "object",
        "required": ["label", "status", *properties],
        "properties": {
            "label": {"type": "string"},
            "status": {"const": status.value},
            **properties,
        },
    }


def _aggregate_input_schema() -> Dict[str, Any]:
    """PRD §5.4's aggregate input.  A synthesized leaf carries no report (D7)."""
    leaf_verdict = {
        "type": "object",
        "required": [key for key in _VERDICT_REQUIRED if key != "report"],
        "properties": {
            key: schema for key, schema in _batch_verdict_properties().items()
            if key != "report"
        },
    }
    leaf_result = {"oneOf": [
        {"type": "null"},
        _leaf_result_schema(LeafResultStatus.SYNTHESIZED, verdict=leaf_verdict),
        _leaf_result_schema(LeafResultStatus.UNENUMERATED),
        _leaf_result_schema(LeafResultStatus.SYNTHESIZE_FAILED, reason={"type": "string"}),
    ]}
    leaf = {"type": "object", "required": ["label"], "properties": {"label": {"type": "string"}}}
    return {
        "type": "object",
        "required": ["leaves", "leaf_results"],
        "properties": {
            "leaves": {"type": "array", "items": leaf},
            "leaf_results": {"type": "array", "items": leaf_result},
        },
    }


def _every_field_required(dataclass_type: type, properties: Dict[str, Any]) -> Dict[str, Any]:
    """A serialised `dataclass_type`: its fields, every one required, typed by `properties`."""
    return {
        "type": "object",
        "required": list(_field_names(dataclass_type)),
        "properties": properties,
    }


def _aggregate_schema() -> Dict[str, Any]:
    """PRD §5.4's aggregate stdout: a serialised WorkflowVerdict."""
    row = _every_field_required(LeafDispositionRow, {
        "label": {"type": "string"},
        "disposition": pcc.enum_schema(LeafDisposition),
        "blocks": {"type": "boolean"},
        "blocking": _string_list(),
        "executed": {"type": "integer"},
        "total": {"type": "integer"},
        "malformed": _string_list(),
        "fixture_absent": _string_list(),
        "report_kind": pcc.enum_schema(LeafResultStatus),
    })
    return _every_field_required(WorkflowVerdict, {
        "disposition": pcc.enum_schema(BatchDisposition),
        "blocks": {"type": "boolean"},
        "blocking": _string_list(),
        "summary": {"type": "string"},
        "leaf_dispositions": {"type": "array", "items": row},
        "leaves_total": {"type": "integer"},
        "leaves_probed": {"type": "integer"},
        "leaves_unenumerated": {"type": "integer"},
        "leaves_not_verified": {"type": "integer"},
        "unenumerated_leaves": _string_list(),
        "not_verified_leaves": _string_list(),
        "malformed_records": {"type": "integer"},
        "fixture_absent_records": {"type": "integer"},
    })


def published_schemas() -> Dict[str, Dict[str, Any]]:
    """The JSON schemas of what pdv reads and emits, built fresh per call.

    premises is the Enumerator's output and `bind`'s input; results is what the
    Prover and Adversary relay and `synthesize` reads; verdict is `synthesize`'s
    output; aggregate_input / aggregate are PRD §5.4's.  Every enum is read off
    a vocabulary — pdv's own, or α's through pcc — never re-spelt.
    """
    return {
        "premises": _premises_schema(),
        "results": _results_schema(),
        "verdict": _verdict_schema(),
        "aggregate_input": _aggregate_input_schema(),
        "aggregate": _aggregate_schema(),
    }


# ---------------------------------------------------------------------------
# _parse_premises_file() — read premises JSON and return list of Premise
# ---------------------------------------------------------------------------

def _parse_premises_file(path: str) -> List[Premise]:
    """Read a premises JSON file and return a list of Premise objects.

    Premises file format:
        {
            "premises": [
                {
                    "text": "...",
                    "assertion_kind": "<an AssertionKind value>",
                    "fixture": "...",
                    "match": {...},            // optional; see premise_to_probe
                    "capability": "..."   // optional
                }
            ]
        }

    Raises:
        OSError: if the file cannot be read.
        ValueError: if the JSON is invalid or missing required fields.
    """
    try:
        with open(path) as fh:
            data = json.load(fh)
    except json.JSONDecodeError as e:
        raise ValueError(f"premises file {path!r} is not valid JSON: {e}") from e

    if not isinstance(data, dict) or "premises" not in data:
        raise ValueError(
            f"premises file {path!r} must be an object with a top-level 'premises' key"
        )

    premises = []
    for i, rec in enumerate(data["premises"]):
        if not isinstance(rec, dict):
            raise ValueError(f"premises[{i}] must be an object (dict)")
        for field_name in ("text", "assertion_kind", "fixture"):
            if field_name not in rec:
                raise ValueError(f"premises[{i}] is missing required field {field_name!r}")
        premises.append(Premise(
            text=rec["text"],
            assertion_kind=rec["assertion_kind"],
            fixture=rec["fixture"],
            match=rec.get("match", {}),
            capability=rec.get("capability"),
        ))
    return premises


# ---------------------------------------------------------------------------
# _parse_results_file() — read synthesize input JSON
# ---------------------------------------------------------------------------

def _parse_results_file(path: str) -> Dict[str, List[Dict[str, Any]]]:
    """Read a results JSON file and return a role_results dict.

    Results file format:
        {
            "prover": [...α result records...],
            "adversary": [...α result records...]
        }

    Both keys are optional (default to empty list).

    Raises:
        OSError: if the file cannot be read.
        ValueError: if the JSON is invalid.
    """
    try:
        with open(path) as fh:
            data = json.load(fh)
    except json.JSONDecodeError as e:
        raise ValueError(f"results file {path!r} is not valid JSON: {e}") from e

    if not isinstance(data, dict):
        raise ValueError(f"results file {path!r} must be a JSON object")

    return {
        "prover": data.get("prover", []),
        "adversary": data.get("adversary", []),
    }


# ---------------------------------------------------------------------------
# _run_aggregate() — the aggregate subcommand
# ---------------------------------------------------------------------------

def _read_aggregate_input(path: str) -> AggregateInput:
    """Read and parse the aggregate input from `path`, or stdin for `-`.

    Raises:
        OSError: if the file cannot be read.
        ValueError: if it is not valid JSON or not a valid aggregate input.
    """
    if path == "-":
        text = sys.stdin.read()
    else:
        with open(path) as fh:
            text = fh.read()
    try:
        data = json.loads(text)
    except json.JSONDecodeError as exc:
        raise ValueError(f"the aggregate input is not valid JSON: {exc}") from exc
    return parse_aggregate_input(data)


def _run_aggregate(path: str) -> int:
    try:
        batch = _read_aggregate_input(path)
    except OSError as exc:
        sys.stderr.write(f"error: cannot read the aggregate input: {exc}\n")
        return 64
    except ValueError as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 64
    verdict = aggregate(batch)
    sys.stdout.write(json.dumps(dataclasses.asdict(verdict), indent=4))
    sys.stdout.write("\n")
    return 1 if verdict.blocks else 0


# ---------------------------------------------------------------------------
# main() — CLI entry-point
# ---------------------------------------------------------------------------

def main(argv: List[str]) -> int:
    """CLI entry-point.  Returns an exit code (0/1/64).

    Usage:
        prd-decompose-verify.py print-schema
        prd-decompose-verify.py bind      <premises.json>
        prd-decompose-verify.py synthesize <results.json>
        prd-decompose-verify.py aggregate <leaf_results.json | ->

    Subcommands:
        print-schema  Emit published_schemas() as JSON to stdout.  Exit 0.

        bind        Read {"premises":[...]} from premises.json, emit α probe-set
                    JSON to stdout.  Exit 0 on success, 64 on usage/IO/parse error.

        synthesize  Read {"prover":[...], "adversary":[...]} result records from
                    results.json, emit BatchVerdict JSON to stdout.
                    Exit 0 if nothing blocks, 1 if blocks, 64 on error.

                    The emitted object carries:
                        blocks          bool  — any evidence-backed falsification
                        blocking        [str] — those capabilities
                        report          str   — captured evidence, by section
                        malformed       [str] — blocking verdicts with NO
                                                executed-probe evidence
                        fixture_absent  [str] — probes whose target file was missing
                        executed        int   — records with probe evidence
                        total           int   — records synthesized

        aggregate   Read PRD §5.4's {leaves, leaf_results} from the file, or
                    stdin for `-`, emit the WorkflowVerdict JSON to stdout:
                    the batch disposition (BLOCKS / INCOMPLETE / PASS), one
                    leaf_dispositions row per non-null leaf result, the
                    counters, the dropped-leaf labels and the summary.
                    Exit 0 if nothing blocks, 1 if it blocks, 64 on error;
                    a refusal names the JSON path and the value found there.

    Exit codes:
        0   success (bind: OK; synthesize / aggregate: nothing blocks)
        1   synthesize / aggregate: something blocks
        64  usage / argument / IO / parse error  (sysexits EX_USAGE)

    IMPORTANT — exit 0 is NOT by itself a clean pass.  MALFORMED and
    fixture-absent records do not block, so a batch can exit 0 having verified
    nothing.  A caller that wants "verified" rather than merely "not falsified"
    must additionally require empty `malformed` and `fixture_absent` and read
    `executed` against `total`.  For aggregate, read `disposition`: INCOMPLETE
    exits 0 too.
    """
    parser = argparse.ArgumentParser(
        prog="prd-decompose-verify.py",
        description="Deterministic harness for γ decompose-phase verification.",
    )
    sub = parser.add_subparsers(dest="subcmd")

    sub.add_parser("print-schema", help="Print the JSON schemas pdv publishes.")

    # bind subcommand
    bind_p = sub.add_parser("bind", help="Bind premises to an α probe-set JSON.")
    bind_p.add_argument("premises", metavar="PREMISES_JSON",
                        help="Path to a {premises:[...]} JSON file.")

    # synthesize subcommand
    syn_p = sub.add_parser("synthesize",
                            help="Synthesize α result records into a BatchVerdict.")
    syn_p.add_argument("results", metavar="RESULTS_JSON",
                       help="Path to a {prover:[...], adversary:[...]} results JSON file.")

    agg_p = sub.add_parser("aggregate",
                           help="Compute the workflow's batch verdict from its per-leaf results.")
    agg_p.add_argument("leaf_results", metavar="LEAF_RESULTS_JSON",
                       help="Path to a {leaves, leaf_results} JSON file (PRD §5.4), "
                            "or - for stdin.")

    try:
        args = parser.parse_args(argv)
    except SystemExit as e:
        code = e.code if isinstance(e.code, int) else 64
        return 0 if code == 0 else 64

    if args.subcmd is None:
        sys.stderr.write(f"error: a subcommand is required: {' | '.join(sub.choices)}\n")
        parser.print_help(sys.stderr)
        return 64

    if args.subcmd == "print-schema":
        sys.stdout.write(json.dumps(published_schemas(), indent=4))
        sys.stdout.write("\n")
        return 0

    # ── bind ──────────────────────────────────────────────────────────────────
    if args.subcmd == "bind":
        try:
            premises = _parse_premises_file(args.premises)
        except OSError as exc:
            sys.stderr.write(f"error: cannot read premises file: {exc}\n")
            return 64
        except ValueError as exc:
            sys.stderr.write(f"error: {exc}\n")
            return 64

        try:
            probe_set = bind_premises(premises)
        except ValueError as exc:
            sys.stderr.write(f"error: {exc}\n")
            return 64

        sys.stdout.write(json.dumps(probe_set, indent=4))
        sys.stdout.write("\n")
        return 0

    # ── synthesize ────────────────────────────────────────────────────────────
    if args.subcmd == "synthesize":
        try:
            role_results = _parse_results_file(args.results)
        except OSError as exc:
            sys.stderr.write(f"error: cannot read results file: {exc}\n")
            return 64
        except ValueError as exc:
            sys.stderr.write(f"error: {exc}\n")
            return 64

        bv = synthesize_batch(role_results)
        sys.stdout.write(json.dumps(dataclasses.asdict(bv), indent=4))
        sys.stdout.write("\n")
        return 1 if bv.blocks else 0

    if args.subcmd == "aggregate":
        return _run_aggregate(args.leaf_results)

    # Should not reach here
    sys.stderr.write(f"error: unknown subcommand {args.subcmd!r}\n")
    return 64


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
