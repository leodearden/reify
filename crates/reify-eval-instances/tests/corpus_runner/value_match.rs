//! Whether an evaluator's value meets a row's expected value, in the
//! catalogue's notation (docs/prds/instances-on-the-core.md section 15 item
//! 3, decided by the first comparing leaf, ε₂ #10645).
//!
//! A number with a unit resolves through the built-in unit table to SI;
//! dimensions compare exactly and SI magnitudes within a relative
//! tolerance. A unit the table lacks is a mismatch, never a skip.

use reify_core::DimensionVector;
use reify_core::units::unit_symbol_to_si;
use reify_eval_instances::DECIDED_VALUES_FIELD;
use reify_ir::{MATERIALIZED_ANNOTATIONS_KEY, SOURCE_SPAN_KEY, Value};

use crate::expected_value::ExpectedValue;

/// The relative tolerance on SI magnitudes: the corpus's values are products
/// and quotients of a few decimal literals, whose float error is ~1e-16.
const RELATIVE_TOLERANCE: f64 = 1e-9;
/// The tolerance when the expected magnitude is zero.
const ABSOLUTE_TOLERANCE: f64 = 1e-12;

/// How `answered` misses `expected`, as text naming both; none where it
/// meets it.
pub fn value_mismatch(expected: &ExpectedValue, answered: &Value) -> Option<String> {
    let why = why_missed(expected, answered)?;
    Some(format!(
        "expected {}, answered {answered:?}: {why}",
        notation(expected)
    ))
}

fn why_missed(expected: &ExpectedValue, answered: &Value) -> Option<String> {
    match expected {
        ExpectedValue::Undefined => {
            (!matches!(answered, Value::Undef)).then(|| "the answer is defined".to_string())
        }
        ExpectedValue::Bool(want) => match answered {
            Value::Bool(got) if got == want => None,
            _ => Some("not that bool".to_string()),
        },
        ExpectedValue::Number { magnitude, unit } => {
            number_missed(*magnitude, unit.as_deref(), answered)
        }
        ExpectedValue::List(items) => list_missed(items, answered),
        ExpectedValue::Structure { type_name, fields } => {
            structure_missed(type_name, fields, answered)
        }
    }
}

fn number_missed(magnitude: f64, unit: Option<&str>, answered: &Value) -> Option<String> {
    let (si_value, dimension) = match unit {
        None => (magnitude, DimensionVector::DIMENSIONLESS),
        Some(unit) => match in_si(unit) {
            Some((factor, dimension)) => (magnitude * factor, dimension),
            None => {
                return Some(format!(
                    "the unit `{unit}` is not in the built-in unit table"
                ));
            }
        },
    };
    let (got, got_dimension) = match answered {
        Value::Scalar {
            si_value,
            dimension,
        } => (*si_value, *dimension),
        Value::Int(got) if unit.is_none() => (*got as f64, DimensionVector::DIMENSIONLESS),
        Value::Real(got) if unit.is_none() => (*got, DimensionVector::DIMENSIONLESS),
        _ => return Some("the answer is not a number of that kind".to_string()),
    };
    if got_dimension != dimension {
        return Some(format!(
            "the dimension differs: expected {dimension}, answered {got_dimension}"
        ));
    }
    (!close(si_value, got))
        .then(|| format!("the SI magnitude differs: expected {si_value}, answered {got}"))
}

/// The SI factor and dimension of `name` or `name^power`.
fn in_si(unit: &str) -> Option<(f64, DimensionVector)> {
    let (name, power) = match unit.split_once('^') {
        Some((name, power)) => (name, power.parse::<i8>().ok()?),
        None => (unit, 1),
    };
    let (factor, dimension) = unit_symbol_to_si(name)?;
    Some((factor.powi(i32::from(power)), dimension.pow(power)))
}

fn close(expected: f64, got: f64) -> bool {
    let difference = (expected - got).abs();
    if expected == 0.0 {
        difference <= ABSOLUTE_TOLERANCE
    } else {
        difference <= RELATIVE_TOLERANCE * expected.abs()
    }
}

fn list_missed(items: &[ExpectedValue], answered: &Value) -> Option<String> {
    let Value::List(got) = answered else {
        return Some("the answer is not a list".to_string());
    };
    if got.len() != items.len() {
        return Some(format!(
            "expected {} elements, answered {}",
            items.len(),
            got.len()
        ));
    }
    items
        .iter()
        .zip(got)
        .enumerate()
        .find_map(|(index, (item, got))| {
            why_missed(item, got).map(|why| format!("element {index}: {why}"))
        })
}

