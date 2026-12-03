//! Locating the real fault inside a tree-sitter `ERROR` node, and the module-level backstop
//! that makes sure every CST fault is reported.
//!
//! INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), task #5392.
//! tree-sitter recovery answers "something below here is broken" with a single `ERROR` node
//! whose span is the whole collapsed construct — often several sibling declarations. A
//! diagnostic built from that node names a blob, not a defect: it spans text the author did
//! not write wrong, and its position lands on a line that is merely downstream of the break.
//!
//! Most of this module turns one such node into the facts a diagnostic needs, and words no
//! message:
//!
//! - [`is_faulty`] — the one test for "this node carries a CST fault".
//! - [`faults_strictly_inside`] — the INNERMOST fault nodes in the subtree, in source order,
//!   so the report is anchored to the narrow break rather than the enclosing blob.
//! - [`LetAnchor`] / [`collect_let_anchors`] — every `let` keyword in the subtree, each
//!   classified as a function-body binding (the only kind the grammar requires a `;` after) by
//!   brace scope rather than by a latched "an `fn` appeared earlier" flag.
//! - [`last_let_anchor_before`] — the nearest preceding anchor for a given fault, by binary
//!   search over that source-ordered table.
//! - [`MAX_DIAGNOSTICS`] — the per-`ERROR`-node budget those reports are spent against.
//! - [`first_error_or_missing_descendant`] — the first fault in a subtree, where every
//!   narrowed single-fault report is located.
//! - [`node_ids`] — the id set behind the walks' O(1) test for a `skipped` child.
//!
//! The exception is [`fault_backstop`], INV-SF-7's safety half at module level: one error for
//! each faulty top-level unit that no emitted error touches, so a CST fault never parses
//! silently. It is the one place here that words a diagnostic, and it words it by the unit's
//! kind alone (`syntax error in <kind>`): no source excerpt, and no claim about the cause.
//!
//! Everything here takes a bare `tree_sitter::Node` (and, for the backstop, the errors
//! already emitted) and reads no lowering state. The policy that consumes the `ERROR`-node
//! facts, meaning which fault earns which message and how the budget is spent, stays with
//! `Lowering::diagnose_error_node`.

use std::collections::HashSet;

use reify_ast::ParseError;
use reify_core::SourceSpan;

/// Upper bound on diagnostics from a single `ERROR` node, so a badly broken file cannot bury
/// its first real error under recovery noise. Truncation is always announced — never silent.
///
/// Spent by [`Lowering::diagnose_error_node`](super::Lowering::diagnose_error_node), which
/// gives located reports first claim on it. Kept `pub(super)`, the narrowest scope both users
/// share; the integration corpus in `tests/harness_syntax/fn_body_separator_ambiguity_tests.rs`
/// still mirrors the value, because `ts_parser` is a private module of this crate and an
/// integration test can name nothing inside it.
pub(super) const MAX_DIAGNOSTICS: usize = 8;

/// Does `node` carry a CST fault: is it an `ERROR` or `MISSING` node, or does one lie below it?
///
/// `has_error()` alone is not this test. A lexer `ERROR` leaf has error cost 0, so its
/// `has_error()` is false (measured on `structure S {}\n$\n`, where the `$` is such a leaf).
pub(super) fn is_faulty(node: tree_sitter::Node<'_>) -> bool {
    node.has_error() || node.is_error() || node.is_missing()
}

