// prd-decompose-verify.mjs — γ Workflow-tool script (PRD §4 D3 / §11 γ)
//
// Thin orchestration shell over the deterministic Python harness
// (scripts/prd-decompose-verify.py) and the α probe runner
// (scripts/prd-capability-check.py).
//
// Design (PRD D2, D6):
//   "a deterministic harness over stochastic agents: agents find+author probes,
//   D1 adjudicates."  This script drives agents and relays what the Python
//   harness decides.  All load-bearing logic (negative-assertion binding,
//   blocking synthesis, the captured-output report, and every disposition,
//   counter, dropped-leaf label and summary) lives in the tested harness;
//   `prd-decompose-verify.py aggregate` computes the batch verdict.
//
// Per-leaf pipeline:
//   Enumerator  — extract premises from leaf signal; enforce negative-assertion
//                 mandate; emit {premises:[...]} JSON
//   Prover ‖ Adversary  — run concurrently:
//     Prover:   receive premises inline; write to temp file; invoke
//               `prd-decompose-verify.py bind` then `prd-capability-check.py
//               --json` (REIFY_BIN-prefixed when args.reify_bin names a
//               binary); return result records via RESULTS_SCHEMA
//     Adversary: independent lens — hunt unlisted premises + falsifications;
//               return its own α result records via RESULTS_SCHEMA
//   Synthesize — agent receives combined records inline; writes to temp file;
//               runs `prd-decompose-verify.py synthesize` (deterministic);
//               returns BatchVerdict via VERDICT_SCHEMA.  Stage 3 then holds
//               the leaf's report and passes on only its typed result.
//
// Then one Aggregate agent receives every leaf's typed result inline, runs
// `prd-decompose-verify.py aggregate` and relays the WorkflowVerdict it prints
// via AGGREGATE_SCHEMA.  No report crosses that hop (PRD D7): this script zips
// each leaf's own report back onto its disposition row by index, after
// checking the row belongs to the result it holds there.  A relay that died or
// mis-copied a row blocks the batch.
//
// Uses ONLY Workflow-injected globals: agent, parallel, pipeline, log, phase,
// args, budget, workflow.  Does NOT use tmp_file or shell (not injected).
//
// Batch verdict (decided by pdv aggregate): blocks on any FAIL/UNPROVABLE from
// any leaf that carries executed-probe evidence, on any HARNESS_ERROR whether
// or not it does (it is the verdict that reports "nothing could be run", so
// absent evidence is its message), and on any leaf the pipeline dropped.  The
// script returns a summary object with per-leaf verdicts, aggregate blocking
// status, and probed-vs-total counters.
//
// Two lines of defence against a verdict with no evidence behind it:
//   1. RESULT_RECORD_SCHEMA (below) — an agent cannot EMIT a record without a
//      capability, a verdict from the closed vocabulary, an argv-array command,
//      an integer exit_code and α's fixture_present, which may be null only
//      beside HARNESS_ERROR.  VERDICT_SCHEMA likewise requires the
//      executed/total counters, so a Synthesize agent cannot drop them.
//      Every schema literal mirrors a `prd-decompose-verify.py print-schema`
//      member (B9 holds them equal).
//   2. The Python harness (has_probe_evidence / classify_record) — a
//      FAIL/UNPROVABLE that still arrives evidence-free, or any record whose
//      fixture_present is not α's boolean, is reported as MALFORMED rather
//      than tabulated as a premise falsification or counted as verified (PRD
//      §6 decision 4, §5.2).
//
// Committed under scripts/ (not .claude/workflows/ which is .gitignored) so
// β can reference it by a stable path and D4 can re-run it.  .mjs extension
// lets `node --check` parse it as ESM regardless of package.json.

export const meta = {
    name: "prd-decompose-verify",
    description: "γ: per-leaf premise verification — Enumerator → Prover‖Adversary → Synthesize, then Aggregate",
    phases: [
        { title: "Enumerate", detail: "Extract premises from each leaf signal", model: "sonnet" },
        { title: "Prove",     detail: "Author probes and run via prd-capability-check.py", model: "sonnet" },
        { title: "Adversary", detail: "Independent lens: hunt unlisted premises/falsifications", model: "opus" },
        { title: "Synthesize", detail: "Deterministic synthesis: block on FAIL/UNPROVABLE/HARNESS_ERROR", model: "haiku" },
        { title: "Aggregate", detail: "Deterministic batch disposition: prd-decompose-verify.py aggregate", model: "haiku" },
    ],
};

// ---------------------------------------------------------------------------
// JSON schemas for structured agent output
// ---------------------------------------------------------------------------
//
// These literals mirror `python3 scripts/prd-decompose-verify.py print-schema`,
// because a Workflow script cannot read files (PRD §3 M4).  B9 in
// scripts/test_prd_decompose_verify_mjs.py holds each schema an agent() call
// receives equal to its member.  One array per vocabulary, in the Python enum
// order, feeds both the schemas and the role prompts.

const ASSERTION_KINDS = ["rejection", "parses", "resolves", "produces", "ir", "value"];
const HARNESS_ERROR = "HARNESS_ERROR";
const VERDICTS = ["PASS", "FAIL", "UNPROVABLE", HARNESS_ERROR];
const PROBE_KINDS = ["grammar", "check", "ir", "value"];
const HARNESS_FAILURE_KINDS = ["launch", "setup", "timeout", "grammar_load"];
const LEAF_DISPOSITIONS = ["BLOCKS", "NOT_VERIFIED", "VERIFIED", "UNENUMERATED"];
const BATCH_DISPOSITIONS = ["BLOCKS", "INCOMPLETE", "PASS"];
const LEAF_RESULT_STATUSES = ["synthesized", "unenumerated", "synthesize_failed"];

