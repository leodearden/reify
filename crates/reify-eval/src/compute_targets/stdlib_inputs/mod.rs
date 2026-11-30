//! The decode of a compute trampoline's stdlib inputs (PRD
//! `docs/prds/v0_6/trampoline-decode-and-result-build.md` §4 C1/C2).
//!
//! A trampoline reads each `value_inputs` entry through a reader here, or
//! through a [`DecodeStdlibInput`] decoder for a trait-typed input. Every
//! reader fails with the ONE error type, [`InputDecodeError`], and
//! [`InputDecodeError::into_failed`] is the one point where that error becomes
//! a `ComputeOutcome::Failed`. Dimension policy comes only from
//! `arg_acceptance` spec constructors, passed down by the caller.

use reify_core::{Diagnostic, DiagnosticCode};
use reify_ir::{StructureInstanceData, UnitVec3, Value};

use crate::ComputeOutcome;
use crate::arg_acceptance::{
    Acceptance, ArgRejection, ArgSpec, FieldAcceptance, FieldRejection, accept_arg, accept_field,
    accept_field_or_bare,
};

mod eigen_options;
mod elastic_material;
mod elastic_options;
mod fdm;
mod loads;
mod supports;
mod target;
#[cfg(test)]
pub(crate) mod test_support;

pub(crate) use eigen_options::{
    BucklingMode, BucklingOptions, DampingKind, MechanismModalOptions, ModalOptions,
};
pub(crate) use elastic_options::{
    AdaptiveParams, ElasticOptions, ExecutionParams, ShellExtractOptions, ShellRouteParams,
};
pub(crate) use fdm::{AsPrintedOptions, FdmProcess};
pub(crate) use loads::{
    GravitySpec, LoadSpec, PointLoadSpec, PressureDirection, PressureLoadSpec, decode_loads,
};
pub(crate) use supports::{SupportSpec, decode_supports, support_structure_name};
pub(crate) use target::{Target, decode_optional_target, decode_target};

/// A stdlib structure (or trait) a trampoline decodes from one input `Value`.
pub(crate) trait DecodeStdlibInput: Sized {
    /// The name every path the decoder emits starts with: the trait name for
    /// a trait-typed input, never a conformer's concrete `type_name`.
    const STRUCTURE: &'static str;

    /// Decode from an already-destructured instance.
    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError>;

    /// Decode from the input `Value`: an `Undef` input is unresolved, and any
    /// other non-structure is not a structure.
    fn decode(value: &Value) -> Result<Self, InputDecodeError> {
        Self::decode_fields(structure_fields(value, Self::STRUCTURE)?)
    }
}

/// The fields of `value`, decoded as the structure `input`: an `Undef` value
/// is unresolved, and any other non-structure is not a structure.
pub(crate) fn structure_fields<'a>(
    value: &'a Value,
    input: &'static str,
) -> Result<&'a StructureInstanceData, InputDecodeError> {
    match value {
        Value::StructureInstance(data) => Ok(data),
        Value::Undef => Err(InputDecodeError::new(
            input,
            None,
            DecodeFailure::Unresolved,
        )),
        other => Err(InputDecodeError::not_a_structure(input, None, other)),
    }
}

/// Why a stdlib input could not be decoded, and where: `input` names what was
/// decoded (a structure or trait, a positional param, or a Rust-minted
/// payload), `field` the field inside it, if any.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InputDecodeError {
    pub input: &'static str,
    pub field: Option<&'static str>,
    pub failure: DecodeFailure,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DecodeFailure {
    /// A defined value where a structure instance belongs.
    NotAStructure { got: String },
    /// A declared non-`Option` field that is absent or `none`.
    Missing,
    /// A value that has not resolved yet (`Undef`): not a mistake.
    Unresolved,
    /// A value of the wrong shape: a scalar positional input that is not a
    /// number, the wrong arity, a non-finite datum, an `Undef` inside a
    /// Rust-minted payload.
    WrongShape { expected: &'static str, got: String },
    /// A value the shared datum decoder (`reify_ir::decode_direction` /
    /// `frame_basis`) refused, whether the wrong kind of value or a malformed
    /// datum (a Frame whose basis is not a rotation), rendered in that
    /// decoder's own message, which for a direction ends in its fix hint.
    DatumRefused(reify_ir::DecodeDirectionError),
    /// Any present value the position's `ArgSpec` refuses, a wrong dimension
    /// or not a number at all; the rejection names its own path.
    Rejected(FieldRejection),
    /// A structure whose kind the trampoline does not support.
    UnsupportedKind { kind: String },
    /// A string- or kind-typed position holding a value outside its closed
    /// set: never a fallthrough to a default variant (C1 inv 4).
    UnknownVariant {
        got: String,
        supported: &'static [&'static str],
    },
}

