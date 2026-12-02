//! The `ElasticOptions` decoders, one per consuming read set (PRD C1 inv 5):
//!
//! - [`ElasticOptions`]: what `solver::elastic_static` reads, the
//!   [`ShellRouteParams`], [`ExecutionParams`] and [`AdaptiveParams`];
//! - [`ShellRouteParams`] alone: what the engine's shell-extract graph wiring
//!   reads, so wiring and trampoline route the same way;
//! - [`ShellExtractOptions`]: what `shell-extract::extract` reads.
//!
//! `max_iter`, `cg_tolerance`, `mesh_size`, `element_order`, `force_tet`,
//! `require_hex_wedge` and `target_quantity_of_interest` are declared but read
//! by no trampoline, so no decoder reads them: honoring them is PDROP's
//! (#7080 for `max_iter` / `cg_tolerance`; #7074, #7075, #7457, #4746), and
//! #7079 attaches its declaration of each read set here.
//!
//! Every declared field is read as declared, and none falls back to a value
//! restated from the `.ri`: an absent non-`Option` field is `Missing`.
//!
//! Undef policy (ruling R5 B1; PRD `dimension-checked-readers.md` decision 2
//! / row B6): every position, the options value included, is `Unresolved` on
//! `Undef`, so a trampoline fails quietly through `into_failed`.

use reify_ir::{StructureInstanceData, Value};

use super::{
    DecodeStdlibInput, InputDecodeError, optional_field, required_bool, required_count,
    required_enum, required_field, required_positive_count, spellings_of,
};
use crate::arg_acceptance::{dimensionless_spec, length_spec};
use crate::compute_targets::shell_solve::ShellForce;

const STRUCTURE: &str = "ElasticOptions";

/// The `.ri` spelling of each [`ShellForce`]: the one statement of that fact.
const SHELL_FORCES: [(&str, ShellForce); 3] = [
    ("Off", ShellForce::Off),
    ("Auto", ShellForce::Auto),
    ("On", ShellForce::On),
];

const SHELL_FORCE_NAMES: [&str; SHELL_FORCES.len()] = spellings_of(&SHELL_FORCES);

/// The two params that pick the shell or tet route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShellRouteParams {
    pub(crate) shell_force: ShellForce,
    /// The thickness/extent ratio below which `Auto` takes the shell route.
    pub(crate) shell_threshold: f64,
}

impl DecodeStdlibInput for ShellRouteParams {
    const STRUCTURE: &'static str = STRUCTURE;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(ShellRouteParams {
            shell_force: required_enum(
                data,
                STRUCTURE,
                "shell_force",
                &SHELL_FORCES,
                &SHELL_FORCE_NAMES,
            )?,
            shell_threshold: shell_threshold(data)?,
        })
    }
}

/// The solver's execution mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ExecutionParams {
    /// Single-threaded, fixed-order reductions for bit-stable results.
    pub(crate) deterministic: bool,
    /// `None` resolves to the host CPU count.
    pub(crate) threads: Option<usize>,
}

impl ExecutionParams {
    /// The mode a solve runs in when its overload declares no options to ask
    /// for one: the solver's own choice. It is not the `.ri`'s
    /// `ElasticOptions()`, and never stands in for an options value that
    /// failed to decode.
    pub(crate) const NO_REQUEST: ExecutionParams = ExecutionParams {
        deterministic: false,
        threads: None,
    };
}

impl DecodeStdlibInput for ExecutionParams {
    const STRUCTURE: &'static str = STRUCTURE;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(ExecutionParams {
            deterministic: required_bool(data, STRUCTURE, "deterministic")?,
            threads: thread_count(data)?,
        })
    }
}

/// The a-posteriori refinement gate and its budget knobs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AdaptiveParams {
    pub(crate) adaptive: bool,
    /// The relative energy-norm error target.
    pub(crate) target_accuracy: f64,
    pub(crate) max_refinement_iterations: usize,
    pub(crate) max_dofs: usize,
}

impl DecodeStdlibInput for AdaptiveParams {
    const STRUCTURE: &'static str = STRUCTURE;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        let count = |key| required_count(data, STRUCTURE, key);
        Ok(AdaptiveParams {
            adaptive: required_bool(data, STRUCTURE, "adaptive")?,
            target_accuracy: required_field(
                data,
                STRUCTURE,
                "target_accuracy",
                &dimensionless_spec(),
            )?,
            max_refinement_iterations: count("max_refinement_iterations")?,
            max_dofs: count("max_dofs")?,
        })
    }
}

