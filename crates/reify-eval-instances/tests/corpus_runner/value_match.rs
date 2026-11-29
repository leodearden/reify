//! Whether an evaluator's value meets a row's expected value, in the
//! catalogue's notation (docs/prds/instances-on-the-core.md section 15 item
//! 3, decided by the first comparing leaf, ε₂ #10645).

#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;
    use reify_ir::Value;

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

    #[test]
    fn a_structure_is_not_compared_until_as_value() {
        let mismatch = missed("Plate{t: 3 mm}", &Value::Undef);
        assert!(
            mismatch.contains("#10650"),
            "the mismatch must name the leaf that compares structures: {mismatch}"
        );
    }
}
