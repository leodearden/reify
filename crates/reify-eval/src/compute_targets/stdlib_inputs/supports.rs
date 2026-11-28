//! The decode of a solver's `supports : List<Support>` input.
//!
//! Undef policy: an unresolved item or list propagates as `Unresolved`,
//! which [`InputDecodeError::into_failed`] turns into the quiet `Failed`
//! (Undef in, Undef out). An unresolved target is a support whose kind is
//! known but whose place is not, so it decodes to [`Target::Unresolved`] and
//! each solver states what that means for its boundary conditions
//! (esc-8683-2): the elastic cantilever treats it as a support it does not
//! realize, modal refuses it with the quiet `Failed`.

use reify_ir::Value;
use reify_solver_elastic::SupportKind;

use super::{DecodeFailure, InputDecodeError, Target, decode_target, structure_fields};

/// The trait every support conforms to: the path of a support whose kind is
/// not known.
const SUPPORT: &str = "Support";

/// The declared field that places a support.
const TARGET_FIELD: &str = "target";

/// The stdlib structure that declares each support kind: the one statement
/// of that fact.
const SUPPORT_KINDS: [(&str, SupportKind); 2] = [
    ("FixedSupport", SupportKind::Fixed),
    ("PinnedSupport", SupportKind::Pinned),
];

const SUPPORT_STRUCTURES: [&str; SUPPORT_KINDS.len()] = {
    let mut names = [""; SUPPORT_KINDS.len()];
    let mut i = 0;
    while i < SUPPORT_KINDS.len() {
        names[i] = SUPPORT_KINDS[i].0;
        i += 1;
    }
    names
};

/// One declared support: what it constrains and where.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SupportSpec {
    pub kind: SupportKind,
    pub target: Target,
}

impl SupportSpec {
    /// The quiet `Unresolved` failure at this support's `target`, for a
    /// solver that refuses a support whose place is not known yet.
    pub(crate) fn unresolved_target(&self) -> InputDecodeError {
        InputDecodeError::new(
            support_structure_name(self.kind),
            Some(TARGET_FIELD),
            DecodeFailure::Unresolved,
        )
    }
}

/// The positional `supports` input, one [`SupportSpec`] per item in order.
pub(crate) fn decode_supports(value: &Value) -> Result<Vec<SupportSpec>, InputDecodeError> {
    match value {
        Value::List(items) => items.iter().map(decode_support).collect(),
        Value::Undef => Err(InputDecodeError::new(
            "supports",
            None,
            DecodeFailure::Unresolved,
        )),
        other => Err(InputDecodeError::wrong_shape(
            "supports",
            None,
            "List",
            format!("{other:?}"),
        )),
    }
}

/// The stdlib structure that declares `kind`.
pub(crate) fn support_structure_name(kind: SupportKind) -> &'static str {
    SUPPORT_KINDS
        .iter()
        .find(|(_, declared)| *declared == kind)
        .map(|(structure, _)| *structure)
        .expect("SUPPORT_KINDS lists every SupportKind")
}