/// A structure value meets `type_name{fields}` when it has that type name,
/// carries no decided values, which the notation cannot state, and has
/// exactly those fields, each meeting its expected value.
fn structure_missed(
    type_name: &str,
    fields: &[(String, ExpectedValue)],
    answered: &Value,
) -> Option<String> {
    let Value::StructureInstance(data) = answered else {
        return Some("the answer is not a structure value".to_string());
    };
    if data.type_name != type_name {
        return Some(format!("the type name is `{}`", data.type_name));
    }
    if data.fields.get(DECIDED_VALUES_FIELD).is_some() {
        return Some(
            "the answer carries decided values, which the notation cannot state".to_string(),
        );
    }
    let mut got: Vec<(&String, &Value)> = data
        .fields
        .iter()
        .filter(|(name, _)| {
            ![MATERIALIZED_ANNOTATIONS_KEY, SOURCE_SPAN_KEY].contains(&name.as_str())
        })
        .collect();
    got.sort_by(|a, b| a.0.cmp(b.0));
    let mut want: Vec<&(String, ExpectedValue)> = fields.iter().collect();
    want.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(extra) = got
        .iter()
        .find(|(name, _)| !want.iter().any(|(w, _)| w == *name))
    {
        return Some(format!("the answer has the field `{}`", extra.0));
    }
    if let Some(lacking) = want
        .iter()
        .find(|(name, _)| !got.iter().any(|(g, _)| *g == name))
    {
        return Some(format!("the answer lacks the field `{}`", lacking.0));
    }
    want.iter()
        .zip(got)
        .find_map(|((name, expected), (_, got))| {
            why_missed(expected, got).map(|why| format!("field `{name}`: {why}"))
        })
}

