#[cfg(test)]
mod tests {
    use reify_core::{DiagnosticCode, DimensionVector};
    use reify_fdm::{BaseElastic, CouponOverride, InfillPattern};
    use reify_ir::Value;

    use super::super::test_support::{
        as_printed_options, assert_one_coded_error, coupon_none, fdm_process, hand_built_material,
        with_field,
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

    fn without(value: Value, key: &str) -> Value {
        let Value::StructureInstance(mut data) = value else {
            unreachable!("the fixtures are StructureInstances");
        };
        data.fields.remove(&key.to_string());
        Value::StructureInstance(data)
    }

    fn vec3(x: f64, y: f64, z: f64) -> Value {
        reify_test_support::vec3_dimensionless(x, y, z)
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
                build_direction: [0.0, 0.0, 1.0],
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
    fn the_build_direction_decodes_as_a_unit_vector() {
        let decoded = FdmProcess::decode(&process_with("build_direction", vec3(0.0, 0.0, 2.0)))
            .expect("a non-zero build direction decodes");
        assert_eq!(decoded.build_direction, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_missing_layer_height_is_missing_and_an_undef_one_unresolved() {
        assert_eq!(
            FdmProcess::decode(&without(fdm_process(), "layer_height")),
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
    fn a_zero_or_non_finite_build_direction_is_a_wrong_shape() {
        for degenerate in [vec3(0.0, 0.0, 0.0), vec3(0.0, f64::NAN, 1.0)] {
            assert_wrong_shape_at(
                FdmProcess::decode(&process_with("build_direction", degenerate)),
                "FDMProcess",
                "build_direction",
            );
        }
    }

    #[test]
    fn a_length_build_direction_is_rejected() {
        let millimetres = Value::Vector(vec![
            scalar(0.0, DimensionVector::LENGTH),
            scalar(0.0, DimensionVector::LENGTH),
            scalar(1.0e-3, DimensionVector::LENGTH),
        ]);
        assert_rejected_at(
            FdmProcess::decode(&process_with("build_direction", millimetres)),
            "FDMProcess.build_direction",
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
            FdmProcess::decode(&without(fdm_process(), "material")),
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
            AsPrintedOptions::decode(&without(as_printed_options(), "line_width")),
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
            AsPrintedOptions::decode(&without(as_printed_options(), "coupon")),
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
        let coupon = without(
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