// Each vocabulary word by its Python member name, read off the arrays above:
// LEAF_RESULT_STATUS.UNENUMERATED is "unenumerated", BATCH_DISPOSITION.BLOCKS
// is "BLOCKS".
function byMemberName(words) {
    return Object.freeze(Object.fromEntries(words.map(word => [word.toUpperCase(), word])));
}
const LEAF_RESULT_STATUS = byMemberName(LEAF_RESULT_STATUSES);
const BATCH_DISPOSITION = byMemberName(BATCH_DISPOSITIONS);

const PREMISES_SCHEMA = {
    type: "object",
    required: ["premises"],
    properties: {
        premises: {
            type: "array",
            items: {
                type: "object",
                required: ["text", "assertion_kind", "fixture", "match"],
                properties: {
                    text:           { type: "string" },
                    assertion_kind: { type: "string", enum: ASSERTION_KINDS },
                    fixture:        { type: "string" },
                    match:          { type: "object" },
                    capability:     { type: "string" },
                },
            },
        },
    },
};

// One α --json result record (prd-capability-check.py's --json record shape).
//
// This is the FIRST line of defence for the evidence gate; the Python harness
// (has_probe_evidence / classify_record) is the second.  Left as the former
// `{type:"object"}`, the schema accepted three shapes that all reached the
// synthesis step and were tabulated as premise falsifications:
//
//   - a PREMISE record (no verdict key at all) validating as a RESULT record;
//   - a record with no `command`/`exit_code` — an unexecuted promise;
//   - `command: "target/release/reify eval f.ri"` (a STRING), which the report
//     builder then rendered character-by-character.
//
// Requiring capability/verdict/command/exit_code, pinning `verdict` to the
// PRD §6 decision 3 vocabulary, and typing `command` as an array of strings
// makes all three unrepresentable at the agent boundary.  Every property is α's
// published result_record shape (§5.1), relayed verbatim; pdv's widening is
// fixture_present's null, admitted only by the if/then arm beside HARNESS_ERROR.
const RESULT_RECORD_SCHEMA = {
    type: "object",
    required: ["capability", "verdict", "command", "exit_code", "fixture_present"],
    properties: {
        capability: { type: "string" },
        probe_kind: { type: "string", enum: PROBE_KINDS },
        verdict:    { type: "string", enum: VERDICTS },
        // argv TOKENS, never a ready-to-paste shell string.
        command:    { type: "array", items: { type: "string" } },
        // A real process outcome.  -1 when no process ran (HARNESS_ERROR).
        exit_code:  { type: "integer" },
        stdout:     { type: "string" },
        stderr:     { type: "string" },
        fixture:    { type: "string" },
        fixture_present: { type: ["boolean", "null"] },
        harness_failure: {
            type: ["object", "null"],
            required: ["kind", "detail", "cache_denied"],
            properties: {
                kind:         { type: "string", enum: HARNESS_FAILURE_KINDS },
                detail:       { type: "string" },
                cache_denied: { type: "boolean" },
            },
        },
        value_observation: {
            type: "object",
            required: ["satisfied", "captured", "failed_constraint"],
            properties: {
                satisfied:         { type: "boolean" },
                captured:          { type: ["string", "null"] },
                failed_constraint: { type: ["string", "null"] },
            },
        },
    },
    // null is the Prover's own no-process HARNESS_ERROR fallback; on any other
    // verdict fixture_present is α's true/false.
    if:   { properties: { verdict: { not: { const: HARNESS_ERROR } } } },
    then: { properties: { fixture_present: { type: "boolean" } } },
};

// The record-shape contract in prose, stated ONCE and interpolated into BOTH
// role prompts.  This is the human-readable form of RESULT_RECORD_SCHEMA above;
// it was duplicated near-verbatim into the Prover and Adversary prompts and the
// two copies had ALREADY drifted in their closing paragraph.  Prose that drifts
// from the schema is prose an agent will follow into a rejected response.
const RECORD_SHAPE_RULES = `RECORD SHAPE — every result record MUST carry all five of capability, verdict,
command, exit_code and fixture_present, and:
  - \`command\` MUST be an ARRAY OF STRINGS (argv tokens, e.g.
    ["python3", "scripts/prd-capability-check.py", "--json", "/tmp/ps.json"]).
    Do NOT return a single ready-to-paste shell string — it is not re-runnable
    as captured evidence and the schema rejects it.
  - \`exit_code\` MUST be an INTEGER (use -1 when no process ran).  Never null.
  - \`verdict\` MUST be one of ${VERDICTS.join(" / ")}.
  - \`fixture\`, \`fixture_present\` and \`harness_failure\` are relayed VERBATIM
    from α's record.  fixture_present is α's true/false.  null is allowed ONLY
    on a ${HARNESS_ERROR} record no α process produced; on any other verdict a
    missing or null fixture_present makes the record MALFORMED — it is set
    aside and never counts as verified.
A FAIL or UNPROVABLE you did not actually RUN is not a falsification — the
harness discards any such record with no captured command+exit_code as an
unexecuted promise, so an invented record wins you nothing.  HARNESS_ERROR is
the ONE exception: it reports that the probe machinery itself could not run, so
it blocks the batch whether or not it carries evidence.  Use it — never a bare
FAIL — when a step of your own procedure died.  That record's stderr is the
failed step's exit code and then its stderr VERBATIM, never a paraphrase, and
it keeps the no-probe shape: command [], exit_code -1, fixture_present null.`;

