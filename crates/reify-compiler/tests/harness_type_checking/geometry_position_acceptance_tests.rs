//! Type-driven geometry-position acceptance (task #5425, PRD
//! `docs/prds/v0_6/uniform-member-access.md` task β, §5 C2, boundary row 10).
//!
//! A geometry position accepts an operand iff its static type is `Geometry`,
//! then classifies HOW it lowers. A statically non-Geometry operand is a coded
//! `GeometryOperandNotGeometry` naming the type; a Geometry-typed operand with
//! no lowering yet is a coded `GeometryOperandUnsupported`. Neither may
//! collapse into the generic "must be a geometry expression" sentence without
//! a code, or into the `unsupported geometry function` wildcard.
//!
//! Assertions are on `DiagnosticCode` identity; message text is asserted only
//! where the PRD pins it (the operator position and the type name).
//!
//! Every RED reason below was measured with `reify check` on the pre-#5425
//! tree (boolean positions) or on the tree where only boolean positions were
//! typed (slot positions).

use reify_compiler::{
    BooleanOp, CompiledGeometryOp, CompiledModule, GeomRef, InstanceMemberRef, PatternKind,
    RealizationDecl, TransformKind,
};
use reify_core::{Diagnostic, DiagnosticCode, Severity, SourceSpan};
use reify_test_support::{build_against_mock_kernel, compile_source};

const PRELUDE: &str = r#"
structure def Inner { let body = box(1mm, 1mm, 1mm) }
structure def Cutter {
    param d: Length = 3mm
    priv sub hidden = Inner()
    let body = cylinder(d / 2, 10mm)
    let half_d = d / 2
}
structure def Mid { sub c = Cutter() }
structure def Kit { let cutter = Cutter(d: 3.4mm) }
structure def Plate { param w: Length = 10mm  let body = box(w, w, 2mm) }
fn cutter_fn(d: Length) -> Geometry { cylinder(d, 1mm) }
"#;

/// The generic, code-less sentence every pre-#5425 rejection collapsed into.
const GENERIC_SENTENCE: &str = "must be a geometry expression";

/// The consumer structure whose last member is `let drilled = <consumer>`.
/// `extra` adds members.
fn consumer_source(consumer: &str, extra: &str) -> String {
    format!(
        "{PRELUDE}
structure def Test {{
    let c = Cutter(d: 3.4mm)
    sub s = Cutter()
    sub m = Mid()
    let k = Kit()
    {extra}
    let plate = box(20mm, 20mm, 5mm)
    let drilled = {consumer}
}}
"
    )
}

/// `operand` in boolean position: `difference(plate, <operand>)`.
fn boolean_source(operand: &str, extra: &str) -> String {
    consumer_source(&format!("difference(plate, {operand})"), extra)
}

/// `operand` in a single-target slot: `translate(<operand>, 1mm, 0mm, 0mm)`.
fn translate_source(operand: &str) -> String {
    consumer_source(&format!("translate({operand}, 1mm, 0mm, 0mm)"), "")
}

fn compile_boolean(operand: &str) -> CompiledModule {
    compile_source(&boolean_source(operand, ""))
}