/// Collect every INNERMOST fault (`ERROR` / `MISSING`) node strictly inside `node`'s subtree,
/// in source order.
///
/// INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), task #5392:
/// tree-sitter's recovery routinely collapses several independently-broken declarations into a
/// SINGLE enclosing `ERROR` node. Measured on two sibling fns that each omit their `;`, the
/// whole file becomes one `(ERROR [0,0]-[7,1])` whose second declaration — keyword, params,
/// its own `let`, and its own fault — is nested one level deeper inside an
/// `(ERROR [51..91])`. One collapsed node is therefore not one fault, and reporting only the
/// outermost leaves the later declaration's break entirely undiagnosed.
///
/// "Innermost" is what makes the result usable: an enclosing `ERROR`'s span is precisely the
/// whole-declaration blob position these diagnostics exist to get away from, so a fault is
/// recorded only once the walk can descend no further. Equivalently, the walk descends
/// wherever `has_error()` reports something broken below — INCLUDING through fault nodes,
/// since recovery debris can contain an entire further declaration — and records a fault only
/// at the point of no further descent. Clean subtrees are pruned in O(1) by the same
/// `has_error()` test, so the cost is proportional to the broken part of the tree.
///
/// Descending through a fault node is speculative, because `has_error()` is true for a fault
/// node itself and says nothing about its children: recovery routinely produces an `ERROR`
/// whose children are all well-formed recovered tokens (measured on
/// `structure S {\n  let a = 1 1\n}`, which yields
/// `(ERROR [1,12]-[1,13] (number_literal [1,12]-[1,13]))`). "Innermost" must therefore be
/// decided on the way BACK UP: a fault node below which the walk found nothing broken is
/// itself the innermost fault and is recorded then. Testing `is_error()` only at the point of
/// no further descent would skip every such node, and where it was the ONLY fault the caller
/// would fall back to the whole enclosing node — reinstating the blob span.
///
/// Iterative, matching the tree-walk pattern used elsewhere in this file: recursion here would
/// be bounded only by CST depth.
///
/// `skipped` holds direct children of `node` whose faults are reported elsewhere (a
/// declaration the lowering dispatched): the walk neither enters nor records them.
///
/// Returns an empty vector when no fault exists strictly below `node` outside `skipped` —
/// including the common case where `node` is itself an `ERROR` leaf.
pub(super) fn faults_strictly_inside<'t>(
    node: tree_sitter::Node<'t>,
    skipped: &[tree_sitter::Node<'t>],
) -> Vec<tree_sitter::Node<'t>> {
    let mut out = Vec::new();
    let skipped_ids = node_ids(skipped);
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return out;
    }
    // The cursor's depth below `node`, kept by hand (see [`at_skipped_child`]).
    let mut depth: usize = 1;
    // Fault nodes the walk has descended INTO, each paired with `out.len()` at that moment.
    // On the ascent an unchanged length proves nothing broken lies below, making the node
    // itself innermost. Depth-bounded, and only fault nodes are ever pushed.
    let mut descended_faults: Vec<(tree_sitter::Node<'t>, usize)> = Vec::new();
    loop {
        let cur = cursor.node();
        // A skipped child is treated like a clean subtree: not entered, not recorded.
        let skip = at_skipped_child(depth, cur, &skipped_ids);
        let cur_is_fault = !skip && (cur.is_error() || cur.is_missing());
        if !skip && cur.has_error() && cursor.goto_first_child() {
            depth += 1;
            // Something MAY be broken deeper down — keep narrowing.
            if cur_is_fault {
                descended_faults.push((cur, out.len()));
            }
            continue;
        }
        if cur_is_fault {
            out.push(cur); // innermost: no children to descend into
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
            depth -= 1;
            let parent = cursor.node();
            if let Some(&(fault, mark)) = descended_faults.last()
                && fault == parent
            {
                descended_faults.pop();
                if out.len() == mark {
                    // Descended into a fault and found nothing broken below it: this node
                    // IS the innermost fault. Source order holds — every entry recorded
                    // after `mark` would have come from inside it, and there are none.
                    out.push(parent);
                }
            }
            if parent == node {
                return out;
            }
        }
    }
}

/// Walk `node`'s descendants depth-first and return the first node whose
/// `is_error()` or `is_missing()` is true, pruning subtrees where
/// `has_error()` is false for O(1) early-out on clean branches.
///
/// Uses an iterative `TreeCursor` pre-order walk (goto_first_child /
/// goto_next_sibling / goto_parent) rather than recursion, so deeply-nested
/// type-arg trees cannot cause a stack overflow — matching the iterative
/// tree-walk pattern used elsewhere in this file.
///
/// Uses the same `is_error() || is_missing()` predicate as the test-only
/// `count_errors` helper (`ts_parser::tests`) and the production guards
/// in struct/connect lowering — keeping the predicate shape canonical.
///
/// Returns `None` only when the subtree contains no ERROR or MISSING node.
/// For a node whose `has_error()` holds this cannot happen, so callers treat
/// `None` as a purely defensive fallback and anchor at the node itself.
pub(super) fn first_error_or_missing_descendant(
    node: tree_sitter::Node<'_>,
) -> Option<tree_sitter::Node<'_>> {
    if node.is_error() || node.is_missing() {
        return Some(node);
    }
    if !node.has_error() {
        return None; // O(1) prune — no error anywhere in this subtree
    }
    // Iterative pre-order DFS: descend into subtrees that contain an error,
    // skip clean subtrees in O(1), and terminate when we ascend back to `node`.
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return None; // defensive: has_error() true but node has no children
    }
    loop {
        let cur = cursor.node();
        if cur.is_error() || cur.is_missing() {
            return Some(cur);
        }
        // Descend only into subtrees that contain an error (O(1) per node).
        if cur.has_error() && cursor.goto_first_child() {
            continue;
        }
        // No error in this subtree (or no children); advance to next sibling,
        // ascending as needed until we find one or return to the starting node.
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() || cursor.node() == node {
                return None;
            }
        }
    }
}

/// One anonymous `let` keyword found inside an `ERROR` subtree, with the two facts a
/// separator diagnostic needs about it.
///
/// INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), task #5392.
#[derive(Clone, Copy)]
pub(super) struct LetAnchor {
    /// Byte offset of the `let` keyword — the span start of the diagnostic it anchors.
    pub(super) start_byte: usize,
    /// Row of the `let` keyword. A missing `;` fuses two LINES, so a fault on the same row as
    /// its `let` is not a separator omission (see [`Lowering::diagnose_error_node`]).
    pub(super) row: usize,
    /// Is this `let` a FUNCTION-BODY binding — the only kind the grammar requires a `;` after?
    ///
    /// A structure/module member `let` is newline-separated and takes no `;`, so anchoring
    /// "missing ';' after `let` binding in function body" to one would advise an edit the
    /// grammar rejects, about a construct that is not a function body. Recovery flattens both
    /// kinds to bare tokens under an `ERROR`, so the classification is: parent kind when the
    /// binding survived intact, otherwise whether this `let` sits inside the still-open braces
    /// of a preceding `fn` keyword within the same debris — see [`collect_let_anchors`], which
    /// tracks that scope rather than latching a "an `fn` appeared somewhere earlier" flag.
    pub(super) in_fn_body: bool,
}

