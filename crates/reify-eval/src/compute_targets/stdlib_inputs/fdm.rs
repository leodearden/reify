//! The FDM structure family's decoders: `FDMProcess`, `AsPrintedOptions`
//! and `FDMCouponOverride`.
//!
//! Undef policy (ruling R5 B1; PRD `dimension-checked-readers.md` decision 2
//! / row B6): every position is `Unresolved` on `Undef`, so a trampoline fails
//! quietly through `into_failed`.

use reify_fdm::{BaseElastic, CouponOverride, InfillPattern};
use reify_ir::{StructureInstanceData, UnitVec3};
use reify_solver_elastic::IsotropicElastic;

use super::{
    DecodeStdlibInput, InputDecodeError, optional_field, read_vec3, required_bool, required_count,
    required_enum, required_field, required_finite_field, required_structure, required_value,
    spellings_of,
};
use crate::arg_acceptance::{density_spec, dimensionless_spec, length_spec, pressure_spec};

/// The `FDMProcess` params the FDM trampolines read, in SI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FdmProcess {
    pub(crate) build_direction: UnitVec3,
    pub(crate) layer_height: f64,
    pub(crate) walls: u32,
    pub(crate) top_bottom_layers: u32,
    pub(crate) infill_density: f64,
    pub(crate) infill_pattern: InfillPattern,
    pub(crate) material: BaseElastic,
}

impl DecodeStdlibInput for FdmProcess {
    const STRUCTURE: &'static str = "FDMProcess";

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(FdmProcess {
            build_direction: build_direction(data)?,
            layer_height: required_finite_field(
                data,
                Self::STRUCTURE,
                "layer_height",
                &length_spec(),
            )?,
            walls: required_count(data, Self::STRUCTURE, "walls")?,
            top_bottom_layers: required_count(data, Self::STRUCTURE, "top_bottom_layers")?,
            infill_density: infill_density(data)?,
            infill_pattern: infill_pattern(data)?,
            material: base_material(required_structure(data, Self::STRUCTURE, "material")?)?,
        })
    }
}

/// `FDMProcess.build_direction`, normalised: a zero or non-finite direction
/// is a `WrongShape`.
fn build_direction(process: &StructureInstanceData) -> Result<UnitVec3, InputDecodeError> {
    const KEY: &str = "build_direction";
    let input = FdmProcess::STRUCTURE;
    let vector = read_vec3(
        required_value(process, input, KEY)?,
        input,
        Some(KEY),
        &dimensionless_spec(),
    )?;
    UnitVec3::from_vector(vector).map_err(|fault| {
        InputDecodeError::wrong_shape(
            input,
            Some(KEY),
            "a non-zero, finite direction",
            format!("{vector:?} ({fault})"),
        )
    })
}

/// `FDMProcess.infill_density`, a volume fraction in (0, 1]: any other value,
/// NaN included, is a `WrongShape`.
fn infill_density(process: &StructureInstanceData) -> Result<f64, InputDecodeError> {
    const KEY: &str = "infill_density";
    let input = FdmProcess::STRUCTURE;
    let density = required_field(process, input, KEY, &dimensionless_spec())?;
    if density > 0.0 && density <= 1.0 {
        Ok(density)
    } else {
        Err(InputDecodeError::wrong_shape(
            input,
            Some(KEY),
            "a volume fraction in (0, 1]",
            density.to_string(),
        ))
    }
}

/// The `.ri` spelling of each [`InfillPattern`]: the one statement of that
/// fact.
const INFILL_PATTERNS: [(&str, InfillPattern); 5] = [
    ("Gyroid", InfillPattern::Gyroid),
    ("Cubic", InfillPattern::Cubic),
    ("Grid", InfillPattern::Grid),
    ("Triangular", InfillPattern::Triangular),
    ("Honeycomb", InfillPattern::Honeycomb),
];

const INFILL_PATTERN_NAMES: [&str; INFILL_PATTERNS.len()] = spellings_of(&INFILL_PATTERNS);