const RESULTS_SCHEMA = {
    type: "object",
    required: ["prover"],
    properties: {
        prover:    { type: "array", items: RESULT_RECORD_SCHEMA },
        adversary: { type: "array", items: RESULT_RECORD_SCHEMA },
    },
};

// `executed` and `total` are REQUIRED.  The earlier reasoning for leaving them
// optional — "an older harness build might not emit them" — describes a skew
// that cannot occur: the Synthesize agent shells `python3
// scripts/prd-decompose-verify.py` out of the SAME checkout as this file, so
// harness and orchestrator always ship together.  The scenario a loose schema
// actually admits is an LLM Synthesize agent that drops the fields despite the
// prompt.  The schema is the enforcement point that makes the agent retry,
// rather than the batch reaching `pdv aggregate` with a leaf it refuses.
//
// `malformed` and `fixture_absent` stay optional: an absent list and an empty
// list mean the same thing, and `pdv aggregate` reads an absent one as empty.
const VERDICT_SCHEMA = {
    type: "object",
    required: ["blocks", "blocking", "report", "executed", "total"],
    properties: {
        blocks:         { type: "boolean" },
        blocking:       { type: "array", items: { type: "string" } },
        report:         { type: "string" },
        malformed:      { type: "array", items: { type: "string" } },
        fixture_absent: { type: "array", items: { type: "string" } },
        executed:       { type: "integer" },
        total:          { type: "integer" },
    },
};

// The batch verdict `pdv aggregate` prints and the Aggregate agent relays: a
// serialised WorkflowVerdict, every field required.  Its keys, less
// leaf_dispositions, are the workflow's return keys (PRD D8).
const STRING_LIST = { type: "array", items: { type: "string" } };
const AGGREGATE_SCHEMA = {
    type: "object",
    required: [
        "disposition", "blocks", "blocking", "summary", "leaf_dispositions",
        "leaves_total", "leaves_probed", "leaves_unenumerated", "leaves_not_verified",
        "unenumerated_leaves", "not_verified_leaves", "malformed_records",
        "fixture_absent_records",
    ],
    properties: {
        disposition: { type: "string", enum: BATCH_DISPOSITIONS },
        blocks:      { type: "boolean" },
        blocking:    STRING_LIST,
        summary:     { type: "string" },
        leaf_dispositions: {
            type: "array",
            items: {
                type: "object",
                required: [
                    "label", "disposition", "blocks", "blocking", "executed", "total",
                    "malformed", "fixture_absent", "report_kind",
                ],
                properties: {
                    label:          { type: "string" },
                    disposition:    { type: "string", enum: LEAF_DISPOSITIONS },
                    blocks:         { type: "boolean" },
                    blocking:       STRING_LIST,
                    executed:       { type: "integer" },
                    total:          { type: "integer" },
                    malformed:      STRING_LIST,
                    fixture_absent: STRING_LIST,
                    report_kind:    { type: "string", enum: LEAF_RESULT_STATUSES },
                },
            },
        },
        leaves_total:           { type: "integer" },
        leaves_probed:          { type: "integer" },
        leaves_unenumerated:    { type: "integer" },
        leaves_not_verified:    { type: "integer" },
        unenumerated_leaves:    STRING_LIST,
        not_verified_leaves:    STRING_LIST,
        malformed_records:      { type: "integer" },
        fixture_absent_records: { type: "integer" },
    },
};

// ---------------------------------------------------------------------------
// normalizeLeaves — defensive args→leaves normalization (task #4960)
//
// The Workflow tool is documented to invoke this script with args set to the
// leaf array directly, but args has been observed arriving JSON-STRINGIFIED
// (3x). Array.isArray(<string>) is false, so a naive `args ? [args] : []`
// fallback wraps the ENTIRE stringified batch as ONE mega-leaf, silently
// destroying per-leaf fan-out (mega-leaf trap): one Enumerator confidence-
// filters premises from a giant blob (recall loss) and one Prover/Adversary
// pass runs instead of N.
//
// This helper is a PURE function of its two params (rawArgs, warn) — no
// injected Workflow globals, no Node APIs — so it can be unit-tested in
// isolation. Every non-string input (real array, single object leaf,
// undefined/null) falls through to the exact pre-fix expression unchanged.
// ---------------------------------------------------------------------------

function normalizeLeaves(rawArgs, warn) {
    return leavesFrom(destringifyArgs(rawArgs), warn);
}

// The one place a stringified args is parsed, and the one place its record is
// built: raw is the args as given; value is its JSON value (a non-JSON string
// stays itself, with parseError set; a non-string passes through).
function destringifyArgs(raw) {
    let value = raw;
    let parseError = null;
    if (typeof raw === "string") {
        try {
            value = JSON.parse(raw);
        } catch (e) {
            parseError = e;
        }
    }
    return Object.freeze({ raw, value, parseError });
}

