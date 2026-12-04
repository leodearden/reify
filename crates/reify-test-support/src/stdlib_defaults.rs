//! Stdlib options values whose defaults come from the `.ri` alone.
//!
//! A trampoline test that needs an `ElasticOptions`, `ModalOptions` or
//! `BucklingOptions` value builds it here instead of spelling the fields in
//! Rust. [`stdlib_instance`] compiles a ctor expression against the stdlib
//! and evaluates it through a real [`reify_eval::Engine`], so every field the
//! expression leaves out carries the value its `.ri` declaration gives it, and
//! no default is restated in a test. [`with_fields`] and [`without_field`]
//! then derive a variant of such an instance; [`without_field`] is the only
//! way to build a value that lacks a declared field.
//!
//! The returned `reify_ir::Value` is the type the trampolines read, shared by
//! the `reify-eval` under test and this crate's `reify-eval` dependency.

use std::cell::RefCell;
use std::collections::HashMap;

use reify_ir::Value;

use crate::compile::parse_and_compile_with_stdlib;
use crate::diagnostics::collect_errors;
use crate::eval_helpers::{cell_value, make_engine};

/// The stdlib modules a probe source imports: the options structures' homes
/// and what their fields' values are built from (supports, damping, units).
const PROBE_IMPORTS: &[&str] = &[
    "std.fea.multi_case",
    "std.fea.types",
    "std.modal.analysis",
    "std.si_units",
    "std.solver.buckling",
    "std.solver.elastic",
];

const PROBE_STRUCTURE: &str = "StdlibDefaultsProbe";
const PROBE_MEMBER: &str = "value";

thread_local! {
    static EVALUATED: RefCell<HashMap<String, Value>> = RefCell::new(HashMap::new());
}

/// The value of the stdlib ctor expression `ctor_expr`, for example
/// `ElasticOptions(max_iter: 1000)`, compiled against the stdlib and
/// evaluated through a real engine. Results are cached per expression and
/// per thread.
///
/// # Panics
/// Panics, naming the probe source, on any compile or eval error.
#[track_caller]
pub fn stdlib_instance(ctor_expr: &str) -> Value {
    if let Some(cached) = EVALUATED.with(|cache| cache.borrow().get(ctor_expr).cloned()) {
        return cached;
    }
    let value = evaluate(ctor_expr);
    EVALUATED.with(|cache| {
        cache
            .borrow_mut()
            .insert(ctor_expr.to_string(), value.clone())
    });
    value
}

/// The zero-arg ctor of the stdlib structure `type_name`, so every field
/// holds its `.ri`-declared default. A field declared without a default is
/// absent.
#[track_caller]
pub fn stdlib_default_instance(type_name: &str) -> Value {
    stdlib_instance(&format!("{type_name}()"))
}

/// `instance` with each `(field, value)` of `overrides` replacing or adding
/// that field.
///
/// # Panics
/// Panics if `instance` is not a `StructureInstance`.
#[track_caller]
pub fn with_fields(instance: Value, overrides: &[(&str, Value)]) -> Value {
    let Value::StructureInstance(mut data) = instance else {
        panic!("with_fields expects a StructureInstance, got {instance:?}");
    };
    for (field, value) in overrides {
        data.fields.insert((*field).to_string(), value.clone());
    }
    Value::StructureInstance(data)
}

/// `instance` without its `field`.
///
/// # Panics
/// Panics if `instance` is not a `StructureInstance` or has no such field, so
/// a misspelt field cannot pass as a removed one.
#[track_caller]
pub fn without_field(instance: Value, field: &str) -> Value {
    let Value::StructureInstance(mut data) = instance else {
        panic!("without_field expects a StructureInstance, got {instance:?}");
    };
    let key = field.to_string();
    assert!(
        data.fields.contains_key(&key),
        "{}.{field} is not a field of this instance; fields: {:?}",
        data.type_name,
        data.fields.keys().collect::<Vec<_>>()
    );
    data.fields.remove(&key);
    Value::StructureInstance(data)
}

#[track_caller]
fn evaluate(ctor_expr: &str) -> Value {
    let imports: String = PROBE_IMPORTS
        .iter()
        .map(|module| format!("import {module}\n"))
        .collect();
    let source = format!(
        "{imports}\nstructure {PROBE_STRUCTURE} {{\n    let {PROBE_MEMBER} = {ctor_expr}\n}}\n"
    );
    let compiled = parse_and_compile_with_stdlib(&source);
    let result = make_engine().eval(&compiled);
    let errors = collect_errors(&result.diagnostics);
    assert!(
        errors.is_empty(),
        "evaluating `{ctor_expr}` failed: {errors:?}\nsource:\n{source}"
    );
    cell_value(&result, PROBE_STRUCTURE, PROBE_MEMBER)
}

#[cfg(test)]
mod tests {
    use reify_ir::Value;

    use super::{stdlib_default_instance, stdlib_instance, with_fields, without_field};

    const TYPE_NAME: &str = "ElasticOptions";
    const FIELD: &str = "max_iter";

    fn fields(instance: &Value) -> &reify_ir::PersistentMap<String, Value> {
        match instance {
            Value::StructureInstance(data) => &data.fields,
            other => panic!("expected a StructureInstance, got {other:?}"),
        }
    }

    #[test]
    fn the_default_instance_carries_each_declared_field() {
        let defaults = stdlib_default_instance(TYPE_NAME);
        let Value::StructureInstance(data) = &defaults else {
            panic!("{TYPE_NAME}() must evaluate to a structure, got {defaults:?}");
        };
        assert_eq!(data.type_name.as_str(), TYPE_NAME);
        assert!(data.fields.get(FIELD).is_some(), "{:?}", data.fields);
    }

    #[test]
    fn a_repeated_ctor_expression_evaluates_to_an_equal_value() {
        assert_eq!(
            stdlib_instance(&format!("{TYPE_NAME}()")),
            stdlib_default_instance(TYPE_NAME)
        );
    }

    #[test]
    fn without_field_removes_that_field_only() {
        let defaults = stdlib_default_instance(TYPE_NAME);
        let removed = without_field(defaults.clone(), FIELD);
        assert!(fields(&removed).get(FIELD).is_none());
        assert_eq!(fields(&removed).len() + 1, fields(&defaults).len());
    }

    #[test]
    #[should_panic(expected = "is not a field of this instance")]
    fn without_field_refuses_a_field_the_instance_lacks() {
        without_field(stdlib_default_instance(TYPE_NAME), "max_itter");
    }

    #[test]
    fn with_fields_replaces_a_present_field_and_adds_an_absent_one() {
        let defaults = stdlib_default_instance(TYPE_NAME);
        let replacement = Value::Int(-7);
        assert_ne!(fields(&defaults).get(FIELD), Some(&replacement));
        let changed = with_fields(
            defaults.clone(),
            &[(FIELD, replacement.clone()), ("added", Value::Bool(true))],
        );
        assert_eq!(fields(&changed).get(FIELD), Some(&replacement));
        assert_eq!(fields(&changed).get("added"), Some(&Value::Bool(true)));
        assert_eq!(fields(&changed).len(), fields(&defaults).len() + 1);
    }
}