/// `FDMProcess.infill_pattern`: a variant outside [`INFILL_PATTERNS`] is an
/// `UnknownVariant`.
fn infill_pattern(process: &StructureInstanceData) -> Result<InfillPattern, InputDecodeError> {
    required_enum(
        process,
        FdmProcess::STRUCTURE,
        "infill_pattern",
        &INFILL_PATTERNS,
        &INFILL_PATTERN_NAMES,
    )
}

/// `FDMProcess.material`: the isotropic pair plus `density`, every path named
/// by the `ElasticMaterial` trait.
fn base_material(material: &StructureInstanceData) -> Result<BaseElastic, InputDecodeError> {
    let elastic = IsotropicElastic::decode_fields(material)?;
    Ok(BaseElastic {
        youngs_modulus: elastic.youngs_modulus,
        poisson_ratio: elastic.poisson_ratio,
        density: required_field(
            material,
            IsotropicElastic::STRUCTURE,
            "density",
            &density_spec(),
        )?,
    })
}

/// The `AsPrintedOptions` params the as-printed trampolines read, in SI.
/// `target_fidelity` is not decoded (#7087).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AsPrintedOptions {
    pub(crate) line_width: f64,
    pub(crate) coupon: CouponOverride,
    pub(crate) orthotropic: bool,
}

impl DecodeStdlibInput for AsPrintedOptions {
    const STRUCTURE: &'static str = "AsPrintedOptions";

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(AsPrintedOptions {
            line_width: required_finite_field(data, Self::STRUCTURE, "line_width", &length_spec())?,
            coupon: CouponOverride::decode_fields(required_structure(
                data,
                Self::STRUCTURE,
                "coupon",
            )?)?,
            orthotropic: required_bool(data, Self::STRUCTURE, "orthotropic")?,
        })
    }
}