// A destringifyArgs record -> the leaf array.  A JSON string delivers what it
// decodes to, the value isLeafBatch judged: a leaf array fans out and a leaf
// object is that one leaf.  Only a string leaf is a mega-leaf, and says so.
function leavesFrom({ value, parseError }, warn) {
    if (Array.isArray(value)) return value;
    if (parseError !== null) {
        warn("normalizeLeaves: args arrived as a non-JSON string; treating the "
            + "whole string as ONE mega-leaf — per-leaf fan-out is DEGRADED. "
            + "JSON.parse error: " + parseError.message);
    } else if (typeof value === "string") {
        warn("normalizeLeaves: args arrived as a JSON string that decoded to a "
            + "string; treating that string as ONE mega-leaf — per-leaf "
            + "fan-out is DEGRADED.");
    }
    return value ? [value] : [];
}

// ---------------------------------------------------------------------------
// batchArgs — the args envelope {leaves, reify_bin} (task #9772)
//
// The operator, never an agent, names the reify binary α probes with: binary
// trust is SHA identity (#8649), and this script cannot read files or env
// (PRD §3 M4), so args is the only channel.  A non-array object (or a JSON
// string of one) owning an envelope key is an envelope; anything else must
// itself be a leaf batch, by the same isLeafBatch rule as an envelope's
// leaves, or it is refused (task #9946).  The rule judges a JSON string by its
// decoded value, so "null" is refused like null (task #10063), and the batch
// that runs is that same decoded value (task #10188).  Operator contract:
// .claude/skills/prd/project.md, "Choosing the reify binary".
// ---------------------------------------------------------------------------

const BATCH_ENVELOPE_KEYS = ["leaves", "reify_bin"];

function batchEnvelope(value) {
    const isObject = value !== null && typeof value === "object" && !Array.isArray(value);
    return isObject && BATCH_ENVELOPE_KEYS.some(
        key => Object.prototype.hasOwnProperty.call(value, key)) ? value : null;
}

// The leaf batch rule, for the top-level args and an envelope's leaves alike:
// an array (an explicit [] is the only empty batch), one leaf object, or a
// non-blank string.  Anything else, a blank template slot rendered as ""
// included, would become a vacuous zero-leaf PASS or a leaf made of a bare
// scalar.  It is applied to the decoded value: a JSON string is held to what it
// encodes (task #10063).
function isLeafBatch(leaves) {
    return (leaves !== null && typeof leaves === "object")
        || (typeof leaves === "string" && leaves.trim() !== "");
}

// How a refusal names an offending value: its JSON text, except that a
// non-finite number, which JSON would spell null, keeps its own name.
function renderValue(value) {
    return typeof value === "number" && !Number.isFinite(value)
        ? String(value)
        : JSON.stringify(value);
}

// Names the args as given and, when a JSON string was decoded, the value that
// was actually judged.
function leafBatchRefusal(subject, { raw, value, parseError }) {
    if (isLeafBatch(value)) return null;
    const decoding = typeof raw === "string" && parseError === null
        ? `, which decodes to ${renderValue(value)}`
        : "";
    return `${subject} must be the leaf array, one leaf object, a non-blank string, `
        + `or the JSON string of one of these; got ${renderValue(raw)}${decoding}`;
}

// The invariant a malformed envelope breaks, or null.  A malformed envelope is
// an invocation error, so it throws before any agent is paid rather than
// returning a verdict that would read as a premise falsification.  Whether the
// binary exists is α's to report (a launch HARNESS_ERROR); this script cannot
// stat it.
function envelopeRefusal(envelope) {
    const unknown = Object.keys(envelope).filter(key => !BATCH_ENVELOPE_KEYS.includes(key));
    if (unknown.length > 0) {
        return `the envelope accepts only ${BATCH_ENVELOPE_KEYS.join(", ")}; `
            + `unknown key(s): ${JSON.stringify(unknown)}`;
    }
    const leavesRefusal = leafBatchRefusal("leaves", destringifyArgs(envelope.leaves));
    if (leavesRefusal !== null) return leavesRefusal;
    const bin = envelope.reify_bin;
    if (bin != null && !(typeof bin === "string" && bin.startsWith("/"))) {
        return "reify_bin must be the absolute path of the reify binary α probes with; "
            + `got ${renderValue(bin)}`;
    }
    return null;
}

function batchArgs(rawArgs, warn) {
    const destringified = destringifyArgs(rawArgs);
    const envelope = batchEnvelope(destringified.value);
    const refusal = envelope === null
        ? leafBatchRefusal("args", destringified)
        : envelopeRefusal(envelope);
    if (refusal !== null) throw new Error(`prd-decompose-verify args: ${refusal}`);
    if (envelope === null) {
        return { leaves: leavesFrom(destringified, warn), reifyBin: null };
    }
    return { leaves: normalizeLeaves(envelope.leaves, warn), reifyBin: envelope.reify_bin ?? null };
}

function shellQuote(s) {
    return "'" + s.replaceAll("'", "'\\''") + "'";
}

// The one home of the α command line the Prover and Adversary are told to run.
const ALPHA_RUNNER = "python3 scripts/prd-capability-check.py --json";

function alphaInvocation(reifyBin) {
    return reifyBin === null ? ALPHA_RUNNER : `REIFY_BIN=${shellQuote(reifyBin)} ${ALPHA_RUNNER}`;
}

// ---------------------------------------------------------------------------
// leafLabelFor — a leaf's display label (task #7369)
//
// SPOT: the single definition of "what a leaf is called for display purposes".
// The per-leaf pipeline labels each leaf it runs, and the aggregate input's
// `leaves` carries every submitted leaf's label, so `pdv aggregate` names a
// leaf the pipeline dropped by the same label it would have had.
// ---------------------------------------------------------------------------

