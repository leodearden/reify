#[cfg(test)]
mod tests {
    use reify_core::{DiagnosticCode, DimensionVector};
    use reify_ir::Value;
    use reify_test_support::stdlib_defaults::{stdlib_default_instance, with_fields, without_field};

    use super::super::test_support::assert_one_coded_error;
    use super::super::{DecodeFailure, DecodeStdlibInput, InputDecodeError};
    use super::{ElasticOptions, ShellExtractOptions, ShellRouteParams};
    use crate::arg_acceptance::FieldRejection;
    use crate::compute_targets::scalar;
    use crate::compute_targets::shell_solve::ShellForce;

    const INPUT: &str = "ElasticOptions";

    fn defaults() -> Value {
        stdlib_default_instance(INPUT)
    }

    fn defaults_with(key: &str, field: Value) -> Value {
        with_fields(defaults(), &[(key, field)])
    }

    fn some(value: Value) -> Value {
        Value::Option(Some(Box::new(value)))
    }

    fn at(key: &'static str, failure: DecodeFailure) -> InputDecodeError {
        InputDecodeError::new(INPUT, Some(key), failure)
    }

    fn assert_wrong_shape_at<T: std::fmt::Debug>(decoded: Result<T, InputDecodeError>, key: &str) {
        match decoded {
            Err(InputDecodeError {
                input,
                field: Some(field),
                failure: DecodeFailure::WrongShape { .. },
            }) => assert_eq!((input, field), (INPUT, key)),
            other => panic!("expected WrongShape at {INPUT}.{key}, got {other:?}"),
        }
    }