fn errors(module: &CompiledModule) -> Vec<&Diagnostic> {
    module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn errors_with_code(module: &CompiledModule, code: DiagnosticCode) -> Vec<&Diagnostic> {
    errors(module)
        .into_iter()
        .filter(|d| d.code == Some(code))
        .collect()
}

fn messages(module: &CompiledModule) -> Vec<&str> {
    errors(module).iter().map(|d| d.message.as_str()).collect()
}

#[track_caller]
fn assert_no_errors(module: &CompiledModule) {
    assert!(
        errors(module).is_empty(),
        "expected no Error diagnostics, got: {:?}",
        messages(module)
    );
}

#[track_caller]
fn assert_no_generic_sentence(module: &CompiledModule) {
    let generic: Vec<_> = errors(module)
        .into_iter()
        .filter(|d| d.message.contains(GENERIC_SENTENCE) && d.code.is_none())
        .collect();
    assert!(
        generic.is_empty(),
        "the code-less generic sentence must not fire, got: {:?}",
        messages(module)
    );
}

/// Exactly one Error carries `code`; returns it.
#[track_caller]
fn single_error_with_code(module: &CompiledModule, code: DiagnosticCode) -> &Diagnostic {
    let hits = errors_with_code(module, code);
    assert_eq!(
        hits.len(),
        1,
        "expected exactly one {code:?} Error, got: {:?}",
        messages(module)
    );
    hits[0]
}

fn realization<'m>(module: &'m CompiledModule, entity: &str, name: &str) -> &'m RealizationDecl {
    module
        .templates
        .iter()
        .find(|t| t.name == entity)
        .unwrap_or_else(|| panic!("template {entity} must be present"))
        .realizations
        .iter()
        .find(|r| r.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("{entity}.{name} realization must be present"))
}

fn drilled_ops(module: &CompiledModule) -> &[CompiledGeometryOp] {
    &realization(module, "Test", "drilled").operations
}

/// The `right` operand of `drilled`'s `difference`.
fn difference_right_operand(module: &CompiledModule) -> &GeomRef {
    drilled_ops(module)
        .iter()
        .find_map(|op| match op {
            CompiledGeometryOp::Boolean {
                op: BooleanOp::Difference,
                right,
                ..
            } => Some(right),
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!(
                "drilled must lower to a Difference, got: {:?}",
                drilled_ops(module)
            )
        })
}

/// The target of `drilled`'s top-level (last) op, which must be a `kind`
/// transform.
fn transform_target(module: &CompiledModule, kind: TransformKind) -> &GeomRef {
    match drilled_ops(module).last() {
        Some(CompiledGeometryOp::Transform {
            kind: found,
            target,
            ..
        }) if *found == kind => target,
        other => panic!("drilled must lower to a {kind:?} transform, got: {other:?}"),
    }
}

/// The target of `drilled`'s top-level (last) op, which must be a linear
/// pattern.
fn linear_pattern_target(module: &CompiledModule) -> &GeomRef {
    match drilled_ops(module).last() {
        Some(CompiledGeometryOp::Pattern {
            kind: PatternKind::Linear,
            target,
            ..
        }) => target,
        other => panic!("drilled must lower to a linear pattern, got: {other:?}"),
    }
}

fn instance_member(path: &[&str], structure: &str, member: &str) -> GeomRef {
    GeomRef::InstanceMember(InstanceMemberRef {
        instance_path: path.iter().map(|s| s.to_string()).collect(),
        structure: structure.to_string(),
        member: member.to_string(),
    })
}

/// The byte span of the LAST occurrence of `needle` in `source` — the operand
/// sits in the last member of the consumer structure.
fn span_of_last(source: &str, needle: &str) -> SourceSpan {
    let start = source
        .rfind(needle)
        .unwrap_or_else(|| panic!("{needle} must occur in the source"));
    SourceSpan::new(start as u32, (start + needle.len()) as u32)
}

/// Boundary row 10. RED: the code-less generic sentence, no type named.
#[test]
fn row10_non_geometry_member_names_its_type() {
    let source = boolean_source("c.half_d", "");
    let module = compile_source(&source);
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry);
    assert!(
        d.message.contains("difference() argument 2"),
        "names the position: {}",
        d.message
    );
    assert!(
        d.message.contains("Scalar[m]"),
        "names the type: {}",
        d.message
    );
    let operand_span = span_of_last(&source, "c.half_d");
    assert!(
        d.labels.iter().any(|l| l.span == operand_span),
        "a label must point at the operand {operand_span:?}, got: {:?}",
        d.labels
    );
    assert_no_generic_sentence(&module);
}