impl InputDecodeError {
    pub(crate) fn new(
        input: &'static str,
        field: Option<&'static str>,
        failure: DecodeFailure,
    ) -> Self {
        Self {
            input,
            field,
            failure,
        }
    }

    pub(crate) fn not_a_structure(
        input: &'static str,
        field: Option<&'static str>,
        got: &Value,
    ) -> Self {
        Self::new(
            input,
            field,
            DecodeFailure::NotAStructure {
                got: format!("{got:?}"),
            },
        )
    }

    pub(crate) fn missing(input: &'static str, field: &'static str) -> Self {
        Self::new(input, Some(field), DecodeFailure::Missing)
    }

    pub(crate) fn wrong_shape(
        input: &'static str,
        field: Option<&'static str>,
        expected: &'static str,
        got: String,
    ) -> Self {
        Self::new(input, field, DecodeFailure::WrongShape { expected, got })
    }

    /// Lift a legacy reader's bare `FieldRejection`, which names its own path,
    /// read inside `input`.
    pub(crate) fn refused(input: &'static str, rejection: FieldRejection) -> Self {
        Self::new(input, None, DecodeFailure::Rejected(rejection))
    }

    pub(crate) fn is_unresolved(&self) -> bool {
        self.failure == DecodeFailure::Unresolved
    }

    /// The `Failed` outcome of `target` for this error: a value its
    /// position's spec refuses is `DimensionedArgRejected` in the shared
    /// rejection wording, an unsupported kind `FeaLoadKindUnsupported`, any
    /// other defined fault `ComputeInputMalformed`, and an unresolved input
    /// fails quietly, with no diagnostic.
    pub(crate) fn into_failed(self, target: &str) -> ComputeOutcome {
        let diagnostic = match &self.failure {
            DecodeFailure::Unresolved => None,
            DecodeFailure::Rejected(rejection) => Some(rejection.to_error(target)),
            DecodeFailure::UnsupportedKind { .. } => Some(
                Diagnostic::error(format!("{target}: {self}"))
                    .with_code(DiagnosticCode::FeaLoadKindUnsupported),
            ),
            DecodeFailure::NotAStructure { .. }
            | DecodeFailure::Missing
            | DecodeFailure::WrongShape { .. }
            | DecodeFailure::DatumRefused(_)
            | DecodeFailure::UnknownVariant { .. } => Some(
                Diagnostic::error(format!("{target}: {self}"))
                    .with_code(DiagnosticCode::ComputeInputMalformed),
            ),
        };
        ComputeOutcome::Failed {
            diagnostics: diagnostic.into_iter().collect(),
            structured_detail: vec![],
        }
    }
}

/// `"{input}[.{field}]: {reason}"`; a rejection renders in the shared
/// rejection wording, which names its own path.
impl std::fmt::Display for InputDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let DecodeFailure::Rejected(rejection) = &self.failure {
            return write!(f, "{rejection}");
        }
        f.write_str(self.input)?;
        if let Some(field) = self.field {
            write!(f, ".{field}")?;
        }
        match &self.failure {
            DecodeFailure::NotAStructure { got } => write!(f, ": expected a structure, got {got}"),
            DecodeFailure::Missing => f.write_str(": missing"),
            DecodeFailure::Unresolved => f.write_str(": unresolved (Undef)"),
            DecodeFailure::WrongShape { expected, got } => {
                write!(f, ": expected {expected}, got {got}")
            }
            DecodeFailure::DatumRefused(error) => write!(f, ": {error}"),
            DecodeFailure::UnsupportedKind { kind } => write!(f, ": unsupported kind '{kind}'"),
            DecodeFailure::UnknownVariant { got, supported } => write!(
                f,
                ": unknown variant {got:?}, expected one of {}",
                supported.join(", ")
            ),
            DecodeFailure::Rejected(_) => Ok(()),
        }
    }
}

