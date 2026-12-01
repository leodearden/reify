//! Hand-built stdlib-input fixtures shared by the trampolines' decode tests,
//! and the one assertion those tests make about a decode failure.

use reify_core::ty::SelectorKind;
use reify_core::{Diagnostic, DiagnosticCode, DimensionVector, Severity};
use reify_ir::Value;
use reify_test_support::selector_fixtures::named_leaf_selector;

use crate::ComputeOutcome;
use crate::compute_targets::{scalar, structure};

/// A registry-free material instance of a CONCRETE conformer type, never
/// `ElasticMaterial` itself, so a path that names the trait proves the
/// decoder named it.
pub(crate) fn hand_built_material(fields: Vec<(&str, Value)>) -> Value {
    structure("HandBuiltSteel", fields)
}

pub(crate) fn steel_youngs_modulus() -> Value {
    scalar(2.0e11, DimensionVector::PRESSURE)
}

pub(crate) fn steel_density() -> Value {
    scalar(7850.0, DimensionVector::MASS_DENSITY)
}

/// A material with `youngs_modulus` and `density` but no `poisson_ratio`.
pub(crate) fn material_missing_poisson_ratio() -> Value {
    hand_built_material(vec![
        ("youngs_modulus", steel_youngs_modulus()),
        ("density", steel_density()),
    ])
}

/// A complete material whose `youngs_modulus` is a LENGTH.
pub(crate) fn material_with_length_youngs_modulus() -> Value {
    hand_built_material(vec![
        ("youngs_modulus", scalar(2.0e11, DimensionVector::LENGTH)),
        ("poisson_ratio", Value::Real(0.29)),
        ("density", steel_density()),
    ])
}

/// The typed target `face(body, name)` mints: a Named face leaf.
pub(crate) fn named_target(name: &str) -> Value {
    named_leaf_selector(SelectorKind::Face, name)
}

/// A `FixedSupport` carrying every field the support decoder reads.
pub(crate) fn fixed_support(target: Value) -> Value {
    structure("FixedSupport", vec![("target", target)])
}

/// A `PinnedSupport` carrying every field the support decoder reads.
pub(crate) fn pinned_support(target: Value) -> Value {
    structure("PinnedSupport", vec![("target", target)])
}

/// The unit −Z `Direction`, every load fixture's default.
pub(crate) fn down() -> Value {
    reify_test_support::values::direction_val(0.0, 0.0, -1.0)
}

/// A `PointLoad` carrying every field the load decoder reads.
pub(crate) fn point_load(force: Value, direction: Value) -> Value {
    structure(
        "PointLoad",
        vec![("force", force), ("direction", direction)],
    )
}

/// A `PressureLoad` carrying every field the load decoder reads.
pub(crate) fn pressure_load(magnitude: Value, face: Value, direction: Value) -> Value {
    structure(
        "PressureLoad",
        vec![
            ("magnitude", magnitude),
            ("face", face),
            ("direction", direction),
        ],
    )
}

/// The default `PressureDirection.Normal`.
pub(crate) fn normal_pressure_direction() -> Value {
    Value::enum_unit("PressureDirection", "Normal")
}

/// `PressureDirection.Fixed { dir: dir }`.
pub(crate) fn fixed_pressure_direction(dir: Value) -> Value {
    Value::Enum {
        type_name: "PressureDirection".to_string(),
        variant: "Fixed".to_string(),
        payload: vec![("dir".to_string(), dir)],
    }
}

/// A `Gravity` load carrying every field the load decoder reads.
pub(crate) fn gravity_load(magnitude: Value, direction: Value) -> Value {
    structure(
        "Gravity",
        vec![("magnitude", magnitude), ("direction", direction)],
    )
}

