//! The resolution problem a compiled template states, for solver and routing
//! tests that must see the compiler's own output rather than hand-built IR.

use reify_compiler::{TopologyTemplate, ValueCellKind};
use reify_ir::{AutoParam, ResolutionProblem, ValueMap};

use crate::compile::parse_and_compile;

/// Compile `source` and return the [`ResolutionProblem`] stated by its
/// template named `template`: its autos (in declaration order) and its
/// constraints, with the module's functions, no current values, no objective
/// and no dependent cells.
///
/// # Panics
/// Panics if `source` has parse or compile errors, if no template is named
/// `template`, or if the template holds a `let` cell (this problem carries no
/// `dependent_cells`, so a let between autos and constraints would vanish).
#[track_caller]
pub fn compiled_resolution_problem(source: &str, template: &str) -> ResolutionProblem {
    let module = parse_and_compile(source);
    // let-else, not a closure: see tests/track_caller_panic_location.rs
    let Some(found) = module.templates.iter().find(|t| t.name == template) else {
        let names: Vec<&str> = module.templates.iter().map(|t| t.name.as_str()).collect();
        panic!(
            "compiled_resolution_problem: template {template:?} not found; templates present: {names:?}"
        );
    };
    refuse_let_cells(found);

    let auto_params = found
        .value_cells
        .iter()
        .filter_map(|cell| match cell.kind {
            ValueCellKind::Auto { free } => Some(AutoParam {
                id: cell.id.clone(),
                param_type: cell.cell_type.clone(),
                free,
            }),
            ValueCellKind::Param | ValueCellKind::Let => None,
        })
        .collect();
    let constraints = found
        .constraints
        .iter()
        .map(|c| (c.id.clone(), c.expr.clone()))
        .collect();

    ResolutionProblem {
        auto_params,
        constraints,
        current_values: ValueMap::new(),
        objective: None,
        functions: module.functions.clone().into(),
        dependent_cells: Vec::new(),
    }
}

#[track_caller]
fn refuse_let_cells(template: &TopologyTemplate) {
    if let Some(cell) = template
        .value_cells
        .iter()
        .find(|cell| matches!(cell.kind, ValueCellKind::Let))
    {
        panic!(
            "compiled_resolution_problem: template {:?} holds let cell {}; this helper builds no \
             dependent_cells, so a let between autos and constraints would silently vanish from \
             the problem",
            template.name, cell.id
        );
    }
}