/// The required field `key` of `data`, read through `spec` as part of
/// `input`: absent or `none` is `Missing`, `Undef` is `Unresolved`, and a
/// present value the spec refuses is `Rejected`, naming `<input>.<key>`.
pub(crate) fn required_field(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
    spec: &ArgSpec,
) -> Result<f64, InputDecodeError> {
    decoded_field(accept_field(data, key, spec), input, key)
}

/// [`required_field`] for a position that still takes the legacy bare
/// spelling of a dimensioned number (`accept_field_or_bare`).
pub(crate) fn required_field_or_bare(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
    spec: &ArgSpec,
) -> Result<f64, InputDecodeError> {
    decoded_field(accept_field_or_bare(data, key, spec), input, key)
}

/// [`required_field`] that also refuses a non-finite value as a `WrongShape`.
pub(crate) fn required_finite_field(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
    spec: &ArgSpec,
) -> Result<f64, InputDecodeError> {
    let si = required_field(data, input, key, spec)?;
    if si.is_finite() {
        Ok(si)
    } else {
        Err(InputDecodeError::wrong_shape(
            input,
            Some(key),
            "a finite number",
            si.to_string(),
        ))
    }
}

/// The `Option<T>` field `key` of `data`, read through `spec` as part of
/// `input`: absent or `none` is `None`, otherwise as [`required_field`].
pub(crate) fn optional_field(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
    spec: &ArgSpec,
) -> Result<Option<f64>, InputDecodeError> {
    decoded_optional_field(accept_field(data, key, spec), input, key)
}

/// The decode of the required field `key` of `input` from its classification.
fn decoded_field(
    acceptance: FieldAcceptance,
    input: &'static str,
    key: &'static str,
) -> Result<f64, InputDecodeError> {
    decoded_optional_field(acceptance, input, key)?
        .ok_or_else(|| InputDecodeError::missing(input, key))
}

/// The decode of field `key` of `input` from its classification, an absent
/// one `None`.
fn decoded_optional_field(
    acceptance: FieldAcceptance,
    input: &'static str,
    key: &'static str,
) -> Result<Option<f64>, InputDecodeError> {
    match acceptance {
        FieldAcceptance::Accepted(si) => Ok(Some(si)),
        FieldAcceptance::Absent => Ok(None),
        FieldAcceptance::Undefined => Err(InputDecodeError::new(
            input,
            Some(key),
            DecodeFailure::Unresolved,
        )),
        FieldAcceptance::Rejected(rejection) => Err(rejected_at(input, Some(key), rejection)),
    }
}

/// The value of the required field `key` of `data`, part of `input`: absent
/// or `none` is `Missing`, and `some(v)` is `v`.
pub(crate) fn required_value<'a>(
    data: &'a StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<&'a Value, InputDecodeError> {
    match data.fields.get(key) {
        None | Some(Value::Option(None)) => Err(InputDecodeError::missing(input, key)),
        Some(Value::Option(Some(inner))) => Ok(inner),
        Some(value) => Ok(value),
    }
}

/// The structure-typed required field `key` of `data`, part of `input`.
pub(crate) fn required_structure<'a>(
    data: &'a StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<&'a StructureInstanceData, InputDecodeError> {
    match required_value(data, input, key)? {
        Value::StructureInstance(inner) => Ok(inner),
        Value::Undef => Err(InputDecodeError::new(
            input,
            Some(key),
            DecodeFailure::Unresolved,
        )),
        other => Err(InputDecodeError::not_a_structure(input, Some(key), other)),
    }
}

