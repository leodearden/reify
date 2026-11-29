#[cfg(test)]
mod tests {
    use super::*;
    use reify_core::identity::{RealizationNodeId, ValueCellId};
    use reify_ir::{CompiledExpr, CompiledFunction, Value, ValueMap};
    use std::collections::HashMap;

    fn eval_both(
        expr: &CompiledExpr,
        values: &ValueMap,
        functions: &[CompiledFunction],
        meta_map: &MetaMap,
    ) -> (Value, Value) {
        let env = OpEnv {
            values,
            functions,
            meta_map,
        };
        let reference =
            reify_expr::eval_expr(expr, &crate::eval_ctx_with_meta(values, functions, meta_map));
        (env.eval(expr), reference)
    }

    fn cell_default(module: &reify_compiler::CompiledModule, entity: &str, member: &str) -> CompiledExpr {
        let id = ValueCellId::new(entity, member);
        module
            .templates
            .iter()
            .flat_map(|t| t.value_cells.iter())
            .find(|c| c.id == id)
            .and_then(|c| c.default_expr.clone())
            .unwrap_or_else(|| panic!("{entity}.{member} must carry a default expression"))
    }

    #[test]
    fn op_env_eval_carries_the_meta_map() {
        let values = ValueMap::new();
        let mut meta_map: MetaMap = HashMap::new();
        meta_map.insert(
            "Widget".to_string(),
            HashMap::from([("description".to_string(), "A gadget".to_string())]),
        );
        let expr = CompiledExpr::meta_access("Widget".into(), "description".into());

        let (got, reference) = eval_both(&expr, &values, &[], &meta_map);

        assert_eq!(got, reference);
        assert_eq!(got, Value::String("A gadget".to_string()));
    }

    #[test]
    fn op_env_eval_carries_the_symbolic_selector_ctor_below_a_list_literal() {
        let module = reify_test_support::compile_source(
            r#"structure W {
    let body = box(2mm, 2mm, 2mm)
    let s = [faces(body)]
}"#,
        );
        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("W", "body"),
            Value::GeometryHandle {
                realization_ref: RealizationNodeId::new("W", 0),
                upstream_values_hash: [7u8; 32],
                kernel_handle: None,
            },
        );
        let expr = cell_default(&module, "W", "s");

        let (got, reference) = eval_both(&expr, &values, &module.functions, &HashMap::new());

        assert_eq!(got, reference);
        let Value::List(elements) = &got else {
            panic!("a list literal must evaluate to a list; got {got:?}");
        };
        assert!(
            matches!(elements.as_slice(), [Value::Selector(_)]),
            "the nested selector ctor must resolve symbolically; got {got:?}"
        );
    }

    #[test]
    fn op_env_eval_carries_the_user_functions() {
        let module = reify_test_support::compile_source(
            r#"fn twice(x: Length) -> Length { x * 2 }

structure W {
    param n : Length = 3mm
    let d = twice(n)
}"#,
        );
        let mut values = ValueMap::new();
        values.insert(ValueCellId::new("W", "n"), Value::length(0.003));
        let expr = cell_default(&module, "W", "d");

        let (got, reference) = eval_both(&expr, &values, &module.functions, &HashMap::new());

        assert_eq!(got, reference);
        assert_eq!(got, Value::length(0.006));
    }
}
