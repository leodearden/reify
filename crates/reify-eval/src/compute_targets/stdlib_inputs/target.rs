//! The decode of a typed FEA load or support target: a `Selector` position
//! (`FixedSupport.target`, `PressureLoad.face`), or the face-handle list the
//! build resolves such a selector to (the task-4092 realized-mesh seam).
//!
//! The read is kernel-less: the trampoline sees the `Value::Selector` the
//! named-leaf ctor minted, never a live kernel. Bmig2-consume (#5313, PRD
//! `docs/prds/v0_6/fea-load-support-selector-migration.md` D9) replaces the
//! name read with real selector → FE node-set resolution.
//!
//! An `Undef` target decodes to [`Target::Unresolved`], not to an error:
//! each consumer states what an unrealized target means for its solve
//! (esc-8683-2).

use std::fmt;

use reify_ir::value::{GeometryHandleRef, LeafQuery, SelectorNode, SelectorValue};
use reify_ir::{GeometryHandleId, StructureInstanceData, Value};

use super::{InputDecodeError, required_value};

/// What a load or support target names.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    /// The single `Named` leaf of a selector of any kind: `face(body, "root")`
    /// is `Named("root")`.
    Named(String),
    /// The kernel handles the build resolved the selector to.
    Resolved(Vec<GeometryHandleId>),
    /// A selector no kernel-less read can name (a predicate or a composed
    /// selector), shown for diagnostics.
    Unreadable(String),
    /// The target position held `Undef`: the selector was never evaluated.
    Unresolved,
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::Named(name) => write!(f, "{name:?}"),
            Target::Resolved(handles) => {
                write!(f, "{} resolved handle(s) {handles:?}", handles.len())
            }
            Target::Unreadable(selector) => f.write_str(selector),
            Target::Unresolved => f.write_str("unresolved (undef)"),
        }
    }
}

/// The target at the required field `field` of `data`, part of `input`:
/// absent or `none` is `Missing`, `Undef` is [`Target::Unresolved`], and any
/// value that is neither a selector nor a handle list, a bare `String`
/// included (D8), is a `WrongShape`.
pub(crate) fn decode_target(
    data: &StructureInstanceData,
    input: &'static str,
    field: &'static str,
) -> Result<Target, InputDecodeError> {
    match required_value(data, input, field)? {
        Value::Selector(SelectorValue {
            node:
                SelectorNode::Leaf {
                    query: LeafQuery::Named(name),
                    ..
                },
            ..
        }) => Ok(Target::Named(name.clone())),
        Value::Selector(selector) => Ok(Target::Unreadable(format!("{selector:?}"))),
        Value::List(items) => Ok(Target::Resolved(
            items.iter().filter_map(kernel_handle).collect(),
        )),
        Value::Undef => Ok(Target::Unresolved),
        other => Err(InputDecodeError::wrong_shape(
            input,
            Some(field),
            "Selector",
            format!("{other:?}"),
        )),
    }
}

/// [`decode_target`] for an `Option`-typed position: absent or `none` is no
/// target.
pub(crate) fn decode_optional_target(
    data: &StructureInstanceData,
    input: &'static str,
    field: &'static str,
) -> Result<Option<Target>, InputDecodeError> {
    match data.fields.get(field) {
        None | Some(Value::Option(None)) => Ok(None),
        Some(_) => decode_target(data, input, field).map(Some),
    }
}

/// The live kernel handle of a realized `Value::GeometryHandle`; `None` for
/// any other value or an unrealized handle.
fn kernel_handle(value: &Value) -> Option<GeometryHandleId> {
    GeometryHandleRef::from_geometry_handle(value)?.kernel_handle
}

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
    fn an_undef_target_is_an_unresolved_target() {
        assert_eq!(decode(Value::Undef), Ok(Target::Unresolved));
        assert_eq!(
            decode(Value::Option(Some(Box::new(Value::Undef)))),
            Ok(Target::Unresolved)
        );
        assert_eq!(Target::Unresolved.to_string(), "unresolved (undef)");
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
            Ok(Some(Target::Unresolved))
        );
    }
}