/// The count-typed required field `key` of `data`, part of `input`: a
/// non-negative `Int`, in `C`, the integer type its consumer counts in. A
/// count `C` cannot hold is a `WrongShape`.
pub(crate) fn required_count<C: TryFrom<i64>>(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<C, InputDecodeError> {
    const EXPECTED: &str = "a non-negative Int";
    match required_value(data, input, key)? {
        Value::Int(n) if *n < 0 => Err(InputDecodeError::wrong_shape(
            input,
            Some(key),
            EXPECTED,
            n.to_string(),
        )),
        Value::Int(n) => C::try_from(*n).map_err(|_| {
            InputDecodeError::wrong_shape(
                input,
                Some(key),
                "a count within its consumer's range",
                n.to_string(),
            )
        }),
        other => Err(unexpected_value(other, input, key, EXPECTED)),
    }
}

/// The `Bool` required field `key` of `data`, part of `input`.
pub(crate) fn required_bool(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<bool, InputDecodeError> {
    match required_value(data, input, key)? {
        Value::Bool(b) => Ok(*b),
        other => Err(unexpected_value(other, input, key, "Bool")),
    }
}

/// The variant name of the enum-typed required field `key` of `data`, part
/// of `input`.
pub(crate) fn required_variant<'a>(
    data: &'a StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<&'a str, InputDecodeError> {
    match required_value(data, input, key)? {
        Value::Enum { variant, .. } => Ok(variant),
        other => Err(unexpected_value(other, input, key, "an enum variant")),
    }
}

/// The count-typed required field `key` of `data`, part of `input`, read as
/// [`required_count`] reads it, except that zero is a `WrongShape`. Whether a
/// `.ri` constraint declares that refusal is the caller's to state.
pub(crate) fn required_positive_count<C: TryFrom<i64>>(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<C, InputDecodeError> {
    match required_value(data, input, key)? {
        Value::Int(0) => Err(InputDecodeError::wrong_shape(
            input,
            Some(key),
            "a positive Int",
            "0".to_string(),
        )),
        _ => required_count(data, input, key),
    }
}

/// The `String` required field `key` of `data`, part of `input`.
pub(crate) fn required_string<'a>(
    data: &'a StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<&'a str, InputDecodeError> {
    match required_value(data, input, key)? {
        Value::String(s) => Ok(s),
        other => Err(unexpected_value(other, input, key, "String")),
    }
}

/// The enum-typed required field `key` of `data`, part of `input`, mapped
/// through `table`, its closed set of `.ri` spellings.
pub(crate) fn required_enum<T: Copy>(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
    table: &'static [(&'static str, T)],
    spellings: &'static [&'static str],
) -> Result<T, InputDecodeError> {
    closed_set_member(
        required_variant(data, input, key)?,
        input,
        key,
        table,
        spellings,
    )
}

/// The member of `table` spelled `name`, read at `input.key`: a name outside
/// the table is an `UnknownVariant` naming `spellings`, never a fallthrough
/// to a default member (C1 inv 4).
pub(crate) fn closed_set_member<T: Copy>(
    name: &str,
    input: &'static str,
    key: &'static str,
    table: &'static [(&'static str, T)],
    spellings: &'static [&'static str],
) -> Result<T, InputDecodeError> {
    table
        .iter()
        .find(|(spelling, _)| *spelling == name)
        .map(|(_, member)| *member)
        .ok_or_else(|| {
            InputDecodeError::new(
                input,
                Some(key),
                DecodeFailure::UnknownVariant {
                    got: name.to_string(),
                    supported: spellings,
                },
            )
        })
}