function leafLabelFor(leaf, idx) {
    if (leaf == null) return `leaf-${idx}`;
    return typeof leaf === "string" ? leaf
        : (leaf.signal || leaf.text || `leaf-${idx}`);
}

// ---------------------------------------------------------------------------
// Stage 3's outcome for one leaf: {leafResult, report} (PRD D6, D7)
//
// leafResult is exactly one element of `pdv aggregate`'s leaf_results; report
// is that leaf's evidence.  This script holds the report and sends only the
// leafResult, so no report can enter the aggregate input.  The two reports
// written here state a condition only this script observes: an Enumerator
// that returned nothing, and a Synthesize agent that returned nothing.
// ---------------------------------------------------------------------------

function unenumeratedOutcome(label) {
    return {
        leafResult: { label, status: LEAF_RESULT_STATUS.UNENUMERATED },
        report: `${label} — Enumerator returned zero premises; NO probe `
            + `was executed for this leaf. This is NOT a verified pass.`,
    };
}

// The Synthesize agent's relayed BatchVerdict, or null when it died.  Only the
// six counter keys pass on; `pdv aggregate` defaults the optional lists.
function synthesizedOutcome(label, synthesized) {
    if (!synthesized) {
        const reason = "synthesize agent returned null";
        return {
            leafResult: { label, status: LEAF_RESULT_STATUS.SYNTHESIZE_FAILED, reason },
            report: `${reason} for leaf: ${label}`,
        };
    }
    const { blocks, blocking, executed, total, malformed, fixture_absent } = synthesized;
    return {
        leafResult: {
            label,
            status: LEAF_RESULT_STATUS.SYNTHESIZED,
            verdict: { blocks, blocking, executed, total, malformed, fixture_absent },
        },
        report: synthesized.report,
    };
}

// ---------------------------------------------------------------------------
// The Aggregate relay (PRD D6, §5.4)
// ---------------------------------------------------------------------------

// The line the payload follows in the Aggregate prompt; a blank line ends it.
const AGGREGATE_PAYLOAD_LINE = "AGGREGATE INPUT JSON:";
const AGGREGATE_RELAY_FAILED = "<aggregate-relay-failed>";

function aggregatePrompt(aggregateInput) {
    return `You are the Aggregate step for γ decompose-phase verification.

Your task: run the deterministic aggregation harness over the per-leaf results
and return the batch verdict it prints.

${AGGREGATE_PAYLOAD_LINE}
${JSON.stringify(aggregateInput, null, 2)}

Steps (use your own shell/file tools):
1. Write the AGGREGATE INPUT JSON above to a temp file, e.g.:
     /tmp/pdv_aggregate.json
2. Run: python3 scripts/prd-decompose-verify.py aggregate /tmp/pdv_aggregate.json
   Capture stdout VERBATIM.
3. On exit 0 or 1, parse the stdout as JSON — it is the batch verdict
     {disposition, blocks, blocking, summary, leaf_dispositions, leaves_total,
      leaves_probed, leaves_unenumerated, leaves_not_verified,
      unenumerated_leaves, not_verified_leaves, malformed_records,
      fixture_absent_records}
   and return that object VERBATIM.  Exit 1 means the batch blocks; its
   stdout is still the answer to relay.  Do NOT recompute, reorder, summarize
   or drop anything: the harness is the adjudicator and you are relaying its
   answer.  disposition is one of ${BATCH_DISPOSITIONS.join(" / ")}, and each
   leaf_dispositions[].disposition one of ${LEAF_DISPOSITIONS.join(" / ")}.

If the command exits with any other code, or stdout is not valid JSON, return:
  {disposition: "${BATCH_DISPOSITION.BLOCKS}", blocks: true,
   blocking: ["${AGGREGATE_RELAY_FAILED}"],
   summary: "γ BLOCKS — the Aggregate relay failed: exit <exit code>: <stderr VERBATIM>",
   leaf_dispositions: [], leaves_total: ${aggregateInput.leaves.length}, leaves_probed: 0,
   leaves_unenumerated: 0, leaves_not_verified: 0, unenumerated_leaves: [],
   not_verified_leaves: [], malformed_records: 0, fixture_absent_records: 0}`;
}

// The one fail-closed verdict, shaped as pdv's WorkflowVerdict: the Aggregate
// relay died or mis-copied a row, so none of its dispositions can be trusted.
// blocking names the failure; leaves_total is the submitted batch size, a
// fact; no other counter is invented.
function relayFailedVerdict(reason, leavesTotal) {
    return {
        disposition: BATCH_DISPOSITION.BLOCKS,
        blocks: true,
        blocking: [AGGREGATE_RELAY_FAILED],
        summary: `γ BLOCKS — the Aggregate relay ${reason}; no leaf disposition `
            + `can be trusted, so the batch blocks`,
        leaf_dispositions: [],
        leaves_total: leavesTotal,
        leaves_probed: 0,
        leaves_unenumerated: 0,
        leaves_not_verified: 0,
        unenumerated_leaves: [],
        not_verified_leaves: [],
        malformed_records: 0,
        fixture_absent_records: 0,
    };
}