/// Collect every anonymous `let` keyword inside `node`'s subtree, in source order, each
/// classified by [`LetAnchor::in_fn_body`].
///
/// INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), task #5392.
/// When a missing `;` makes tree-sitter fuse a `let` RHS with the following statement, the
/// recovered fault node sits on the ABSORBED line — one row after the line that actually
/// needs editing. The `let` keyword is the absorbing line's anchor, so it, not the fault, is
/// what a diagnostic must point at.
///
/// Collected ONCE per `ERROR` node rather than re-walked per fault. The subtree cannot be
/// pruned by `has_error()` here (a `let` keyword usually sits in a perfectly clean part of the
/// debris), so a per-fault walk costs O(faults × nodes); on a badly broken file that is the
/// whole point of the bound, and `reify_syntax::parse` runs on the LSP's per-keystroke path
/// where a transiently malformed large file is the normal state. One pass, O(1) per node
/// including the `skipped` test (see [`at_skipped_child`]), plus a binary search per fault
/// (see [`Lowering::diagnose_error_node`]) makes it O(nodes + faults × log n).
///
/// The search is confined to `node`'s subtree minus `skipped` (direct children of `node`), so
/// an unrelated well-formed `let` elsewhere in the file, or inside a declaration the lowering
/// dispatched and reports itself, can never be blamed for a fault it does not enclose. A
/// skipped child is not entered, and its braces and `fn` keywords are not counted: it is a
/// complete reduced node, so leaving it out keeps the surrounding brace scope intact.
/// Pre-order DFS visits nodes in source order, so the result is sorted by `start_byte` and
/// binary-searchable.
///
/// The [`LetAnchor::in_fn_body`] fallback is BRACE-SCOPED, not latched. Recovery routinely
/// collapses a function AND the structure members that follow it into one `ERROR`; measured on
/// `structure T {\n  fn g() -> Int { let y = (1 }\n  let a = 3\n}`, tree-sitter emits a single
/// `ERROR` holding `fn … { let y … }` followed by the member `let a` as bare tokens. A
/// monotonic "an `fn` keyword was seen" flag classifies that member `let` as a function-body
/// binding, which is exactly the misclassification `in_fn_body` exists to prevent — and the
/// `fault.row > let.row` guard in [`Lowering::diagnose_error_node`] does not close it, because
/// a member `let` whose RHS ran onto the next line satisfies that too. So the walk tracks `{`
/// / `}` nesting and treats a `let` as a function-body binding only while the braces opened
/// after the most recent `fn` keyword are still open.
pub(super) fn collect_let_anchors<'t>(
    node: tree_sitter::Node<'t>,
    skipped: &[tree_sitter::Node<'t>],
) -> Vec<LetAnchor> {
    let mut out: Vec<LetAnchor> = Vec::new();
    let skipped_ids = node_ids(skipped);
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return out;
    }
    // The cursor's depth below `node`, kept by hand (see [`at_skipped_child`]).
    let mut depth: usize = 1;
    // Brace nesting relative to `node`, and the depth at which the most recent `fn` keyword
    // appeared. Together they answer "is this `let` inside a function body?" for a `let` whose
    // own binding node recovery destroyed: `fn_scope` is armed by an `fn` keyword and DISARMED
    // by the `}` that closes the body it opened, so a member `let` following a collapsed
    // function is not swept up by it.
    let mut brace_depth: usize = 0;
    let mut fn_scope: Option<usize> = None;
    loop {
        let cur = cursor.node();
        let skip = at_skipped_child(depth, cur, &skipped_ids);
        if !skip && !cur.is_named() {
            match cur.kind() {
                "fn" => fn_scope = Some(brace_depth),
                "{" => brace_depth += 1,
                "}" => {
                    // Saturating: an `ERROR` can begin mid-body, so the first `}` in the
                    // subtree may have no `{` to match.
                    brace_depth = brace_depth.saturating_sub(1);
                    if fn_scope.is_some_and(|d| brace_depth <= d) {
                        fn_scope = None;
                    }
                }
                "let" => {
                    let in_fn_body = match cur.parent().map(|p| p.kind()) {
                        // The binding survived recovery intact: its kind is decisive.
                        Some("fn_let_binding") => true,
                        Some("let_declaration") => false,
                        // Recovery debris — fall back to positional evidence. The `let` must be
                        // strictly INSIDE the braces opened after the `fn` keyword: a header so
                        // mangled that no `{` survived (`fn g(` followed by member `let`s) is
                        // not evidence of a function body.
                        _ => fn_scope.is_some_and(|d| brace_depth > d),
                    };
                    out.push(LetAnchor {
                        start_byte: cur.start_byte(),
                        row: cur.start_position().row,
                        in_fn_body,
                    });
                }
                _ => {}
            }
        }
        if !skip && cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() || cursor.node() == node {
                return out;
            }
            depth -= 1;
        }
    }
}

