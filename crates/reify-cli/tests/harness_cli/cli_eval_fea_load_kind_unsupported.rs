//! CLI signals for dimension-checked-readers γ3
//! (docs/prds/v0_6/dimension-checked-readers.md row B3): a load kind a solver
//! cannot honour fails `reify eval` naming the kind and the live task that
//! owns honouring it, and no solved result is printed.
//!
//! The CLI prints no diagnostic codes, so code identity is asserted in-process
//! by the decoder and trampoline tests in reify-eval.

use std::process::ExitStatus;

use crate::common;

/// `dcr_solver_load_dropped_bare.ri` with its tip load replaced by a
/// `TractionLoad`, which no solver path honours yet.
const ELASTIC_TRACTION: &str = r#"module elastic_traction_refused

import std.fea.multi_case
import std.materials.fea
import std.si_units
import std.solver.elastic

structure ElasticTractionRefused {
    param length : Length = 1000mm
    param width  : Length = 100mm
    param height : Length = 100mm

    let material = Steel_AISI_1045()
    let top_load = TractionLoad(face: face(body, "top"), traction: 5000000Pa)
    let mount    = FixedSupport(target: face(body, "root"))

    let result = solve_elastic_static(
        material, length, width, height, [top_load], [mount], ElasticOptions()
    )
    let body = box(length, width, height)
}
"#;

/// `examples/buckling_column_smoke.ri`'s column, material, support and
/// options, loaded only by a `Gravity` load, which buckling does not honour
/// yet.
const BUCKLING_GRAVITY: &str = r#"module buckling_gravity_refused

import std.fea.multi_case
import std.materials.fea
import std.si_units
import std.solver.buckling
import std.solver.elastic
import std.units

structure BucklingGravityRefused {
    param length : Length = 800mm
    param width  : Length = 20mm
    param height : Length = 20mm

    let material = Steel_AISI_1045()
    let weight   = Gravity(magnitude: STANDARD_GRAVITY())
    let base_support = FixedSupport(target: face(body, "base"))
    let lc = LoadCase(name: "buckling_gravity", loads: [weight], supports: [base_support])
    let mi = FEAMaterialInput(material: material)

    let result = solve_buckling(
        mi.material, length, width, height, lc.loads, lc.supports, BucklingOptions()
    )
    let body = box(length, width, height)
}
"#;

/// `reify eval` of `source`, written as `<stem>.ri` into a fresh tempdir: the
/// stem must equal the scene's `module` line.
fn eval_scene(stem: &str, source: &str) -> (ExitStatus, String, String) {
    let dir = tempfile::tempdir().expect("a tempdir");
    let path = dir.path().join(format!("{stem}.ri"));
    std::fs::write(&path, source).expect("the scene is written");
    common::run_subcommand("eval", &path.to_string_lossy())
}

/// Exit 1, stderr naming `named`, and the `<entity>.result = ` line printed
/// without `solved_field`, a field only a solve fills: no solve produced it.
fn assert_refused_unsolved(
    entity: &str,
    named: &[&str],
    solved_field: &str,
    outcome: (ExitStatus, String, String),
) {
    let (status, stdout, stderr) = outcome;
    assert_eq!(
        status.code(),
        Some(1),
        "reify eval must exit 1\nstdout: {stdout}\nstderr: {stderr}"
    );
    for name in named {
        assert!(
            stderr.contains(name),
            "stderr must name {name}\nstderr: {stderr}"
        );
    }
    let cell = format!("{entity}.result = ");
    let result = stdout
        .lines()
        .find(|line| line.starts_with(&cell))
        .unwrap_or_else(|| panic!("the scene must evaluate to {cell}\nstdout: {stdout}"));
    assert!(
        !result.contains(&format!("{solved_field}:")),
        "a refused solve prints no solved {solved_field}: {result}"
    );
}

#[test]
fn eval_refuses_a_traction_load_naming_its_owner() {
    assert_refused_unsolved(
        "ElasticTractionRefused",
        &["TractionLoad", "#5800"],
        "displacement",
        eval_scene("elastic_traction_refused", ELASTIC_TRACTION),
    );
}

/// No buckling mode is printed: the refusal replaces the solve the deleted
/// 1 N sentinel used to run against a phantom load.
#[test]
fn eval_refuses_a_gravity_load_on_buckling_naming_its_owner() {
    assert_refused_unsolved(
        "BucklingGravityRefused",
        &["Gravity", "#7081"],
        "eigenvalue",
        eval_scene("buckling_gravity_refused", BUCKLING_GRAVITY),
    );
}