fn decode_support(item: &Value) -> Result<SupportSpec, InputDecodeError> {
    let data = structure_fields(item, SUPPORT)?;
    let (structure, kind) = SUPPORT_KINDS
        .iter()
        .find(|(structure, _)| *structure == data.type_name)
        .copied()
        .ok_or_else(|| {
            InputDecodeError::new(
                SUPPORT,
                None,
                DecodeFailure::UnknownVariant {
                    got: data.type_name.clone(),
                    supported: &SUPPORT_STRUCTURES,
                },
            )
        })?;
    Ok(SupportSpec {
        kind,
        target: decode_target(data, structure, TARGET_FIELD)?,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use reify_core::DiagnosticCode;
    use reify_ir::{GeometryHandleId, Value};
    use reify_solver_elastic::SupportKind;

    use super::*;
    use crate::compute_targets::stdlib_inputs::test_support::{
        assert_one_coded_error, fixed_support, named_target, pinned_support,
    };
    use crate::compute_targets::stdlib_inputs::{DecodeFailure, InputDecodeError, Target};
    use crate::compute_targets::structure;

    const TARGET: &str = "solve_elastic_static_trampoline";

    fn decode(items: Vec<Value>) -> Result<Vec<SupportSpec>, InputDecodeError> {
        decode_supports(&Value::List(items))
    }

    #[test]
    fn fixed_and_pinned_supports_decode_in_order_to_their_kinds() {
        assert_eq!(
            decode(vec![
                fixed_support(named_target("root")),
                pinned_support(named_target("x_max")),
            ]),
            Ok(vec![
                SupportSpec {
                    kind: SupportKind::Fixed,
                    target: Target::Named("root".into()),
                },
                SupportSpec {
                    kind: SupportKind::Pinned,
                    target: Target::Named("x_max".into()),
                },
            ])
        );
    }

    #[test]
    fn a_resolved_handle_list_target_decodes() {
        let handle = Value::GeometryHandle {
            realization_ref: reify_core::RealizationNodeId::new("TestBody", 0),
            upstream_values_hash: [0u8; 32],
            kernel_handle: Some(GeometryHandleId(201)),
        };
        assert_eq!(
            decode(vec![pinned_support(Value::List(vec![handle]))]),
            Ok(vec![SupportSpec {
                kind: SupportKind::Pinned,
                target: Target::Resolved(vec![GeometryHandleId(201)]),
            }])
        );
    }

    #[test]
    fn an_unknown_support_kind_is_an_unknown_variant_naming_the_trait() {
        let roller = structure("RollerSupport", vec![("target", named_target("root"))]);
        let err = decode(vec![roller]).expect_err("an unknown kind is refused");
        assert_eq!(
            err,
            InputDecodeError::new(
                "Support",
                None,
                DecodeFailure::UnknownVariant {
                    got: "RollerSupport".into(),
                    supported: &["FixedSupport", "PinnedSupport"],
                },
            )
        );
        assert_one_coded_error(
            &err.into_failed(TARGET),
            DiagnosticCode::ComputeInputMalformed,
            "RollerSupport",
        );
    }

    #[test]
    fn a_non_structure_item_is_not_a_structure_at_the_trait() {
        for item in [Value::Real(1.0), Value::Map(BTreeMap::new())] {
            match decode(vec![item.clone()]) {
                Err(InputDecodeError {
                    input: "Support",
                    field: None,
                    failure: DecodeFailure::NotAStructure { .. },
                }) => {}
                other => panic!("{item:?} must be NotAStructure at Support, got {other:?}"),
            }
        }
    }

    #[test]
    fn an_undef_item_or_list_is_unresolved() {
        assert!(
            decode(vec![Value::Undef])
                .expect_err("an Undef item")
                .is_unresolved()
        );
        assert!(
            decode_supports(&Value::Undef)
                .expect_err("an Undef list")
                .is_unresolved()
        );
    }

    #[test]
    fn an_undef_target_decodes_to_an_unresolved_target() {
        assert_eq!(
            decode(vec![fixed_support(Value::Undef)]),
            Ok(vec![SupportSpec {
                kind: SupportKind::Fixed,
                target: Target::Unresolved,
            }])
        );
    }

    #[test]
    fn a_support_without_a_target_is_missing_at_its_own_structure() {
        assert_eq!(
            decode(vec![structure("FixedSupport", vec![])]),
            Err(InputDecodeError::missing("FixedSupport", "target"))
        );
    }

    #[test]
    fn a_non_list_supports_is_a_wrong_shape() {
        match decode_supports(&fixed_support(named_target("root"))) {
            Err(InputDecodeError {
                input: "supports",
                field: None,
                failure: DecodeFailure::WrongShape { expected, .. },
            }) => assert_eq!(expected, "List"),
            other => panic!("a bare support must be WrongShape at supports, got {other:?}"),
        }
    }

    #[test]
    fn the_structure_name_of_a_kind_round_trips_through_the_decode() {
        for kind in [SupportKind::Fixed, SupportKind::Pinned] {
            let support = structure(
                support_structure_name(kind),
                vec![("target", named_target("root"))],
            );
            assert_eq!(
                decode(vec![support]).map(|specs| specs[0].kind),
                Ok(kind),
                "{kind:?}"
            );
        }
        assert_eq!(support_structure_name(SupportKind::Pinned), "PinnedSupport");
    }
}