/// Is `node`, reached `depth` levels below the node a walk started from, one of the skipped
/// direct children whose ids are `skipped_ids`? O(1) per node.
///
/// `depth` is the walk's own counter, never `TreeCursor::depth`: in tree-sitter 0.24 that
/// re-counts the cursor's whole stack on every call, so asking it per node made a walk cost
/// O(nodes × depth) rather than O(nodes).
fn at_skipped_child(
    depth: usize,
    node: tree_sitter::Node<'_>,
    skipped_ids: &HashSet<usize>,
) -> bool {
    depth == 1 && skipped_ids.contains(&node.id())
}

/// The ids of `nodes`, for an O(1) membership test. Node ids are unique within one tree.
pub(super) fn node_ids(nodes: &[tree_sitter::Node<'_>]) -> HashSet<usize> {
    nodes.iter().map(tree_sitter::Node::id).collect()
}

/// The LAST anchor in `anchors` starting strictly before byte offset `before`, or `None`.
///
/// INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), task #5392.
/// `anchors` is in source order (see [`collect_let_anchors`]), so this is a binary search.
/// Deliberately returns the nearest preceding `let` WHATEVER its classification, leaving the
/// `in_fn_body` decision to the caller: skipping a non-fn `let` to blame an earlier fn one
/// would report a fault against a `let` that does not even enclose it.
pub(super) fn last_let_anchor_before(anchors: &[LetAnchor], before: usize) -> Option<LetAnchor> {
    let idx = anchors.partition_point(|a| a.start_byte < before);
    idx.checked_sub(1).map(|i| anchors[i])
}

/// The errors that make `errors` cover every CST fault under `root`: one for each faulty
/// unit that no element of `errors` touches, in source order.
///
/// INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), safety half: a
/// subtree with an ERROR or MISSING node lowers to an AST that no longer matches its source,
/// so it must never parse with no error. The lowering reports most faults itself, with a
/// precise message; this guarantees the property for the ones it does not, rather than
/// resting it on every lowering path remembering to check.
///
/// `debris` is the lowering's undispatched children of an `ERROR` root (empty otherwise).
/// The units are each faulty dispatched child of `root`; the faulty debris taken together,
/// since the root diagnosis reads it as one region against one budget; and `root` itself
/// when it faults and nothing else does (an unclosed body at end of input). At most one
/// error per unit, located at its first fault, worded only by its kind: no source excerpt.
pub(super) fn fault_backstop(
    root: tree_sitter::Node<'_>,
    debris: &[tree_sitter::Node<'_>],
    errors: &[ParseError],
) -> Vec<ParseError> {
    faulty_units(root, debris)
        .into_iter()
        .filter(|unit| !errors.iter().any(|e| touches(e.span, unit.region)))
        .map(|unit| {
            ParseError::new(
                format!("syntax error in {}", fault_context(unit.region.kind())),
                SourceSpan::new(
                    unit.anchor.start_byte() as u32,
                    unit.anchor.end_byte() as u32,
                ),
            )
        })
        .collect()
}

/// One region of the tree that some error must touch, and the fault to report if none does.
struct FaultUnit<'t> {
    region: tree_sitter::Node<'t>,
    anchor: tree_sitter::Node<'t>,
}

impl<'t> FaultUnit<'t> {
    fn located_in(region: tree_sitter::Node<'t>, fault_in: tree_sitter::Node<'t>) -> Self {
        let anchor = first_error_or_missing_descendant(fault_in).unwrap_or(fault_in);
        FaultUnit { region, anchor }
    }
}

/// The units of [`fault_backstop`], in source order of their first fault.
///
/// The faulty debris is one unit whose region is the whole `ERROR` root: the root diagnosis
/// spends one budget over it and dedupes across it, so any report it made covers every
/// debris fault, including those it declined once the budget was spent.
fn faulty_units<'t>(
    root: tree_sitter::Node<'t>,
    debris: &[tree_sitter::Node<'t>],
) -> Vec<FaultUnit<'t>> {
    let debris_ids = node_ids(debris);
    let mut cursor = root.walk();
    let mut units: Vec<_> = root
        .children(&mut cursor)
        .filter(|c| is_faulty(*c) && !debris_ids.contains(&c.id()))
        .map(|c| FaultUnit::located_in(c, c))
        .collect();
    if let Some(&first) = debris.iter().find(|d| is_faulty(**d)) {
        units.push(FaultUnit::located_in(root, first));
    } else if units.is_empty() && is_faulty(root) {
        units.push(FaultUnit::located_in(root, root));
    }
    units.sort_by_key(|unit| unit.anchor.start_byte());
    units
}

/// Does `span` overlap or abut `node`? Inclusive at both ends, so a zero-width span (a
/// MISSING token) at the node's edge counts.
fn touches(span: SourceSpan, node: tree_sitter::Node<'_>) -> bool {
    span.start as usize <= node.end_byte() && node.start_byte() <= span.end as usize
}

