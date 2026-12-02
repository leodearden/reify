#[cfg(test)]
mod tests {
    use super::*;
    use reify_core::DimensionVector;
    use reify_ir::Value;
    use reify_test_support::tensegrity_fixtures::tensegrity;
    use reify_test_support::{point3, vec3};

    const GROUPS: [MemberGroup; 2] = [MemberGroup::Strut, MemberGroup::Cable];

    fn group_key(group: MemberGroup) -> &'static str {
        match group {
            MemberGroup::Strut => "struts",
            MemberGroup::Cable => "cables",
        }
    }

    fn with_field(t: Value, key: &str, value: Option<Value>) -> Value {
        let Value::StructureInstance(mut data) = t else {
            panic!("fixture must be a StructureInstance, got {t:?}");
        };
        match value {
            Some(v) => data.fields.insert(key.to_string(), v),
            None => data.fields.remove(&key.to_string()),
        }
        Value::StructureInstance(data)
    }

    fn renamed(t: Value, type_name: &str) -> Value {
        let Value::StructureInstance(mut data) = t else {
            panic!("fixture must be a StructureInstance, got {t:?}");
        };
        data.type_name = type_name.to_string();
        Value::StructureInstance(data)
    }

    fn row(indices: &[Value]) -> Value {
        Value::List(indices.to_vec())
    }

    fn int_row(indices: &[i64]) -> Value {
        Value::List(indices.iter().map(|&i| Value::Int(i)).collect())
    }

    fn rows(rows: Vec<Value>) -> Value {
        Value::List(rows)
    }

    fn components(point: &Value) -> [Value; 3] {
        match point {
            Value::Point(c) | Value::Vector(c) if c.len() == 3 => {
                [c[0].clone(), c[1].clone(), c[2].clone()]
            }
            other => panic!("fixture node must be a 3-component point, got {other:?}"),
        }
    }

    fn two_nodes() -> Vec<Value> {
        vec![point3(0.0, 0.0, 0.0), point3(1.0, 0.0, 0.0)]
    }

    fn three_nodes() -> Vec<Value> {
        vec![
            point3(0.0, 0.0, 0.0),
            point3(1.0, 0.0, 0.0),
            point3(0.5, 1.0, 0.0),
        ]
    }

    fn decoded(t: &Value) -> TensegrityTopology {
        TensegrityTopology::from_value(t).expect("fixture should decode")
    }

    fn refusal(t: &Value) -> TopologyDecodeError {
        TensegrityTopology::from_value(t).expect_err("fixture should be refused")
    }

    fn out_of_range(entry: usize, slot: usize, index: i64, node_count: usize) -> IndexRowFault {
        IndexRowFault::OutOfRange {
            entry,
            slot,
            error: NodeIndexOutOfRange { index, node_count },
        }
    }

    fn line_only_with_group_rows(group: MemberGroup, value: Option<Value>) -> Value {
        with_field(tensegrity(two_nodes(), &[], &[], None), group_key(group), value)
    }

    #[test]
    fn decodes_members_in_struts_then_cables_order_with_surfaces() {
        let nodes = vec![
            point3(0.0, 0.0, 0.0),
            point3(1.0, 0.0, 0.0),
            point3(0.0, 2.0, 0.0),
            point3(0.0, 0.0, 3.0),
        ];
        let t = tensegrity(nodes.clone(), &[[0, 2], [1, 3]], &[[0, 1], [1, 2]], Some(&[[0, 1, 2], [1, 2, 3]]));
        let topology = decoded(&t);

        assert_eq!(
            topology.members(),
            &[
                (0, 2, MemberGroup::Strut),
                (1, 3, MemberGroup::Strut),
                (0, 1, MemberGroup::Cable),
                (1, 2, MemberGroup::Cable),
            ]
        );
        assert_eq!(topology.surfaces(), &[(0, 1, 2), (1, 2, 3)]);
        assert_eq!(topology.nodes().len(), nodes.len());
        for (decoded_node, authored) in topology.nodes().iter().zip(&nodes) {
            assert_eq!(decoded_node.coordinates(), &components(authored));
        }
        let si: Vec<[f64; 3]> = topology.nodes().iter().map(TensegrityNode::si).collect();
        assert_eq!(
            si,
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 3.0]]
        );
    }

    #[test]
    fn member_group_comes_from_the_declared_field_not_list_position() {
        let cables_only = tensegrity(three_nodes(), &[], &[[0, 1], [1, 2]], None);
        assert_eq!(
            decoded(&cables_only).members(),
            &[(0, 1, MemberGroup::Cable), (1, 2, MemberGroup::Cable)]
        );

        let struts_only = tensegrity(three_nodes(), &[[0, 1]], &[], None);
        assert_eq!(decoded(&struts_only).members(), &[(0, 1, MemberGroup::Strut)]);
    }

    #[test]
    fn member_group_names_its_tensegrity_field() {
        assert_eq!(MemberGroup::Strut.field(), "struts");
        assert_eq!(MemberGroup::Cable.field(), "cables");
    }

    #[test]
    fn absent_or_undef_surfaces_decode_to_no_surfaces() {
        let absent = tensegrity(two_nodes(), &[[0, 1]], &[], None);
        assert!(decoded(&absent).surfaces().is_empty());

        let undef = with_field(absent, "surfaces", Some(Value::Undef));
        assert!(decoded(&undef).surfaces().is_empty());
    }

    #[test]
    fn vector_nodes_and_every_numeric_coordinate_spelling_are_accepted() {
        let mass = Value::Scalar {
            si_value: 3.0,
            dimension: DimensionVector::MASS,
        };
        let mixed = Value::Point(vec![Value::Int(2), Value::Real(0.5), mass]);
        let vector = vec3(4.0, 5.0, 6.0);
        let t = tensegrity(vec![mixed.clone(), vector.clone()], &[[0, 1]], &[], None);
        let topology = decoded(&t);

        assert_eq!(topology.nodes()[0].coordinates(), &components(&mixed));
        assert_eq!(topology.nodes()[0].si(), [2.0, 0.5, 3.0]);
        assert_eq!(topology.nodes()[1].coordinates(), &components(&vector));
        assert_eq!(topology.nodes()[1].si(), [4.0, 5.0, 6.0]);
    }

    #[test]
    fn a_value_that_is_not_a_tensegrity_is_refused_whole() {
        assert_eq!(
            refusal(&Value::Real(1.0)),
            TopologyDecodeError::NotATensegrity {
                got: Value::Real(1.0)
            }
        );

        let other = renamed(tensegrity(two_nodes(), &[[0, 1]], &[], None), "NotATensegrity");
        assert_eq!(
            refusal(&other),
            TopologyDecodeError::NotATensegrity { got: other.clone() }
        );
    }

    #[test]
    fn node_faults_are_located() {
        let base = || tensegrity(two_nodes(), &[[0, 1]], &[], None);

        assert_eq!(
            refusal(&with_field(base(), "nodes", None)),
            TopologyDecodeError::Nodes(NodesFault::NotAList { got: None })
        );
        assert_eq!(
            refusal(&with_field(base(), "nodes", Some(Value::Int(5)))),
            TopologyDecodeError::Nodes(NodesFault::NotAList {
                got: Some(Value::Int(5))
            })
        );

        let flat = Value::Point(vec![Value::length(0.0), Value::length(0.0)]);
        let with_flat_node = tensegrity(vec![point3(0.0, 0.0, 0.0), flat.clone()], &[[0, 1]], &[], None);
        assert_eq!(
            refusal(&with_flat_node),
            TopologyDecodeError::Nodes(NodesFault::NotAPoint { entry: 1, got: flat })
        );

        for bad_component in [Value::String("x".to_string()), Value::Undef] {
            let node = Value::Point(vec![Value::length(0.0), bad_component.clone(), Value::length(0.0)]);
            let t = tensegrity(vec![node, point3(1.0, 0.0, 0.0)], &[[0, 1]], &[], None);
            assert_eq!(
                refusal(&t),
                TopologyDecodeError::Nodes(NodesFault::NonNumericCoordinate { entry: 0 }),
                "component {bad_component:?}"
            );
        }
    }

    #[test]
    fn member_faults_are_located_and_labelled_with_their_group() {
        for group in GROUPS {
            let fault = |value: Option<Value>| match refusal(&line_only_with_group_rows(group, value)) {
                TopologyDecodeError::Members { group: got_group, fault } => {
                    assert_eq!(got_group, group, "fault group");
                    fault
                }
                other => panic!("{group:?}: expected a Members fault, got {other:?}"),
            };

            assert_eq!(fault(None), IndexRowFault::NotAList { got: None }, "{group:?}");
            assert_eq!(
                fault(Some(Value::Int(5))),
                IndexRowFault::NotAList {
                    got: Some(Value::Int(5))
                },
                "{group:?}"
            );
            assert_eq!(
                fault(Some(rows(vec![int_row(&[0, 1, 1])]))),
                IndexRowFault::WrongArity { entry: 0 },
                "{group:?}"
            );
            assert_eq!(
                fault(Some(rows(vec![Value::Int(3)]))),
                IndexRowFault::WrongArity { entry: 0 },
                "{group:?}"
            );
            assert_eq!(
                fault(Some(rows(vec![row(&[Value::Real(0.0), Value::Int(1)])]))),
                IndexRowFault::NonIntegerIndex { entry: 0 },
                "{group:?}"
            );
            assert_eq!(
                fault(Some(rows(vec![int_row(&[0, 5])]))),
                out_of_range(0, 1, 5, 2),
                "{group:?}"
            );
            assert_eq!(
                fault(Some(rows(vec![int_row(&[-1, 1])]))),
                out_of_range(0, 0, -1, 2),
                "{group:?}"
            );
            assert_eq!(
                fault(Some(rows(vec![int_row(&[0, 1]), int_row(&[2, 0])]))),
                out_of_range(1, 0, 2, 2),
                "{group:?}"
            );
        }
    }

    #[test]
    fn surface_faults_are_located() {
        let with_surfaces = |value: Value| {
            with_field(tensegrity(three_nodes(), &[[0, 1]], &[], None), "surfaces", Some(value))
        };

        assert_eq!(
            refusal(&with_surfaces(Value::Int(5))),
            TopologyDecodeError::Surfaces(IndexRowFault::NotAList {
                got: Some(Value::Int(5))
            })
        );
        assert_eq!(
            refusal(&with_surfaces(rows(vec![int_row(&[0, 1])]))),
            TopologyDecodeError::Surfaces(IndexRowFault::WrongArity { entry: 0 })
        );
        assert_eq!(
            refusal(&with_surfaces(rows(vec![row(&[
                Value::Real(0.0),
                Value::Int(1),
                Value::Int(2)
            ])]))),
            TopologyDecodeError::Surfaces(IndexRowFault::NonIntegerIndex { entry: 0 })
        );
        assert_eq!(
            refusal(&with_surfaces(rows(vec![int_row(&[0, 1, 9])]))),
            TopologyDecodeError::Surfaces(out_of_range(0, 2, 9, 3))
        );
    }

    #[test]
    fn faults_are_reported_in_field_order() {
        let malformed_rows = || rows(vec![int_row(&[0, 1, 2])]);
        let base = || tensegrity(three_nodes(), &[[0, 1]], &[[1, 2]], Some(&[[0, 1, 2]]));

        let nodes_and_struts = with_field(
            with_field(base(), "nodes", Some(Value::Int(5))),
            "struts",
            Some(malformed_rows()),
        );
        assert_eq!(
            refusal(&nodes_and_struts),
            TopologyDecodeError::Nodes(NodesFault::NotAList {
                got: Some(Value::Int(5))
            })
        );

        let struts_and_cables = with_field(
            with_field(base(), "struts", Some(malformed_rows())),
            "cables",
            Some(Value::Int(5)),
        );
        assert_eq!(
            refusal(&struts_and_cables),
            TopologyDecodeError::Members {
                group: MemberGroup::Strut,
                fault: IndexRowFault::WrongArity { entry: 0 },
            }
        );

        let cables_and_surfaces = with_field(
            with_field(base(), "cables", Some(malformed_rows())),
            "surfaces",
            Some(Value::Int(5)),
        );
        assert_eq!(
            refusal(&cables_and_surfaces),
            TopologyDecodeError::Members {
                group: MemberGroup::Cable,
                fault: IndexRowFault::WrongArity { entry: 0 },
            }
        );

        let struts_and_surfaces = with_field(
            with_field(base(), "struts", Some(rows(vec![int_row(&[0, 7])]))),
            "surfaces",
            Some(rows(vec![int_row(&[0, 1])])),
        );
        assert_eq!(
            refusal(&struts_and_surfaces),
            TopologyDecodeError::Members {
                group: MemberGroup::Strut,
                fault: out_of_range(0, 1, 7, 3),
            }
        );
    }

    #[test]
    fn within_a_field_faults_are_reported_by_entry_with_shape_before_range() {
        let with_struts = |value: Value| with_field(tensegrity(three_nodes(), &[], &[], None), "struts", Some(value));
        let strut_fault = |fault: IndexRowFault| TopologyDecodeError::Members {
            group: MemberGroup::Strut,
            fault,
        };

        assert_eq!(
            refusal(&with_struts(rows(vec![int_row(&[0, 5]), int_row(&[0, 1, 2])]))),
            strut_fault(out_of_range(0, 1, 5, 3))
        );
        assert_eq!(
            refusal(&with_struts(rows(vec![int_row(&[0, 1, 2]), int_row(&[0, 5])]))),
            strut_fault(IndexRowFault::WrongArity { entry: 0 })
        );
        assert_eq!(
            refusal(&with_struts(rows(vec![row(&[Value::Int(5), Value::Real(0.0)])]))),
            strut_fault(IndexRowFault::NonIntegerIndex { entry: 0 })
        );

        let numeric_fault_first = tensegrity(
            vec![
                Value::Point(vec![Value::Undef, Value::length(0.0), Value::length(0.0)]),
                Value::Point(vec![Value::length(0.0)]),
            ],
            &[],
            &[],
            None,
        );
        assert_eq!(
            refusal(&numeric_fault_first),
            TopologyDecodeError::Nodes(NodesFault::NonNumericCoordinate { entry: 0 })
        );
    }

    #[test]
    fn node_index_admits_exactly_zero_up_to_the_node_count() {
        assert_eq!(node_index(0, 3), Ok(0));
        assert_eq!(node_index(2, 3), Ok(2));
        assert_eq!(
            node_index(-1, 3),
            Err(NodeIndexOutOfRange {
                index: -1,
                node_count: 3
            })
        );
        assert_eq!(
            node_index(3, 3),
            Err(NodeIndexOutOfRange {
                index: 3,
                node_count: 3
            })
        );
    }
}
