//! What only the trampolines themselves prove: each threads its own consumer
//! name and code into the one decoder's messages and range-checks its anchors
//! or supports through it, `form_find_free` keeps `form_find`'s wording, the
//! first faulty field wins, and the viewport's `Undef` comes from the same
//! decoder. The full located-message matrix is pinned once, beside its
//! formatter, in `super::tests`.

use crate::compute_targets::form_find::{
    solve_form_find_free_trampoline, solve_form_find_trampoline,
};
use crate::compute_targets::membrane_load::solve_membrane_load_trampoline;
use crate::compute_targets::tensegrity_load::solve_tensegrity_load_trampoline;
use crate::{CancellationHandle, ComputeOutcome, RealizationReadHandle};
use reify_ir::{OpaqueState, Value};
use reify_stdlib::tensegrity_topology::{
    IndexRowFault, MemberGroup, NodeIndexOutOfRange, TensegrityTopology, TopologyDecodeError,
};
use reify_test_support::point3;
use reify_test_support::tensegrity_fixtures::tensegrity;

type Trampoline = fn(
    &[Value],
    &[RealizationReadHandle],
    &Value,
    Option<&OpaqueState>,
    &CancellationHandle,
) -> ComputeOutcome;

/// Builds a trampoline's inputs from a structure and its node indices (the
/// anchors of `form_find`, the supports of the load trampolines).
type Inputs = fn(Value, &[i64]) -> Vec<Value>;

const FF: &str = "E_FormFindInfeasible";
const TL: &str = "E_TensegrityLoadInfeasible";
const ML: &str = "E_MembraneLoadInfeasible";

fn failure(trampoline: Trampoline, value_inputs: &[Value]) -> String {
    match trampoline(
        value_inputs,
        &[],
        &Value::Undef,
        None,
        &CancellationHandle::new(),
    ) {
        ComputeOutcome::Failed { diagnostics, .. } => {
            assert_eq!(
                diagnostics.len(),
                1,
                "expected one diagnostic, got {diagnostics:?}"
            );
            diagnostics[0].message.clone()
        }
        other => panic!("expected ComputeOutcome::Failed, got {other:?}"),
    }
}

fn int_list(indices: &[i64]) -> Value {
    Value::List(indices.iter().map(|&i| Value::Int(i)).collect())
}

fn rows(rows: Vec<Value>) -> Value {
    Value::List(rows)
}

fn form_find_inputs(structure: Value, anchors: &[i64]) -> Vec<Value> {
    vec![
        structure,
        Value::List(vec![Value::Real(1.0)]),
        int_list(anchors),
    ]
}

fn form_find_free_inputs(structure: Value) -> Vec<Value> {
    vec![
        structure,
        int_list(&[0]),
        Value::List(vec![Value::Real(1.0)]),
        Value::Int(0),
    ]
}

/// The leading `structure, prestress, youngs_modulus, area, loads, supports`
/// both load trampolines share, padded with `Undef` to `arity`.
fn load_inputs(structure: Value, supports: &[i64], arity: usize) -> Vec<Value> {
    let mut inputs = vec![
        structure,
        Value::List(vec![Value::Real(1.0)]),
        Value::Real(1.0),
        Value::Real(1.0),
        Value::List(vec![]),
        int_list(supports),
    ];
    inputs.resize(arity, Value::Undef);
    inputs
}

fn tensegrity_load_inputs(structure: Value, supports: &[i64]) -> Vec<Value> {
    load_inputs(structure, supports, 6)
}

fn membrane_load_inputs(structure: Value, supports: &[i64]) -> Vec<Value> {
    load_inputs(structure, supports, 10)
}

fn three_points() -> Vec<Value> {
    vec![
        point3(0.0, 0.0, 0.0),
        point3(1.0, 0.0, 0.0),
        point3(0.5, 1.0, 0.0),
    ]
}

/// Three nodes, one strut, one cable, no `surfaces` key.
fn well_formed() -> Value {
    tensegrity(three_points(), &[[0, 1]], &[[1, 2]], None)
}

fn with_field(t: Value, key: &str, value: Value) -> Value {
    let Value::StructureInstance(mut data) = t else {
        panic!("fixture must be a StructureInstance, got {t:?}");
    };
    data.fields.insert(key.to_string(), value);
    Value::StructureInstance(data)
}

#[test]
fn form_find_reports_the_first_field_in_field_order() {
    let struts_and_surfaces = with_field(
        with_field(well_formed(), "struts", rows(vec![int_list(&[0, 9])])),
        "surfaces",
        Value::Int(5),
    );
    assert_eq!(
        failure(
            solve_form_find_trampoline,
            &form_find_inputs(struts_and_surfaces, &[0])
        ),
        format!("{FF}: Tensegrity.struts[0] end index 9 is out of range 0..3")
    );
}

#[test]
fn form_find_free_reports_a_non_tensegrity_in_form_find_wording() {
    assert_eq!(
        failure(
            solve_form_find_free_trampoline,
            &form_find_free_inputs(Value::Real(1.0))
        ),
        format!("{FF}: form_find expected a Tensegrity structure, got Real(1.0)")
    );
}

#[test]
fn each_trampoline_locates_faults_under_its_own_consumer_and_code() {
    let out_of_range_strut = tensegrity(three_points(), &[[0, 5]], &[], None);
    let cases: [(Trampoline, Inputs, &str, &str, &str); 3] = [
        (
            solve_form_find_trampoline,
            form_find_inputs,
            FF,
            "form_find",
            "anchors",
        ),
        (
            solve_tensegrity_load_trampoline,
            tensegrity_load_inputs,
            TL,
            "tensegrity_load",
            "supports",
        ),
        (
            solve_membrane_load_trampoline,
            membrane_load_inputs,
            ML,
            "membrane_load",
            "supports",
        ),
    ];
    for (trampoline, inputs, code, consumer, node_indices) in cases {
        assert_eq!(
            failure(trampoline, &inputs(Value::Real(1.0), &[0])),
            format!("{code}: {consumer} expected a Tensegrity structure, got Real(1.0)")
        );
        assert_eq!(
            failure(trampoline, &inputs(out_of_range_strut.clone(), &[0])),
            format!("{code}: Tensegrity.struts[0] end index 5 is out of range 0..3")
        );
        assert_eq!(
            failure(trampoline, &inputs(well_formed(), &[9])),
            format!("{code}: {node_indices}[0] index 9 is out of range 0..3")
        );
    }
}

#[test]
fn malformed_member_index_is_located_on_solve_and_undef_in_the_viewport_from_one_decoder() {
    let t = tensegrity(
        vec![point3(0.0, 0.0, 0.0), point3(1.0, 0.0, 0.0)],
        &[[0, 5]],
        &[],
        None,
    );

    assert_eq!(
        failure(
            solve_form_find_trampoline,
            &form_find_inputs(t.clone(), &[0])
        ),
        format!("{FF}: Tensegrity.struts[0] end index 5 is out of range 0..2")
    );
    assert!(reify_stdlib::eval_builtin("tensegrity_wires", std::slice::from_ref(&t)).is_undef());
    assert_eq!(
        TensegrityTopology::from_value(&t),
        Err(TopologyDecodeError::Members {
            group: MemberGroup::Strut,
            fault: IndexRowFault::OutOfRange {
                entry: 0,
                slot: 1,
                error: NodeIndexOutOfRange {
                    index: 5,
                    node_count: 2,
                },
            },
        })
    );
}
