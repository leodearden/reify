//! Tensegrity stdlib builtins.
//!
//! Provides `tensegrity_wires(t)` — the generic wire accessor that converts a
//! `Tensegrity` structure-instance into a `List<TensegrityWire>` for viewport
//! rendering and solver consumption (PRD §3 open typed-element-groups seam).
//!
//! Design decisions (from plan):
//!   DD2: struts/cables are explicit named fields; the accessor is the seam.
//!   DD3: emits Value::StructureInstance(TensegrityWire) with inline endpoint
//!        coordinates (not just indices) so consumers render without a second
//!        nodes-table dereference.
//!   DD4: T0a signal is CLI-only; no kernel line_segment emission here.
//!   Reuse 4: both accessors decode through `crate::tensegrity_topology` and
//!            map its Err to Undef.

use crate::tensegrity_topology::{MemberGroup, TensegrityTopology};
use reify_ir::{PersistentMap, StructureInstanceData, Value};

/// Evaluate a tensegrity stdlib function by name.
///
/// Returns `Some(value)` if the name is recognised, `None` otherwise.
pub(crate) fn eval_tensegrity(name: &str, args: &[Value]) -> Option<Value> {
    Some(match name {
        "tensegrity_wires"    => tensegrity_wires(args),
        "tensegrity_surfaces" => tensegrity_surfaces(args),
        _ => return None,
    })
}

/// The viewport's failure policy: `Some` only for exactly one argument that
/// decodes as a `Tensegrity`; anything else becomes `Value::Undef` in the caller.
fn decoded_argument(args: &[Value]) -> Option<TensegrityTopology> {
    match args {
        [t] => TensegrityTopology::from_value(t).ok(),
        _ => None,
    }
}

/// The viewport's `TensegrityWire.kind` spelling of a member group.
fn wire_kind(group: MemberGroup) -> &'static str {
    match group {
        MemberGroup::Strut => "strut",
        MemberGroup::Cable => "cable",
    }
}

/// Build a registry-free `TensegrityWire` `Value::StructureInstance`.
fn build_wire(kind: &str, from: usize, to: usize, p_from: &[Value; 3], p_to: &[Value; 3]) -> Value {
    let fields: PersistentMap<String, Value> = [
        ("kind".to_string(),       Value::String(kind.to_string())),
        ("from_index".to_string(), Value::Int(from as i64)),
        ("to_index".to_string(),   Value::Int(to as i64)),
        ("x1".to_string(),         p_from[0].clone()),
        ("y1".to_string(),         p_from[1].clone()),
        ("z1".to_string(),         p_from[2].clone()),
        ("x2".to_string(),         p_to[0].clone()),
        ("y2".to_string(),         p_to[1].clone()),
        ("z2".to_string(),         p_to[2].clone()),
    ]
    .into_iter()
    .collect();

    Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
        "TensegrityWire",
        fields,
    )))
}

/// `tensegrity_wires(t : Tensegrity) -> List<TensegrityWire>`
///
/// Converts a `Tensegrity` structure-instance into a flat list of
/// `TensegrityWire` instances — 3 struts then 3 cables for a T-prism,
/// generalising to any combination of strut/cable pairs.
///
/// # Shape contract
///
/// Exactly 1 argument, which `TensegrityTopology::from_value` must accept
/// (every field, `surfaces` included, is decoded). Anything else returns
/// `Value::Undef` (silent-Undef per PRD task #10 / DD4).
///
/// # Output order
///
/// Struts precede cables (declaration order per DD2 / open-groups seam).
/// Within each group, pairs are emitted in declaration order.
fn tensegrity_wires(args: &[Value]) -> Value {
    let Some(topology) = decoded_argument(args) else {
        return Value::Undef;
    };
    let nodes = topology.nodes();
    let wires = topology
        .members()
        .iter()
        .map(|&(from, to, group)| {
            build_wire(
                wire_kind(group),
                from,
                to,
                nodes[from].coordinates(),
                nodes[to].coordinates(),
            )
        })
        .collect();
    Value::List(wires)
}