/// `value`, a StructureInstance fixture, with its `key` field replaced.
pub(crate) fn with_field(value: Value, key: &str, field: Value) -> Value {
    match value {
        Value::StructureInstance(mut data) => {
            data.fields.insert(key.to_string(), field);
            Value::StructureInstance(data)
        }
        other => panic!("with_field expects a StructureInstance, got {other:?}"),
    }
}

/// `value`, a StructureInstance fixture, without its `key` field.
pub(crate) fn without_field(value: Value, key: &str) -> Value {
    match value {
        Value::StructureInstance(mut data) => {
            data.fields.remove(&key.to_string());
            Value::StructureInstance(data)
        }
        other => panic!("without_field expects a StructureInstance, got {other:?}"),
    }
}

/// An `FDMCouponOverride` overriding nothing: every field `none`.
pub(crate) fn coupon_none() -> Value {
    structure(
        "FDMCouponOverride",
        vec![
            ("ex", Value::Option(None)),
            ("ey", Value::Option(None)),
            ("ez", Value::Option(None)),
            ("gxy", Value::Option(None)),
            ("infill_gibson_ashby_c", Value::Option(None)),
            ("infill_gibson_ashby_n", Value::Option(None)),
        ],
    )
}

/// A complete `AsPrintedOptions`: 0.4 mm lines, no coupon override,
/// transverse-isotropic.
pub(crate) fn as_printed_options() -> Value {
    structure(
        "AsPrintedOptions",
        vec![
            ("line_width", scalar(4.0e-4, DimensionVector::LENGTH)),
            ("coupon", coupon_none()),
            ("orthotropic", Value::Bool(false)),
            ("target_fidelity", Value::Int(0)),
        ],
    )
}

/// A complete `FDMProcess`: Z build axis, 0.2 mm layers, 3 walls, 4
/// top/bottom layers, 20 % gyroid infill, an ABS-like base material.
pub(crate) fn fdm_process() -> Value {
    structure(
        "FDMProcess",
        vec![
            (
                "build_direction",
                reify_test_support::values::direction_val(0.0, 0.0, 1.0),
            ),
            ("layer_height", scalar(2.0e-4, DimensionVector::LENGTH)),
            ("walls", Value::Int(3)),
            ("top_bottom_layers", Value::Int(4)),
            ("infill_density", Value::Real(0.2)),
            (
                "infill_pattern",
                Value::enum_unit("InfillPattern", "Gyroid"),
            ),
            (
                "material",
                hand_built_material(vec![
                    ("youngs_modulus", scalar(2.0e9, DimensionVector::PRESSURE)),
                    ("poisson_ratio", Value::Real(0.35)),
                    ("density", scalar(1040.0, DimensionVector::MASS_DENSITY)),
                ]),
            ),
        ],
    )
}

/// `outcome` is `Failed` quietly: no diagnostic and no structured detail.
pub(crate) fn assert_quiet_failure(outcome: &ComputeOutcome) {
    let ComputeOutcome::Failed {
        diagnostics,
        structured_detail,
    } = outcome
    else {
        panic!("expected a quiet Failed, got {outcome:?}");
    };
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(structured_detail.is_empty(), "{structured_detail:?}");
}

/// `outcome` is `Failed` with exactly one diagnostic: an Error carrying
/// `code` whose message names `path`. Returns that diagnostic, for a caller
/// that asserts more of its message.
pub(crate) fn assert_one_coded_error<'a>(
    outcome: &'a ComputeOutcome,
    code: DiagnosticCode,
    path: &str,
) -> &'a Diagnostic {
    let ComputeOutcome::Failed { diagnostics, .. } = outcome else {
        panic!("expected Failed with one {code:?} naming {path}, got {outcome:?}");
    };
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected exactly one diagnostic naming {path}, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.severity, Severity::Error, "{diagnostic:?}");
    assert_eq!(diagnostic.code, Some(code), "{diagnostic:?}");
    assert!(
        diagnostic.message.contains(path),
        "the message must name {path}: {:?}",
        diagnostic.message
    );
    diagnostic
}