/// How a backstop message names a unit of `kind`: the kind in words, with an `ERROR` read as
/// the source file, the wording the lowering uses for a top-level `ERROR`.
fn fault_context(kind: &str) -> String {
    match kind {
        "ERROR" => "source file".to_string(),
        _ => kind.replace('_', " "),
    }
}

/// Parse `source` and hand the root node to `f`. Deliberately tolerates a broken parse:
/// every caller feeds malformed source on purpose.
///
/// Test-only, and deliberately at module scope rather than inside [`mod tests`](self::tests):
/// the `snippet` tests in the parent module need the same parse-and-hand-me-the-root step, and
/// a second copy there would be two helpers to keep in agreement.
#[cfg(test)]
pub(super) fn with_root<R>(source: &str, f: impl FnOnce(tree_sitter::Node) -> R) -> R {
    let mut ts_parser = tree_sitter::Parser::new();
    ts_parser
        .set_language(&tree_sitter_reify::language().into())
        .expect("Error loading Reify grammar");
    let tree = ts_parser.parse(source, None).expect("Failed to parse");
    f(tree.root_node())
}

/// Unit coverage for the fault-location primitives behind the fn-body separator diagnostics.
///
/// INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), task #5392.
/// The properties pinned here — "innermost" fault selection, fn-vs-member `let`
/// classification, nearest-preceding-anchor search — are contracts of the helpers themselves,
/// not of any one malformed fixture, so they are asserted directly rather than through
/// `parse`. The end-to-end behaviour they add up to is pinned separately, by the corpus in
/// `tests/harness_syntax/fn_body_separator_ambiguity_tests.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    /// An `ERROR` node whose children are all well-formed is itself the innermost fault.
    ///
    /// INV-SF-7, task #5392. Measured shape: `structure S {\n  let a = 1 1\n}` yields
    /// `(ERROR [1,12]-[1,13] (number_literal [1,12]-[1,13]))` — an `ERROR` whose only child is
    /// a clean recovered token. `has_error()` is true for the `ERROR` itself and says nothing
    /// about its children, so a walk that tests for a fault only where it can descend no
    /// further walks straight past this node and records nothing. With no fault recorded,
    /// `diagnose_error_node` falls back to the whole enclosing node — the blob span this
    /// class of diagnostic exists to eliminate.
    #[test]
    fn faults_strictly_inside_records_an_error_whose_children_are_clean() {
        let source = "structure S {\n  let a = 1 1\n}\n";
        // The stray trailing literal, located by search rather than a hard-coded offset.
        let stray = source.rfind('1').expect("fixture must contain a stray '1'");

        with_root(source, |root| {
            let faults = faults_strictly_inside(root, &[]);
            assert_eq!(
                faults.len(),
                1,
                "expected exactly the one ERROR-with-clean-children to be recorded, got {:?}",
                faults
                    .iter()
                    .map(|f| (f.kind(), f.start_byte(), f.end_byte()))
                    .collect::<Vec<_>>(),
            );
            let fault = faults[0];
            assert!(
                fault.is_error(),
                "recorded fault should be the ERROR node, got kind {:?}",
                fault.kind(),
            );
            assert_eq!(
                (fault.start_byte(), fault.end_byte()),
                (stray, stray + 1),
                "recorded fault must be the narrow ERROR around the stray literal, not the \
                 enclosing declaration",
            );
        });
    }

    /// The same walk still narrows to the DEEPEST fault when one exists, and never records an
    /// enclosing fault that has a broken descendant.
    ///
    /// INV-SF-7, task #5392. The t9 shape collapses the WHOLE file into one top-level `ERROR`.
    /// Measured inside it: `g`'s break is an `(ERROR (ERROR))` pair at the absorbed token,
    /// while `h`'s entire declaration becomes a nested `ERROR [51..91]` whose header tokens are
    /// each wrapped in their own leaf `ERROR` — seven innermost faults in total. Both
    /// properties asserted here are what make that usable: no recorded fault is the enclosing
    /// blob, and each broken declaration contributes at least one, so a caller that reported
    /// only the first would leave `h` entirely undiagnosed.
    #[test]
    fn faults_strictly_inside_prefers_the_innermost_fault() {
        let source = "fn g(i: Int) -> Real {\n  let a = 2\n  a * sgn(i, 0)\n}\nfn h(i: Int) -> Real {\n  let b = 3\n  b + 1\n}\n";
        let fn_h = source.find("fn h(").expect("fixture must contain 'fn h('");

        with_root(source, |root| {
            let top: Vec<_> = {
                let mut cursor = root.walk();
                root.children(&mut cursor)
                    .filter(|c| c.is_error())
                    .collect()
            };
            assert_eq!(
                top.len(),
                1,
                "fixture should collapse into ONE top-level ERROR"
            );
            let faults = faults_strictly_inside(top[0], &[]);
            let rendered: Vec<_> = faults
                .iter()
                .map(|f| (f.kind(), f.start_byte(), f.end_byte()))
                .collect();

            for fault in &faults {
                assert!(
                    faults_strictly_inside(*fault, &[]).is_empty(),
                    "recorded fault {:?} still has a broken descendant, so it is not innermost",
                    (fault.kind(), fault.start_byte(), fault.end_byte()),
                );
                assert!(
                    fault.end_byte() - fault.start_byte() < source.len(),
                    "recorded fault {:?} spans the whole file — the blob span again",
                    (fault.kind(), fault.start_byte(), fault.end_byte()),
                );
            }

            // One collapsed ERROR node is not one fault: BOTH declarations are represented.
            assert!(
                faults.iter().any(|f| f.start_byte() < fn_h),
                "no fault recorded inside `g` (bytes 0..{fn_h}); got {rendered:?}",
            );
            assert!(
                faults.iter().any(|f| f.start_byte() >= fn_h),
                "no fault recorded inside `h` (bytes {fn_h}..); got {rendered:?}",
            );
        });
    }

    /// A structure-member `let` must NOT be classified as a function-body binding.
    ///
    /// INV-SF-7, task #5392. Only `fn_let_binding` requires a `;`; a structure member `let` is
    /// newline-separated. Anchoring "missing ';' after `let` binding in function body" to a
    /// member `let` would name a construct that is not a function body and demand an edit the
    /// grammar rejects.
    #[test]
    fn let_anchors_distinguish_fn_bindings_from_member_declarations() {
        with_root("structure S {\n  let a = 1\n}\n", |root| {
            let anchors = collect_let_anchors(root, &[]);
            assert_eq!(anchors.len(), 1, "fixture has exactly one `let`");
            assert!(
                !anchors[0].in_fn_body,
                "a structure member `let` is not a function-body binding",
            );
        });

        with_root(
            "fn f(x: Int) -> Int {\n  let y = 2;\n  y + x\n}\n",
            |root| {
                let anchors = collect_let_anchors(root, &[]);
                assert_eq!(anchors.len(), 1, "fixture has exactly one `let`");
                assert!(
                    anchors[0].in_fn_body,
                    "a `fn_let_binding`'s `let` IS a function-body binding",
                );
            },
        );

        // Recovery debris: the collapse destroys `fn_let_binding`, so the classification falls
        // back to "this `let` is inside the still-open braces of a preceding `fn` keyword".
        with_root(
            "fn g(i: Int) -> Real {\n  let a = 2\n  a * b\n}\n",
            |root| {
                let anchors = collect_let_anchors(root, &[]);
                assert_eq!(anchors.len(), 1, "fixture has exactly one `let`");
                assert!(
                    anchors[0].in_fn_body,
                    "a `let` inside the wreckage of a function header is a function-body binding",
                );
            },
        );

        // The only genuinely risky combination, and the one the fallback used to get wrong: a
        // MEMBER `let` in debris that FOLLOWS an `fn` keyword. A latched "an `fn` was seen"
        // flag classifies it as a function-body binding and advises a `;` the grammar rejects.
        //
        // Fixture measured on tree-sitter-reify: the unterminated `(` in `let y = (1` collapses
        // the function AND the member `let a` that follows it into ONE `ERROR` whose children
        // are bare tokens — `fn` `g` `(` `)` `->` Int `{` `let` `y` `=` `(` 1 `}` `let` `a` `=`
        // 3 — so neither `let` has a `fn_let_binding` / `let_declaration` parent to be decided
        // by, and both fall to the fallback. Only the brace scope separates them: `let y` is
        // inside the `{`, `let a` is after the `}` that closed it.
        with_root(
            "structure T {\n  fn g() -> Int { let y = (1 }\n  let a = 3\n}\n",
            |root| {
                let anchors = collect_let_anchors(root, &[]);
                assert_eq!(
                    anchors.len(),
                    2,
                    "fixture has exactly two `let`s (one fn-body, one structure member)",
                );
                assert!(
                    anchors[0].in_fn_body,
                    "`let y` sits inside the function's braces and IS a function-body binding",
                );
                assert!(
                    !anchors[1].in_fn_body,
                    "`let a` is a structure member that merely FOLLOWS a collapsed function; \
                     classifying it as a function-body binding would emit \"missing ';' after \
                     `let` binding in function body\" against a construct that is not a \
                     function body, advising an edit the grammar rejects",
                );
            },
        );
    }

    /// `last_let_anchor_before` returns the NEAREST preceding anchor, whatever its class.
    #[test]
    fn last_let_anchor_before_picks_the_nearest_preceding_anchor() {
        let anchors = [
            LetAnchor {
                start_byte: 10,
                row: 1,
                in_fn_body: true,
            },
            LetAnchor {
                start_byte: 30,
                row: 3,
                in_fn_body: false,
            },
        ];
        assert!(
            last_let_anchor_before(&anchors, 10).is_none(),
            "strictly before"
        );
        assert_eq!(
            last_let_anchor_before(&anchors, 11).map(|a| a.start_byte),
            Some(10)
        );
        assert_eq!(
            last_let_anchor_before(&anchors, 40).map(|a| a.start_byte),
            Some(30)
        );
        assert!(
            last_let_anchor_before(&anchors, 40).is_some_and(|a| !a.in_fn_body),
            "the nearest anchor is returned even when it is a member `let`; skipping it to \
             blame the earlier fn `let` would report a fault against a binding that does not \
             enclose it",
        );
        assert!(last_let_anchor_before(&[], 5).is_none());
    }

    /// A clean function, then a structure left open with a stray `)` in its body: the root is
    /// an ERROR whose first child is the dispatched, well-formed function.
    const CLEAN_FN_THEN_ERROR_ROOT: &str = "fn g(a: Int) -> Int {\n  let b = a;\n  b\n}\nstructure S {\n  param x: Real = 1\n  constraint x > 0 ) (\n    x < 10mm\n    x != 3mm ( (\n  let d = 1\n}\n";

    /// A skipped child is a declaration the lowering already dispatched, so its well-formed
    /// `let` must never anchor a report about the debris around it.
    #[test]
    fn collect_let_anchors_never_enters_a_skipped_subtree() {
        let fn_let = CLEAN_FN_THEN_ERROR_ROOT
            .find("let b")
            .expect("fixture holds `let b`");
        with_root(CLEAN_FN_THEN_ERROR_ROOT, |root| {
            let first = root.child(0).expect("premise: the root has a child");
            assert!(
                collect_let_anchors(root, &[])
                    .iter()
                    .any(|a| a.start_byte == fn_let),
                "premise: unscoped, the walk finds the function's `let` at byte {fn_let}",
            );
            let scoped: Vec<_> = collect_let_anchors(root, &[first])
                .iter()
                .map(|a| a.start_byte)
                .collect();
            assert!(
                scoped.iter().all(|&start| start >= first.end_byte()),
                "an anchor inside the skipped child (bytes 0..{}): {scoped:?}",
                first.end_byte(),
            );
        });
    }

    /// A skipped child's faults are its own lowering's to report, so the walk records none.
    #[test]
    fn faults_strictly_inside_never_enters_a_skipped_subtree() {
        let source = "structure A { param a : Real = }\nstructure S {\n  param x: Real = 1\n";
        with_root(source, |root| {
            let first = root.child(0).expect("premise: the root has a child");
            let inside_first = |fault: &tree_sitter::Node<'_>| {
                first.start_byte() <= fault.start_byte() && fault.end_byte() <= first.end_byte()
            };
            assert!(
                faults_strictly_inside(root, &[]).iter().any(inside_first),
                "premise: unscoped, the walk finds a fault inside the first child",
            );
            let scoped = faults_strictly_inside(root, &[first]);
            assert!(
                !scoped.iter().any(inside_first),
                "a fault inside the skipped child: {:?}",
                scoped
                    .iter()
                    .map(|f| (f.kind(), f.start_byte(), f.end_byte()))
                    .collect::<Vec<_>>(),
            );
        });
    }

    fn parse_error(start: usize, end: usize) -> ParseError {
        ParseError::new(
            "emitted by the lowering",
            reify_core::SourceSpan::new(start as u32, end as u32),
        )
    }

    fn byte_range(node: tree_sitter::Node<'_>) -> (u32, u32) {
        (node.start_byte() as u32, node.end_byte() as u32)
    }

    fn rendered(errors: &[ParseError]) -> Vec<(String, u32, u32)> {
        errors
            .iter()
            .map(|e| (e.message.clone(), e.span.start, e.span.end))
            .collect()
    }

    fn faulty_children(root: tree_sitter::Node<'_>) -> Vec<tree_sitter::Node<'_>> {
        let mut cursor = root.walk();
        root.children(&mut cursor)
            .filter(|c| c.has_error())
            .collect()
    }

    /// INV-SF-7's safety half: a faulty top-level construct the lowering said nothing about
    /// gets one error, located at its first fault rather than across the whole construct.
    #[test]
    fn fault_backstop_reports_a_silent_faulty_child_once_at_its_first_fault() {
        with_root("structure S<T: > { param x: Real = 1 }", |root| {
            let backstop = fault_backstop(root, &[], &[]);
            assert_eq!(
                rendered(&backstop),
                vec![("syntax error in structure definition".to_string(), 13, 14)],
            );
        });
    }

    #[test]
    fn fault_backstop_reports_each_silent_faulty_child_in_source_order() {
        let source = "structure S<T: > { param x: Real = 1 }\ntrait T<X: > { param x: Real }";
        with_root(source, |root| {
            let messages: Vec<_> = fault_backstop(root, &[], &[])
                .into_iter()
                .map(|e| e.message)
                .collect();
            assert_eq!(
                messages,
                vec![
                    "syntax error in structure definition",
                    "syntax error in trait declaration",
                ],
            );
        });
    }

    /// "Touches" is inclusive at both ends, so a zero-width error (a MISSING token's span) at
    /// a unit's edge counts as having reported that unit.
    #[test]
    fn fault_backstop_counts_a_touching_error_inclusively() {
        with_root("\n\nstructure S<T: > { param x: Real = 1 }", |root| {
            let units = faulty_children(root);
            assert_eq!(
                units.len(),
                1,
                "premise: exactly one faulty top-level child"
            );
            let (start, end) = (units[0].start_byte(), units[0].end_byte());

            for (what, error) in [
                ("zero-width at the unit's end byte", parse_error(end, end)),
                (
                    "ending exactly at the unit's start byte",
                    parse_error(0, start),
                ),
                ("inside the unit", parse_error(start + 1, start + 2)),
            ] {
                let backstop = fault_backstop(root, &[], &[error]);
                assert!(
                    backstop.is_empty(),
                    "an error {what} must suppress the backstop, got {:?}",
                    rendered(&backstop),
                );
            }

            let backstop = fault_backstop(root, &[], &[parse_error(0, 1)]);
            assert_eq!(
                backstop.len(),
                1,
                "a disjoint error must not suppress the backstop, got {:?}",
                rendered(&backstop),
            );
        });
    }

    #[test]
    fn fault_backstop_names_an_error_child_as_the_source_file() {
        with_root("structure S { param a : Real = 1 }\n)", |root| {
            let units = faulty_children(root);
            assert!(
                units.len() == 1 && units[0].is_error(),
                "premise: exactly one faulty top-level child, an ERROR",
            );
            assert_eq!(
                rendered(&fault_backstop(root, &[], &[])),
                vec![(
                    "syntax error in source file".to_string(),
                    units[0].start_byte() as u32,
                    units[0].end_byte() as u32,
                )],
            );
        });
    }

    /// An unclosed body at end of input makes the ROOT the ERROR, with every child clean, so
    /// no child can be the faulty unit: the root itself must be.
    #[test]
    fn fault_backstop_covers_an_error_root_with_no_faulty_child() {
        with_root("structure S {\n  param x: Real = 1\n", |root| {
            assert!(root.is_error(), "premise: the root is an ERROR");
            assert!(
                faulty_children(root).is_empty(),
                "premise: no root child has a fault"
            );
            let (start, end) = byte_range(root);
            assert_eq!(
                rendered(&fault_backstop(root, &[], &[])),
                vec![("syntax error in source file".to_string(), start, end)],
            );
        });
    }

    /// Under an `ERROR` root the faulty debris is ONE unit spanning the root: any report the
    /// root diagnosis made covers every debris fault, so faults it declined stay declined;
    /// with no report at all, one error lands at the first debris fault.
    #[test]
    fn fault_backstop_covers_error_root_debris_as_one_unit() {
        let source = "structure S {\n  param x: Real = 1\n  constraint x > 0 ) (\n    x < 10mm\n    x != 3mm ( (\n  let d = 1\n}\n";
        with_root(source, |root| {
            assert!(root.is_error(), "premise: the root is an ERROR");
            let mut cursor = root.walk();
            let debris: Vec<_> = root.children(&mut cursor).collect();
            // `structure`, `{`, `constraint` and the rest are tokens, not declarations, so the
            // lowering dispatches none of these children: all of them are debris.
            let faulty: Vec<_> = debris.iter().copied().filter(|d| is_faulty(*d)).collect();
            assert!(
                faulty.len() >= 2,
                "premise: several faulty debris children, got {:?}",
                debris.iter().map(|d| d.kind()).collect::<Vec<_>>(),
            );
            let last = faulty.last().expect("premise: some debris faults");
            let on_last = parse_error(last.start_byte(), last.end_byte());
            assert!(
                fault_backstop(root, &debris, &[on_last]).is_empty(),
                "one report anywhere in the root covers all of its debris",
            );
            let first = first_error_or_missing_descendant(faulty[0]).unwrap_or(faulty[0]);
            assert_eq!(
                rendered(&fault_backstop(root, &debris, &[])),
                vec![(
                    "syntax error in source file".to_string(),
                    first.start_byte() as u32,
                    first.end_byte() as u32,
                )],
            );
        });
    }

    /// A lexer `ERROR` leaf has error cost 0, so `has_error()` misses it: `is_faulty` must
    /// not, or a test of "does this node carry a fault" written with it skips such a leaf.
    #[test]
    fn is_faulty_sees_an_error_leaf_that_has_error_misses() {
        let source = "structure S {}\n$\n";
        let stray = source.find('$').expect("fixture must contain a stray '$'");
        with_root(source, |root| {
            let leaf = root
                .descendant_for_byte_range(stray, stray + 1)
                .expect("premise: some node covers the stray '$'");
            assert!(
                leaf.is_error() && leaf.child_count() == 0 && !leaf.has_error(),
                "premise: the stray '$' is an ERROR leaf whose has_error() is false, got {} \
                 (children {}, has_error {})",
                leaf.kind(),
                leaf.child_count(),
                leaf.has_error(),
            );
            assert!(is_faulty(leaf), "the ERROR leaf must count as faulty");

            let structure = root.child(0).expect("premise: the root has a child");
            assert!(
                !is_faulty(structure),
                "the clean `structure S {{}}` must not count as faulty",
            );
        });
    }

    #[test]
    fn fault_backstop_is_empty_on_a_clean_tree() {
        with_root("structure S { param x: Real = 1 }", |root| {
            let backstop = fault_backstop(root, &[], &[]);
            assert!(
                backstop.is_empty(),
                "a clean tree needs no backstop, got {:?}",
                rendered(&backstop),
            );
        });
    }
}