/// The spellings of a closed-set `table`, in its order: what an
/// `UnknownVariant` from [`required_enum`] lists.
pub(crate) const fn spellings_of<T, const N: usize>(
    table: &[(&'static str, T); N],
) -> [&'static str; N] {
    let mut spellings = [""; N];
    let mut i = 0;
    while i < N {
        spellings[i] = table[i].0;
        i += 1;
    }
    spellings
}

/// The failure of a present field `key` of `input` that is not `expected`:
/// `Undef` is `Unresolved`, anything else a `WrongShape`.
fn unexpected_value(
    value: &Value,
    input: &'static str,
    key: &'static str,
    expected: &'static str,
) -> InputDecodeError {
    match value {
        Value::Undef => InputDecodeError::new(input, Some(key), DecodeFailure::Unresolved),
        other => InputDecodeError::wrong_shape(input, Some(key), expected, format!("{other:?}")),
    }
}

/// The positional input `input` at `index` of `value_inputs`: an absent one
/// is `Missing`.
pub(crate) fn positional<'a>(
    value_inputs: &'a [Value],
    index: usize,
    input: &'static str,
) -> Result<&'a Value, InputDecodeError> {
    value_inputs
        .get(index)
        .ok_or_else(|| InputDecodeError::new(input, None, DecodeFailure::Missing))
}

/// A scalar positional input `input`, read through `spec`: `Undef` is
/// `Unresolved`, a refused `Scalar` is `Rejected`, and any other refused
/// value is a `WrongShape` naming the spec's type.
///
/// This is the one exception to the refusal rule every other reader
/// follows: #6922's landed positional contract, pinned by the elastic,
/// buckling and modal geometry tests.
pub(crate) fn read_positional(
    value: &Value,
    input: &'static str,
    spec: &ArgSpec,
) -> Result<f64, InputDecodeError> {
    match accept_arg(value, spec) {
        Acceptance::Accepted(si) => Ok(si),
        Acceptance::Undefined => Err(InputDecodeError::new(
            input,
            None,
            DecodeFailure::Unresolved,
        )),
        Acceptance::Rejected(rejection) if matches!(value, Value::Scalar { .. }) => {
            Err(rejected_at(input, None, rejection))
        }
        Acceptance::Rejected(rejection) => Err(InputDecodeError::wrong_shape(
            input,
            None,
            spec.type_name,
            rejection.got,
        )),
    }
}

/// A `Vector3` at `input[.field]`: exactly three components of a
/// `Value::Vector` or `Value::List`, each read through `spec`. `Undef`, for
/// the vector or a component, is `Unresolved`, and a refused component is
/// `Rejected`; only a wrong container (not a Vector or List, the wrong
/// arity) is a `WrongShape`.
pub(crate) fn read_vec3(
    value: &Value,
    input: &'static str,
    field: Option<&'static str>,
    spec: &ArgSpec,
) -> Result<[f64; 3], InputDecodeError> {
    match value {
        Value::Vector(components) | Value::List(components) => match components.as_slice() {
            [x, y, z] => Ok([
                read_number(x, input, field, spec)?,
                read_number(y, input, field, spec)?,
                read_number(z, input, field, spec)?,
            ]),
            _ => Err(InputDecodeError::wrong_shape(
                input,
                field,
                "Vector3",
                format!("{} components", components.len()),
            )),
        },
        Value::Undef => Err(InputDecodeError::new(
            input,
            field,
            DecodeFailure::Unresolved,
        )),
        other => Err(InputDecodeError::wrong_shape(
            input,
            field,
            "Vector3",
            format!("{other:?}"),
        )),
    }
}

/// The one `Direction` reader for trampoline inputs: the unit vector a
/// `Value::Direction` at `input[.field]` holds. `Undef` is `Unresolved`, and
/// any other value is `DatumRefused`, carrying `reify_ir::decode_direction`'s
/// refusal (a raw vector is not a direction).
pub(crate) fn read_direction(
    value: &Value,
    input: &'static str,
    field: Option<&'static str>,
) -> Result<UnitVec3, InputDecodeError> {
    match value {
        Value::Undef => Err(InputDecodeError::new(
            input,
            field,
            DecodeFailure::Unresolved,
        )),
        defined => reify_ir::decode_direction(defined).map_err(|error| {
            InputDecodeError::new(input, field, DecodeFailure::DatumRefused(error))
        }),
    }
}

