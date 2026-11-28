#[cfg(test)]
mod tests {
    use reify_core::ty::SelectorKind;
    use reify_ir::value::{LeafQuery, SelectorValue};
    use reify_ir::{GeometryHandleId, StructureInstanceData, Value};
    use reify_test_support::selector_fixtures::{leaf_selector, named_leaf_selector};

    use super::*;
    use crate::compute_targets::stdlib_inputs::{DecodeFailure, InputDecodeError};
    use crate::compute_targets::structure;

    fn support_with(target: Option<Value>) -> StructureInstanceData {
        let fields = target.into_iter().map(|t| ("target", t)).collect();
        match structure("FixedSupport", fields) {
            Value::StructureInstance(data) => *data,
            other => unreachable!("`structure` builds a StructureInstance, got {other:?}"),
        }
    }

    fn decode(target: Value) -> Result<Target, InputDecodeError> {
        decode_target(&support_with(Some(target)), "FixedSupport", "target")
    }

    fn handle(id: Option<u64>) -> Value {
        Value::GeometryHandle {
            realization_ref: reify_core::RealizationNodeId::new("TestBody", 0),
            upstream_values_hash: [0u8; 32],
            kernel_handle: id.map(GeometryHandleId),
        }
    }

    fn error_at_target(failure: DecodeFailure) -> InputDecodeError {
        InputDecodeError::new("FixedSupport", Some("target"), failure)
    }

    #[test]
    fn a_named_face_leaf_is_a_named_target() {
        assert_eq!(
            decode(named_leaf_selector(SelectorKind::Face, "root")),
            Ok(Target::Named("root".into()))
        );
    }

    #[test]
    fn a_named_leaf_of_any_kind_is_a_named_target() {
        for kind in [
            SelectorKind::Face,
            SelectorKind::Edge,
            SelectorKind::Vertex,
            SelectorKind::Body,
        ] {
            assert_eq!(
                decode(named_leaf_selector(kind, "tip")),
                Ok(Target::Named("tip".into())),
                "kind {kind:?}"
            );
        }
    }

    #[test]
    fn an_option_some_selector_unwraps() {
        let some = Value::Option(Some(Box::new(named_leaf_selector(
            SelectorKind::Face,
            "x_max",
        ))));
        assert_eq!(decode(some), Ok(Target::Named("x_max".into())));
    }

    #[test]
    fn a_predicate_or_composed_selector_is_unreadable() {
        let all = leaf_selector(SelectorKind::Face, LeafQuery::All);
        let leaf = |name: &str| match named_leaf_selector(SelectorKind::Face, name) {
            Value::Selector(sv) => sv,
            other => panic!("builder must mint a Selector, got {other:?}"),
        };
        let union = Value::Selector(
            SelectorValue::union(vec![leaf("x_min"), leaf("x_max")]).expect("same-kind union"),
        );
        for selector in [all, union] {
            match decode(selector.clone()) {
                Ok(Target::Unreadable(shown)) => assert!(!shown.is_empty()),
                other => panic!("{selector:?} must be Unreadable, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_list_of_geometry_handles_is_resolved_skipping_non_handles() {
        let list = Value::List(vec![
            handle(Some(201)),
            Value::Real(1.0),
            handle(None),
            handle(Some(202)),
        ]);
        assert_eq!(
            decode(list),
            Ok(Target::Resolved(vec![
                GeometryHandleId(201),
                GeometryHandleId(202)
            ]))
        );
    }

    #[test]
    fn an_undef_target_is_unresolved_naming_input_dot_field() {
        let unresolved = Err(error_at_target(DecodeFailure::Unresolved));
        assert_eq!(decode(Value::Undef), unresolved);
        assert_eq!(
            decode(Value::Option(Some(Box::new(Value::Undef)))),
            unresolved
        );
    }

    #[test]
    fn an_absent_or_none_target_at_a_required_position_is_missing() {
        let missing = Err(error_at_target(DecodeFailure::Missing));
        assert_eq!(decode(Value::Option(None)), missing);
        assert_eq!(
            decode_target(&support_with(None), "FixedSupport", "target"),
            missing
        );
    }

    #[test]
    fn a_bare_string_or_other_non_selector_is_a_wrong_shape() {
        for wrong in [Value::String("root".into()), Value::Real(1.0)] {
            match decode(wrong.clone()) {
                Err(InputDecodeError {
                    input: "FixedSupport",
                    field: Some("target"),
                    failure: DecodeFailure::WrongShape { expected, .. },
                }) => assert_eq!(expected, "Selector"),
                other => panic!("{wrong:?} must be WrongShape, got {other:?}"),
            }
        }
    }

    #[test]
    fn an_optional_target_reads_absent_and_none_as_no_target() {
        assert_eq!(
            decode_optional_target(&support_with(None), "PressureLoad", "target"),
            Ok(None)
        );
        assert_eq!(
            decode_optional_target(
                &support_with(Some(Value::Option(None))),
                "PressureLoad",
                "target"
            ),
            Ok(None)
        );
        assert_eq!(
            decode_optional_target(
                &support_with(Some(named_leaf_selector(SelectorKind::Face, "x_max"))),
                "PressureLoad",
                "target"
            ),
            Ok(Some(Target::Named("x_max".into())))
        );
        assert_eq!(
            decode_optional_target(&support_with(Some(Value::Undef)), "PressureLoad", "target"),
            Err(InputDecodeError::new(
                "PressureLoad",
                Some("target"),
                DecodeFailure::Unresolved
            ))
        );
    }
}
