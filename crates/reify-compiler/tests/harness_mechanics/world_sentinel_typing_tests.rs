//! The static type of the `world()` ground-frame sentinel, and what follows
//! from it at compile time (task 8885).
//!
//! `world()` is the implicit root of every Mechanism DAG and `body()`'s
//! parent when a body hangs off the ground frame. At runtime it is the
//! `{kind: "world"}` Map (`reify-stdlib/src/mechanism.rs`); in the compiler its
//! call site types as the nominal `World` structure declared in
//! `std.kinematic`, beside the rest of the §13 mechanism family
//! (`reify_compiler::joint_signatures`).
//!
//! Before task 8885 the call fell through `expr.rs`'s `NoUserFunctions` ladder
//! to the terminal first-arg fallback, which typed it `Real` and warned
//! "cannot infer return type of zero-arg function 'world', defaulting to Real"
//! at every call site.

use reify_compiler::CompiledModule;
use reify_core::{DiagnosticCode, Severity, Type};
use reify_test_support::{compile_source_with_stdlib, errors_only, get_let_expr_in, warnings_only};

/// Every diagnostic of `module` as `[severity] message (code)`, for failure
/// messages.
fn all_diagnostics(module: &CompiledModule) -> Vec<String> {
    module
        .diagnostics
        .iter()
        .map(|d| format!("[{:?}] {} ({:?})", d.severity, d.message, d.code))
        .collect()
}

#[test]
fn world_call_types_as_the_world_structure() {
    let module = compile_source_with_stdlib(
        r#"
        structure def W {
            let w = world()
        }
    "#,
    );
    assert_eq!(
        get_let_expr_in(&module, "W", "w").result_type,
        Type::StructureRef("World".into()),
        "world() must type as the nominal `World` structure, not the zero-arg \
         fallback's Real; diagnostics: {:#?}",
        all_diagnostics(&module)
    );
}

/// The task's repro, with the axis spelled `dir(1, 0, 0)`: direction typing
/// landed after the task was filed and rejects the original `vec3(1, 0, 0)`
/// axis.
#[test]
fn task_repro_compiles_with_no_warning() {
    let module = compile_source_with_stdlib(
        r#"
        structure def Slide {
            let j = prismatic(dir(1, 0, 0), 0mm .. 1000mm)
            let m = body(mechanism(), "s", j, world())
        }
    "#,
    );
    assert!(
        errors_only(&module).is_empty(),
        "the repro must compile with no error; diagnostics: {:#?}",
        all_diagnostics(&module)
    );
    assert!(
        warnings_only(&module).is_empty(),
        "the repro must compile with no warning — neither the legacy \"cannot \
         infer return type\" text nor {:?}; diagnostics: {:#?}",
        DiagnosticCode::UnresolvedFunction,
        all_diagnostics(&module)
    );
}

/// `World` conforms to `Joint`, so `world()` is accepted where a `Joint` is
/// required: `docs/reify-stdlib-reference.md` §13.2 documents `fn world() ->
/// Joint` and `body(..., parent: Joint = world(), ...)`. Without the bound,
/// fn-arg conformance would reject this call with `TypeNotConformingToTrait`.
#[test]
fn world_is_accepted_where_a_joint_is_required() {
    let module = compile_source_with_stdlib(
        r#"
        import std.kinematic

        fn attach(parent : Joint) -> Real { 0.0 }

        structure def J {
            let b = attach(world())
        }
    "#,
    );
    assert!(
        !module
            .diagnostics
            .iter()
            .any(|d| d.code == Some(DiagnosticCode::TypeNotConformingToTrait)),
        "world() must satisfy a `Joint` parameter; diagnostics: {:#?}",
        all_diagnostics(&module)
    );
    assert!(
        errors_only(&module).is_empty(),
        "passing world() to a `Joint` parameter must compile with no error; \
         diagnostics: {:#?}",
        all_diagnostics(&module)
    );
}

/// The ground frame has no motion variable, so `World` is a `Joint` but not a
/// `DrivingJoint`, and binding it is rejected at compile time.
#[test]
fn binding_world_as_a_driven_joint_is_rejected_at_compile_time() {
    let module = compile_source_with_stdlib(
        r#"
        import std.kinematic

        structure def B {
            let c = bind(world(), 1.0)
        }
    "#,
    );
    let non_driving: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::MechanismNonDrivingJoint))
        .collect();
    assert_eq!(
        non_driving.len(),
        1,
        "bind(world(), …) must draw exactly one MechanismNonDrivingJoint; \
         diagnostics: {:#?}",
        all_diagnostics(&module)
    );
    assert_eq!(
        non_driving[0].severity,
        Severity::Error,
        "MechanismNonDrivingJoint must be an Error; diagnostics: {:#?}",
        all_diagnostics(&module)
    );
    assert!(
        non_driving[0].message.contains("World"),
        "the diagnostic must name `World`; got: {}",
        non_driving[0].message
    );
}
