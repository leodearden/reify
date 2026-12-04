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
use reify_core::{DiagnosticCode, Type};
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
