//! Direction-typing conformance of `std.modal.analysis`
//! (`crates/reify-compiler/stdlib/modal_analysis.ri`): every modal field or
//! parameter that denotes a direction is a `Direction` datum, so a raw vector
//! there is a static mismatch carrying the `dir(...)` fix hint (PRD
//! docs/prds/v0_6/direction-typing.md C1-C3).
//!
//! Seven slots: `ModalOptions.reference_direction`, the `direction` of the
//! four forcing structures, and the `direction` of both `displacement_at`
//! overloads.

use reify_compiler::{CompiledModule, stdlib_loader};
use reify_core::{Diagnostic, DiagnosticCode, Type};
use reify_test_support::{compile_source_with_stdlib, errors_only};

/// The user-visible fix hint, hard-coded on purpose: this file is a DRIFT
/// PIN, so reading `DIRECTION_MIGRATION_HINT` here would make it a tautology.
const DIRECTION_HINT: &str = "write dir(x, y, z)";

/// One constructor per modal structure owning a direction slot, as
/// `(label, ctor)` with `{d}` standing for the direction expression.
const DIRECTION_SLOT_CTORS: &[(&str, &str)] = &[
    (
        "reference_direction",
        "ModalOptions(boundary_conditions: [], damping: NoDamping(), reference_direction: {d})",
    ),
    (
        "direction",
        "StepForce(at: face_sel, direction: {d}, magnitude: 10N, start_time: 0s)",
    ),
    (
        "direction",
        "ImpulseForce(at: face_sel, direction: {d}, impulse: 1N * 1s, time: 0s)",
    ),
    (
        "direction",
        "HarmonicForce(at: face_sel, direction: {d}, amplitude: 5N, frequency: 30Hz)",
    ),
    (
        "direction",
        "SampledForce(at: face_sel, direction: {d}, time_samples: [0s, 0.1s], force_samples: [0N, 3N])",
    ),
];

/// Compile one structure holding a face selector and `let probe = {expr}`.
fn compile_probe(expr: &str) -> CompiledModule {
    compile_source_with_stdlib(&format!(
        r#"
structure ModalDirectionProbe {{
    let b = box(10mm, 10mm, 10mm)
    let face_sel = faces_by_normal(b, dir(1, 0, 0), 1deg)
    let probe = {expr}
}}
"#
    ))
}

fn owned_errors(module: &CompiledModule) -> Vec<Diagnostic> {
    errors_only(module).into_iter().cloned().collect()
}

/// C3 / B6: a vector at a modal direction slot is exactly one static
/// mismatch naming the slot and `Direction`, ending in the `dir(...)` hint.
#[test]
fn a_vector_at_a_modal_direction_slot_is_one_mismatch_with_the_dir_hint() {
    for (slot, ctor) in DIRECTION_SLOT_CTORS {
        let expr = ctor.replace("{d}", "vec3(0.0, 0.0, 1.0)");
        let errors = owned_errors(&compile_probe(&expr));
        let [diagnostic] = errors.as_slice() else {
            panic!("{expr}: expected exactly one Error, got {errors:?}");
        };
        assert_eq!(
            diagnostic.code,
            Some(DiagnosticCode::ArgTypeMismatch),
            "{expr}: {diagnostic:?}"
        );
        for named in [format!("'{slot}'"), "Direction".to_string()] {
            assert!(
                diagnostic.message.contains(&named),
                "{expr}: the mismatch must name {named}: {diagnostic:?}"
            );
        }
        assert!(
            diagnostic.message.ends_with(DIRECTION_HINT),
            "{expr}: a Vector3 direction must carry the dir(...) fix hint: {:?}",
            diagnostic.message
        );
    }
}

#[test]
fn direction_typed_modal_direction_slots_check_clean() {
    for (_, ctor) in DIRECTION_SLOT_CTORS {
        let expr = ctor.replace("{d}", "dir(0.0, 0.0, 1.0)");
        let errors = owned_errors(&compile_probe(&expr));
        assert!(errors.is_empty(), "{expr} must check clean, got {errors:?}");
    }
}

/// Both `displacement_at` overloads (String and FaceSelector `location`)
/// declare their third parameter `direction : Direction`.
#[test]
fn both_displacement_at_overloads_take_a_direction() {
    let overloads: Vec<_> = stdlib_loader::load_stdlib()
        .iter()
        .find(|m| m.path.to_string() == "std/modal/analysis")
        .expect("stdlib should contain std/modal/analysis")
        .functions
        .iter()
        .filter(|f| f.name == "displacement_at")
        .collect();
    assert_eq!(
        overloads.len(),
        2,
        "expected the String and FaceSelector overloads, got {:?}",
        overloads.iter().map(|f| &f.params).collect::<Vec<_>>()
    );
    for func in overloads {
        let (name, ty) = &func.params[2];
        assert_eq!(
            (name.as_str(), ty),
            ("direction", &Type::Direction),
            "displacement_at (location: {:?})",
            func.params[1].1
        );
    }
}

/// The `DisplacementTimeHistory` and `StepForce` a `displacement_at` call
/// reads, then `let tip = displacement_at(response, "tip", {direction})`.
fn compile_displacement_at(direction: &str) -> CompiledModule {
    compile_source_with_stdlib(&format!(
        r#"
structure DisplacementAtDirectionProbe {{
    let b = box(10mm, 10mm, 10mm)
    let face_sel = faces_by_normal(b, dir(1, 0, 0), 1deg)
    let tip_push = StepForce(at: face_sel, direction: dir(0.0, 0.0, 1.0), magnitude: 10N, start_time: 0s)
    let modal_result = ModalResult(
        part: Part(),
        modes: [],
        boundary_conditions: [],
        damping: NoDamping(),
        mass_matrix_norm: 1.0,
        stiffness_matrix_norm: 1.0
    )
    let response = DisplacementTimeHistory(
        part: Part(),
        modal_result: modal_result,
        t_samples: [0s, 0.01s],
        mode_coords: [[0.0, 0.0]]
    )
    let tip = displacement_at(response, "tip", {direction})
}}
"#
    ))
}

/// `displacement_at` is a user fn, so a vector `direction` matches neither
/// overload; a `Direction`, a literal or a forcing source's own, matches.
#[test]
fn displacement_at_resolves_only_on_a_direction() {
    let errors = owned_errors(&compile_displacement_at("vec3(0.0, 0.0, 1.0)"));
    assert!(
        errors
            .iter()
            .any(|d| d.code == Some(DiagnosticCode::NoMatchingOverload)),
        "a Vector3 direction must match no displacement_at overload, got {errors:?}"
    );
    for direction in ["dir(0.0, 0.0, 1.0)", "tip_push.direction"] {
        let errors = owned_errors(&compile_displacement_at(direction));
        assert!(
            errors.is_empty(),
            "displacement_at(.., {direction}) must check clean, got {errors:?}"
        );
    }
}