// Why the relayed rows cannot be zipped onto the held outcomes, or null.  Row i
// must be the disposition of held result i: same label, and a report_kind that
// is that result's status.  Anything else would attach one leaf's report to
// another leaf's disposition.
function rowMisalignment(rows, held) {
    if (!Array.isArray(rows)) return `leaf_dispositions is ${renderValue(rows)}`;
    if (rows.length !== held.length) {
        return `${rows.length} row(s) for ${held.length} held leaf result(s)`;
    }
    const idx = rows.findIndex((row, i) => row.label !== held[i].leafResult.label
        || row.report_kind !== held[i].leafResult.status);
    return idx === -1 ? null
        : `row ${idx} is ${renderValue(rows[idx].label)} (${rows[idx].report_kind}), `
            + `the held result is ${renderValue(held[idx].leafResult.label)} `
            + `(${held[idx].leafResult.status})`;
}

// The relayed verdict when its rows line up with the held outcomes, else the
// fail-closed one.
function alignedVerdict(relayed, held, leavesTotal) {
    if (!relayed) return relayFailedVerdict("returned nothing", leavesTotal);
    const misalignment = rowMisalignment(relayed.leaf_dispositions, held);
    if (misalignment === null) return relayed;
    return relayFailedVerdict(
        `returned leaf dispositions misaligned with the held leaf results: `
            + `${misalignment}; relayed summary: ${relayed.summary}`,
        leavesTotal);
}

// Run the Aggregate agent and return the verdict to trust.  agent() throws
// once a turn budget is spent, so a throw is a relay failure too: it blocks
// rather than rejecting the whole workflow.
async function relayedVerdict(aggregateInput, held) {
    const leavesTotal = aggregateInput.leaves.length;
    let relayed;
    try {
        relayed = await agent( // eslint-disable-line no-undef
            aggregatePrompt(aggregateInput),
            { label: "aggregate", phase: "Aggregate", schema: AGGREGATE_SCHEMA, model: "haiku", effort: "low" }
        );
    } catch (e) {
        return relayFailedVerdict(`threw: ${e?.message ?? String(e)}`, leavesTotal);
    }
    return alignedVerdict(relayed, held, leavesTotal);
}

// The workflow's return: the verdict less its rows, plus each row as a
// leaf_verdicts element with its leaf's own report zipped back (§5.4).
function workflowReturn(verdict, held) {
    const { leaf_dispositions, ...batch } = verdict;
    const leaf_verdicts = leaf_dispositions.map(({ label, report_kind, ...rest }, idx) =>
        ({ leafLabel: label, report: held[idx].report, ...rest }));
    return { ...batch, leaf_verdicts };
}

// ---------------------------------------------------------------------------
// Main workflow body
//
// The Workflow harness wraps this script body in an async function and takes
// the aggregate verdict from its top-level `return` (every Workflow doc example
// ends `return {...}`). A top-level `return` IS required here — it is how the
// harness receives the result.
//
// IMPORTANT: raw `node --check <file>` and `await import(<file>)` both reject
// the top-level `return` with SyntaxError: Illegal return statement (valid ESM
// has no top-level `return`). Syntax and runtime validation must use the wrapped
// form: strip `export const meta` → `const meta`, wrap the body in an
// `async function __wf() { ... }`, then node --check / AsyncFunction that.
// ---------------------------------------------------------------------------