/// RED: rejected with the generic sentence although `c.body` is Geometry.
#[test]
fn let_instance_geometry_member_lowers_to_an_instance_member_endpoint() {
    let module = compile_boolean("c.body");
    assert_no_errors(&module);
    assert_eq!(
        difference_right_operand(&module),
        &instance_member(&["c"], "Cutter", "body")
    );
}

/// RED: rejected with the generic sentence.
#[test]
fn chained_let_instance_member_lowers_with_the_full_instance_path() {
    let module = compile_boolean("k.cutter.body");
    assert_no_errors(&module);
    assert_eq!(
        difference_right_operand(&module),
        &instance_member(&["k", "cutter"], "Cutter", "body")
    );
}

/// `self.X` ≡ `X` (spec §8.6). RED: the bare form was rejected with the
/// generic sentence while the `self.` form lowered.
#[test]
fn bare_sub_geometry_member_lowers_like_the_self_form() {
    let bare = compile_boolean("s.body");
    assert_no_errors(&bare);
    assert_eq!(
        difference_right_operand(&bare),
        &GeomRef::Sub("s.body".to_string())
    );
    let prefixed = compile_boolean("self.s.body");
    // `CompiledGeometryOp` has no `PartialEq`; its Debug rendering is total.
    assert_eq!(
        format!("{:?}", drilled_ops(&bare)),
        format!("{:?}", drilled_ops(&prefixed))
    );
}

/// RED: a value-level "member access not yet supported" plus the generic
/// sentence; no position-specific verdict.
#[test]
fn nested_sub_geometry_member_is_a_specific_unsupported_diagnostic() {
    let module = compile_boolean("m.c.body");
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandUnsupported);
    assert!(
        d.message.contains("m.c") && d.message.contains("body"),
        "names the sub path and member: {}",
        d.message
    );
    assert!(errors_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry).is_empty());
    assert_no_generic_sentence(&module);
}

/// RED: the `unsupported geometry function: cutter_fn` wildcard, which
/// misdescribes a known user function.
#[test]
fn geometry_returning_user_fn_is_a_specific_unsupported_diagnostic() {
    let module = compile_boolean("cutter_fn(3mm)");
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandUnsupported);
    assert!(
        d.message.contains("cutter_fn"),
        "names the fn: {}",
        d.message
    );
    assert!(
        !messages(&module)
            .iter()
            .any(|m| m.contains("unsupported geometry function")),
        "the wildcard must not fire, got: {:?}",
        messages(&module)
    );
}

/// RED: the generic sentence for an operand that IS Geometry-typed.
#[test]
fn geometry_typed_value_without_realization_is_unsupported_not_mistyped() {
    let module = compile_source(&boolean_source("g", "let g = c.body"));
    single_error_with_code(&module, DiagnosticCode::GeometryOperandUnsupported);
    assert!(errors_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry).is_empty());
    assert!(
        !messages(&module).iter().any(|m| m.contains("found Real")),
        "a Geometry-typed value must not be reported as Real: {:?}",
        messages(&module)
    );
}

/// C1-iii / row 11 in geometry position. RED: the attributed error was
/// followed by the generic sentence.
#[test]
fn unknown_member_in_geometry_position_is_attributed_to_the_concrete_structure() {
    let module = compile_boolean("c.nope");
    let d = single_error_with_code(&module, DiagnosticCode::StructureMemberNotFound);
    assert!(
        d.message.contains("Cutter") && d.message.contains("nope"),
        "attributed to the concrete structure: {}",
        d.message
    );
    assert_no_generic_sentence(&module);
}

/// RED: the priv denial was followed by the generic sentence.
#[test]
fn priv_member_in_geometry_position_is_denied_once() {
    let module = compile_boolean("c.hidden.body");
    single_error_with_code(&module, DiagnosticCode::PrivMemberAccess);
    assert_no_generic_sentence(&module);
}

/// Row 6 floor — green before and after: the working cross-sub path.
#[test]
fn cross_sub_baseline_still_lowers_to_a_sub_ref() {
    let module = compile_boolean("self.s.body");
    assert_no_errors(&module);
    assert_eq!(
        difference_right_operand(&module),
        &GeomRef::Sub("s.body".to_string())
    );
}

