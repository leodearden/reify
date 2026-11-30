//! The evaluation environment a geometry op's arguments are read in.
//!
//! Every per-op compile function evaluates its argument expressions against the
//! same inputs: the cell values, the module's user functions, the entity meta
//! map and, at a realize slot, the realized world. `OpEnv` carries them as one
//! value, and `OpEnv::eval` is the single place that turns them into an
//! evaluation context.

use std::cell::RefCell;
use std::collections::HashMap;

use reify_ir::{CompiledExpr, CompiledFunction, UndefCause, Value, ValueMap};

/// Entity name to (meta key to string value), as declared in `meta {}` blocks.
pub(crate) type MetaMap = HashMap<String, HashMap<String, String>>;

#[derive(Clone, Copy)]
pub(crate) struct OpEnv<'a> {
    pub values: &'a ValueMap,
    pub functions: &'a [CompiledFunction],
    pub meta_map: &'a MetaMap,
    realized: Option<&'a dyn reify_expr::RealizedQueries>,
    /// Where the evaluation records why a value is Undef, for a caller that
    /// reports it.
    undef_causes: Option<&'a RefCell<Vec<UndefCause>>>,
}

impl<'a> OpEnv<'a> {
    /// An environment with no realized world and no undef-cause sink.
    pub(crate) fn new(
        values: &'a ValueMap,
        functions: &'a [CompiledFunction],
        meta_map: &'a MetaMap,
    ) -> Self {
        Self {
            values,
            functions,
            meta_map,
            realized: None,
            undef_causes: None,
        }
    }

    /// This environment with `world` answering realized-world questions.
    pub(crate) fn with_realized(self, world: &'a dyn reify_expr::RealizedQueries) -> Self {
        Self {
            realized: Some(world),
            ..self
        }
    }

    /// This environment recording why a value is Undef into `sink`.
    pub(crate) fn with_undef_causes(self, sink: &'a RefCell<Vec<UndefCause>>) -> Self {
        Self {
            undef_causes: Some(sink),
            ..self
        }
    }

    /// Evaluate `expr` with the engine's standard context, so meta access and
    /// the kernel-free symbolic selector ctors resolve at any depth, plus the
    /// realized world and the undef-cause sink when attached.
    pub(crate) fn eval(&self, expr: &CompiledExpr) -> Value {
        let ctx = crate::eval_ctx_with_meta(self.values, self.functions, self.meta_map);
        let ctx = match self.realized {
            Some(world) => ctx.with_realized_queries(world),
            None => ctx,
        };
        let ctx = match self.undef_causes {
            Some(sink) => ctx.with_undef_cause_sink(sink),
            None => ctx,
        };
        reify_expr::eval_expr(expr, &ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reify_core::identity::{RealizationNodeId, ValueCellId};

    fn eval_both(
        expr: &CompiledExpr,
        values: &ValueMap,
        functions: &[CompiledFunction],
        meta_map: &MetaMap,
    ) -> (Value, Value) {
        let env = OpEnv::new(values, functions, meta_map);
        let reference = reify_expr::eval_expr(
            expr,
            &crate::eval_ctx_with_meta(values, functions, meta_map),
        );
        (env.eval(expr), reference)
    }

    fn cell_default(
        module: &reify_compiler::CompiledModule,
        entity: &str,
        member: &str,
    ) -> CompiledExpr {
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

    /// Answers every question with `answer`.
    struct FixedWorld {
        answer: Value,
    }

    impl reify_expr::RealizedQueries for FixedWorld {
        fn resolve(
            &self,
            _: &reify_ir::realized_query::RealizedQueryKind,
            _: &[Value],
        ) -> reify_expr::RealizedAnswer {
            reify_expr::RealizedAnswer::Value(self.answer.clone())
        }
    }

    #[test]
    fn op_env_eval_asks_the_attached_realized_world() {
        let module = reify_test_support::compile_source(
            r#"structure W {
    let body = cylinder(2mm, 5mm)
    let a = body.axis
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
        let expr = cell_default(&module, "W", "a");
        let world = FixedWorld {
            answer: Value::Bool(true),
        };
        let meta_map = HashMap::new();
        let env = OpEnv::new(&values, &module.functions, &meta_map);

        assert_eq!(env.with_realized(&world).eval(&expr), Value::Bool(true));
        assert!(env.eval(&expr).is_undef());
    }

    #[test]
    fn op_env_eval_records_why_a_datum_without_a_world_is_undef() {
        let module = reify_test_support::compile_source(
            r#"structure W {
    let body = cylinder(2mm, 5mm)
    let a = body.axis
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
        let expr = cell_default(&module, "W", "a");
        let causes = RefCell::new(Vec::new());
        let meta_map = HashMap::new();
        let env = OpEnv::new(&values, &module.functions, &meta_map).with_undef_causes(&causes);

        assert!(env.eval(&expr).is_undef());
        assert_eq!(*causes.borrow(), [UndefCause::AwaitingRealization]);
    }
}