/// The `ElasticOptions` params `solver::elastic_static` reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ElasticOptions {
    pub(crate) shell_route: ShellRouteParams,
    pub(crate) execution: ExecutionParams,
    pub(crate) adaptive: AdaptiveParams,
}

impl DecodeStdlibInput for ElasticOptions {
    const STRUCTURE: &'static str = STRUCTURE;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(ElasticOptions {
            shell_route: ShellRouteParams::decode_fields(data)?,
            execution: ExecutionParams::decode_fields(data)?,
            adaptive: AdaptiveParams::decode_fields(data)?,
        })
    }
}

/// The `ElasticOptions` params `shell-extract::extract` reads, in SI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShellExtractOptions {
    pub(crate) shell_threshold: f64,
    /// The medial-surface voxel size in metres; `None` leaves it to the
    /// extractor.
    pub(crate) shell_voxel_size: Option<f64>,
    pub(crate) shell_branch_prune_ratio: f64,
}

impl DecodeStdlibInput for ShellExtractOptions {
    const STRUCTURE: &'static str = STRUCTURE;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(ShellExtractOptions {
            shell_threshold: shell_threshold(data)?,
            shell_voxel_size: optional_field(data, STRUCTURE, "shell_voxel_size", &length_spec())?,
            shell_branch_prune_ratio: required_field(
                data,
                STRUCTURE,
                "shell_branch_prune_ratio",
                &dimensionless_spec(),
            )?,
        })
    }
}

/// `ElasticOptions.shell_threshold`, a dimensionless ratio.
fn shell_threshold(data: &StructureInstanceData) -> Result<f64, InputDecodeError> {
    required_field(data, STRUCTURE, "shell_threshold", &dimensionless_spec())
}

/// `ElasticOptions.threads : Option<Int>`: absent or `none` is `None`, and a
/// pinned count of zero is refused. No `.ri` constraint declares that
/// refusal: it is this decoder's rule, where the old reader silently swapped
/// a non-positive count for the host CPU count.
fn thread_count(data: &StructureInstanceData) -> Result<Option<usize>, InputDecodeError> {
    const KEY: &str = "threads";
    match data.fields.get(KEY) {
        None | Some(Value::Option(None)) => Ok(None),
        Some(_) => required_positive_count(data, STRUCTURE, KEY).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use reify_core::{DiagnosticCode, DimensionVector};
    use reify_ir::Value;
    use reify_test_support::stdlib_defaults::{
        stdlib_default_instance, with_fields, without_field,
    };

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
                ("target_accuracy", Value::Real(0.01)),
                ("max_refinement_iterations", Value::Int(3)),
                ("max_dofs", Value::Int(1234)),
            ],
        );
        let decoded = ElasticOptions::decode(&options).expect("the spelled options decode");
        assert_eq!(decoded.adaptive.target_accuracy, 0.01);
        assert_eq!(decoded.adaptive.max_refinement_iterations, 3);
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
            let decoded = ShellRouteParams::decode(&defaults_with(
                "shell_force",
                Value::enum_unit("ShellForce", name),
            ));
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
        assert_eq!(
            ElasticOptions::decode(&Value::Undef).map(|_| ()),
            Err(unresolved.clone())
        );
        assert_eq!(
            ShellRouteParams::decode(&Value::Undef).map(|_| ()),
            Err(unresolved.clone())
        );
        assert_eq!(
            ShellExtractOptions::decode(&Value::Undef).map(|_| ()),
            Err(unresolved)
        );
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

    // ── (f) counts: what each refuses, and what each holds ──────────────────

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

    #[test]
    fn a_dof_budget_past_u32_reads_whole() {
        let budget = i64::from(u32::MAX) + 1;
        assert_eq!(
            ElasticOptions::decode(&defaults_with("max_dofs", Value::Int(budget)))
                .map(|decoded| decoded.adaptive.max_dofs),
            Ok(usize::try_from(budget).expect("a 64-bit usize holds it"))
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
            ShellExtractOptions::decode(&defaults_with(
                "shell_voxel_size",
                some(Value::Real(0.002)),
            )),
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