/// Guard — green before and after: a geometry-typed conditional is accepted.
#[test]
fn geometry_typed_conditional_operand_is_not_generically_rejected() {
    let module = compile_boolean("if c.d > 1mm then box(1mm, 1mm, 1mm) else box(2mm, 2mm, 2mm)");
    assert!(errors_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry).is_empty());
    assert_no_generic_sentence(&module);
}

/// RED: the generic sentence, with no hint that `c.body` was meant.
#[test]
fn structure_instance_operand_lists_its_geometry_members() {
    let module = compile_boolean("c");
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry);
    assert!(
        d.message.contains("Cutter"),
        "names the type: {}",
        d.message
    );
    assert!(
        d.candidates.iter().any(|c| c == "body"),
        "candidates must offer the geometry member, got: {:?}",
        d.candidates
    );
    assert!(
        !d.candidates.iter().any(|c| c == "half_d"),
        "candidates are Geometry-typed members only, got: {:?}",
        d.candidates
    );
}

/// D9 interim guard: until per-instance realization lands (#5426 γ flips
/// this to a successful build), the accepted endpoint must reach eval as an
/// `InstanceMember` and fail there loudly — never panic, never a silent
/// `GeomRef::Step` fallback. RED: compile rejected the operand, so eval never
/// saw an endpoint.
#[test]
fn instance_member_endpoint_fails_loudly_at_build_until_realized() {
    let module = compile_boolean("c.body");
    assert_no_errors(&module);
    let (diagnostics, _ops) = build_against_mock_kernel(module);
    let not_realized: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error && d.message.contains("cannot be realized yet"))
        .collect();
    assert_eq!(
        not_realized.len(),
        1,
        "exactly one loud refusal, got: {:?}",
        diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
    assert!(
        not_realized[0].message.contains("'c'"),
        "names the instance: {}",
        not_realized[0].message
    );
    assert!(
        !diagnostics
            .iter()
            .any(|d| d.message.contains("unresolvable GeomRef::Step")),
        "the endpoint must not degrade to a Step fallback: {:?}",
        diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

// ─────────────────────── slot positions ───────────────────────
//
// Every non-boolean geometry slot (transform / pattern / modify targets, sweep
// profiles and paths, loft profiles) is typed by the same authority as the
// boolean operands above.

/// The dogfood probe_08a shape. RED: check-green, then eval failed with
/// "unresolvable GeomRef::Step(0)" — the slot silently fell back.
#[test]
fn dogfood_pattern_of_a_sub_is_rejected_at_check_naming_its_type() {
    let module = compile_source(&consumer_source(
        "linear_pattern(p, dir(1, 0, 0), 4, 20mm)",
        "sub p = Plate()",
    ));
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry);
    assert!(
        d.message.contains("linear_pattern() argument 1") && d.message.contains("Plate"),
        "names the position and the type: {}",
        d.message
    );
    assert!(
        d.candidates.iter().any(|c| c == "body"),
        "candidates must offer the geometry member, got: {:?}",
        d.candidates
    );
}

/// The dogfood probe_08b shape, `self.X` ≡ `X`. RED: the bare form silently
/// fell back to `GeomRef::Step(0)` while the `self.` form lowered.
#[test]
fn dogfood_pattern_of_a_bare_sub_member_lowers_to_the_sub_ref() {
    let bare = compile_source(&consumer_source(
        "linear_pattern(p.body, dir(1, 0, 0), 4, 20mm)",
        "sub p = Plate()",
    ));
    assert_no_errors(&bare);
    assert_eq!(
        linear_pattern_target(&bare),
        &GeomRef::Sub("p.body".to_string())
    );
    let prefixed = compile_source(&consumer_source(
        "linear_pattern(self.p.body, dir(1, 0, 0), 4, 20mm)",
        "sub p = Plate()",
    ));
    assert_no_errors(&prefixed);
    // The geometry lowering is identical. The pattern's value-level `target`
    // argument still compiles per spelling (a dynamic read for the bare form,
    // which eval never reads), a value-level matter for #5430.
    assert_eq!(drilled_ops(&bare).len(), drilled_ops(&prefixed).len());
    assert_eq!(
        linear_pattern_target(&bare),
        linear_pattern_target(&prefixed)
    );
    // Both spellings build the same solid.
    let (bare_diagnostics, bare_kernel_ops) = build_against_mock_kernel(bare);
    let (prefixed_diagnostics, prefixed_kernel_ops) = build_against_mock_kernel(prefixed);
    for diagnostics in [&bare_diagnostics, &prefixed_diagnostics] {
        assert!(
            !diagnostics.iter().any(|d| d.severity == Severity::Error),
            "both spellings must build, got: {:?}",
            diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
    }
    assert!(
        !bare_kernel_ops.is_empty(),
        "the build must reach the kernel"
    );
    assert_eq!(
        format!("{bare_kernel_ops:?}"),
        format!("{prefixed_kernel_ops:?}")
    );
}

/// Boundary row 10 in a slot. RED: silent `GeomRef::Step(0)` fallback.
#[test]
fn scalar_member_as_transform_target_names_its_type() {
    let source = translate_source("c.half_d");
    let module = compile_source(&source);
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry);
    assert!(
        d.message.contains("translate() argument 1") && d.message.contains("Scalar[m]"),
        "names the position and the type: {}",
        d.message
    );
    let operand_span = span_of_last(&source, "c.half_d");
    assert!(
        d.labels.iter().any(|l| l.span == operand_span),
        "a label must point at the operand {operand_span:?}, got: {:?}",
        d.labels
    );
}

/// RED: silent `GeomRef::Step(0)` fallback although `c.body` is Geometry.
#[test]
fn instance_member_as_transform_target_lowers_to_the_endpoint() {
    let module = compile_source(&translate_source("c.body"));
    assert_no_errors(&module);
    assert_eq!(
        transform_target(&module, TransformKind::Translate),
        &instance_member(&["c"], "Cutter", "body")
    );
}

/// The sweep family keeps its role label, and a slot is reported once. RED:
/// the untyped, code-less "sweep() profile (argument 1) must be a geometry
/// expression".
#[test]
fn sweep_slot_typed_rejection_keeps_its_role_label() {
    let module = compile_source(&consumer_source(
        "sweep(42, path)",
        "let path = helix(5mm, 2mm, 20mm)",
    ));
    let d = single_error_with_code(&module, DiagnosticCode::GeometryOperandNotGeometry);
    assert!(
        d.message.contains("sweep() profile (argument 1)") && d.message.contains("Int"),
        "names the role, position and type: {}",
        d.message
    );
    let slot_reports = errors(&module)
        .into_iter()
        .filter(|d| d.message.contains(GENERIC_SENTENCE))
        .count();
    assert_eq!(
        slot_reports,
        1,
        "one report per slot, got: {:?}",
        messages(&module)
    );
}

/// RED: only the value-level "member access not yet supported", and a silent
/// slot fallback.
#[test]
fn nested_sub_member_as_slot_operand_is_unsupported() {
    let module = compile_source(&translate_source("m.c.body"));
    single_error_with_code(&module, DiagnosticCode::GeometryOperandUnsupported);
}

// ──────────────── an operand whose failure has its own reporter ────────────────
//
// A Geometry-typed operand whose nested lowering failed is already reported: by
// the nested consumer, by the declaring let, or by the value-level compile. The
// enclosing consumer must not add a "not a geometry expression" rejection: the
// operand is Geometry, and the real defect is reported elsewhere.

/// No Error rejects an operand as not geometry, typed
/// (`GeometryOperandNotGeometry`) or untyped (`GeometryOperandUntyped`). (The
/// code-less [`assert_no_generic_sentence`] cannot see a coded rejection.)
#[track_caller]
fn assert_no_not_geometry_rejection(module: &CompiledModule) {
    for code in [
        DiagnosticCode::GeometryOperandNotGeometry,
        DiagnosticCode::GeometryOperandUntyped,
    ] {
        assert!(
            errors_with_code(module, code).is_empty(),
            "no operand here is non-Geometry, got {code:?} in: {:?}",
            messages(module)
        );
    }
}

#[track_caller]
fn assert_single_error(module: &CompiledModule) {
    assert_eq!(
        errors(module).len(),
        1,
        "expected exactly one Error, got: {:?}",
        messages(module)
    );
}

/// The declaring let owns the over-cap Error (esc-5385-3). RED: the enclosing
/// `difference` added an untyped rejection of the `union_all` operand.
#[test]
fn over_cap_geometry_list_fold_operand_is_reported_once() {
    let module = compile_source(&boolean_source(
        "union_all(holes)",
        "let holes = generate(300, |i| box(1mm, 1mm, 1mm))",
    ));
    assert_single_error(&module);
    single_error_with_code(&module, DiagnosticCode::GeometryListTooManyElements);
    assert_no_not_geometry_rejection(&module);
}

/// RED: the outer `difference` added an untyped rejection of the inner one.
#[test]
fn rejected_member_inside_a_nested_boolean_is_reported_once() {
    let module = compile_boolean("difference(plate, c.nope)");
    assert_single_error(&module);
    single_error_with_code(&module, DiagnosticCode::StructureMemberNotFound);
    assert_no_not_geometry_rejection(&module);
}

/// RED: `union` added an untyped rejection of the geometry let `inner`.
#[test]
fn geometry_let_whose_initializer_was_rejected_is_reported_once() {
    let module = compile_source(&consumer_source(
        "union(plate, inner)",
        "let inner = difference(box(2mm, 2mm, 2mm), c.nope)",
    ));
    assert_single_error(&module);
    single_error_with_code(&module, DiagnosticCode::StructureMemberNotFound);
    assert_no_not_geometry_rejection(&module);
}

/// RED: the fold added an untyped rejection of its third operand.
#[test]
fn rejected_member_inside_a_fold_operand_is_reported_once() {
    let module = compile_source(&consumer_source(
        "union_all(plate, plate, difference(plate, c.nope))",
        "",
    ));
    assert_single_error(&module);
    single_error_with_code(&module, DiagnosticCode::StructureMemberNotFound);
    assert_no_not_geometry_rejection(&module);
}

/// `sweep(<profile>, path)` with a helix path.
fn sweep_source(profile: &str) -> String {
    consumer_source(
        &format!("sweep({profile}, path)"),
        "let path = helix(5mm, 2mm, 20mm)",
    )
}

#[track_caller]
fn assert_member_not_found_reported(module: &CompiledModule) {
    assert!(
        !errors_with_code(module, DiagnosticCode::StructureMemberNotFound).is_empty(),
        "the unknown member must be reported, got: {:?}",
        messages(module)
    );
}

// The value-level compile reports the member error more than once here, and the
// nested case also trips the profile precondition; neither comes from the slot
// reporter under test, so no exact Error count is asserted.

/// RED: the sweep slot reporter added "sweep() profile (argument 1) must be
/// a geometry expression" after the member error.
#[test]
fn rejected_member_in_a_sweep_slot_is_not_retyped_by_the_slot() {
    let module = compile_source(&sweep_source("c.nope"));
    assert_member_not_found_reported(&module);
    assert_no_not_geometry_rejection(&module);
}

/// RED: as above, for a profile whose nested boolean lowering failed.
#[test]
fn rejected_nested_lowering_in_a_sweep_slot_is_not_retyped_by_the_slot() {
    let module = compile_source(&sweep_source("difference(circle(5mm), c.nope)"));
    assert_member_not_found_reported(&module);
    assert_no_not_geometry_rejection(&module);
}
