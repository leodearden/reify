//! Decodes a `structure def Tensegrity` value (crates/reify-compiler/stdlib/tensegrity.ri).

use reify_ir::Value;

/// A decoded `Tensegrity`: every member and surface index is below `nodes().len()`.
#[derive(Debug, Clone, PartialEq)]
pub struct TensegrityTopology {
    nodes: Vec<TensegrityNode>,
    members: Vec<(usize, usize, MemberGroup)>,
    surfaces: Vec<(usize, usize, usize)>,
}

/// One node: its authored coordinate Values and their SI numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct TensegrityNode {
    coordinates: [Value; 3],
    si: [f64; 3],
}

/// The `Tensegrity` field a member was declared in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberGroup {
    Strut,
    Cable,
}

/// A node index outside `0..node_count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeIndexOutOfRange {
    pub index: i64,
    pub node_count: usize,
}

/// Why a value is not a decodable `Tensegrity`, located by field.
#[derive(Debug, Clone, PartialEq)]
pub enum TopologyDecodeError {
    NotATensegrity {
        got: Box<Value>,
    },
    Nodes(NodesFault),
    Members {
        group: MemberGroup,
        fault: IndexRowFault,
    },
    Surfaces(IndexRowFault),
}

/// A fault in the `nodes` field.
#[derive(Debug, Clone, PartialEq)]
pub enum NodesFault {
    NotAList { got: Option<Box<Value>> },
    NotAPoint { entry: usize, got: Box<Value> },
    NonNumericCoordinate { entry: usize },
}

/// A fault in a list of node-index rows (`struts`, `cables` or `surfaces`).
#[derive(Debug, Clone, PartialEq)]
pub enum IndexRowFault {
    NotAList {
        got: Option<Box<Value>>,
    },
    WrongArity {
        entry: usize,
    },
    NonIntegerIndex {
        entry: usize,
    },
    OutOfRange {
        entry: usize,
        slot: usize,
        error: NodeIndexOutOfRange,
    },
}

/// The one range check for a node index.
pub fn node_index(index: i64, node_count: usize) -> Result<usize, NodeIndexOutOfRange> {
    match usize::try_from(index) {
        Ok(position) if position < node_count => Ok(position),
        _ => Err(NodeIndexOutOfRange { index, node_count }),
    }
}

impl TensegrityTopology {
    pub fn from_value(value: &Value) -> Result<Self, TopologyDecodeError> {
        let fields = match value {
            Value::StructureInstance(data) if data.type_name == "Tensegrity" => &data.fields,
            _ => {
                return Err(TopologyDecodeError::NotATensegrity {
                    got: Box::new(value.clone()),
                });
            }
        };

        let nodes = decode_nodes(fields.get("nodes")).map_err(TopologyDecodeError::Nodes)?;
        let node_count = nodes.len();

        let mut members = Vec::new();
        for group in [MemberGroup::Strut, MemberGroup::Cable] {
            let rows = decode_index_rows(fields.get(group.field()), node_count)
                .map_err(|fault| TopologyDecodeError::Members { group, fault })?;
            members.extend(rows.into_iter().map(|[from, to]| (from, to, group)));
        }

        // The solver has always read an `Undef` `surfaces` as a line-only net.
        // The viewport shares that one acceptance set instead of propagating
        // Undef, so the two consumers cannot disagree on what a net contains.
        let surfaces = match fields.get("surfaces") {
            None | Some(Value::Undef) => Vec::new(),
            present => decode_index_rows(present, node_count)
                .map_err(TopologyDecodeError::Surfaces)?
                .into_iter()
                .map(|[a, b, c]| (a, b, c))
                .collect(),
        };

        Ok(Self {
            nodes,
            members,
            surfaces,
        })
    }

    pub fn nodes(&self) -> &[TensegrityNode] {
        &self.nodes
    }

    /// Struts, then cables, each in declaration order.
    pub fn members(&self) -> &[(usize, usize, MemberGroup)] {
        &self.members
    }

    pub fn surfaces(&self) -> &[(usize, usize, usize)] {
        &self.surfaces
    }
}

impl TensegrityNode {
    pub fn coordinates(&self) -> &[Value; 3] {
        &self.coordinates
    }

    pub fn si(&self) -> [f64; 3] {
        self.si
    }

    fn decode(entry: usize, node: &Value) -> Result<Self, NodesFault> {
        let coordinates: [Value; 3] = match node {
            Value::Point(components) | Value::Vector(components) => {
                <&[Value; 3]>::try_from(components.as_slice()).ok().cloned()
            }
            _ => None,
        }
        .ok_or_else(|| NodesFault::NotAPoint {
            entry,
            got: Box::new(node.clone()),
        })?;

        let mut si = [0.0; 3];
        for (number, component) in si.iter_mut().zip(&coordinates) {
            *number = component
                .as_f64()
                .ok_or(NodesFault::NonNumericCoordinate { entry })?;
        }
        Ok(Self { coordinates, si })
    }
}

impl MemberGroup {
    pub fn field(self) -> &'static str {
        match self {
            MemberGroup::Strut => "struts",
            MemberGroup::Cable => "cables",
        }
    }
}

fn decode_nodes(value: Option<&Value>) -> Result<Vec<TensegrityNode>, NodesFault> {
    let Some(Value::List(entries)) = value else {
        return Err(NodesFault::NotAList {
            got: value.cloned().map(Box::new),
        });
    };
    entries
        .iter()
        .enumerate()
        .map(|(entry, node)| TensegrityNode::decode(entry, node))
        .collect()
}

