//! The resolution problem a compiled template states, for solver and routing
//! tests that must see the compiler's own output rather than hand-built IR.

use reify_compiler::{TopologyTemplate, ValueCellDecl, ValueCellKind};
use reify_ir::{AutoParam, CompiledExprKind, ResolutionProblem, Value, ValueMap};

use crate::compile::parse_and_compile;

/// Compile `source` and return the [`ResolutionProblem`] stated by its
/// template named `template`: its autos (in declaration order), its
/// constraints, the module's functions, each `param`'s literal default as its
/// current value, no objective and no dependent cells.
///
/// Every non-auto cell either reaches the problem the way a default
/// instantiation would carry it, or the template is refused.
///
/// # Panics
/// Panics if `source` has parse or compile errors, if no template is named
/// `template`, if a `param` cell's default is not a literal (this helper
/// evaluates nothing, so it has no value to seed), or if the template holds a
/// non-auto `let` cell (`ValueCellKind::Let`: this problem carries no
/// `dependent_cells`, so a let between autos and constraints would vanish).
#[track_caller]
pub fn compiled_resolution_problem(source: &str, template: &str) -> ResolutionProblem {
    let module = parse_and_compile(source);
    // let-else, not a closure: `#[track_caller]` does not reach a closure body.
    let Some(found) = module.templates.iter().find(|t| t.name == template) else {
        let names: Vec<&str> = module.templates.iter().map(|t| t.name.as_str()).collect();
        panic!(
            "compiled_resolution_problem: template {template:?} not found; templates present: {names:?}"
        );
    };

    let mut auto_params = Vec::new();
    let mut current_values = ValueMap::new();
    for cell in &found.value_cells {
        match cell.kind {
            ValueCellKind::Auto { free } => auto_params.push(AutoParam {
                id: cell.id.clone(),
                param_type: cell.cell_type.clone(),
                free,
            }),
            ValueCellKind::Param => {
                current_values.insert(cell.id.clone(), literal_param_default(found, cell));
            }
            ValueCellKind::Let => refuse_let_cell(found, cell),
        }
    }
    let constraints = found
        .constraints
        .iter()
        .map(|c| (c.id.clone(), c.expr.clone()))
        .collect();

    ResolutionProblem {
        auto_params,
        constraints,
        current_values,
        objective: None,
        functions: module.functions.clone().into(),
        dependent_cells: Vec::new(),
    }
}

#[track_caller]
fn literal_param_default(template: &TopologyTemplate, cell: &ValueCellDecl) -> Value {
    let Some(CompiledExprKind::Literal(value)) = cell.default_expr.as_ref().map(|e| &e.kind) else {
        panic!(
            "compiled_resolution_problem: template {:?} holds param {} whose default is not a \
             literal; this helper evaluates nothing, so it has no current value to seed",
            template.name, cell.id
        );
    };
    value.clone()
}

#[track_caller]
fn refuse_let_cell(template: &TopologyTemplate, cell: &ValueCellDecl) -> ! {
    panic!(
        "compiled_resolution_problem: template {:?} holds non-auto let cell {} \
         (ValueCellKind::Let); this helper builds no dependent_cells, so a let between autos \
         and constraints would silently vanish from the problem",
        template.name, cell.id
    );
}

#[cfg(test)]
mod tests {
    use super::compiled_resolution_problem;
    use crate::panic_message_of;
    use reify_core::{DimensionVector, ValueCellId};
    use reify_ir::Value;

    #[test]
    fn states_autos_in_order_params_as_current_values_and_every_constraint() {
        let problem = compiled_resolution_problem(
            r#"structure def P {
    param width : Length = 5mm
    let a : Length = auto
    param on : Bool = true
    let b : Length = auto(free)
    constraint a > width
    constraint b < 20mm
    constraint a + b == 30mm
}"#,
            "P",
        );

        let autos: Vec<(ValueCellId, bool)> = problem
            .auto_params
            .iter()
            .map(|ap| (ap.id.clone(), ap.free))
            .collect();
        assert_eq!(
            autos,
            vec![
                (ValueCellId::new("P", "a"), false),
                (ValueCellId::new("P", "b"), true),
            ],
        );
        assert_eq!(problem.constraints.len(), 3);
        assert_eq!(problem.current_values.len(), 2);
        assert_eq!(
            problem.current_values.get(&ValueCellId::new("P", "width")),
            Some(&Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            }),
        );
        assert_eq!(
            problem.current_values.get(&ValueCellId::new("P", "on")),
            Some(&Value::Bool(true)),
        );
        assert!(problem.objective.is_none());
        assert!(problem.dependent_cells.is_empty());
    }

    #[test]
    fn refuses_a_non_auto_let_naming_it() {
        let message = panic_message_of(|| {
            compiled_resolution_problem(
                r#"structure def P {
    let x : Length = auto
    let y = x * 2
    constraint y > 4mm
}"#,
                "P",
            )
        });

        assert!(
            message.contains("holds non-auto let cell P.y"),
            "got: {message}"
        );
    }

    #[test]
    fn refuses_a_param_whose_default_is_not_a_literal() {
        let message = panic_message_of(|| {
            compiled_resolution_problem(
                r#"structure def P {
    param a : Length = 5mm
    param b : Length = a * 2
    let x : Length = auto
    constraint x == b
}"#,
                "P",
            )
        });

        assert!(message.contains("holds param P.b"), "got: {message}");
    }

    #[test]
    fn missing_template_lists_the_templates_present() {
        let message = panic_message_of(|| {
            compiled_resolution_problem(
                "structure def P {\n    let x : Length = auto\n}\nstructure def Q {\n    let y : Length = auto\n}",
                "Nope",
            )
        });

        assert!(message.contains(r#"["P", "Q"]"#), "got: {message}");
    }
}