/// Build a registry-free `TensegritySurface` `Value::StructureInstance`.
fn build_surface(
    (i0, i1, i2): (usize, usize, usize),
    p0: &[Value; 3],
    p1: &[Value; 3],
    p2: &[Value; 3],
) -> Value {
    let fields: PersistentMap<String, Value> = [
        ("kind".to_string(), Value::String("membrane".to_string())),
        ("i0".to_string(),   Value::Int(i0 as i64)),
        ("i1".to_string(),   Value::Int(i1 as i64)),
        ("i2".to_string(),   Value::Int(i2 as i64)),
        ("x0".to_string(),   p0[0].clone()),
        ("y0".to_string(),   p0[1].clone()),
        ("z0".to_string(),   p0[2].clone()),
        ("x1".to_string(),   p1[0].clone()),
        ("y1".to_string(),   p1[1].clone()),
        ("z1".to_string(),   p1[2].clone()),
        ("x2".to_string(),   p2[0].clone()),
        ("y2".to_string(),   p2[1].clone()),
        ("z2".to_string(),   p2[2].clone()),
    ]
    .into_iter()
    .collect();

    Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
        "TensegritySurface",
        fields,
    )))
}

/// `tensegrity_surfaces(t : Tensegrity) -> List<TensegritySurface>`
///
/// Converts the `surfaces` triangle list of a `Tensegrity` structure-instance
/// into a flat list of `TensegritySurface` instances (one per triangle).
///
/// # Shape contract
///
/// Exactly 1 argument, which `TensegrityTopology::from_value` must accept
/// (every field is decoded, so malformed nodes, struts or cables refuse it
/// even when there are no surfaces). Anything else returns `Value::Undef`
/// (silent-Undef per DD4 / Reuse-4). An absent, `Undef` or empty `surfaces`
/// field is legitimate for non-membrane nets and returns `Value::List([])`.
///
/// # Output order
///
/// Facets are emitted in declaration order (matching `surfaces` list order).
fn tensegrity_surfaces(args: &[Value]) -> Value {
    let Some(topology) = decoded_argument(args) else {
        return Value::Undef;
    };
    let nodes = topology.nodes();
    let facets = topology
        .surfaces()
        .iter()
        .map(|&(i0, i1, i2)| {
            build_surface(
                (i0, i1, i2),
                nodes[i0].coordinates(),
                nodes[i1].coordinates(),
                nodes[i2].coordinates(),
            )
        })
        .collect();
    Value::List(facets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tensegrity_topology::TensegrityTopology;
    use reify_core::DimensionVector;
    use reify_ir::StructureTypeId;
    use reify_test_support::tensegrity_fixtures::tensegrity;
    use reify_test_support::{point3, vec3};

    fn length(m: f64) -> Value {
        Value::Scalar { si_value: m, dimension: DimensionVector::LENGTH }
    }

    fn node(x: f64, y: f64, z: f64) -> Value {
        Value::Point(vec![length(x), length(y), length(z)])
    }

    fn simple_tensegrity() -> Value {
        let nodes = Value::List(vec![node(0.0, 0.0, 0.0), node(1.0, 0.0, 0.0)]);
        let struts = Value::List(vec![Value::List(vec![Value::Int(0), Value::Int(1)])]);
        let cables = Value::List(vec![]);
        let fields: PersistentMap<String, Value> = [
            ("nodes".to_string(), nodes),
            ("struts".to_string(), struts),
            ("cables".to_string(), cables),
        ]
        .into_iter()
        .collect();
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "Tensegrity".to_string(),
            version: 1,
            fields,
        }))
    }

    #[test]
    fn happy_path_one_strut_no_cables() {
        let t = simple_tensegrity();
        let result = tensegrity_wires(&[t]);
        match &result {
            Value::List(wires) => {
                assert_eq!(wires.len(), 1, "expected 1 wire");
                match &wires[0] {
                    Value::StructureInstance(data) => {
                        assert_eq!(data.type_name, "TensegrityWire");
                        assert_eq!(data.fields.get(&"kind".to_string()), Some(&Value::String("strut".to_string())));
                        assert_eq!(data.fields.get(&"from_index".to_string()), Some(&Value::Int(0)));
                        assert_eq!(data.fields.get(&"to_index".to_string()), Some(&Value::Int(1)));
                    }
                    other => panic!("expected StructureInstance, got {:?}", other),
                }
            }
            other => panic!("expected List, got {:?}", other),
        }
    }

    #[test]
    fn undef_on_wrong_arity() {
        assert!(tensegrity_wires(&[]).is_undef());
        let t = simple_tensegrity();
        assert!(tensegrity_wires(&[t.clone(), t]).is_undef());
    }

    #[test]
    fn undef_on_wrong_type() {
        assert!(tensegrity_wires(&[Value::Real(1.0)]).is_undef());
    }

    #[test]
    fn undef_on_out_of_range_index() {
        let nodes = Value::List(vec![node(0.0, 0.0, 0.0)]);
        let struts = Value::List(vec![Value::List(vec![Value::Int(0), Value::Int(5)])]);
        let cables = Value::List(vec![]);
        let fields: PersistentMap<String, Value> = [
            ("nodes".to_string(), nodes),
            ("struts".to_string(), struts),
            ("cables".to_string(), cables),
        ]
        .into_iter()
        .collect();
        let bad = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "Tensegrity".to_string(),
            version: 1,
            fields,
        }));
        assert!(tensegrity_wires(&[bad]).is_undef());
    }

    // ── tensegrity_surfaces unit tests (step-7) ───────────────────────────────

    /// Build a Tensegrity with the given surfaces field value.
    fn tensegrity_with_surfaces(surfaces_val: Value) -> Value {
        let nodes = Value::List(vec![
            node(0.0, 0.0, 0.0),
            node(1.0, 0.0, 0.0),
            node(0.5, 1.0, 0.0),
        ]);
        let struts = Value::List(vec![]);
        let cables = Value::List(vec![]);
        let fields: PersistentMap<String, Value> = [
            ("nodes".to_string(), nodes),
            ("struts".to_string(), struts),
            ("cables".to_string(), cables),
            ("surfaces".to_string(), surfaces_val),
        ]
        .into_iter()
        .collect();
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "Tensegrity".to_string(),
            version: 1,
            fields,
        }))
    }

    /// Build a Tensegrity WITHOUT a surfaces field (simulates existing call sites).
    fn tensegrity_no_surfaces() -> Value {
        let nodes = Value::List(vec![
            node(0.0, 0.0, 0.0),
            node(1.0, 0.0, 0.0),
            node(0.5, 1.0, 0.0),
        ]);
        let struts = Value::List(vec![]);
        let cables = Value::List(vec![]);
        let fields: PersistentMap<String, Value> = [
            ("nodes".to_string(), nodes),
            ("struts".to_string(), struts),
            ("cables".to_string(), cables),
        ]
        .into_iter()
        .collect();
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "Tensegrity".to_string(),
            version: 1,
            fields,
        }))
    }

    /// Helper: a single triangle index-triple [[0, 1, 2]].
    fn one_triangle() -> Value {
        Value::List(vec![
            Value::List(vec![Value::Int(0), Value::Int(1), Value::Int(2)]),
        ])
    }

    /// tensegrity_surfaces(0 args) and tensegrity_surfaces(2 args) → Undef.
    #[test]
    fn surfaces_undef_on_wrong_arity() {
        assert!(tensegrity_surfaces(&[]).is_undef(), "0-arg should be Undef");
        let t = tensegrity_with_surfaces(one_triangle());
        assert!(
            tensegrity_surfaces(&[t.clone(), t]).is_undef(),
            "2-arg should be Undef"
        );
    }

    /// tensegrity_surfaces(Real(1.0)) and tensegrity_surfaces(wrong type_name) → Undef.
    #[test]
    fn surfaces_undef_on_wrong_type() {
        assert!(
            tensegrity_surfaces(&[Value::Real(1.0)]).is_undef(),
            "Real arg should be Undef"
        );
        // StructureInstance with wrong type_name
        let fields: PersistentMap<String, Value> = [
            ("nodes".to_string(), Value::List(vec![])),
            ("surfaces".to_string(), Value::List(vec![])),
        ]
        .into_iter()
        .collect();
        let wrong_type = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "NotATensegrity".to_string(),
            version: 1,
            fields,
        }));
        assert!(
            tensegrity_surfaces(&[wrong_type]).is_undef(),
            "wrong type_name should be Undef"
        );
    }

    /// surfaces=[[0,1,2]] with 3 nodes → 1 TensegritySurface with correct fields.
    #[test]
    fn surfaces_happy_path_single_triangle() {
        let t = tensegrity_with_surfaces(one_triangle());
        let result = tensegrity_surfaces(&[t]);
        match &result {
            Value::List(facets) => {
                assert_eq!(facets.len(), 1, "expected 1 facet, got {:?}", facets.len());
                match &facets[0] {
                    Value::StructureInstance(data) => {
                        assert_eq!(data.type_name, "TensegritySurface");
                        assert_eq!(
                            data.fields.get(&"kind".to_string()),
                            Some(&Value::String("membrane".to_string()))
                        );
                        assert_eq!(data.fields.get(&"i0".to_string()), Some(&Value::Int(0)));
                        assert_eq!(data.fields.get(&"i1".to_string()), Some(&Value::Int(1)));
                        assert_eq!(data.fields.get(&"i2".to_string()), Some(&Value::Int(2)));
                        // x0 == node(0.0, 0.0, 0.0).x == 0.0
                        match data.fields.get(&"x0".to_string()) {
                            Some(Value::Scalar { si_value, dimension }) => {
                                assert!((si_value - 0.0).abs() < 1e-12, "x0 should be 0.0m");
                                assert_eq!(*dimension, DimensionVector::LENGTH);
                            }
                            other => panic!("x0 should be Scalar, got {:?}", other),
                        }
                        // x1 == node(1.0, 0.0, 0.0).x == 1.0
                        match data.fields.get(&"x1".to_string()) {
                            Some(Value::Scalar { si_value, .. }) => {
                                assert!((si_value - 1.0).abs() < 1e-12, "x1 should be 1.0m");
                            }
                            other => panic!("x1 should be Scalar, got {:?}", other),
                        }
                        // x2 == node(0.5, 1.0, 0.0).x == 0.5
                        match data.fields.get(&"x2".to_string()) {
                            Some(Value::Scalar { si_value, .. }) => {
                                assert!((si_value - 0.5).abs() < 1e-12, "x2 should be 0.5m");
                            }
                            other => panic!("x2 should be Scalar, got {:?}", other),
                        }
                    }
                    other => panic!("expected StructureInstance, got {:?}", other),
                }
            }
            other => panic!("expected List, got {:?}", other),
        }
    }

    /// surfaces=[] (explicitly empty) → Value::List([]).
    #[test]
    fn surfaces_empty_surfaces_field_returns_empty_list() {
        let t = tensegrity_with_surfaces(Value::List(vec![]));
        let result = tensegrity_surfaces(&[t]);
        match &result {
            Value::List(facets) => assert_eq!(facets.len(), 0, "expected empty list"),
            other => panic!("expected List([]), got {:?}", other),
        }
    }

    /// surfaces field ABSENT (no surfaces key in fields) → Value::List([]).
    /// Design decision: missing surfaces is not a violation (legitimate for non-membrane nets).
    #[test]
    fn surfaces_missing_surfaces_field_returns_empty_list() {
        let t = tensegrity_no_surfaces();
        let result = tensegrity_surfaces(&[t]);
        match &result {
            Value::List(facets) => assert_eq!(
                facets.len(),
                0,
                "missing surfaces field should return empty list (not Undef)"
            ),
            other => panic!("expected List([]), got {:?}", other),
        }
    }

    /// surfaces=[[0, 1]] (inner list of length 2, not 3) → Undef.
    #[test]
    fn surfaces_undef_on_non_triple() {
        let pair = Value::List(vec![
            Value::List(vec![Value::Int(0), Value::Int(1)]), // only 2 indices
        ]);
        let t = tensegrity_with_surfaces(pair);
        assert!(
            tensegrity_surfaces(&[t]).is_undef(),
            "inner list of length 2 should be Undef (must be a triple)"
        );
    }

    /// surfaces=[[0, 1, 9]] with only 3 nodes (index 9 out of range) → Undef.
    #[test]
    fn surfaces_undef_on_out_of_range_index() {
        let oob = Value::List(vec![
            Value::List(vec![Value::Int(0), Value::Int(1), Value::Int(9)]),
        ]);
        let t = tensegrity_with_surfaces(oob);
        assert!(
            tensegrity_surfaces(&[t]).is_undef(),
            "out-of-range index should be Undef"
        );
    }

    /// surfaces=[[-1, 0, 1]] (negative index) → Undef.
    #[test]
    fn surfaces_undef_on_negative_index() {
        let neg = Value::List(vec![
            Value::List(vec![Value::Int(-1), Value::Int(0), Value::Int(1)]),
        ]);
        let t = tensegrity_with_surfaces(neg);
        assert!(
            tensegrity_surfaces(&[t]).is_undef(),
            "negative index should be Undef"
        );
    }

    /// surfaces=[[Real(0.0), 1, 2]] (non-Int element in inner triple) → Undef:
    /// the decoder refuses a non-integer surface index.
    #[test]
    fn surfaces_undef_on_non_int_triple_element() {
        let bad = Value::List(vec![
            Value::List(vec![Value::Real(0.0), Value::Int(1), Value::Int(2)]),
        ]);
        let t = tensegrity_with_surfaces(bad);
        assert!(
            tensegrity_surfaces(&[t]).is_undef(),
            "non-Int triple element (Real) should be Undef"
        );
    }

    /// surfaces=Value::Int(5) (surfaces field is not a List) → Undef: the
    /// decoder refuses a non-List surfaces value.
    #[test]
    fn surfaces_undef_on_surfaces_not_a_list() {
        let t = tensegrity_with_surfaces(Value::Int(5));
        assert!(
            tensegrity_surfaces(&[t]).is_undef(),
            "surfaces=Int(5) (not a List) should be Undef"
        );
    }

    /// Tensegrity with a malformed node (2-component Point, not 3) and a
    /// non-empty surfaces field → Undef: the decoder refuses the node, so
    /// `tensegrity_surfaces` emits no facets.
    #[test]
    fn surfaces_undef_on_malformed_node() {
        // 2-component Point — the decoder refuses it → Undef.
        let bad_node = Value::Point(vec![length(0.0), length(0.0)]); // only 2 components
        let nodes = Value::List(vec![
            bad_node,
            node(1.0, 0.0, 0.0),
            node(0.5, 1.0, 0.0),
        ]);
        let fields: PersistentMap<String, Value> = [
            ("nodes".to_string(), nodes),
            ("struts".to_string(), Value::List(vec![])),
            ("cables".to_string(), Value::List(vec![])),
            ("surfaces".to_string(), one_triangle()),
        ]
        .into_iter()
        .collect();
        let t = Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "Tensegrity".to_string(),
            version: 1,
            fields,
        }));
        assert!(
            tensegrity_surfaces(&[t]).is_undef(),
            "malformed node (2-component Point) should be Undef"
        );
    }

    // ── agreement with the decoder ────────────────────────────────────────────

    fn with_field(t: Value, key: &str, value: Value) -> Value {
        let Value::StructureInstance(mut data) = t else {
            panic!("fixture must be a StructureInstance, got {t:?}");
        };
        data.fields.insert(key.to_string(), value);
        Value::StructureInstance(data)
    }

    fn renamed(t: Value, type_name: &str) -> Value {
        let Value::StructureInstance(mut data) = t else {
            panic!("fixture must be a StructureInstance, got {t:?}");
        };
        data.type_name = type_name.to_string();
        Value::StructureInstance(data)
    }

    fn three_points() -> Vec<Value> {
        vec![
            point3(0.0, 0.0, 0.0),
            point3(1.0, 0.0, 0.0),
            point3(0.5, 1.0, 0.0),
        ]
    }

    fn wire_field<'a>(wire: &'a Value, name: &str) -> &'a Value {
        match wire {
            Value::StructureInstance(data) => data
                .fields
                .get(name)
                .unwrap_or_else(|| panic!("wire has no field {name}: {wire:?}")),
            other => panic!("expected a TensegrityWire, got {other:?}"),
        }
    }

    fn wires(t: Value) -> Vec<Value> {
        match tensegrity_wires(&[t]) {
            Value::List(wires) => wires,
            other => panic!("expected a list of wires, got {other:?}"),
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Verdict {
        Accepted,
        Refused,
    }

    #[test]
    fn decoder_and_accessors_refuse_exactly_the_malformed_fixtures() {
        use Verdict::{Accepted, Refused};
        let string_component = Value::Point(vec![
            length(0.0),
            Value::String("x".to_string()),
            length(0.0),
        ]);
        let fixtures = [
            (
                "valid line-only",
                tensegrity(three_points(), &[[0, 1]], &[[1, 2]], None),
                Accepted,
            ),
            (
                "valid with surfaces",
                tensegrity(three_points(), &[[0, 1]], &[[1, 2]], Some(&[[0, 1, 2]])),
                Accepted,
            ),
            (
                "vector nodes",
                tensegrity(
                    vec![vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0)],
                    &[[0, 1]],
                    &[],
                    None,
                ),
                Accepted,
            ),
            (
                "well-formed struts, 2-element surfaces row",
                with_field(
                    tensegrity(three_points(), &[[0, 1]], &[], None),
                    "surfaces",
                    Value::List(vec![Value::List(vec![Value::Int(0), Value::Int(1)])]),
                ),
                Refused,
            ),
            (
                "out-of-range strut, absent surfaces",
                tensegrity(three_points(), &[[0, 5]], &[], None),
                Refused,
            ),
            (
                "surfaces = Undef, valid nodes",
                with_field(
                    tensegrity(three_points(), &[[0, 1]], &[], None),
                    "surfaces",
                    Value::Undef,
                ),
                Accepted,
            ),
            (
                "string node component",
                tensegrity(
                    vec![string_component, point3(1.0, 0.0, 0.0)],
                    &[[0, 1]],
                    &[],
                    None,
                ),
                Refused,
            ),
            (
                "out-of-range strut",
                tensegrity(three_points(), &[[0, 5]], &[], Some(&[[0, 1, 2]])),
                Refused,
            ),
            (
                "type_name NotATensegrity",
                renamed(
                    tensegrity(three_points(), &[[0, 1]], &[], None),
                    "NotATensegrity",
                ),
                Refused,
            ),
        ];

        for (label, t, verdict) in fixtures {
            let refused = verdict == Refused;
            assert_eq!(
                TensegrityTopology::from_value(&t).is_err(),
                refused,
                "{label}: the decoder should have {verdict:?} it"
            );
            assert_eq!(
                tensegrity_wires(std::slice::from_ref(&t)).is_undef(),
                refused,
                "{label} ({verdict:?}): tensegrity_wires is Undef exactly when Refused"
            );
            assert_eq!(
                tensegrity_surfaces(&[t]).is_undef(),
                refused,
                "{label} ({verdict:?}): tensegrity_surfaces is Undef exactly when Refused"
            );
        }
    }

    #[test]
    fn wires_forward_vector_node_components_verbatim() {
        let from = vec3(0.0, 0.0, 0.0);
        let to = vec3(1.0, 2.0, 3.0);
        let wires = wires(tensegrity(
            vec![from.clone(), to.clone()],
            &[[0, 1]],
            &[],
            None,
        ));
        assert_eq!(wires.len(), 1, "expected one wire, got {wires:?}");
        let wire = &wires[0];

        assert_eq!(
            wire_field(wire, "kind"),
            &Value::String("strut".to_string())
        );
        assert_eq!(wire_field(wire, "from_index"), &Value::Int(0));
        assert_eq!(wire_field(wire, "to_index"), &Value::Int(1));
        let (Value::Vector(from_components), Value::Vector(to_components)) = (&from, &to) else {
            panic!("vec3 must build Vector nodes");
        };
        for (axis, name) in ["x", "y", "z"].iter().enumerate() {
            assert_eq!(
                wire_field(wire, &format!("{name}1")),
                &from_components[axis]
            );
            assert_eq!(wire_field(wire, &format!("{name}2")), &to_components[axis]);
        }
    }

    #[test]
    fn wire_kind_comes_from_the_declared_group() {
        let wires = wires(tensegrity(three_points(), &[], &[[0, 1]], None));
        assert_eq!(wires.len(), 1, "expected one wire, got {wires:?}");
        assert_eq!(
            wire_field(&wires[0], "kind"),
            &Value::String("cable".to_string())
        );
    }
}