/// A `List` at `input[.field]`, each entry read through `spec`. `Undef`, for
/// the list or an entry, is `Unresolved`, and a refused entry is `Rejected`;
/// only a non-list is a `WrongShape`.
pub(crate) fn read_list(
    value: &Value,
    input: &'static str,
    field: Option<&'static str>,
    spec: &ArgSpec,
) -> Result<Vec<f64>, InputDecodeError> {
    match value {
        Value::List(items) => items
            .iter()
            .map(|item| read_number(item, input, field, spec))
            .collect(),
        Value::Undef => Err(InputDecodeError::new(
            input,
            field,
            DecodeFailure::Unresolved,
        )),
        other => Err(InputDecodeError::wrong_shape(
            input,
            field,
            "List",
            format!("{other:?}"),
        )),
    }
}

/// One number at `input[.field]`, read through `spec`: `Undef` is
/// `Unresolved`.
fn read_number(
    value: &Value,
    input: &'static str,
    field: Option<&'static str>,
    spec: &ArgSpec,
) -> Result<f64, InputDecodeError> {
    match read_component(value, input, field, spec) {
        ComponentRead::Accepted(si) => Ok(si),
        ComponentRead::Undefined => Err(InputDecodeError::new(
            input,
            field,
            DecodeFailure::Unresolved,
        )),
        ComponentRead::Rejected(err) => Err(err),
    }
}

/// The outcome of reading ONE numeric value — a component, a list entry or a
/// field's value — against an `ArgSpec`: any refused value is `Rejected` at
/// its path. `Undefined` stays distinct from `Rejected` because the caller
/// decides what an unresolved value means at its position (PRD
/// `dimension-checked-readers.md` decision 2).
pub(crate) enum ComponentRead {
    Accepted(f64),
    Undefined,
    Rejected(InputDecodeError),
}

/// Classify `value`, read at `input[.field]`, against `spec`: any refused
/// value is `Rejected` at that path.
pub(crate) fn read_component(
    value: &Value,
    input: &'static str,
    field: Option<&'static str>,
    spec: &ArgSpec,
) -> ComponentRead {
    match accept_arg(value, spec) {
        Acceptance::Accepted(si) => ComponentRead::Accepted(si),
        Acceptance::Undefined => ComponentRead::Undefined,
        Acceptance::Rejected(rejection) => {
            ComponentRead::Rejected(rejected_at(input, field, rejection))
        }
    }
}

/// The refusal, by its position's spec, of the value at `input[.field]`:
/// the one place a spec refusal becomes a decode error.
fn rejected_at(
    input: &'static str,
    field: Option<&'static str>,
    rejection: ArgRejection,
) -> InputDecodeError {
    let rejection = match field {
        Some(field) => FieldRejection::new(input, field, rejection),
        None => FieldRejection {
            path: input.to_string(),
            rejection,
        },
    };
    InputDecodeError::new(input, field, DecodeFailure::Rejected(rejection))
}

#[cfg(test)]
mod tests {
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
                got: "tangential".into(),
                supported: &["normal"],
            },
        };
        let message = only_diagnostic(err.clone().into_failed(TARGET)).message;
        assert_malformed(err, "PressureLoad.direction");
        for named in ["tangential", "normal"] {
            assert!(message.contains(named), "names {named}: {message:?}");
        }
    }

    #[test]
    fn a_rejected_field_fails_in_the_shared_rejection_wording() {
        let rejection =
            FieldRejection::new("ElasticMaterial", "youngs_modulus", length_rejection());
        let expected = rejection.to_error(TARGET);
        let d = only_diagnostic(
            error(Some("youngs_modulus"), DecodeFailure::Rejected(rejection)).into_failed(TARGET),
        );
        assert_eq!(d.code, Some(DiagnosticCode::DimensionedArgRejected));
        assert_eq!(d.severity, expected.severity);
        assert_eq!(d.message, expected.message);
    }

    #[test]
    fn an_unsupported_kind_fails_as_one_unsupported_kind_error_naming_it() {
        let d = only_diagnostic(
            InputDecodeError {
                input: "ForcingFunction",
                field: None,
                failure: DecodeFailure::UnsupportedKind {
                    kind: "MyForce".to_string(),
                },
            }
            .into_failed("transient_response"),
        );
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::FeaLoadKindUnsupported));
        assert!(d.message.contains("MyForce"), "{:?}", d.message);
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
}