const _wfResult = await (async function runWorkflow() {

    // `args` is injected by the Workflow harness. Normalize defensively: args
    // has been observed arriving JSON-stringified (task #4960 mega-leaf trap).
    const { leaves, reifyBin } = batchArgs(args, log); // eslint-disable-line no-undef
    const alphaCommand = alphaInvocation(reifyBin);

    // A zero-leaf batch runs no per-leaf role; the Aggregate relay alone
    // answers it, so its verdict comes from where every batch's does.
    log(`γ verification: ${leaves.length} leaf(ves)`); // eslint-disable-line no-undef

    // Every role pins its own model. Left unpinned, an agent() call inherits the
    // main-loop model and session effort, so a /prd decompose driven from a Fable
    // window ran all four per-leaf roles on Fable — 8 leaves × 4 roles = 41.7M
    // tokens on 2026-08-26, of which the Adversary alone was 24.4M.
    // Enumerate/Prove are bounded (read one leaf; shell the α runner), and
    // Synthesize and Aggregate just shell the deterministic harness. The
    // Adversary is the one role held at the top tier: it is the
    // adversarial-verify stage, and a downgraded adversary is how a
    // verification gate goes quietly vacuous while still reporting PASS.

    // ── per-leaf pipeline: Enumerate → (Prove ‖ Adversary) → Synthesize ──────

    // Stage 3 logs each leaf's status as it settles.
    const loggedOutcome = (idx, outcome) => {
        log(`[${idx}] ${outcome.leafResult.label}: ${outcome.leafResult.status}`); // eslint-disable-line no-undef
        return outcome;
    };

    const outcomes = await pipeline( // eslint-disable-line no-undef
        leaves,

        // Stage 1: Enumerator — extract premises from leaf signal
        async (leaf, originalLeaf, idx) => {
            const leafLabel = leafLabelFor(leaf, idx);

            const enumerated = await agent( // eslint-disable-line no-undef
                `You are the Enumerator for γ decompose-phase verification (PRD §11 γ).

Your task: given the following decompose leaf signal, extract every premise it
asserts as a structured list.

LEAF SIGNAL:
${JSON.stringify(leaf, null, 2)}

Instructions:
1. Read the leaf signal carefully.
2. For each factual claim or behavioral assertion, create one premise record.
3. Enforce the NEGATIVE-ASSERTION MANDATE: for any "X is rejected" or "X should
   fail" assertion, use assertion_kind="rejection".  Bind ALWAYS sets
   match.exit_code=1 for a rejection, whether or not the premise writes it,
   and refuses a premise that writes any other exit_code.  Add
   match.stderr_contains naming the diagnostic, to pin WHICH rejection fires.
   DO NOT use observation="absent" for rejection premises — that would silently
   pass the 4575 silent-accept bug.
4. assertion_kind values, and the match keys each accepts.  The closed list is
   ${ASSERTION_KINDS.join(", ")}.  Bind refuses any
   match key the kind does not consult: a misspelt key would otherwise be
   silently ignored, leaving the probe asserting nothing.
   - "rejection": compiler must reject — e.g. type mismatches.  Bind sets
                  exit_code 1 (step 3); optional stderr_contains /
                  stdout_contains.
   - "parses":    tree-sitter parses the fixture without errors.  match must
                  be {}.
   - "resolves":  reify check passes.  Bind sets exit_code 0 whether or not
                  the premise says so, and refuses any other exit_code.
                  Optional stderr_contains / stdout_contains.
   - "produces":  reify eval exits non-zero with this signature in stderr.
                  match.stderr_contains is the signature, and it is the only
                  key.  Bind refuses a produces premise without one: it could
                  never pass.
   - "ir":        reify eval exits 0 (clean, no error) — observation=absent.
                  Optional stderr_contains only.
                  This proves ONLY "eval exits 0, clean".  It CANNOT see what
                  was printed: the ir arm answers on exit 0 without reading the
                  match dict at all.
   - "value":     reify eval exits 0 AND the value it printed satisfies a
                  numeric constraint.  Any premise asserting the printed value
                  is finite / nonzero / in range / equals X must use "value",
                  NOT "ir" — bound as "ir" such a premise asserts only that
                  eval did not crash, and passes on a fixture that printed 0 or
                  undef.
                  A "value" premise's match must be:
                    {"stdout_value": {"pattern": "<regex with >=1 capture
                      group>", "group": <int|str, optional, default 1>,
                      "min": <number>, "max": <number>, "finite": <bool>}}
                  with AT LEAST ONE of min/max/finite — a pattern alone asserts
                  nothing about the value and is rejected at bind time.  The
                  pattern must match what reify eval actually prints
                  ("Structure.field = <value> [unit]"): a pattern that locates
                  nothing is UNPROVABLE, not a failure, because a mis-aimed
                  probe is indistinguishable from an absent capability.
5. Each premise needs a non-empty fixture path (repo-relative); bind refuses
   an empty one.  If the leaf doesn't specify one, you may need to reference an
   existing fixture in tests/prd-gate/fixtures/ or note that a new fixture is
   needed.
6. Return ONLY premises you are confident about. An empty list is valid.

Return a JSON object {premises: [...]} matching the schema.`,
                { label: `enumerate:${idx}`, phase: "Enumerate", schema: PREMISES_SCHEMA, model: "sonnet" }
            );

            return { leaf, leafLabel, enumerated, idx };
        },

        // Stage 2: Prover ‖ Adversary (concurrent)
        // Premises are passed INLINE as JSON. Each agent uses its own tools
        // to write temp files and shell out — no tmp_file/shell globals needed.
        async ({ leaf, leafLabel, enumerated, idx }) => {
            if (!enumerated || !enumerated.premises || enumerated.premises.length === 0) {
                // Carry the reason forward. Without this marker stage 3 cannot tell
                // "nothing was asserted" from "everything asserted held", because
                // synthesizing an empty record set is vacuously non-blocking.
                log(`[${idx}] UNENUMERATED — Enumerator returned zero premises for leaf: ${leafLabel}. ` // eslint-disable-line no-undef
                    + `NO probe will run and this leaf is NOT verified.`);
                return { leaf, leafLabel, idx, prover: [], adversary: [], unenumerated: true };
            }

            const premisesJson = JSON.stringify(enumerated, null, 2);

            const [proverOut, adversaryOut] = await parallel([ // eslint-disable-line no-undef
                // Prover: write premises to temp file, bind, run α, return records
                async () => agent( // eslint-disable-line no-undef
                    `You are the Prover for γ decompose-phase verification.

Your task: bind the enumerated premises to a probe-set and run it through the α
probe runner, then return the result records.

LEAF: ${leafLabel}
PREMISES JSON:
${premisesJson}

Steps (use your own shell/file tools):
1. Write the PREMISES JSON above to a temp file, e.g.:
     echo '<premises_json>' > /tmp/pdv_premises_${idx}.json
2. Run: python3 scripts/prd-decompose-verify.py bind /tmp/pdv_premises_${idx}.json
   Capture stdout (the probe-set JSON). If exit code != 0, return a HARNESS_ERROR record.
3. Write the probe-set JSON to another temp file, e.g.:
     /tmp/pdv_probeset_${idx}.json
4. Run: ${alphaCommand} /tmp/pdv_probeset_${idx}.json
   Capture the full stdout JSON. Parse the "results" array from it.
5. Return {prover: [result_records...], adversary: []}.

${RECORD_SHAPE_RULES}
Pass through α's captured command/exit_code/stdout/stderr VERBATIM — do not
reconstruct, re-quote or summarize them.

If any step fails, return a single HARNESS_ERROR result record (this record is
EXEMPT from the evidence rule above and DOES block — it is how "I could not run
anything at all" reaches the caller):
  {capability: "${leafLabel}", probe_kind: "check", verdict: "HARNESS_ERROR",
   command: [], exit_code: -1, fixture_present: null, stdout: "",
   stderr: "<as RECORD SHAPE above says>"}`,
                    { label: `prove:${idx}`, phase: "Prove", schema: RESULTS_SCHEMA, model: "sonnet", effort: "medium" }
                ),

                // Adversary: independent lens
                async () => agent( // eslint-disable-line no-undef
                    `You are the Adversary for γ decompose-phase verification.

Your task: independently examine the leaf signal and hunt for premises that the
Prover may have missed, or attempt to FALSIFY the enumerated premises.

LEAF SIGNAL:
${JSON.stringify(leaf, null, 2)}

ENUMERATED PREMISES (what the Prover checked):
${premisesJson}

Instructions:
1. Are there any premises NOT listed above that should hold? If so, bind them
   to probes and run them using your own tools, with exactly:
     ${alphaCommand} <your probe-set file>
2. Are any of the enumerated premises stated with the WRONG polarity (e.g., a
   rejection premise bound to observation="absent" instead of "present")?
   Flag these as FAIL records.
3. Return any additional result records as the "adversary" field.
4. You can only ADD blocking signals — if you find nothing new, return empty
   adversary list.

${RECORD_SHAPE_RULES}
Report only what you probed, with α's captured output verbatim.

Return JSON: {prover: [], adversary: [result_records...]}`,
                    { label: `adversary:${idx}`, phase: "Adversary", schema: RESULTS_SCHEMA, model: "opus", effort: "xhigh" }
                ),
            ]);

            const proverRecords = (proverOut && proverOut.prover) ? proverOut.prover : [];
            const adversaryRecords = (adversaryOut && adversaryOut.adversary) ? adversaryOut.adversary : [];

            return { leaf, leafLabel, idx, prover: proverRecords, adversary: adversaryRecords };
        },

        // Stage 3: Synthesize — agent receives combined records inline, runs
        // deterministic harness, returns BatchVerdict via VERDICT_SCHEMA.
        // Returns {leafResult, report}: the leaf's typed result and its report.
        async ({ leafLabel, idx, prover, adversary, unenumerated }) => {
            // A leaf whose Enumerator produced nothing was never probed. Do NOT
            // pay a Synthesize agent to adjudicate an empty record set: α over {}
            // is vacuously non-blocking, so the call could only ever come back
            // clean — which is precisely how "nothing ran" gets laundered into
            // "nothing failed". Short-circuit with an explicit status.
            if (unenumerated) return loggedOutcome(idx, unenumeratedOutcome(leafLabel));

            const resultsJson = JSON.stringify({ prover, adversary }, null, 2);

            const synthesized = await agent( // eslint-disable-line no-undef
                `You are the Synthesize step for γ decompose-phase verification.

Your task: run the deterministic synthesis harness and return the BatchVerdict.

LEAF: ${leafLabel}
COMBINED RESULTS JSON:
${resultsJson}

Steps (use your own shell/file tools):
1. Write the COMBINED RESULTS JSON above to a temp file, e.g.:
     /tmp/pdv_results_${idx}.json
2. Run: python3 scripts/prd-decompose-verify.py synthesize /tmp/pdv_results_${idx}.json
   Capture stdout VERBATIM.
3. Parse the stdout as JSON — it is a BatchVerdict object
     {blocks, blocking, report, malformed, fixture_absent, executed, total}.
4. Return that object VERBATIM, including malformed, fixture_absent, executed
   and total. Do NOT summarize or alter the report field, do NOT drop fields you
   do not recognize, and do NOT recompute \`blocks\` yourself — the harness is
   the adjudicator and you are relaying its answer.

NOTE: exit code 0 from the harness does NOT mean "verified". Malformed and
fixture-absent records do not block, so a batch can exit 0 having probed
nothing. Relay executed/total unchanged so the caller can tell the difference.

If the command fails or stdout is not valid JSON, return (executed/total are
REQUIRED by the schema — report 0/0, because nothing was adjudicated):
  {blocks: true, blocking: ["${leafLabel}"], report: "<error from synthesize>",
   malformed: [], fixture_absent: [], executed: 0, total: 0}`,
                { label: `synthesize:${idx}`, phase: "Synthesize", schema: VERDICT_SCHEMA, model: "haiku", effort: "medium" }
            );

            // A null verdict means the agent died or returned nothing: the
            // leaf's status says so, and pdv aggregate blocks it with nothing
            // executed.
            return loggedOutcome(idx, synthesizedOutcome(leafLabel, synthesized));
        },
    );

    // ── Aggregate: pdv aggregate decides; this script relays ─────────────────

    // The pipeline's null at a leaf's index is the dropped-leaf marker.
    const held = outcomes.filter(Boolean);
    const aggregateInput = {
        leaves: leaves.map((leaf, idx) => ({ label: leafLabelFor(leaf, idx) })),
        leaf_results: outcomes.map(outcome => (outcome ? outcome.leafResult : null)),
    };
    const verdict = await relayedVerdict(aggregateInput, held);

    for (const row of verdict.leaf_dispositions) {
        log(`${row.label}: ${row.disposition}` // eslint-disable-line no-undef
            + (row.blocking.length > 0 ? ` — ${row.blocking.join(", ")}` : ""));
    }
    log(verdict.summary); // eslint-disable-line no-undef

    return workflowReturn(verdict, held);

})();
return _wfResult;
