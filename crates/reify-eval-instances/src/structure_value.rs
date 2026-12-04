//! A structure value (PRD 5.4): an instance read as a value. It holds the
//! instance's definition, as its path text, and the present parameters as
//! its fields. The values decided at or below the instance sit under one
//! reserved key, [`DECIDED_VALUES_FIELD`], as a map from relative path text
//! to value. That key takes part in equality, order and hashing, because
//! reify-ir's overlay exclusion names only its own two keys; it is left out
//! when nothing is decided, so such a value is its name and fields alone.

use std::collections::BTreeMap;

use reify_core::{DefinitionName, InstancePath, PathName};
use reify_ir::{PersistentMap, StructureInstanceData, Value};

/// The reserved field holding the values decided at or below an instance.
/// No identifier starts `@@`, so no parameter can be called so.
pub const DECIDED_VALUES_FIELD: &str = "@@decided";

#[derive(Debug, Clone)]
pub(crate) struct StructureValue {
    definition: DefinitionName,
    fields: Vec<(PathName, Value)>,
    decided: Vec<(String, Value)>,
}

impl StructureValue {
    /// The value of an instance of `definition`, with no fields yet.
    pub(crate) fn new(definition: DefinitionName) -> Self {
        Self {
            definition,
            fields: Vec::new(),
            decided: Vec::new(),
        }
    }

    /// This value with the parameter `name` holding `value`.
    pub(crate) fn with_field(mut self, name: PathName, value: Value) -> Self {
        self.fields.push((name, value));
        self
    }

    /// This value with `value` decided at `relative_path`, below the
    /// instance.
    #[cfg(test)]
    pub(crate) fn with_decided(mut self, relative_path: &str, value: Value) -> Self {
        self.decided.push((relative_path.to_owned(), value));
        self
    }

    pub(crate) fn into_value(self) -> Value {
        let type_name = InstancePath::new(self.definition).to_string();
        let mut fields: PersistentMap<String, Value> = self
            .fields
            .into_iter()
            .map(|(name, value)| (name.as_str().to_owned(), value))
            .collect();
        if !self.decided.is_empty() {
            let decided: BTreeMap<Value, Value> = self
                .decided
                .into_iter()
                .map(|(path, value)| (Value::String(path), value))
                .collect();
            fields.insert(DECIDED_VALUES_FIELD.to_owned(), Value::Map(decided));
        }
        Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
            type_name, fields,
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use reify_core::{DefinitionName, DimensionVector, ModuleName, PathName};
    use reify_ir::Value;

    use super::{DECIDED_VALUES_FIELD, StructureValue};

    fn name(text: &str) -> PathName {
        PathName::new(text).expect("a test name is an identifier")
    }

    fn definitions() -> Vec<DefinitionName> {
        let module =
            ModuleName::new(vec![name("std"), name("parts")]).expect("a module of two segments");
        vec![
            DefinitionName::new(None, name("Plate")),
            DefinitionName::new(Some(module), name("Plate")),
        ]
    }

    fn length(millimetres: f64) -> Value {
        Value::Scalar {
            si_value: millimetres / 1000.0,
            dimension: DimensionVector::LENGTH,
        }
    }

    fn field_sets() -> Vec<Vec<(&'static str, Value)>> {
        vec![
            vec![],
            vec![("t", length(3.0))],
            vec![("t", length(4.0))],
            vec![("t", Value::Undef)],
            vec![("t", length(3.0)), ("w", length(2.0))],
        ]
    }

    fn decided_sets() -> Vec<Vec<(&'static str, Value)>> {
        vec![
            vec![],
            vec![("a.len", length(1.0))],
            vec![("a.len", length(2.0))],
        ]
    }

    /// Every generated value, with the indices of the definition, field set
    /// and decided set it was built from: two values are built from equal
    /// parts exactly when their indices are equal.
    fn generated() -> Vec<((usize, usize, usize), Value)> {
        let mut values = Vec::new();
        for (d, definition) in definitions().into_iter().enumerate() {
            for (f, fields) in field_sets().into_iter().enumerate() {
                for (k, decided) in decided_sets().into_iter().enumerate() {
                    let mut value = StructureValue::new(definition.clone());
                    for (field, v) in &fields {
                        value = value.with_field(name(field), v.clone());
                    }
                    for (path, v) in &decided {
                        value = value.with_decided(path, v.clone());
                    }
                    values.push(((d, f, k), value.into_value()));
                }
            }
        }
        values
    }

    #[test]
    fn a_structure_value_is_equal_by_name_fields_and_decided_values() {
        assert!(DECIDED_VALUES_FIELD.starts_with("@@"));
        let values = generated();
        for (parts, value) in &values {
            let Value::StructureInstance(data) = value else {
                panic!("a structure value is a structure instance: {value:?}");
            };
            if parts.2 == 0 {
                let mut keys: Vec<&str> = data.fields.iter().map(|(k, _)| k.as_str()).collect();
                keys.sort_unstable();
                let mut expected: Vec<&str> =
                    field_sets()[parts.1].iter().map(|(k, _)| *k).collect();
                expected.sort_unstable();
                assert_eq!(keys, expected, "{value:?}");
            }
            for (other_parts, other) in &values {
                let same = parts == other_parts;
                assert_eq!(value == other, same, "{value:?} == {other:?}");
                assert_eq!(
                    value.content_hash() == other.content_hash(),
                    same,
                    "hash of {value:?} and {other:?}"
                );
                assert_eq!(
                    value.cmp(other) == Ordering::Equal,
                    same,
                    "order of {value:?} and {other:?}"
                );
            }
        }
    }
}
