//! Author-surface end-to-end gate: a modal solve that cannot be honoured FAILS
//! its cell, rather than completing with an empty result beside an Error.
//!
//! ## What this pins
//!
//! The modal family's error paths return `ComputeOutcome::Failed`, so the
//! engine marks the result cell failed and writes `Value::Undef` to it. Before,
//! they completed with a structurally valid `ModalResult` carrying no modes, so
//! a consumer reading the result without inspecting the diagnostics channel saw
//! a plausible empty solve.
//!
//! ## Fixture
//!
//! A material that type-checks as `ElasticMaterial` with a zero `density`: the
//! consistent mass matrix cannot be assembled, so the density guard refuses the
//! solve before any mesh or assembly work. That makes the probe fast in debug
//! lanes, so it is not `#[ignore]`d.
//!
//! The source is inlined as a `&str` rather than committed as a `.ri` fixture,
//! for the reason `modal_material_damping_e2e.rs` states: a committed `.ri` read
//! by a Rust test must be registered in `scripts/verify.sh`, a verify-pipeline
//! file.

use reify_core::{Diagnostic, Severity, ValueCellId};
use reify_eval::compute_targets::register_compute_fns;
use reify_ir::Value;
use reify_test_support::{errors_only, make_simple_engine, parse_and_compile_with_stdlib};

/// The message-prefix code of the density guard's Error.
const NO_MASS_CODE: &str = "E_ModalNoMassMatrix";

/// A zero-density `ElasticMaterial` conformer solved by `modal_analysis`.
const NO_MASS_SOURCE: &str = r#"
structure def MasslessSteel : ElasticMaterial {
    param youngs_modulus : Pressure = 205GPa
    param poisson_ratio : Real = 0.29
    param density : Density = 0kg/m^3
    param yield_stress : Option<Pressure> = some(310MPa)
}

structure def NoMassProbe {
    param length : Length = 100mm
    param width  : Length = 20mm
    param height : Length = 5mm

    let massless = MasslessSteel()
    let mi = FEAMaterialInput(material: massless)
    let root = FixedSupport(target: face(beam, "x_min"))

    let opts = ModalOptions(
        n_modes: 2,
        boundary_conditions: [root],
        damping: NoDamping(),
        shift_frequency: 0Hz,
        tol: 0.000000001,
        max_iters: 200,
        reference_direction: dir(0.0, 0.0, 1.0),
        element_order: ElementOrder.P1
    )
    let r = modal_analysis(mi.material, length, width, height, opts)
    let beam = box(length, width, height)
}
"#;

/// Compile `source`, asserting it compiles clean, evaluate it, and return the
/// `NoMassProbe.<cell>` value together with the eval diagnostics.
fn eval_cell(source: &str, cell: &str) -> (Value, Vec<Diagnostic>) {
    let compiled = parse_and_compile_with_stdlib(source);
    assert!(
        errors_only(&compiled).is_empty(),
        "the probe source must COMPILE with no error-severity diagnostics — the \
         missing mass density is deliberately an eval-time failure; got:\n{:#?}",
        errors_only(&compiled)
    );
    let mut engine = make_simple_engine();
    register_compute_fns(&mut engine);
    let eval_result = engine.eval(&compiled);
    let value = eval_result
        .values
        .get(&ValueCellId::new("NoMassProbe", cell))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "NoMassProbe.{cell} not found; diagnostics: {:#?}",
                eval_result.diagnostics
            )
        });
    (value, eval_result.diagnostics.clone())
}

/// A modal solve over a material with no mass density fails its cell: the `r`
/// cell is `Undef`, never a `ModalResult` with no modes, and the eval reports
/// exactly one Error, the density guard's.
#[test]
fn a_modal_solve_with_no_mass_density_fails_its_cell() {
    let (r, diagnostics) = eval_cell(NO_MASS_SOURCE, "r");

    assert_eq!(
        r,
        Value::Undef,
        "a failed modal solve must leave its result cell Undef, not a ModalResult \
         a consumer could read as a solve with no modes; got {r:?}"
    );

    let errors: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert_eq!(
        errors.len(),
        1,
        "the failed solve must report EXACTLY ONE Error, the density guard's; got \
         {diagnostics:#?}"
    );
    assert!(
        errors[0].message.starts_with(NO_MASS_CODE),
        "the Error must start with `{NO_MASS_CODE}`; got: {}",
        errors[0].message
    );
}