/// `FDMCouponOverride`: each `none` field is no override.
impl DecodeStdlibInput for CouponOverride {
    const STRUCTURE: &'static str = "FDMCouponOverride";

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        let modulus =
            |key: &'static str| optional_field(data, Self::STRUCTURE, key, &pressure_spec());
        let coefficient =
            |key: &'static str| optional_field(data, Self::STRUCTURE, key, &dimensionless_spec());
        Ok(CouponOverride {
            ex: modulus("ex")?,
            ey: modulus("ey")?,
            ez: modulus("ez")?,
            gxy: modulus("gxy")?,
            infill_c: coefficient("infill_gibson_ashby_c")?,
            infill_n: coefficient("infill_gibson_ashby_n")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use reify_core::{DiagnosticCode, DimensionVector};
    use reify_fdm::{BaseElastic, CouponOverride, InfillPattern};
    use reify_ir::{UnitVec3, Value};

    use super::super::test_support::{
        as_printed_options, assert_one_coded_error, coupon_none, fdm_process, hand_built_material,
        with_field, without_field,
    };
    use super::super::{DecodeFailure, DecodeStdlibInput, InputDecodeError};
    use super::{AsPrintedOptions, FdmProcess};
    use crate::arg_acceptance::FieldRejection;
    use crate::compute_targets::scalar;

    fn at(input: &'static str, key: &'static str, failure: DecodeFailure) -> InputDecodeError {
        InputDecodeError::new(input, Some(key), failure)
    }

    fn process_with(key: &str, field: Value) -> Value {
        with_field(fdm_process(), key, field)
    }

    fn assert_wrong_shape_at<T: std::fmt::Debug>(
        decoded: Result<T, InputDecodeError>,
        input: &str,
        key: &str,
    ) {
        match decoded {
            Err(InputDecodeError {
                input: got_input,
                field: Some(field),
                failure: DecodeFailure::WrongShape { .. },
            }) => assert_eq!((got_input, field), (input, key)),
            other => panic!("expected WrongShape at {input}.{key}, got {other:?}"),
        }
    }

    fn assert_rejected_at<T: std::fmt::Debug>(decoded: Result<T, InputDecodeError>, path: &str) {
        match decoded {
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path: got_path, .. }),
                ..
            }) => assert_eq!(got_path, path),
            other => panic!("expected Rejected at {path}, got {other:?}"),
        }
    }

    // ── FDMProcess ───────────────────────────────────────────────────────────

    #[test]
    fn a_complete_process_decodes_every_field_it_declares() {
        assert_eq!(
            FdmProcess::decode(&fdm_process()),
            Ok(FdmProcess {
                build_direction: UnitVec3::from_vector([0.0, 0.0, 1.0]).expect("+Z is a direction"),
                layer_height: 2.0e-4,
                walls: 3,
                top_bottom_layers: 4,
                infill_density: 0.2,
                infill_pattern: InfillPattern::Gyroid,
                material: BaseElastic {
                    youngs_modulus: 2.0e9,
                    poisson_ratio: 0.35,
                    density: 1040.0,
                },
            })
        );
    }

    #[test]
    fn a_direction_build_direction_decodes_to_the_unit_vector_it_holds() {
        let decoded = FdmProcess::decode(&process_with(
            "build_direction",
            reify_test_support::values::direction_val(1.0, 2.0, 3.0),
        ))
        .expect("a Direction build direction decodes");
        assert_eq!(
            decoded.build_direction,
            UnitVec3::from_vector([1.0, 2.0, 3.0]).expect("a non-zero direction")
        );
    }

    /// A vector is never read as a build axis, the old `vec3(0, 0, 1)`
    /// default spelling included: never +Z.
    #[test]
    fn a_build_direction_that_is_not_a_direction_is_the_decoders_refusal() {
        let millimetres = Value::Vector(vec![
            scalar(0.0, DimensionVector::LENGTH),
            scalar(0.0, DimensionVector::LENGTH),
            scalar(1.0e-3, DimensionVector::LENGTH),
        ]);
        for refused in [
            reify_test_support::vec3_dimensionless(0.0, 0.0, 1.0),
            reify_test_support::vec3_dimensionless(0.0, 0.0, 0.0),
            millimetres,
            Value::Real(1.0),
        ] {
            let refusal = reify_ir::decode_direction(&refused)
                .expect_err("the decoder refuses a non-Direction");
            assert_eq!(
                FdmProcess::decode(&process_with("build_direction", refused)),
                Err(at(
                    "FDMProcess",
                    "build_direction",
                    DecodeFailure::DatumRefused(refusal)
                ))
            );
        }
    }

    #[test]
    fn an_undef_build_direction_is_unresolved_and_an_absent_one_missing() {
        assert_eq!(
            FdmProcess::decode(&process_with("build_direction", Value::Undef)),
            Err(at(
                "FDMProcess",
                "build_direction",
                DecodeFailure::Unresolved
            ))
        );
        assert_eq!(
            FdmProcess::decode(&without_field(fdm_process(), "build_direction")),
            Err(at("FDMProcess", "build_direction", DecodeFailure::Missing))
        );
    }

    #[test]
    fn a_missing_layer_height_is_missing_and_an_undef_one_unresolved() {
        assert_eq!(
            FdmProcess::decode(&without_field(fdm_process(), "layer_height")),
            Err(at("FDMProcess", "layer_height", DecodeFailure::Missing))
        );
        assert_eq!(
            FdmProcess::decode(&process_with("layer_height", Value::Undef)),
            Err(at("FDMProcess", "layer_height", DecodeFailure::Unresolved))
        );
    }

    #[test]
    fn an_undef_process_is_unresolved() {
        assert_eq!(
            FdmProcess::decode(&Value::Undef),
            Err(InputDecodeError::new(
                "FDMProcess",
                None,
                DecodeFailure::Unresolved
            ))
        );
    }

    #[test]
    fn a_negative_wall_count_is_a_wrong_shape() {
        assert_wrong_shape_at(
            FdmProcess::decode(&process_with("walls", Value::Int(-1))),
            "FDMProcess",
            "walls",
        );
    }

    #[test]
    fn an_infill_density_outside_its_volume_fraction_domain_is_a_wrong_shape() {
        for outside in [0.0, -0.1, 1.5, f64::NAN, f64::INFINITY] {
            assert_wrong_shape_at(
                FdmProcess::decode(&process_with("infill_density", Value::Real(outside))),
                "FDMProcess",
                "infill_density",
            );
        }
    }

    #[test]
    fn a_solid_infill_density_decodes() {
        assert_eq!(
            FdmProcess::decode(&process_with("infill_density", Value::Real(1.0)))
                .map(|p| p.infill_density),
            Ok(1.0)
        );
    }

    #[test]
    fn an_unknown_infill_pattern_is_an_unknown_variant_naming_the_supported_set() {
        let err = FdmProcess::decode(&process_with(
            "infill_pattern",
            Value::enum_unit("InfillPattern", "Spiral"),
        ))
        .expect_err("Spiral is not an InfillPattern");
        assert_eq!(
            err,
            InputDecodeError::new(
                "FDMProcess",
                Some("infill_pattern"),
                DecodeFailure::UnknownVariant {
                    got: "Spiral".into(),
                    supported: &["Gyroid", "Cubic", "Grid", "Triangular", "Honeycomb"],
                },
            )
        );
        let outcome = err.into_failed("fdm_slice");
        assert_one_coded_error(
            &outcome,
            DiagnosticCode::ComputeInputMalformed,
            "FDMProcess.infill_pattern",
        );
        assert_one_coded_error(&outcome, DiagnosticCode::ComputeInputMalformed, "Spiral");
    }

    #[test]
    fn every_known_infill_pattern_decodes_to_its_variant() {
        for (name, pattern) in [
            ("Gyroid", InfillPattern::Gyroid),
            ("Cubic", InfillPattern::Cubic),
            ("Grid", InfillPattern::Grid),
            ("Triangular", InfillPattern::Triangular),
            ("Honeycomb", InfillPattern::Honeycomb),
        ] {
            let decoded = FdmProcess::decode(&process_with(
                "infill_pattern",
                Value::enum_unit("InfillPattern", name),
            ));
            assert_eq!(decoded.map(|p| p.infill_pattern), Ok(pattern), "{name}");
        }
    }

    #[test]
    fn a_missing_or_incomplete_material_is_missing_at_its_path() {
        assert_eq!(
            FdmProcess::decode(&without_field(fdm_process(), "material")),
            Err(at("FDMProcess", "material", DecodeFailure::Missing))
        );
        let no_density = hand_built_material(vec![
            ("youngs_modulus", scalar(2.0e9, DimensionVector::PRESSURE)),
            ("poisson_ratio", Value::Real(0.35)),
        ]);
        assert_eq!(
            FdmProcess::decode(&process_with("material", no_density)),
            Err(at("ElasticMaterial", "density", DecodeFailure::Missing))
        );
        let no_poisson_ratio = hand_built_material(vec![
            ("youngs_modulus", scalar(2.0e9, DimensionVector::PRESSURE)),
            ("density", scalar(1040.0, DimensionVector::MASS_DENSITY)),
        ]);
        assert_eq!(
            FdmProcess::decode(&process_with("material", no_poisson_ratio)),
            Err(at(
                "ElasticMaterial",
                "poisson_ratio",
                DecodeFailure::Missing
            ))
        );
    }

    #[test]
    fn an_undef_base_modulus_is_unresolved() {
        let undef_modulus = hand_built_material(vec![
            ("youngs_modulus", Value::Undef),
            ("poisson_ratio", Value::Real(0.35)),
            ("density", scalar(1040.0, DimensionVector::MASS_DENSITY)),
        ]);
        assert_eq!(
            FdmProcess::decode(&process_with("material", undef_modulus)),
            Err(at(
                "ElasticMaterial",
                "youngs_modulus",
                DecodeFailure::Unresolved
            ))
        );
    }

    // ── AsPrintedOptions ─────────────────────────────────────────────────────

    fn options_with(key: &str, field: Value) -> Value {
        with_field(as_printed_options(), key, field)
    }

    #[test]
    fn complete_options_decode_every_field_but_the_target_fidelity() {
        assert_eq!(
            AsPrintedOptions::decode(&as_printed_options()),
            Ok(AsPrintedOptions {
                line_width: 4.0e-4,
                coupon: CouponOverride::default(),
                orthotropic: false,
            })
        );
    }

    #[test]
    fn a_missing_non_finite_or_bare_line_width_fails_at_its_path() {
        assert_eq!(
            AsPrintedOptions::decode(&without_field(as_printed_options(), "line_width")),
            Err(at("AsPrintedOptions", "line_width", DecodeFailure::Missing))
        );
        assert_wrong_shape_at(
            AsPrintedOptions::decode(&options_with(
                "line_width",
                scalar(f64::NAN, DimensionVector::LENGTH),
            )),
            "AsPrintedOptions",
            "line_width",
        );
        assert_rejected_at(
            AsPrintedOptions::decode(&options_with("line_width", Value::Real(4.0e-4))),
            "AsPrintedOptions.line_width",
        );
    }

    #[test]
    fn a_missing_coupon_is_missing_and_an_undef_one_unresolved() {
        assert_eq!(
            AsPrintedOptions::decode(&without_field(as_printed_options(), "coupon")),
            Err(at("AsPrintedOptions", "coupon", DecodeFailure::Missing))
        );
        assert_eq!(
            AsPrintedOptions::decode(&options_with("coupon", Value::Undef)),
            Err(at("AsPrintedOptions", "coupon", DecodeFailure::Unresolved))
        );
    }

    #[test]
    fn a_non_bool_orthotropic_is_a_wrong_shape() {
        assert_wrong_shape_at(
            AsPrintedOptions::decode(&options_with("orthotropic", Value::Int(1))),
            "AsPrintedOptions",
            "orthotropic",
        );
    }

    // ── FDMCouponOverride ────────────────────────────────────────────────────

    fn coupon_with(key: &str, field: Value) -> Value {
        with_field(coupon_none(), key, field)
    }

    fn some(value: Value) -> Value {
        Value::Option(Some(Box::new(value)))
    }

    #[test]
    fn an_all_none_coupon_overrides_nothing() {
        assert_eq!(
            CouponOverride::decode(&coupon_none()),
            Ok(CouponOverride::default())
        );
    }

    #[test]
    fn a_coupon_modulus_reads_through_the_pressure_spec() {
        assert_eq!(
            CouponOverride::decode(&coupon_with(
                "ex",
                some(scalar(2.0e9, DimensionVector::PRESSURE))
            ))
            .map(|c| c.ex),
            Ok(Some(2.0e9))
        );
        assert_rejected_at(
            CouponOverride::decode(&coupon_with(
                "ex",
                some(scalar(2.0e9, DimensionVector::LENGTH)),
            )),
            "FDMCouponOverride.ex",
        );
    }

    #[test]
    fn a_bare_infill_coefficient_reads_and_an_absent_modulus_is_no_override() {
        let coupon = without_field(
            coupon_with("infill_gibson_ashby_c", Value::Real(2.0)),
            "gxy",
        );
        let decoded = CouponOverride::decode(&coupon).expect("the coupon decodes");
        assert_eq!(decoded.infill_c, Some(2.0));
        assert_eq!(decoded.gxy, None);
    }

    #[test]
    fn an_undef_coupon_field_is_unresolved() {
        assert_eq!(
            CouponOverride::decode(&coupon_with("ez", Value::Undef)),
            Err(at("FDMCouponOverride", "ez", DecodeFailure::Unresolved))
        );
    }
}