fn decode_index_rows<const ARITY: usize>(
    value: Option<&Value>,
    node_count: usize,
) -> Result<Vec<[usize; ARITY]>, IndexRowFault> {
    let Some(Value::List(rows)) = value else {
        return Err(IndexRowFault::NotAList {
            got: value.cloned().map(Box::new),
        });
    };
    rows.iter()
        .enumerate()
        .map(|(entry, row)| decode_index_row(entry, row, node_count))
        .collect()
}

fn decode_index_row<const ARITY: usize>(
    entry: usize,
    row: &Value,
    node_count: usize,
) -> Result<[usize; ARITY], IndexRowFault> {
    let items: &[Value; ARITY] = match row {
        Value::List(items) => items.as_slice().try_into().ok(),
        _ => None,
    }
    .ok_or(IndexRowFault::WrongArity { entry })?;

    let mut indices = [0_i64; ARITY];
    for (index, item) in indices.iter_mut().zip(items) {
        let Value::Int(integer) = item else {
            return Err(IndexRowFault::NonIntegerIndex { entry });
        };
        *index = *integer;
    }

    let mut positions = [0_usize; ARITY];
    for (slot, (position, &index)) in positions.iter_mut().zip(&indices).enumerate() {
        *position = node_index(index, node_count).map_err(|error| IndexRowFault::OutOfRange {
            entry,
            slot,
            error,
        })?;
    }
    Ok(positions)
}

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
        with_field(
            tensegrity(two_nodes(), &[], &[], None),
            group_key(group),
            value,
        )
    }

    #[test]
    fn decodes_members_in_struts_then_cables_order_with_surfaces() {
        let nodes = vec![
            point3(0.0, 0.0, 0.0),
            point3(1.0, 0.0, 0.0),
            point3(0.0, 2.0, 0.0),
            point3(0.0, 0.0, 3.0),
        ];
        let t = tensegrity(
            nodes.clone(),
            &[[0, 2], [1, 3]],
            &[[0, 1], [1, 2]],
            Some(&[[0, 1, 2], [1, 2, 3]]),
        );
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
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 2.0, 0.0],
                [0.0, 0.0, 3.0]
            ]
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
        assert_eq!(
            decoded(&struts_only).members(),
            &[(0, 1, MemberGroup::Strut)]
        );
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
                got: Box::new(Value::Real(1.0))
            }
        );

        let other = renamed(
            tensegrity(two_nodes(), &[[0, 1]], &[], None),
            "NotATensegrity",
        );
        assert_eq!(
            refusal(&other),
            TopologyDecodeError::NotATensegrity {
                got: Box::new(other.clone())
            }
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
                got: Some(Box::new(Value::Int(5)))
            })
        );

        let flat = Value::Point(vec![Value::length(0.0), Value::length(0.0)]);
        let with_flat_node = tensegrity(
            vec![point3(0.0, 0.0, 0.0), flat.clone()],
            &[[0, 1]],
            &[],
            None,
        );
        assert_eq!(
            refusal(&with_flat_node),
            TopologyDecodeError::Nodes(NodesFault::NotAPoint {
                entry: 1,
                got: Box::new(flat)
            })
        );

        for bad_component in [Value::String("x".to_string()), Value::Undef] {
            let node = Value::Point(vec![
                Value::length(0.0),
                bad_component.clone(),
                Value::length(0.0),
            ]);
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
            let fault =
                |value: Option<Value>| match refusal(&line_only_with_group_rows(group, value)) {
                    TopologyDecodeError::Members {
                        group: got_group,
                        fault,
                    } => {
                        assert_eq!(got_group, group, "fault group");
                        fault
                    }
                    other => panic!("{group:?}: expected a Members fault, got {other:?}"),
                };

            assert_eq!(
                fault(None),
                IndexRowFault::NotAList { got: None },
                "{group:?}"
            );
            assert_eq!(
                fault(Some(Value::Int(5))),
                IndexRowFault::NotAList {
                    got: Some(Box::new(Value::Int(5)))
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
            with_field(
                tensegrity(three_nodes(), &[[0, 1]], &[], None),
                "surfaces",
                Some(value),
            )
        };

        assert_eq!(
            refusal(&with_surfaces(Value::Int(5))),
            TopologyDecodeError::Surfaces(IndexRowFault::NotAList {
                got: Some(Box::new(Value::Int(5)))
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
                got: Some(Box::new(Value::Int(5)))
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
        let with_struts = |value: Value| {
            with_field(
                tensegrity(three_nodes(), &[], &[], None),
                "struts",
                Some(value),
            )
        };
        let strut_fault = |fault: IndexRowFault| TopologyDecodeError::Members {
            group: MemberGroup::Strut,
            fault,
        };

        assert_eq!(
            refusal(&with_struts(rows(vec![
                int_row(&[0, 5]),
                int_row(&[0, 1, 2])
            ]))),
            strut_fault(out_of_range(0, 1, 5, 3))
        );
        assert_eq!(
            refusal(&with_struts(rows(vec![
                int_row(&[0, 1, 2]),
                int_row(&[0, 5])
            ]))),
            strut_fault(IndexRowFault::WrongArity { entry: 0 })
        );
        assert_eq!(
            refusal(&with_struts(rows(vec![row(&[
                Value::Int(5),
                Value::Real(0.0)
            ])]))),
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