/// `expected` in the catalogue's notation.
fn notation(expected: &ExpectedValue) -> String {
    match expected {
        ExpectedValue::Undefined => "undefined".to_string(),
        ExpectedValue::Bool(value) => value.to_string(),
        ExpectedValue::Number {
            magnitude,
            unit: Some(unit),
        } => format!("{magnitude} {unit}"),
        ExpectedValue::Number {
            magnitude,
            unit: None,
        } => magnitude.to_string(),
        ExpectedValue::List(items) => {
            let items: Vec<String> = items.iter().map(notation).collect();
            format!("[{}]", items.join(", "))
        }
        ExpectedValue::Structure { type_name, fields } => {
            let fields: Vec<String> = fields
                .iter()
                .map(|(name, value)| format!("{name}: {}", notation(value)))
                .collect();
            format!("{type_name}{{{}}}", fields.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;
    use reify_eval_instances::DECIDED_VALUES_FIELD;
    use reify_ir::{PersistentMap, StructureInstanceData, Value};

    use super::value_mismatch;
    use crate::expected_value::{ExpectedValue, parse};

    fn expected(text: &str) -> ExpectedValue {
        parse(text).unwrap_or_else(|error| panic!("`{text}` parses: {error}"))
    }

    fn scalar(si_value: f64, dimension: DimensionVector) -> Value {
        Value::Scalar {
            si_value,
            dimension,
        }
    }

    fn met(text: &str, answered: &Value) {
        if let Some(mismatch) = value_mismatch(&expected(text), answered) {
            panic!("`{text}` must meet {answered:?}, but: {mismatch}");
        }
    }

    fn missed(text: &str, answered: &Value) -> String {
        value_mismatch(&expected(text), answered)
            .unwrap_or_else(|| panic!("`{text}` must not meet {answered:?}"))
    }

    #[test]
    fn a_length_meets_its_si_scalar() {
        met("5 mm", &scalar(0.005, DimensionVector::LENGTH));
    }

    #[test]
    fn a_powered_unit_meets_its_si_scalar() {
        met("400 mm^2", &scalar(4e-4, DimensionVector::LENGTH.pow(2)));
    }

    #[test]
    fn a_wrong_magnitude_names_both_sides() {
        let mismatch = missed("5 mm", &scalar(5.0, DimensionVector::LENGTH));
        assert!(
            mismatch.contains("5 mm") && mismatch.contains('5'),
            "the mismatch must name the expectation and the answer: {mismatch}"
        );
        assert!(
            mismatch.contains("Scalar"),
            "the mismatch must name the answered value: {mismatch}"
        );
    }

    #[test]
    fn a_wrong_dimension_is_a_mismatch() {
        let mismatch = missed("5 mm", &scalar(0.005, DimensionVector::DIMENSIONLESS));
        assert!(
            mismatch.contains("dimension"),
            "the mismatch must say the dimension differs: {mismatch}"
        );
    }

    #[test]
    fn undefined_meets_undef_only() {
        met("undefined", &Value::Undef);
        missed("undefined", &scalar(0.005, DimensionVector::LENGTH));
        missed("undefined", &Value::Bool(false));
        missed("5 mm", &Value::Undef);
        missed("true", &Value::Undef);
    }

    #[test]
    fn a_bool_meets_its_bool() {
        met("true", &Value::Bool(true));
        met("false", &Value::Bool(false));
        missed("true", &Value::Bool(false));
    }

    #[test]
    fn a_unitless_number_meets_an_int_a_real_or_a_dimensionless_scalar() {
        met("8", &Value::Int(8));
        met("8", &Value::Real(8.0));
        met("8", &scalar(8.0, DimensionVector::DIMENSIONLESS));
        missed("8", &Value::Int(9));
        missed("8", &scalar(8.0, DimensionVector::LENGTH));
    }

    #[test]
    fn an_unknown_unit_is_a_mismatch_naming_it() {
        let mismatch = missed("5 furlongs", &scalar(0.005, DimensionVector::LENGTH));
        assert!(
            mismatch.contains("furlongs"),
            "the mismatch must name the unknown unit: {mismatch}"
        );
    }

    #[test]
    fn a_list_compares_element_wise_and_by_length() {
        let lengths = |values: &[f64]| {
            Value::List(
                values
                    .iter()
                    .map(|&v| scalar(v, DimensionVector::LENGTH))
                    .collect(),
            )
        };
        met("[1 mm, 2 mm]", &lengths(&[0.001, 0.002]));
        missed("[1 mm, 2 mm]", &lengths(&[0.001, 0.003]));
        missed("[1 mm, 2 mm]", &lengths(&[0.001]));
        missed("[1 mm]", &lengths(&[0.001, 0.002]));
        missed("[1 mm]", &scalar(0.001, DimensionVector::LENGTH));
    }

    fn structure(type_name: &str, fields: &[(&str, Value)]) -> Value {
        let fields: PersistentMap<String, Value> = fields
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.clone()))
            .collect();
        Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
            type_name, fields,
        )))
    }

    fn length(millimetres: f64) -> Value {
        scalar(millimetres / 1000.0, DimensionVector::LENGTH)
    }

    #[test]
    fn a_structure_meets_a_value_of_that_name_and_exactly_those_fields() {
        met(
            "Plate{thick: false}",
            &structure("Plate", &[("thick", Value::Bool(false))]),
        );
    }

    #[test]
    fn a_structure_misses_an_extra_field_another_name_or_another_field_value() {
        let extra = missed(
            "Plate{thick: false}",
            &structure(
                "Plate",
                &[("thick", Value::Bool(false)), ("t", length(3.0))],
            ),
        );
        assert!(
            extra.contains("`t`"),
            "the mismatch must name the field: {extra}"
        );
        let renamed = missed(
            "Plate{thick: false}",
            &structure("Pate", &[("thick", Value::Bool(false))]),
        );
        assert!(
            renamed.contains("`Pate`"),
            "the mismatch must name the type name: {renamed}"
        );
        let other = missed(
            "Plate{thick: false}",
            &structure("Plate", &[("thick", Value::Bool(true))]),
        );
        assert!(
            other.contains("`thick`"),
            "the mismatch must name the field: {other}"
        );
    }

    #[test]
    fn a_structure_compares_undefined_and_number_fields_in_any_order() {
        met(
            "Case{u: undef, w: 2 mm, rpm: undef}",
            &structure(
                "Case",
                &[
                    ("rpm", Value::Undef),
                    ("w", scalar(0.002, DimensionVector::LENGTH)),
                    ("u", Value::Undef),
                ],
            ),
        );
    }

    #[test]
    fn a_list_of_structures_compares_element_wise() {
        let vent = structure("Vent", &[("w", length(2.0))]);
        met(
            "[Vent{w: 2 mm}, Vent{w: 2 mm}]",
            &Value::List(vec![vent.clone(), vent]),
        );
    }

    #[test]
    fn a_structure_carrying_decided_values_is_not_met() {
        let decided = Value::Map(
            [(Value::String("a.len".to_string()), length(1.0))]
                .into_iter()
                .collect(),
        );
        let mismatch = missed(
            "Plate{thick: false}",
            &structure(
                "Plate",
                &[
                    ("thick", Value::Bool(false)),
                    (DECIDED_VALUES_FIELD, decided),
                ],
            ),
        );
        assert!(
            mismatch.contains("decided values"),
            "the mismatch must say the notation cannot state decided values: {mismatch}"
        );
    }

    #[test]
    fn a_structure_misses_an_answer_that_is_not_a_structure() {
        missed("Plate{thick: false}", &Value::Bool(false));
        missed("Plate{thick: false}", &Value::Undef);
    }
}
