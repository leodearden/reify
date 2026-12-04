//! Tests of the stdlib-input readers and `InputDecodeError` in [`super`].

use reify_core::{DiagnosticCode, DimensionVector, Severity};
use reify_ir::{StructureInstanceData, Value};

use super::*;
use crate::ComputeOutcome;
use crate::arg_acceptance::{
    ArgRejection, FieldRejection, dimensionless_spec, force_spec, length_spec, pressure_spec,
    time_spec,
};
use crate::compute_targets::{scalar, structure};

const TARGET: &str = "solve_elastic_static_trampoline";

fn data(type_name: &str, fields: Vec<(&str, Value)>) -> StructureInstanceData {
    match structure(type_name, fields) {
        Value::StructureInstance(data) => *data,
        other => unreachable!("`structure` builds a StructureInstance, got {other:?}"),
    }
}

fn error(field: Option<&'static str>, failure: DecodeFailure) -> InputDecodeError {
    InputDecodeError {
        input: "ElasticMaterial",
        field,
        failure,
    }
}

fn length_rejection() -> ArgRejection {
    ArgRejection {
        got: "Length Scalar".to_string(),
        expected: "Pressure",
        migration_hint: None,
    }
}

/// The one diagnostic of a `Failed` outcome.
fn only_diagnostic(outcome: ComputeOutcome) -> reify_core::Diagnostic {
    match outcome {
        ComputeOutcome::Failed {
            mut diagnostics, ..
        } => {
            assert_eq!(
                diagnostics.len(),
                1,
                "exactly one diagnostic: {diagnostics:?}"
            );
            diagnostics.remove(0)
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

fn assert_malformed(err: InputDecodeError, path: &str) {
    let d = only_diagnostic(err.into_failed(TARGET));
    assert_eq!(d.severity, Severity::Error);
    assert_eq!(d.code, Some(DiagnosticCode::ComputeInputMalformed));
    assert!(
        d.message.starts_with(&format!("{TARGET}: ")),
        "the message names the target first: {:?}",
        d.message
    );
    assert!(
        d.message.contains(path),
        "the message names {path}: {:?}",
        d.message
    );
}

#[test]
fn a_missing_field_fails_as_one_malformed_input_error_naming_its_path() {
    assert_malformed(
        error(Some("poisson_ratio"), DecodeFailure::Missing),
        "ElasticMaterial.poisson_ratio",
    );
}

#[test]
fn a_non_structure_and_a_wrong_shape_fail_as_malformed_input_errors() {
    assert_malformed(
        error(
            None,
            DecodeFailure::NotAStructure {
                got: "Real(1.0)".to_string(),
            },
        ),
        "ElasticMaterial",
    );
    assert_malformed(
        InputDecodeError {
            input: "length",
            field: None,
            failure: DecodeFailure::WrongShape {
                expected: "Length",
                got: "Real".to_string(),
            },
        },
        "length",
    );
}

#[test]
fn an_unknown_variant_fails_as_one_malformed_input_error_naming_the_supported_set() {
    let err = InputDecodeError {
        input: "PressureLoad",
        field: Some("direction"),
        failure: DecodeFailure::UnknownVariant {
            got: "Tangential".into(),
            supported: &["Normal", "Fixed"],
        },
    };
    let message = only_diagnostic(err.clone().into_failed(TARGET)).message;
    assert_malformed(err, "PressureLoad.direction");
    for named in ["Tangential", "Normal", "Fixed"] {
        assert!(message.contains(named), "names {named}: {message:?}");
    }
}

#[test]
fn a_rejected_field_fails_in_the_shared_rejection_wording() {
    let rejection = FieldRejection::new("ElasticMaterial", "youngs_modulus", length_rejection());
    let expected = rejection.to_error(TARGET);
    let d = only_diagnostic(
        error(Some("youngs_modulus"), DecodeFailure::Rejected(rejection)).into_failed(TARGET),
    );
    assert_eq!(d.code, Some(DiagnosticCode::DimensionedArgRejected));
    assert_eq!(d.severity, expected.severity);
    assert_eq!(d.message, expected.message);
}

/// A kind no task owns honouring (a user-defined one) renders with no owner
/// cite.
#[test]
fn an_unsupported_kind_fails_as_one_unsupported_kind_error_naming_it() {
    let d = only_diagnostic(
        InputDecodeError {
            input: "ForcingFunction",
            field: None,
            failure: DecodeFailure::UnsupportedKind {
                kind: "MyForce".to_string(),
                owner: None,
            },
        }
        .into_failed("transient_response"),
    );
    assert_eq!(d.severity, Severity::Error);
    assert_eq!(d.code, Some(DiagnosticCode::FeaLoadKindUnsupported));
    assert!(d.message.contains("MyForce"), "{:?}", d.message);
    assert!(
        !d.message.contains('#'),
        "no owner, no cite: {:?}",
        d.message
    );
}

/// Undef in, Undef out, quietly: an unresolved input is no Error.
#[test]
fn an_unresolved_input_fails_quietly() {
    match error(Some("youngs_modulus"), DecodeFailure::Unresolved).into_failed(TARGET) {
        ComputeOutcome::Failed {
            diagnostics,
            structured_detail,
        } => {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            assert!(structured_detail.is_empty());
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

// ── the strict field reader ──────────────────────────────────────────────

fn read(field: Value, spec: &crate::arg_acceptance::ArgSpec) -> Result<f64, InputDecodeError> {
    required_field(
        &data("HandBuiltSteel", vec![("youngs_modulus", field)]),
        "ElasticMaterial",
        "youngs_modulus",
        spec,
    )
}

#[test]
fn the_field_reader_reads_an_accepted_value_in_si() {
    assert_eq!(
        read(scalar(2.0e11, DimensionVector::PRESSURE), &pressure_spec()),
        Ok(2.0e11)
    );
}

#[test]
fn an_absent_or_none_field_is_missing_and_names_input_and_field() {
    let missing = Err(error(Some("youngs_modulus"), DecodeFailure::Missing));
    assert_eq!(read(Value::Option(None), &pressure_spec()), missing);
    assert_eq!(
        required_field(
            &data("HandBuiltSteel", vec![]),
            "ElasticMaterial",
            "youngs_modulus",
            &pressure_spec(),
        ),
        missing
    );
}

#[test]
fn an_undef_field_is_unresolved_through_an_option_too() {
    let unresolved = Err(error(Some("youngs_modulus"), DecodeFailure::Unresolved));
    assert_eq!(read(Value::Undef, &pressure_spec()), unresolved);
    assert_eq!(
        read(
            Value::Option(Some(Box::new(Value::Undef))),
            &pressure_spec()
        ),
        unresolved
    );
}

#[test]
fn a_refused_field_is_rejected_naming_input_dot_field() {
    for refused in [scalar(2.0e11, DimensionVector::LENGTH), Value::Real(2.0e11)] {
        match read(refused.clone(), &pressure_spec()) {
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
                ..
            }) => {
                assert_eq!(path, "ElasticMaterial.youngs_modulus");
                assert_eq!(rejection.expected, "Pressure");
            }
            other => panic!("{refused:?} must be Rejected, got {other:?}"),
        }
    }
}

#[test]
fn every_dimensionless_spelling_reads_at_a_dimensionless_field() {
    for (ratio, expected) in [
        (Value::Real(0.25), 0.25),
        (Value::Int(0), 0.0),
        (scalar(0.25, DimensionVector::DIMENSIONLESS), 0.25),
    ] {
        assert_eq!(
            read(ratio.clone(), &dimensionless_spec()),
            Ok(expected),
            "{ratio:?}"
        );
    }
}

// ── the positional reader ────────────────────────────────────────────────

#[test]
fn the_positional_reader_reads_an_accepted_value() {
    assert_eq!(
        read_positional(
            &scalar(2.5, DimensionVector::LENGTH),
            "length",
            &length_spec()
        ),
        Ok(2.5)
    );
}

#[test]
fn an_undef_positional_is_unresolved() {
    assert_eq!(
        read_positional(&Value::Undef, "length", &length_spec()),
        Err(InputDecodeError {
            input: "length",
            field: None,
            failure: DecodeFailure::Unresolved,
        })
    );
}

#[test]
fn a_wrong_dimension_positional_is_rejected_at_the_input_name() {
    match read_positional(
        &scalar(2.5, DimensionVector::MASS),
        "length",
        &length_spec(),
    ) {
        Err(InputDecodeError {
            input: "length",
            failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
            ..
        }) => {
            assert_eq!(path, "length");
            assert_eq!(rejection.expected, "Length");
        }
        other => panic!("a MASS length must be Rejected, got {other:?}"),
    }
}

#[test]
fn an_absent_positional_is_missing_at_the_input_name() {
    assert_eq!(
        positional(&[Value::Undef], 1, "direction"),
        Err(InputDecodeError {
            input: "direction",
            field: None,
            failure: DecodeFailure::Missing,
        })
    );
}

// ── the vector and list readers ──────────────────────────────────────────

#[test]
fn a_vec3_reads_exactly_three_components_of_a_vector_or_a_list() {
    let components = vec![Value::Real(1.0), Value::Int(2), Value::Real(3.0)];
    for value in [Value::Vector(components.clone()), Value::List(components)] {
        assert_eq!(
            read_vec3(&value, "Mode", Some("shape"), &dimensionless_spec()),
            Ok([1.0, 2.0, 3.0])
        );
    }
    for wrong in [
        Value::Vector(vec![Value::Real(1.0), Value::Real(2.0)]),
        Value::Real(1.0),
    ] {
        match read_vec3(&wrong, "Mode", Some("shape"), &dimensionless_spec()) {
            Err(InputDecodeError {
                input: "Mode",
                field: Some("shape"),
                failure: DecodeFailure::WrongShape { expected, .. },
            }) => assert_eq!(expected, "Vector3"),
            other => panic!("{wrong:?} must be WrongShape, got {other:?}"),
        }
    }
}

#[test]
fn an_undef_vec3_or_component_is_unresolved() {
    let unresolved = Err(InputDecodeError {
        input: "direction",
        field: None,
        failure: DecodeFailure::Unresolved,
    });
    let undef_component = Value::Vector(vec![Value::Real(0.0), Value::Undef, Value::Real(1.0)]);
    for value in [Value::Undef, undef_component] {
        assert_eq!(
            read_vec3(&value, "direction", None, &dimensionless_spec()),
            unresolved
        );
    }
}

#[test]
fn a_list_reads_every_entry_through_the_spec() {
    let times = Value::List(vec![
        scalar(0.0, DimensionVector::TIME),
        scalar(0.5, DimensionVector::TIME),
    ]);
    assert_eq!(
        read_list(&times, "SampledForce", Some("time_samples"), &time_spec()),
        Ok(vec![0.0, 0.5])
    );
    let mixed = Value::List(vec![
        scalar(0.0, DimensionVector::TIME),
        scalar(0.5, DimensionVector::LENGTH),
    ]);
    match read_list(&mixed, "SampledForce", Some("time_samples"), &time_spec()) {
        Err(InputDecodeError {
            failure: DecodeFailure::Rejected(FieldRejection { path, .. }),
            ..
        }) => assert_eq!(path, "SampledForce.time_samples"),
        other => panic!("a LENGTH entry must be Rejected, got {other:?}"),
    }
    match read_list(
        &Value::Real(0.5),
        "SampledForce",
        Some("time_samples"),
        &time_spec(),
    ) {
        Err(InputDecodeError {
            failure: DecodeFailure::WrongShape { expected, .. },
            ..
        }) => assert_eq!(expected, "List"),
        other => panic!("a non-list must be WrongShape, got {other:?}"),
    }
}

/// `err` is `Rejected` at `path`, by a spec expecting `expected`.
fn assert_rejected_at(err: &InputDecodeError, path: &str, expected: &str) {
    match &err.failure {
        DecodeFailure::Rejected(FieldRejection {
            path: got_path,
            rejection,
        }) => {
            assert_eq!(got_path, path, "{err:?}");
            assert_eq!(rejection.expected, expected, "{err:?}");
        }
        other => panic!("expected Rejected at {path}, got {other:?}"),
    }
}

#[test]
fn a_refused_component_or_entry_is_rejected_whatever_its_shape() {
    let non_numeric_direction = Value::Vector(vec![
        Value::Real(0.0),
        Value::String("up".to_string()),
        Value::Real(1.0),
    ]);
    let err = read_vec3(
        &non_numeric_direction,
        "StepForce",
        Some("direction"),
        &dimensionless_spec(),
    )
    .expect_err("a String component is refused");
    assert_rejected_at(&err, "StepForce.direction", "Real");

    let err = read_list(
        &Value::List(vec![Value::Real(1.0)]),
        "SampledForce",
        Some("force_samples"),
        &force_spec(),
    )
    .expect_err("a bare entry is refused at a Force list");
    assert_rejected_at(&err, "SampledForce.force_samples", "Force");

    match read_component(
        &Value::Bool(true),
        "AsPrintedZones",
        Some("aabb_min"),
        &length_spec(),
    ) {
        ComponentRead::Rejected(err) => {
            assert_rejected_at(&err, "AsPrintedZones.aabb_min", "Length")
        }
        ComponentRead::Accepted(_) | ComponentRead::Undefined => {
            panic!("a Bool component must be Rejected")
        }
    }
}

#[test]
fn a_bare_number_is_one_refusal_at_a_scalar_field_a_list_entry_and_a_component() {
    let bare = Value::Real(1.0);
    let at_field = required_field(
        &data("StepForce", vec![("magnitude", bare.clone())]),
        "StepForce",
        "magnitude",
        &force_spec(),
    );
    let at_entry = read_list(
        &Value::List(vec![bare.clone()]),
        "SampledForce",
        Some("force_samples"),
        &force_spec(),
    )
    .map(|_| ());
    let at_component = read_vec3(
        &Value::Vector(vec![
            scalar(0.0, DimensionVector::FORCE),
            scalar(0.0, DimensionVector::FORCE),
            bare,
        ]),
        "StepForce",
        Some("direction"),
        &force_spec(),
    )
    .map(|_| ());
    for (position, err) in [
        ("field", at_field.map(|_| ()).expect_err("refused")),
        ("list entry", at_entry.expect_err("refused")),
        ("vec3 component", at_component.expect_err("refused")),
    ] {
        let d = only_diagnostic(err.into_failed(TARGET));
        assert_eq!(
            d.code,
            Some(DiagnosticCode::DimensionedArgRejected),
            "a bare number at a {position}: {d:?}"
        );
    }
}

// ── the direction reader ─────────────────────────────────────────────────

fn read_load_direction(value: &Value) -> Result<reify_ir::UnitVec3, InputDecodeError> {
    read_direction(value, "PointLoad", Some("direction"))
}

#[test]
fn a_direction_reads_as_the_unit_vector_it_holds() {
    assert_eq!(
        read_load_direction(&reify_test_support::values::direction_val(0.0, -1.0, 0.0)),
        Ok(reify_ir::UnitVec3::from_vector([0.0, -1.0, 0.0]).unwrap())
    );
}

#[test]
fn an_undef_direction_is_unresolved() {
    assert_eq!(
        read_load_direction(&Value::Undef),
        Err(InputDecodeError::new(
            "PointLoad",
            Some("direction"),
            DecodeFailure::Unresolved
        ))
    );
}

/// C3: a raw vector is not a direction, whatever its components; the
/// decoder's own verdict reaches the error whole.
#[test]
fn any_defined_value_that_is_not_a_direction_is_the_decoders_refusal() {
    let reals = |c: [f64; 3]| c.map(Value::Real).to_vec();
    let vector = Value::Vector(reals([0.0, 0.0, -1.0]));
    let not_directions = [
        vector.clone(),
        Value::List(reals([0.0, 0.0, -1.0])),
        Value::Vector(
            [0.0, 0.0, -1.0]
                .map(|c| scalar(c, DimensionVector::DIMENSIONLESS))
                .to_vec(),
        ),
        Value::Real(-1.0),
        Value::String("neg_z".into()),
    ];
    for value in not_directions {
        assert_eq!(
            read_load_direction(&value),
            Err(InputDecodeError::new(
                "PointLoad",
                Some("direction"),
                DecodeFailure::DatumRefused(reify_ir::decode_direction(&value).unwrap_err()),
            )),
            "{value:?}"
        );
    }
    let err = read_load_direction(&vector).expect_err("a Vector is not a Direction");
    assert_eq!(
        err.to_string(),
        format!(
            "PointLoad.direction: expected a Direction, got Vector; {}",
            reify_core::direction::DIRECTION_MIGRATION_HINT
        )
    );
    let d = only_diagnostic(err.into_failed(TARGET));
    assert_eq!(d.code, Some(DiagnosticCode::ComputeInputMalformed));
    assert!(d.message.contains("PointLoad.direction"), "{:?}", d.message);
    assert!(
        d.message
            .ends_with(reify_core::direction::DIRECTION_MIGRATION_HINT),
        "the message ends in the fix hint: {:?}",
        d.message
    );
}

/// What a required `Direction` field adds to [`read_direction`]: a present
/// one is read, and an absent or `none` one is `Missing`.
#[test]
fn a_required_direction_reads_a_present_field_and_an_absent_or_none_one_is_missing() {
    let force = |fields| data("StepForce", fields);
    let up = reify_test_support::values::direction_val(0.0, 0.0, 1.0);
    assert_eq!(
        required_direction(&force(vec![("direction", up)]), "StepForce", "direction"),
        Ok(reify_ir::UnitVec3::from_vector([0.0, 0.0, 1.0]).unwrap())
    );
    for absent in [
        force(vec![]),
        force(vec![("direction", Value::Option(None))]),
    ] {
        assert_eq!(
            required_direction(&absent, "StepForce", "direction"),
            Err(InputDecodeError::missing("StepForce", "direction"))
        );
    }
}

// ── the generic field readers ────────────────────────────────────────────

const OWNER: &str = "Owner";

fn owner(key: &'static str, field: Value) -> StructureInstanceData {
    data("HandBuilt", vec![(key, field)])
}

fn at(key: &'static str, failure: DecodeFailure) -> InputDecodeError {
    InputDecodeError::new(OWNER, Some(key), failure)
}

fn assert_wrong_shape<T: std::fmt::Debug>(read: Result<T, InputDecodeError>, key: &str) {
    match read {
        Err(InputDecodeError {
            input: OWNER,
            field: Some(field),
            failure: DecodeFailure::WrongShape { .. },
        }) => assert_eq!(field, key),
        other => panic!("expected WrongShape at {OWNER}.{key}, got {other:?}"),
    }
}

#[test]
fn an_optional_field_reads_absent_and_none_as_none_and_some_through_its_spec() {
    let absent = data("HandBuilt", vec![]);
    assert_eq!(
        optional_field(&absent, OWNER, "ex", &pressure_spec()),
        Ok(None)
    );
    assert_eq!(
        optional_field(
            &owner("ex", Value::Option(None)),
            OWNER,
            "ex",
            &pressure_spec()
        ),
        Ok(None)
    );
    let some = Value::Option(Some(Box::new(scalar(2.0e9, DimensionVector::PRESSURE))));
    assert_eq!(
        optional_field(&owner("ex", some), OWNER, "ex", &pressure_spec()),
        Ok(Some(2.0e9))
    );
}

#[test]
fn an_undef_optional_field_is_unresolved_and_a_refused_one_rejected_at_its_path() {
    let unresolved = Err(at("ex", DecodeFailure::Unresolved));
    for undef in [Value::Undef, Value::Option(Some(Box::new(Value::Undef)))] {
        assert_eq!(
            optional_field(&owner("ex", undef.clone()), OWNER, "ex", &pressure_spec()),
            unresolved,
            "{undef:?}"
        );
    }
    let err = optional_field(
        &owner("ex", scalar(2.0e9, DimensionVector::LENGTH)),
        OWNER,
        "ex",
        &pressure_spec(),
    )
    .expect_err("a LENGTH ex is refused");
    assert_rejected_at(&err, "Owner.ex", "Pressure");
}

#[test]
fn a_required_structure_reads_an_instance_and_names_every_failure_at_its_field() {
    let inner = structure("Inner", vec![("x", Value::Int(1))]);
    let read = owner("coupon", inner);
    assert_eq!(
        required_structure(&read, OWNER, "coupon").map(|d| d.type_name.as_str()),
        Ok("Inner")
    );
    assert_eq!(
        required_structure(&data("HandBuilt", vec![]), OWNER, "coupon").err(),
        Some(at("coupon", DecodeFailure::Missing))
    );
    assert_eq!(
        required_structure(&owner("coupon", Value::Option(None)), OWNER, "coupon").err(),
        Some(at("coupon", DecodeFailure::Missing))
    );
    assert_eq!(
        required_structure(&owner("coupon", Value::Undef), OWNER, "coupon").err(),
        Some(at("coupon", DecodeFailure::Unresolved))
    );
    match required_structure(&owner("coupon", Value::Real(1.0)), OWNER, "coupon").err() {
        Some(InputDecodeError {
            input: OWNER,
            field: Some("coupon"),
            failure: DecodeFailure::NotAStructure { .. },
        }) => {}
        other => panic!("a Real must be NotAStructure at Owner.coupon, got {other:?}"),
    }
}

#[test]
fn a_required_count_reads_a_non_negative_int_only() {
    assert_eq!(
        required_count::<u32>(&owner("walls", Value::Int(3)), OWNER, "walls"),
        Ok(3)
    );
    for wrong in [
        Value::Int(-1),
        Value::Int(i64::from(u32::MAX) + 1),
        Value::Real(3.0),
    ] {
        assert_wrong_shape(
            required_count::<u32>(&owner("walls", wrong), OWNER, "walls"),
            "walls",
        );
    }
    assert_eq!(
        required_count::<u32>(&owner("walls", Value::Undef), OWNER, "walls"),
        Err(at("walls", DecodeFailure::Unresolved))
    );
    assert_eq!(
        required_count::<u32>(&data("HandBuilt", vec![]), OWNER, "walls"),
        Err(at("walls", DecodeFailure::Missing))
    );
}

#[test]
fn a_required_count_holds_what_its_consumer_type_holds() {
    let past_u32 = i64::from(u32::MAX) + 1;
    let count = owner("walls", Value::Int(past_u32));
    assert_eq!(
        required_count::<usize>(&count, OWNER, "walls"),
        Ok(usize::try_from(past_u32).expect("a 64-bit usize holds it"))
    );
    assert_wrong_shape(required_count::<u32>(&count, OWNER, "walls"), "walls");
    assert_wrong_shape(
        required_count::<usize>(&owner("walls", Value::Int(-1)), OWNER, "walls"),
        "walls",
    );
}

#[test]
fn a_required_bool_reads_a_bool_only() {
    for b in [true, false] {
        assert_eq!(
            required_bool(&owner("orthotropic", Value::Bool(b)), OWNER, "orthotropic"),
            Ok(b)
        );
    }
    assert_wrong_shape(
        required_bool(&owner("orthotropic", Value::Int(1)), OWNER, "orthotropic"),
        "orthotropic",
    );
    assert_eq!(
        required_bool(&owner("orthotropic", Value::Undef), OWNER, "orthotropic"),
        Err(at("orthotropic", DecodeFailure::Unresolved))
    );
    assert_eq!(
        required_bool(&data("HandBuilt", vec![]), OWNER, "orthotropic"),
        Err(at("orthotropic", DecodeFailure::Missing))
    );
}

#[test]
fn a_required_variant_reads_an_enum_variant_name_whatever_its_type() {
    for type_name in ["InfillPattern", "SomethingElse"] {
        let pattern = owner("infill_pattern", Value::enum_unit(type_name, "Cubic"));
        assert_eq!(
            required_variant(&pattern, OWNER, "infill_pattern"),
            Ok("Cubic")
        );
    }
    assert_wrong_shape(
        required_variant(
            &owner("infill_pattern", Value::String("Cubic".to_string())),
            OWNER,
            "infill_pattern",
        ),
        "infill_pattern",
    );
    assert_eq!(
        required_variant(
            &owner("infill_pattern", Value::Undef),
            OWNER,
            "infill_pattern"
        ),
        Err(at("infill_pattern", DecodeFailure::Unresolved))
    );
    assert_eq!(
        required_variant(&data("HandBuilt", vec![]), OWNER, "infill_pattern"),
        Err(at("infill_pattern", DecodeFailure::Missing))
    );
}

#[test]
fn a_required_variant_and_payload_reads_both_whatever_its_type() {
    let payload = vec![(
        "dir".to_string(),
        reify_test_support::values::direction_val(0.0, 0.0, 1.0),
    )];
    for type_name in ["PressureDirection", "SomethingElse"] {
        let fixed = owner(
            "direction",
            Value::Enum {
                type_name: type_name.to_string(),
                variant: "Fixed".to_string(),
                payload: payload.clone(),
            },
        );
        assert_eq!(
            required_variant_and_payload(&fixed, OWNER, "direction"),
            Ok(("Fixed", payload.as_slice()))
        );
        let normal = owner("direction", Value::enum_unit(type_name, "Normal"));
        assert_eq!(
            required_variant_and_payload(&normal, OWNER, "direction"),
            Ok(("Normal", [].as_slice()))
        );
    }
    assert_wrong_shape(
        required_variant_and_payload(
            &owner("direction", Value::String("normal".to_string())),
            OWNER,
            "direction",
        ),
        "direction",
    );
    assert_eq!(
        required_variant_and_payload(&owner("direction", Value::Undef), OWNER, "direction"),
        Err(at("direction", DecodeFailure::Unresolved))
    );
    assert_eq!(
        required_variant_and_payload(&data("HandBuilt", vec![]), OWNER, "direction"),
        Err(at("direction", DecodeFailure::Missing))
    );
}

#[test]
fn a_required_positive_count_refuses_zero_as_a_wrong_shape() {
    assert_eq!(
        required_positive_count::<usize>(&owner("n_modes", Value::Int(3)), OWNER, "n_modes"),
        Ok(3)
    );
    for wrong in [Value::Int(0), Value::Int(-1)] {
        assert_wrong_shape(
            required_positive_count::<usize>(&owner("n_modes", wrong), OWNER, "n_modes"),
            "n_modes",
        );
    }
    assert_eq!(
        required_positive_count::<usize>(&data("HandBuilt", vec![]), OWNER, "n_modes"),
        Err(at("n_modes", DecodeFailure::Missing))
    );
}

#[test]
fn a_required_string_reads_a_string_only() {
    let mode = owner("mode", Value::String("dense".to_string()));
    assert_eq!(required_string(&mode, OWNER, "mode"), Ok("dense"));
    assert_wrong_shape(
        required_string(
            &owner("mode", Value::enum_unit("Mode", "dense")),
            OWNER,
            "mode",
        ),
        "mode",
    );
    assert_eq!(
        required_string(&owner("mode", Value::Undef), OWNER, "mode"),
        Err(at("mode", DecodeFailure::Unresolved))
    );
    assert_eq!(
        required_string(&data("HandBuilt", vec![]), OWNER, "mode"),
        Err(at("mode", DecodeFailure::Missing))
    );
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shade {
    Light,
    Dark,
}

const SHADES: [(&str, Shade); 2] = [("Light", Shade::Light), ("Dark", Shade::Dark)];
const SHADE_NAMES: [&str; 2] = spellings_of(&SHADES);

#[test]
fn a_required_enum_maps_its_closed_set_and_names_it_for_any_other_variant() {
    assert_eq!(SHADE_NAMES, ["Light", "Dark"]);
    let read = |variant| {
        required_enum(
            &owner("shade", Value::enum_unit("Shade", variant)),
            OWNER,
            "shade",
            &SHADES,
            &SHADE_NAMES,
        )
    };
    assert_eq!(read("Dark"), Ok(Shade::Dark));
    assert_eq!(
        read("Grey"),
        Err(at(
            "shade",
            DecodeFailure::UnknownVariant {
                got: "Grey".into(),
                supported: &["Light", "Dark"],
            }
        ))
    );
}

#[test]
fn a_required_finite_field_refuses_a_non_finite_value_as_a_wrong_shape() {
    assert_eq!(
        required_finite_field(
            &owner("layer_height", scalar(2.0e-4, DimensionVector::LENGTH)),
            OWNER,
            "layer_height",
            &length_spec(),
        ),
        Ok(2.0e-4)
    );
    for non_finite in [f64::NAN, f64::INFINITY] {
        assert_wrong_shape(
            required_finite_field(
                &owner("layer_height", scalar(non_finite, DimensionVector::LENGTH)),
                OWNER,
                "layer_height",
                &length_spec(),
            ),
            "layer_height",
        );
    }
}

#[test]
fn any_other_defined_positional_is_a_wrong_shape_naming_the_spec() {
    for wrong in [Value::Real(2.5), Value::Bool(true)] {
        match read_positional(&wrong, "length", &length_spec()) {
            Err(InputDecodeError {
                input: "length",
                field: None,
                failure: DecodeFailure::WrongShape { expected, .. },
            }) => assert_eq!(expected, "Length"),
            other => panic!("{wrong:?} must be WrongShape, got {other:?}"),
        }
    }
}
