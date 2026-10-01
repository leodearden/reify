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
//! tree.

use reify_compiler::{
    BooleanOp, CompiledGeometryOp, CompiledModule, GeomRef, InstanceMemberRef, RealizationDecl,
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
fn cutter_fn(d: Length) -> Geometry { cylinder(d, 1mm) }
"#;

/// The generic, code-less sentence every pre-#5425 rejection collapsed into.
const GENERIC_SENTENCE: &str = "must be a geometry expression";

/// The consumer structure with `operand` in boolean position:
/// `let drilled = difference(plate, <operand>)`. `extra` adds members.
fn boolean_source(operand: &str, extra: &str) -> String {
    format!(
        "{PRELUDE}
structure def Test {{
    let c = Cutter(d: 3.4mm)
    sub s = Cutter()
    sub m = Mid()
    let k = Kit()
    {extra}
    let plate = box(20mm, 20mm, 5mm)
    let drilled = difference(plate, {operand})
}}
"
    )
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