    fn assert_rejected_at<T: std::fmt::Debug>(decoded: Result<T, InputDecodeError>, key: &str) {
        let path = format!("{INPUT}.{key}");
        match decoded {
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path: got, .. }),
                ..
            }) => assert_eq!(got, path),
            other => panic!("expected Rejected at {path}, got {other:?}"),
        }
    }

    // ── (a) the ctor-built instance decodes, and a spelled field reaches it ──

    #[test]
    fn the_ctor_built_default_instance_decodes_through_every_decoder() {
        let options = defaults();
        ElasticOptions::decode(&options).expect("ElasticOptions() decodes");
        ShellRouteParams::decode(&options).expect("ElasticOptions() decodes as a shell route");
        ShellExtractOptions::decode(&options).expect("ElasticOptions() decodes for shell-extract");
    }

    #[test]
    fn a_spelled_field_is_what_the_decode_reads() {
        let options = with_fields(
            defaults(),
            &[
                ("shell_force", Value::enum_unit("ShellForce", "On")),
                ("threads", some(Value::Int(4))),
                ("deterministic", Value::Bool(true)),
                ("adaptive", Value::Bool(true)),
                ("max_dofs", Value::Int(1234)),
            ],
        );
        let decoded = ElasticOptions::decode(&options).expect("the spelled options decode");
        assert_eq!(decoded.shell_route.shell_force, ShellForce::On);
        assert_eq!(decoded.execution.threads, Some(4));
        assert!(decoded.execution.deterministic);
        assert!(decoded.adaptive.adaptive);
        assert_eq!(decoded.adaptive.max_dofs, 1234);
    }

    #[test]
    fn every_shell_force_spelling_decodes_to_its_variant() {
        for (name, force) in [
            ("Off", ShellForce::Off),
            ("Auto", ShellForce::Auto),
            ("On", ShellForce::On),
        ] {
            let decoded =
                ShellRouteParams::decode(&defaults_with("shell_force", Value::enum_unit("ShellForce", name)));
            assert_eq!(decoded.map(|route| route.shell_force), Ok(force), "{name}");
        }
    }

    // ── (b) an absent declared field is Missing; an absent Option is None ────

    #[test]
    fn every_absent_param_the_elastic_solve_reads_is_missing() {
        for key in [
            "shell_force",
            "shell_threshold",
            "deterministic",
            "adaptive",
            "target_accuracy",
            "max_refinement_iterations",
            "max_dofs",
        ] {
            assert_eq!(
                ElasticOptions::decode(&without_field(defaults(), key)).map(|_| ()),
                Err(at(key, DecodeFailure::Missing)),
                "{key}"
            );
        }
    }

    #[test]
    fn every_absent_param_shell_extract_reads_is_missing() {
        for key in ["shell_threshold", "shell_branch_prune_ratio"] {
            assert_eq!(
                ShellExtractOptions::decode(&without_field(defaults(), key)).map(|_| ()),
                Err(at(key, DecodeFailure::Missing)),
                "{key}"
            );
        }
    }

    #[test]
    fn an_absent_or_none_optional_param_decodes_to_none() {
        for options in [
            without_field(defaults(), "threads"),
            defaults_with("threads", Value::Option(None)),
        ] {
            assert_eq!(
                ElasticOptions::decode(&options).map(|decoded| decoded.execution.threads),
                Ok(None)
            );
        }
        for options in [
            without_field(defaults(), "shell_voxel_size"),
            defaults_with("shell_voxel_size", Value::Option(None)),
        ] {
            assert_eq!(
                ShellExtractOptions::decode(&options).map(|decoded| decoded.shell_voxel_size),
                Ok(None)
            );
        }
    }

    // ── (c) Undef is Unresolved ──────────────────────────────────────────────

    #[test]
    fn undef_options_and_an_undef_field_are_unresolved() {
        let unresolved = InputDecodeError::new(INPUT, None, DecodeFailure::Unresolved);
        assert_eq!(ElasticOptions::decode(&Value::Undef).map(|_| ()), Err(unresolved.clone()));
        assert_eq!(ShellRouteParams::decode(&Value::Undef).map(|_| ()), Err(unresolved.clone()));
        assert_eq!(ShellExtractOptions::decode(&Value::Undef).map(|_| ()), Err(unresolved));
        assert_eq!(
            ElasticOptions::decode(&defaults_with("max_dofs", Value::Undef)).map(|_| ()),
            Err(at("max_dofs", DecodeFailure::Unresolved))
        );
    }

    // ── (d) shell_force is a closed set ──────────────────────────────────────

    #[test]
    fn an_unknown_shell_force_is_an_unknown_variant_naming_the_three_spellings() {
        let err = ShellRouteParams::decode(&defaults_with(
            "shell_force",
            Value::enum_unit("ShellForce", "Sideways"),
        ))
        .expect_err("Sideways is not a ShellForce");
        assert_eq!(
            err,
            at(
                "shell_force",
                DecodeFailure::UnknownVariant {
                    got: "Sideways".into(),
                    supported: &["Off", "Auto", "On"],
                }
            )
        );
        assert_wrong_shape_at(
            ShellRouteParams::decode(&defaults_with("shell_force", Value::Real(1.0))),
            "shell_force",
        );
    }

    // ── (e) shell_threshold reads through the dimensionless spec ────────────

    #[test]
    fn a_dimensioned_shell_threshold_is_rejected_in_the_shared_wording() {
        let options = defaults_with("shell_threshold", scalar(0.2, DimensionVector::PRESSURE));
        assert_rejected_at(ShellRouteParams::decode(&options), "shell_threshold");
        let err = ElasticOptions::decode(&options).expect_err("a pressure is no ratio");
        assert_one_coded_error(
            &err.into_failed("solver::elastic_static"),
            DiagnosticCode::DimensionedArgRejected,
            "ElasticOptions.shell_threshold",
        );
    }

    #[test]
    fn an_int_spelled_shell_threshold_reads_as_its_value() {
        assert_eq!(
            ShellRouteParams::decode(&defaults_with("shell_threshold", Value::Int(1)))
                .map(|route| route.shell_threshold),
            Ok(1.0)
        );
    }

    // ── (f) counts refuse what their declared constraint refuses ────────────

    #[test]
    fn a_zero_thread_count_is_a_wrong_shape() {
        assert_wrong_shape_at(
            ElasticOptions::decode(&defaults_with("threads", some(Value::Int(0)))),
            "threads",
        );
    }

    #[test]
    fn a_negative_refinement_iteration_count_is_a_wrong_shape() {
        assert_wrong_shape_at(
            ElasticOptions::decode(&defaults_with("max_refinement_iterations", Value::Int(-1))),
            "max_refinement_iterations",
        );
    }

    // ── (g) shell_voxel_size is an optional length ───────────────────────────

    #[test]
    fn a_some_voxel_size_reads_in_metres_and_a_bare_one_is_rejected() {
        assert_eq!(
            ShellExtractOptions::decode(&defaults_with(
                "shell_voxel_size",
                some(scalar(0.002, DimensionVector::LENGTH))
            ))
            .map(|decoded| decoded.shell_voxel_size),
            Ok(Some(0.002))
        );
        assert_rejected_at(
            ShellExtractOptions::decode(&defaults_with("shell_voxel_size", some(Value::Real(0.002)))),
            "shell_voxel_size",
        );
    }

    // ── (h) a decoder reads its own read set only ────────────────────────────

    #[test]
    fn the_shell_route_decodes_without_reading_the_execution_knobs() {
        let options = defaults_with("deterministic", Value::Real(1.0));
        assert_wrong_shape_at(ElasticOptions::decode(&options), "deterministic");
        ShellRouteParams::decode(&options).expect("the route pair ignores deterministic");
    }
}
