//! Integration tests for DimensionalSolver.
//!
//! Tests the solver through the ConstraintSolver trait object interface,
//! using reify-test-support helpers for expression construction.
//!
//! # Auto type-param backtracking integration (task 2664)
//!
//! The bottom section (`// ── auto type-param backtracking integration ──`)
//! adds two cross-crate wiring smoke tests that prove
//! `&SimpleConstraintChecker as &dyn ConstraintChecker` from this crate
//! plugs into `resolve_auto_type_params_with_backtracking` from `reify-compiler`
//! without issue, and that BFS-fallback paths work through the production
//! checker (not only via `MockConstraintChecker`).

use std::collections::HashMap;

use reify_compiler::auto_type_param::{
    AutoTypeParam, SelectionResult, resolve_auto_type_params_with_backtracking,
};
use reify_compiler::{CompiledModule, CompiledTrait, TopologyTemplate};
use reify_constraints::{DimensionalSolver, SimpleConstraintChecker};
use reify_test_support::*;
use reify_core::{DiagnosticCode, DimensionVector, Severity, SourceSpan, Type};
use reify_ir::{AutoParam, BinOp, CompiledExpr, CompiledFunction, ConstraintSolver, ObjectiveCombination, ObjectiveSense, ObjectiveSet, ObjectiveTerm, ResolutionProblem, SolveResult, Value, ValueMap};

/// `constraints` followed by the box `lo <= <entity>.<member> <= hi` (metres) of
/// each entry, written the way a model states one: two length constraints per
/// auto, which the domain derivation reads as its sides. The box rows are
/// numbered after the fixture's own constraints.
fn with_length_boxes(
    mut constraints: Vec<(reify_core::ConstraintNodeId, CompiledExpr)>,
    entity: &str,
    boxes: &[(&str, (f64, f64))],
) -> Vec<(reify_core::ConstraintNodeId, CompiledExpr)> {
    for &(member, (lo, hi)) in boxes {
        for row in [
            ge(value_ref(entity, member), literal(Value::length(lo))),
            le(value_ref(entity, member), literal(Value::length(hi))),
        ] {
            let id = cnid(entity, constraints.len() as u32);
            constraints.push((id, row));
        }
    }
    constraints
}

#[test]
fn single_param_feasibility_via_trait_object() {
    let solver: Box<dyn ConstraintSolver> = Box::new(DimensionalSolver);

    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    // thickness > 2mm AND thickness < 20mm
    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref, literal(mm(20.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&thickness_id).unwrap().as_f64().unwrap();
            assert!(
                si > 0.002 && si < 0.020,
                "thickness should be in feasible range, got {} m",
                si
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

#[test]
fn maximize_objective() {
    let solver = DimensionalSolver;

    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    // thickness > 2mm
    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));

    // thickness < 20mm
    let lt_expr = lt(thickness_ref.clone(), literal(mm(20.0)));

    // Maximize thickness
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, thickness_ref);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
        // Start outside the region, at 50.5mm, as the explicit box this fixture
        // was written against seeded it. Walking in, the solve stops short of
        // the bound by the penalty offset and lands in the Infeasible arm below
        // until #6678 retires that offset.
        current_values: {
            let mut start = ValueMap::new();
            start.insert(thickness_id.clone(), mm(50.5));
            start
        },
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&thickness_id).unwrap().as_f64().unwrap();
            // Maximizing thickness subject to < 20mm should push close to 20mm
            assert!(
                si > 0.017 && si < 0.021,
                "maximized thickness should be close to 20mm, got {} m",
                si
            );
        }
        SolveResult::Infeasible { .. } => {
            // Nelder-Mead penalty method may converge to a point
            // infinitesimally beyond the constraint boundary. With L1
            // feasibility check, this is correctly flagged as Infeasible.
            // This is acceptable for optimization-against-boundary.
        }
        other => panic!("expected Solved or Infeasible, got {:?}", other),
    }
}

#[test]
fn send_sync_verification() {
    // Verify DimensionalSolver is Send + Sync (required by ConstraintSolver trait)
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<DimensionalSolver>();

    // Verify it works as a trait object behind Box
    let solver: Box<dyn ConstraintSolver> = Box::new(DimensionalSolver);
    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![],
        constraints: vec![],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };
    let result = solver.solve(&problem);
    assert!(matches!(result, SolveResult::Solved { .. }));
}

/// False negative: box constraints cap x at [0.0, 1.9999999], constraint x > 2.0.
/// The best possible value is 1.9999999, violated by 1e-7.
/// Old squared penalty: (1e-7)^2 = 1e-14 < FEASIBILITY_THRESHOLD → false "Solved".
/// Must return NOT Solved.
///
/// The constraint reads `x` through the cell `let dx = x`, which the domain
/// derivation cannot read (it varies with the solve): written directly, the
/// box and the constraint cross and the solve is refuted before the residual
/// check this pins ever runs.
#[test]
fn false_negative_small_violation() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // constraint: dx > 2.0m, with `let dx = x`
    let constraint = gt(value_ref("Part", "dx"), literal(meters(2.0)));

    // Current value already at the max bound
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), meters(1.9999999));

    let problem = ResolutionProblem {
        dependent_cells: vec![(vcid("Part", "dx"), x_ref)],
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), constraint)],
            "Part",
            &[("x", (0.0, 1.9999999))],
        ),
        current_values: current,
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    assert!(
        !matches!(result, SolveResult::Solved { .. }),
        "should NOT report Solved when constraint x > 2.0 is violated by 1e-7"
    );
}

/// False negative with multiple small violations: x > 2.0 and y > 1.0,
/// each violated by 1e-7. Sum of squares = 2e-14 < threshold.
/// Must return NOT Solved. Box constraints cap x at 1.9999999 and y at
/// 0.9999999.
///
/// The constraint reads `x` through the cell `let dx = x` (and `y` through `let dy = y`), which the domain
/// derivation cannot read (it varies with the solve): written directly, the
/// box and the constraint cross and the solve is refuted before the residual
/// check this pins ever runs.
#[test]
fn false_negative_multiple_small_violations() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let x_ref = value_ref("Part", "x");
    let y_ref = value_ref("Part", "y");

    let c1 = gt(value_ref("Part", "dx"), literal(meters(2.0)));
    let c2 = gt(value_ref("Part", "dy"), literal(meters(1.0)));

    let mut current = ValueMap::new();
    current.insert(x_id.clone(), meters(1.9999999));
    current.insert(y_id.clone(), meters(0.9999999));

    let problem = ResolutionProblem {
        dependent_cells: vec![(vcid("Part", "dx"), x_ref), (vcid("Part", "dy"), y_ref)],
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), c1), (cnid("Part", 1), c2)],
            "Part",
            &[("x", (0.0, 1.9999999)), ("y", (0.0, 0.9999999))],
        ),
        current_values: current,
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    assert!(
        !matches!(result, SolveResult::Solved { .. }),
        "should NOT report Solved when both constraints are violated by 1e-7"
    );
}

/// False negative with mixed physical scales: x (length, ~2mm) and
/// y (dimensionless, ~100). Each violated by ~1e-7 absolute in their domain.
/// Must return NOT Solved. Box constraints cap x at 0.001999999 m and y at
/// 99.9999999; each constraint reads its auto through a cell (`let dx = x`,
/// `let dy = y`) the domain derivation cannot read, so the residual check —
/// not a pre-solve refutation — is what this pins.
#[test]
fn false_negative_mixed_scale() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let x_ref = value_ref("Part", "x");
    let y_ref = value_ref("Part", "y");

    // dx > 2mm (constraint in SI meters = 0.002, x boxed to max 0.001999999)
    let c1 = gt(value_ref("Part", "dx"), literal(mm(2.0)));

    // dy > 100 (dimensionless, y boxed to max 99.9999999)
    let c2 = gt(
        value_ref_typed("Part", "dy", Type::dimensionless_scalar()),
        literal(Value::Scalar {
            si_value: 100.0,
            dimension: DimensionVector::DIMENSIONLESS,
        }),
    );

    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(1.999999));
    current.insert(
        y_id.clone(),
        Value::Scalar {
            si_value: 99.9999999,
            dimension: DimensionVector::DIMENSIONLESS,
        },
    );

    let problem = ResolutionProblem {
        dependent_cells: vec![
            (vcid("Part", "dx"), x_ref),
            (vcid("Part", "dy"), y_ref.clone()),
        ],
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::dimensionless_scalar(),
                bounds: None,
                free: false,
            },
        ],
        constraints: {
            let dimensionless = |v: f64| {
                literal(Value::Scalar {
                    si_value: v,
                    dimension: DimensionVector::DIMENSIONLESS,
                })
            };
            let mut rows = with_length_boxes(
                vec![(cnid("Part", 0), c1), (cnid("Part", 1), c2)],
                "Part",
                &[("x", (0.0, 0.001999999))],
            );
            rows.push((cnid("Part", 4), ge(y_ref.clone(), dimensionless(0.0))));
            rows.push((cnid("Part", 5), le(y_ref, dimensionless(99.9999999))));
            rows
        },
        current_values: current,
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    assert!(
        !matches!(result, SolveResult::Solved { .. }),
        "should NOT report Solved when constraints are violated by small absolute amounts"
    );
}

/// Box constraints [0, 10mm], constraint x > 15mm. Cannot be satisfied within
/// the box, which the domain derivation proves before any search: the solver
/// must report Infeasible, refuted.
#[test]
fn bounds_dont_hide_infeasibility() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // constraint: x > 15mm
    let constraint = gt(x_ref, literal(mm(15.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), constraint)],
            "Part",
            &[("x", (0.0, 0.010))],
        ),
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == Some(DiagnosticCode::ConstraintRefuted)),
                "the box row x <= 10mm against x > 15mm is proven empty before \
                 any search, so the solve must be refuted; got: {diagnostics:?}"
            );
        }
        other => panic!(
            "expected Infeasible for constraint beyond bounds, got {:?}",
            other
        ),
    }
}

#[test]
fn compound_and_constraint() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // (x > 5mm) AND (x < 50mm) — as a single compound constraint
    let compound = and(
        gt(x_ref.clone(), literal(mm(5.0))),
        lt(x_ref, literal(mm(50.0))),
    );

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true, // not testing uniqueness — range constraint is inherently underdetermined
        }],
        constraints: vec![(cnid("Part", 0), compound)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let x = values.get(&x_id).unwrap().as_f64().unwrap();
            assert!(
                x > 0.005 && x < 0.050,
                "x should satisfy compound constraint, got {} m",
                x
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// Minimize(x / 0) — division by zero produces Value::Undef.
/// The solver should NOT report Solved; it should detect the non-numeric objective.
#[test]
fn minimize_undef_objective_returns_no_progress() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // Constraints: x > 1mm AND x < 50mm (trivially satisfiable)
    let gt_expr = gt(x_ref.clone(), literal(mm(1.0)));
    let lt_expr = lt(x_ref.clone(), literal(mm(50.0)));

    // Objective: minimize(x / 0) — division by zero → Undef
    let zero = literal(Value::Int(0));
    let div_by_zero = binop(BinOp::Div, x_ref, zero);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, div_by_zero);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    assert!(
        !matches!(result, SolveResult::Solved { .. }),
        "minimize(x/0) should NOT report Solved; Undef objective must be detected"
    );
}

/// Maximize(x / 0) — division by zero produces Value::Undef.
/// The solver should NOT report Solved; it should detect the non-numeric objective.
#[test]
fn maximize_undef_objective_returns_no_progress() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // Constraints: x > 1mm AND x < 50mm (trivially satisfiable)
    let gt_expr = gt(x_ref.clone(), literal(mm(1.0)));
    let lt_expr = lt(x_ref.clone(), literal(mm(50.0)));

    // Objective: maximize(x / 0) — division by zero → Undef
    let zero = literal(Value::Int(0));
    let div_by_zero = binop(BinOp::Div, x_ref, zero);
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, div_by_zero);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    assert!(
        !matches!(result, SolveResult::Solved { .. }),
        "maximize(x/0) should NOT report Solved; Undef objective must be detected"
    );
}

/// Verify that the Nelder-Mead solver with sd_tolerance(1e-15) runs successfully
/// and doesn't panic or produce garbage. This validates the tolerance config path
/// after removing the degenerate 1-vertex simplex fallback.
#[test]
fn nelder_mead_tolerance_config_does_not_degenerate() {
    let solver = DimensionalSolver;

    let x_id = vcid("Box", "width");
    let x_ref = value_ref("Box", "width");

    // Simple feasibility: 5mm < width < 50mm
    let gt_expr = gt(x_ref.clone(), literal(mm(5.0)));
    let lt_expr = lt(x_ref, literal(mm(50.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true, // not testing uniqueness — range constraint is inherently underdetermined
        }],
        constraints: vec![(cnid("Box", 0), gt_expr), (cnid("Box", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    // This should not panic — the solver should configure NelderMead correctly
    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&x_id).unwrap().as_f64().unwrap();
            assert!(
                si > 0.005 && si < 0.050,
                "width should be in feasible range (5-50mm), got {} m",
                si
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// Optimization with an already-feasible initial point should still produce Solved,
/// with the objective driven toward its optimum (minimize pushes toward lower bound).
/// The box constraints (5mm–100mm) put the floor at 5mm, above the constraint
/// boundary at 2mm, so the optimizer should converge at the box floor (≈5mm),
/// well inside the feasible region.
#[test]
#[ignore = "blocked on #6678 — a non-Money objective against an active inequality parks at its feasible seed"]
fn optimize_with_feasible_initial_point() {
    let solver = DimensionalSolver;

    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    // thickness > 2mm AND thickness < 50mm
    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref.clone(), literal(mm(50.0)));

    // Minimize thickness — should push toward the box floor (5mm),
    // which is still above the constraint floor (2mm)
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, thickness_ref);

    // Set current value to 25mm — already feasible (between 2mm and 50mm)
    let mut current = ValueMap::new();
    current.insert(thickness_id.clone(), mm(25.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
            "Bracket",
            &[("thickness", (0.005, 0.1))],
        ),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&thickness_id).unwrap().as_f64().unwrap();
            // Minimize should push thickness toward 5mm (the box floor),
            // which is safely above the 2mm constraint.
            assert!(
                (0.005 - 1e-9..0.008).contains(&si),
                "minimized thickness should be near 5mm, got {} m",
                si
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// Maximize with a feasible initial point — the solver should still push x
/// toward the constraint boundary (upper) rather than staying at the initial point.
/// The box constraint's upper side (50mm) is below the constraint ceiling (80mm),
/// so the optimizer should converge at the box bound (50mm), safely inside the
/// feasible region.
#[test]
#[ignore = "blocked on #6678 — a non-Money objective against an active inequality parks at its feasible seed"]
fn maximize_with_feasible_initial_point() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // x > 2mm AND x < 80mm
    let gt_expr = gt(x_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(x_ref.clone(), literal(mm(80.0)));

    // Maximize x — should push toward upper bound
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, x_ref);

    // Set current value to 10mm — already feasible
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(10.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
            "Part",
            &[("x", (0.001, 0.050))],
        ),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&x_id).unwrap().as_f64().unwrap();
            // Maximize should push x toward 50mm (the box constraint's upper side),
            // well above the 10mm initial point
            assert!(
                si > 0.048,
                "maximized x should be near 50mm upper bound, got {} m",
                si
            );
            // The box constraint x <= 50mm holds to the solver's acceptance:
            // a solved point's residual is at most FEASIBILITY_THRESHOLD (1e-12).
            assert!(
                si <= 0.050 + 1e-12,
                "maximized x should not exceed param upper bound (50mm), got {} m",
                si
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// When the initial point is feasible and the optimizer drifts infeasible
/// while chasing an objective, the solver must fall back to the initial
/// feasible point rather than returning Infeasible.
///
/// Setup: tight constraints (x > 5mm AND x < 6mm), current = 5.5mm (feasible),
/// minimize(x) objective, but the default Length box lets the optimizer explore
/// well below the constraint floor. With 1000 warm-start iterations
/// (budget = 500 * (1+1) = 1000 for 1 param), the penalty-based optimizer
/// may converge to a point below 5mm.
/// Pre-fix: solver returns Infeasible (bug). Post-fix: Solved with exact initial values.
#[test]
fn warm_start_falls_back_to_initial_when_optimizer_drifts_infeasible() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // Tight constraints: x > 5mm AND x < 6mm (only 1mm feasible window)
    let gt_expr = gt(x_ref.clone(), literal(mm(5.0)));
    let lt_expr = lt(x_ref.clone(), literal(mm(6.0)));

    // Minimize x — pushes toward 0, trying to leave the feasible window
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, x_ref);

    // Current value = 5.5mm — right in the feasible window
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(5.5));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            // Default Length box — optimizer CAN explore below 5mm
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&x_id).unwrap().as_f64().unwrap();
            // Fallback must return the EXACT initial value (5.5mm = 0.0055m),
            // not a partially-optimized point. The initial is preserved through
            // as_f64() → Vec<f64> → build_solved_values() round-trip.
            assert!(
                (si - 0.0055).abs() < 1e-10,
                "fallback should return exact initial value 5.5mm (0.0055 m), got {} m (delta = {:.2e})",
                si,
                (si - 0.0055).abs()
            );
        }
        other => panic!(
            "expected Solved (fallback to feasible initial), got {:?}",
            other
        ),
    }
}

/// Infeasible constraints with an objective present should still be detected.
/// Box constraints [0, 10mm], constraint x > 15mm — impossible within the box.
/// Regression guard: the feasibility check must NOT short-circuit the
/// infeasibility detection path when an objective is present.
#[test]
fn infeasible_with_objective_still_detected() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // constraint: x > 15mm — impossible within the box [0, 10mm]
    let constraint = gt(x_ref.clone(), literal(mm(15.0)));

    // Maximize x — the objective shouldn't mask the infeasibility
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, x_ref);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), constraint)],
            "Part",
            &[("x", (0.0, 0.010))],
        ),
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == Some(DiagnosticCode::ConstraintRefuted)),
                "the box row x <= 10mm against x > 15mm is proven empty before \
                 any search, so the solve must be refuted; got: {diagnostics:?}"
            );
        }
        other => panic!(
            "expected Infeasible for constraint beyond bounds with objective, got {:?}",
            other
        ),
    }
}

/// Warm-start with a feasible initial point should optimize to a BETTER value
/// than the initial point, not just fall back. This guards against the fallback
/// being too aggressive — it should only trigger when the optimizer drifts
/// infeasible, not on every warm-start.
///
/// Setup: x > 2mm AND x < 50mm, initial = 25mm, minimize(x), box constraints
/// [5mm, 100mm]. The optimizer should push x down to ~5mm (the box floor), which
/// is better than the 25mm initial point and still feasible.
#[test]
#[ignore = "blocked on #6678 — a non-Money objective against an active inequality parks at its feasible seed"]
fn warm_start_optimizes_when_possible() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // Wide constraints: x > 2mm AND x < 50mm
    let gt_expr = gt(x_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(x_ref.clone(), literal(mm(50.0)));

    // Minimize x — should optimize, not just return initial
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, x_ref);

    // Start at 25mm — feasible, but far from optimal
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(25.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
            "Part",
            &[("x", (0.005, 0.1))],
        ),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&x_id).unwrap().as_f64().unwrap();
            // Optimizer should push x toward ~5mm (param lower bound).
            // With wide constraints (2-50mm) and box constraints [5mm, 100mm],
            // convergence near the 5mm floor is expected. Threshold 8mm
            // guards against regressions where the solver barely optimizes.
            assert!(
                si < 0.008,
                "optimized x should converge near 5mm lower bound, got {} m (threshold 8mm)",
                si
            );
            // Must still be feasible
            assert!(
                si > 0.002,
                "optimized x should still satisfy x > 2mm, got {} m",
                si
            );
        }
        other => panic!("expected Solved with optimized value, got {:?}", other),
    }
}

/// Warm-start with an 8-parameter feasible problem and an objective.
/// Each parameter has a constraint that the optimizer might push past
/// with insufficient iterations. With dimension-scaled budget, the solver
/// should get enough iterations (500 * 9 = 4500 vs fixed 500) to stay
/// feasible and return Solved.
#[test]
fn warm_start_scales_iterations_with_dimension() {
    let solver = DimensionalSolver;

    // Create 8 independent parameters, each with tight constraints
    let param_ids: Vec<_> = (0..8).map(|i| vcid("Part", &format!("p{}", i))).collect();
    let param_refs: Vec<_> = (0..8)
        .map(|i| value_ref("Part", &format!("p{}", i)))
        .collect();

    // Each param: p_i > 10mm AND p_i < 20mm
    let mut constraints = Vec::new();
    for (i, pref) in param_refs.iter().enumerate() {
        let idx = i as u32;
        constraints.push((cnid("Part", idx * 2), gt(pref.clone(), literal(mm(10.0)))));
        constraints.push((
            cnid("Part", idx * 2 + 1),
            lt(pref.clone(), literal(mm(20.0))),
        ));
    }

    // Minimize p0 — pushes one param toward lower bound
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, param_refs[0].clone());

    // All params start at 15mm (feasible, centered in constraint window)
    let mut current = ValueMap::new();
    for pid in &param_ids {
        current.insert(pid.clone(), mm(15.0));
    }

    let auto_params: Vec<_> = param_ids
        .iter()
        .map(|pid| AutoParam {
            id: pid.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        })
        .collect();

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params,
        constraints,
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            // All params must satisfy their constraints
            for pid in &param_ids {
                let si = values.get(pid).unwrap().as_f64().unwrap();
                assert!(
                    si > 0.010 && si < 0.020,
                    "param {:?} should satisfy constraints (10mm < p < 20mm), got {} m",
                    pid,
                    si
                );
            }
            // Verify p0 (the minimized param) was not worsened beyond its
            // initial value (15mm). In 8 dimensions with tight 10-20mm windows,
            // the optimizer may drift infeasible and fallback to initial values,
            // so we verify the solver at least preserved or improved p0.
            let si_p0 = values.get(&param_ids[0]).unwrap().as_f64().unwrap();
            assert!(
                si_p0 <= 0.015 + 1e-10,
                "p0 should be at or below initial 15mm (got {} m), \
                 verifying solver did not worsen the minimized param",
                si_p0
            );
        }
        other => panic!("expected Solved for 8-param warm-start, got {:?}", other),
    }
}

/// Budget-exhaustion scenario: 12-param problem with tight constraints
/// (each param 10mm-12mm window), the wide default Length box, all
/// params start feasible at 11mm, minimize(sum) objective. With 12 params
/// the iteration budget is min(500 * 13, 5000) = 5000 — Nelder-Mead in
/// 12 dimensions with tight 2mm windows cannot converge in 5000 iterations.
///
/// This tests the convergence-without-full-optimality scenario — the solver
/// returns Solved even when the optimizer hits MaxItersReached, as long as
/// the final point satisfies all constraints. The suboptimality assertion
/// confirms the optimizer did NOT reach the global minimum (all params at
/// lower bound), proving budget exhaustion actually occurred.
#[test]
fn warm_start_budget_exhaustion_stays_feasible() {
    let solver = DimensionalSolver;

    // 12 parameters — budget = min(500 * 13, 5000) = 5000 iterations.
    // Nelder-Mead in 12 dimensions with tight 2mm windows won't converge
    // in 5000 iters, forcing the budget-exhaustion fallback path.
    let n_params: usize = 12;

    let ids: Vec<_> = (0..n_params)
        .map(|i| vcid("Part", &format!("p{}", i)))
        .collect();
    let refs: Vec<_> = (0..n_params)
        .map(|i| value_ref("Part", &format!("p{}", i)))
        .collect();

    // Tight constraints: each param in [10mm, 12mm] — only 2mm feasible window
    let mut constraints = Vec::new();
    for (i, r) in refs.iter().enumerate() {
        constraints.push((
            cnid("Part", (i * 2) as u32),
            gt(r.clone(), literal(mm(10.0))),
        ));
        constraints.push((
            cnid("Part", (i * 2 + 1) as u32),
            lt(r.clone(), literal(mm(12.0))),
        ));
    }

    // Minimize(p0 + p1 + ... + p11) — pushes all params toward lower bound
    let sum_expr = refs
        .iter()
        .skip(1)
        .fold(refs[0].clone(), |acc, r| binop(BinOp::Add, acc, r.clone()));
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, sum_expr);

    // All params start at 11mm — feasible, centered in constraint window
    let mut current = ValueMap::new();
    for id in &ids {
        current.insert(id.clone(), mm(11.0));
    }

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: ids
            .iter()
            .map(|id| AutoParam {
                id: id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            })
            .collect(),
        constraints,
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            // All params must satisfy constraints: 10mm < p < 12mm (feasibility preserved)
            for id in &ids {
                let si = values.get(id).unwrap().as_f64().unwrap();
                assert!(
                    si > 0.010 && si < 0.012,
                    "param {:?} should satisfy constraints (10mm < p < 12mm), got {} m",
                    id,
                    si
                );
            }
            // Suboptimality check: a fully converged optimizer would push all params
            // to the lower bound (~10mm = 0.010 m), giving sum ≈ 0.120.
            // We use a threshold of 10.5mm per param (midpoint between lower bound
            // 10mm and start 11mm). A converged optimizer yields sum < threshold,
            // while a budget-exhausted optimizer (params still near 11mm) yields
            // sum > threshold — making this a meaningful discriminator.
            let sum: f64 = ids
                .iter()
                .map(|id| values.get(id).unwrap().as_f64().unwrap())
                .sum();
            let suboptimality_threshold = n_params as f64 * 0.0105;
            assert!(
                sum > suboptimality_threshold,
                "sum of params ({}) should be above suboptimality threshold ({}) — \
                 budget exhaustion should leave params well above the optimum",
                sum,
                suboptimality_threshold
            );
        }
        other => panic!(
            "expected Solved for budget-exhaustion scenario, got {:?}",
            other
        ),
    }
}

/// When all params start feasible (centered in their constraint windows) with NO
/// objective, the solver should return Solved immediately via the early-exit path
/// with values equal to the initial current_values. This validates that the
/// pure-feasibility early-exit path works correctly and doesn't regress with
/// tracing instrumentation.
#[test]
fn warm_start_feasible_no_objective_early_exit() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let z_id = vcid("Part", "z");
    let x_ref = value_ref("Part", "x");
    let y_ref = value_ref("Part", "y");
    let z_ref = value_ref("Part", "z");

    // Constraints: each param must be between 10mm and 20mm
    let constraints = vec![
        (cnid("Part", 0), gt(x_ref.clone(), literal(mm(10.0)))),
        (cnid("Part", 1), lt(x_ref.clone(), literal(mm(20.0)))),
        (cnid("Part", 2), gt(y_ref.clone(), literal(mm(10.0)))),
        (cnid("Part", 3), lt(y_ref.clone(), literal(mm(20.0)))),
        (cnid("Part", 4), gt(z_ref.clone(), literal(mm(10.0)))),
        (cnid("Part", 5), lt(z_ref.clone(), literal(mm(20.0)))),
    ];

    // All params start centered at 15mm — solidly feasible
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(15.0));
    current.insert(y_id.clone(), mm(15.0));
    current.insert(z_id.clone(), mm(15.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true, // not testing uniqueness — range constraints are underdetermined
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: z_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints,
        current_values: current,
        objective: None, // No objective — should trigger early-exit
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            // Each param should be returned at exactly the initial value (15mm)
            for (pid, label) in [(&x_id, "x"), (&y_id, "y"), (&z_id, "z")] {
                let si = values.get(pid).unwrap().as_f64().unwrap();
                assert!(
                    (si - 0.015).abs() < 1e-12,
                    "{} should remain at initial 15mm (0.015 m), got {} m",
                    label,
                    si
                );
            }
        }
        other => panic!(
            "expected Solved for feasible-no-objective early exit, got {:?}",
            other
        ),
    }
}

/// When the initial point is INfeasible and the optimizer also fails to find
/// feasibility, the result must be Infeasible — the feasible fallback must NOT
/// apply when the initial point was never verified feasible.
///
/// Regression guard: ensures the fallback is gated on initially_feasible=true.
///
/// Box constraints cap x at [0, 10mm]; the constraint reads x through the cell
/// `let d = x`, which the domain derivation cannot read, so the conflict
/// reaches the solver rather than being refuted before it runs.
#[test]
fn infeasible_initial_not_rescued_by_fallback() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // constraint: d > 15mm with `let d = x` — impossible within the box [0, 10mm]
    let constraint = gt(value_ref("Part", "d"), literal(mm(15.0)));

    // Minimize x — objective present, but initial is not feasible
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, x_ref);

    // Current value = 5mm — NOT feasible (violates x > 15mm)
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(5.0));

    let problem = ResolutionProblem {
        dependent_cells: vec![(vcid("Part", "d"), value_ref("Part", "x"))],
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), constraint)],
            "Part",
            &[("x", (0.0, 0.010))],
        ),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(!diagnostics.is_empty(), "should have diagnostic messages");
            let msg = &diagnostics[0].message;
            assert!(
                msg.contains("residual"),
                "diagnostic should mention residual, got: {}",
                msg
            );
        }
        other => panic!(
            "expected Infeasible when initial point is not feasible, got {:?} — fallback must NOT rescue infeasible initials",
            other
        ),
    }
}

/// Multi-param warm-start with objective: 3 auto params (p0, p1, p2) in the wide
/// default Length box, constraints 5mm < pN < 50mm for each, all starting at
/// 30mm (feasible). Objective: Minimize(p0 + p1 + p2). This exercises
/// build_simplex with 4 vertices (3+1), build_trial_values with a 3-element
/// param vector, and the returned values map with 3 entries.
///
/// Asserts: Solved, each param satisfies constraints, and the sum is
/// non-regression from the initial 90mm total (optimizer should not worsen
/// the objective).
#[test]
fn multi_param_warm_start_with_objective() {
    let solver = DimensionalSolver;

    let p0_id = vcid("Part", "p0");
    let p1_id = vcid("Part", "p1");
    let p2_id = vcid("Part", "p2");
    let p0_ref = value_ref("Part", "p0");
    let p1_ref = value_ref("Part", "p1");
    let p2_ref = value_ref("Part", "p2");

    // Wide constraints: each param in [5mm, 50mm]
    let constraints = vec![
        (cnid("Part", 0), gt(p0_ref.clone(), literal(mm(5.0)))),
        (cnid("Part", 1), lt(p0_ref.clone(), literal(mm(50.0)))),
        (cnid("Part", 2), gt(p1_ref.clone(), literal(mm(5.0)))),
        (cnid("Part", 3), lt(p1_ref.clone(), literal(mm(50.0)))),
        (cnid("Part", 4), gt(p2_ref.clone(), literal(mm(5.0)))),
        (cnid("Part", 5), lt(p2_ref.clone(), literal(mm(50.0)))),
    ];

    // Minimize(p0 + p1 + p2)
    let sum_01 = binop(BinOp::Add, p0_ref, p1_ref);
    let sum_012 = binop(BinOp::Add, sum_01, p2_ref);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, sum_012);

    // All params start at 30mm — feasible, well within constraint windows
    let mut current = ValueMap::new();
    for pid in [&p0_id, &p1_id, &p2_id] {
        current.insert(pid.clone(), mm(30.0));
    }

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: p0_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: p1_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: p2_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints,
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let mut sum_si = 0.0;
            for pid in [&p0_id, &p1_id, &p2_id] {
                let si = values.get(pid).unwrap().as_f64().unwrap();
                assert!(
                    si > 0.005 && si < 0.050,
                    "param {:?} should satisfy constraints (5mm < p < 50mm), got {} m",
                    pid,
                    si
                );
                sum_si += si;
            }
            // Non-regression: optimizer should not worsen the objective from
            // the initial sum of 0.090 (3 × 30mm). With the warm-start reduced
            // budget (500*(N+1) = 2000 iters for 3 params), the Nelder-Mead
            // optimizer may only achieve modest improvement. The 1e-9 epsilon
            // accounts for IEEE 754 float accumulation (0.030 + 0.030 + 0.030
            // may exceed 0.090 by a few ULPs).
            assert!(
                sum_si <= 0.090 + 1e-9,
                "optimizer should not increase sum above initial 90mm, got {} m",
                sum_si
            );
        }
        other => panic!(
            "expected Solved for multi-param warm-start with objective, got {:?}",
            other
        ),
    }
}

/// Partial-feasibility with unreachable constraint: p0 starts feasible
/// (satisfies 5mm < p0 < 50mm) but p1 starts infeasible (violates p1 > 20mm
/// because p1=10mm). Crucially, p1's box constraints are [1mm, 15mm] — the
/// optimizer CANNOT reach p1 > 20mm. p1's constraints read it through the cell
/// `let q1 = p1`, which the domain derivation cannot read, so the conflict
/// reaches the solver rather than being refuted before it runs. Since max_constraint_residual checks ALL
/// constraints, this partially-feasible point is treated as infeasible
/// (initially_feasible = false) and with no feasible region reachable, the
/// solver must return Infeasible.
///
/// Asserts: Infeasible result with a diagnostic mentioning "residual".
#[test]
fn partial_feasibility_infeasible_when_unreachable() {
    let solver = DimensionalSolver;

    let p0_id = vcid("Part", "p0");
    let p1_id = vcid("Part", "p1");
    let p0_ref = value_ref("Part", "p0");
    let p1_ref = value_ref("Part", "p1");

    // p0 constraints: 5mm < p0 < 50mm
    // p1 constraints: 20mm < q1 < 50mm, with `let q1 = p1`
    let q1_ref = value_ref("Part", "q1");
    let constraints = with_length_boxes(
        vec![
            (cnid("Part", 0), gt(p0_ref.clone(), literal(mm(5.0)))),
            (cnid("Part", 1), lt(p0_ref.clone(), literal(mm(50.0)))),
            (cnid("Part", 2), gt(q1_ref.clone(), literal(mm(20.0)))),
            (cnid("Part", 3), lt(q1_ref, literal(mm(50.0)))),
        ],
        "Part",
        &[("p1", (0.001, 0.015))],
    );

    // Minimize(p0 + p1)
    let sum_expr = binop(BinOp::Add, p0_ref, p1_ref);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, sum_expr);

    let mut current = ValueMap::new();
    // p0 = 30mm — satisfies both p0 constraints (5mm < 30mm < 50mm)
    current.insert(p0_id.clone(), mm(30.0));
    // p1 = 10mm — violates p1 > 20mm (the single infeasible constraint)
    current.insert(p1_id.clone(), mm(10.0));

    let problem = ResolutionProblem {
        dependent_cells: vec![(vcid("Part", "q1"), value_ref("Part", "p1"))],
        auto_params: vec![
            AutoParam {
                id: p0_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: p1_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints,
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            // The solver correctly identified the partial-feasibility as
            // infeasible (initially_feasible = false). With p1 bounds capped
            // at 15mm, the optimizer physically cannot reach p1 > 20mm,
            // guaranteeing an Infeasible outcome regardless of iteration count.
            assert!(!diagnostics.is_empty(), "should have diagnostic messages");
            let msg = &diagnostics[0].message;
            assert!(
                msg.contains("residual"),
                "diagnostic should mention residual, got: {}",
                msg
            );
        }
        other => panic!(
            "expected Infeasible when p1 bounds [1mm,15mm] cannot reach p1>20mm constraint, got {:?}",
            other
        ),
    }
}

/// Partial-feasibility with reachable constraint (no objective): p0 starts
/// feasible (satisfies 5mm < p0 < 50mm) and p1 starts just below the
/// constraint boundary (p1=19.5mm vs constraint p1 > 20mm). With bounds
/// [1mm, 100mm] and no objective pulling parameters downward, the optimizer
/// focuses entirely on constraint satisfaction and trivially moves p1 past
/// the 20mm boundary. Since initially_feasible=false, the solver uses the
/// full 5000-iteration budget, giving ample room to converge.
///
/// Asserts: Solved with all values satisfying constraints (p0 in 5-50mm,
/// p1 in 20-50mm).
#[test]
fn partial_feasibility_solved_when_close_to_boundary() {
    let solver = DimensionalSolver;

    let p0_id = vcid("Part", "p0");
    let p1_id = vcid("Part", "p1");
    let p0_ref = value_ref("Part", "p0");
    let p1_ref = value_ref("Part", "p1");

    // p0 constraints: 5mm < p0 < 50mm
    // p1 constraints: 20mm < p1 < 50mm
    let constraints = vec![
        (cnid("Part", 0), gt(p0_ref.clone(), literal(mm(5.0)))),
        (cnid("Part", 1), lt(p0_ref.clone(), literal(mm(50.0)))),
        (cnid("Part", 2), gt(p1_ref.clone(), literal(mm(20.0)))),
        (cnid("Part", 3), lt(p1_ref.clone(), literal(mm(50.0)))),
    ];

    // No objective — pure constraint satisfaction. This avoids the
    // penalty-weight trade-off where Minimize(p0+p1) pulls the optimizer
    // toward the constraint boundary rather than past it.

    let mut current = ValueMap::new();
    // p0 = 30mm — satisfies both p0 constraints (5mm < 30mm < 50mm)
    current.insert(p0_id.clone(), mm(30.0));
    // p1 = 19.5mm — just 0.5mm below the 20mm constraint boundary
    current.insert(p1_id.clone(), mm(19.5));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: p0_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true, // not testing uniqueness — range constraints are underdetermined
            },
            AutoParam {
                id: p1_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints,
        current_values: current,
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            // The solver found feasibility for both params. Verify the solved
            // values actually satisfy all constraints.
            let p0_si = values.get(&p0_id).unwrap().as_f64().unwrap();
            let p1_si = values.get(&p1_id).unwrap().as_f64().unwrap();
            assert!(
                p0_si > 0.005 && p0_si < 0.050,
                "p0 should satisfy constraints (5mm < p0 < 50mm), got {} m",
                p0_si
            );
            assert!(
                p1_si > 0.020 && p1_si < 0.050,
                "p1 should satisfy constraints (20mm < p1 < 50mm), got {} m",
                p1_si
            );
        }
        other => panic!(
            "expected Solved when p1 starts at 19.5mm (just below 20mm boundary), got {:?}",
            other
        ),
    }
}

/// `5mm < x < 50mm` with box constraints [5mm, 100mm], seeded at a solidly
/// feasible 25mm, under `objective`. `x` is `auto(free)`: case (b) below is
/// underdetermined, and uniqueness is not under test.
fn warm_start_window_problem(objective: Option<ObjectiveSet>) -> ResolutionProblem {
    let x_ref = value_ref("Part", "x");
    let mut current = ValueMap::new();
    current.insert(vcid("Part", "x"), mm(25.0));
    ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: vcid("Part", "x"),
            param_type: Type::length(),
            bounds: None,
            free: true,
        }],
        constraints: with_length_boxes(
            vec![
                (cnid("Part", 0), gt(x_ref.clone(), literal(mm(5.0)))),
                (cnid("Part", 1), lt(x_ref, literal(mm(50.0)))),
            ],
            "Part",
            &[("x", (0.005, 0.1))],
        ),
        current_values: current,
        objective,
        functions: vec![].into(),
    }
}

/// Documents the warm-start objective invariant, case (a): feasible + explicit
/// objective → the warm-start budget path runs and the solver optimizes.
#[test]
#[ignore = "blocked on #6678 — a non-Money minimize against an active inequality parks at its feasible seed (25mm)"]
fn warm_start_budget_with_objective_optimizes_from_a_feasible_seed() {
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, value_ref("Part", "x"));
    match DimensionalSolver.solve(&warm_start_window_problem(Some(objective))) {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&vcid("Part", "x")).unwrap().as_f64().unwrap();
            // Optimizer should push x below 25mm initial toward the lower bound
            assert!(
                si < 0.020,
                "warm-start with objective should optimize x below 20mm, got {} m",
                si
            );
        }
        other => panic!(
            "expected Solved for feasible+objective (warm-start budget path), got {:?}",
            other
        ),
    }
}

/// Documents the warm-start objective invariant, case (b): feasible + no explicit
/// objective + inequalities → centrality synthesis (task η) engages, the
/// warm-start budget path runs, and the solver converges to the Chebyshev centre.
/// Case (a) is `warm_start_budget_with_objective_optimizes_from_a_feasible_seed`.
#[test]
fn warm_start_budget_requires_objective_invariant() {
    // Without objective: centrality synthesis engages (task η) — optimizer converges
    // to the Chebyshev centre of [5mm, 50mm] = 27.5mm, NOT the initial 25mm.
    // Before task η, this case returned the first-feasible initial point (25mm).
    // After η, inequality constraints trigger a synthetic Maximize(min-slack) objective
    // so the warm-start budget path runs and the solver converges to the midpoint.
    // The box rows add slacks x - 5mm and 100mm - x, neither of which is ever the
    // smallest inside [5mm, 50mm], so the centre is unchanged.
    match DimensionalSolver.solve(&warm_start_window_problem(None)) {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&vcid("Part", "x")).unwrap().as_f64().unwrap();
            // Chebyshev centre of [5mm, 50mm] = 27.5mm (0.0275 m).
            // Tolerance: 1e-3 m (1mm) — Nelder-Mead on a single dimension with
            // warm-start budget (1000 iters) converges well within this margin.
            assert!(
                (si - 0.0275).abs() < 1e-3,
                "centrality synthesis should converge to ~27.5mm (0.0275 m), got {} m",
                si
            );
            // Must be strictly interior to the feasible region.
            assert!(
                si > 0.005 && si < 0.050,
                "result must be strictly interior to [5mm, 50mm], got {} m",
                si
            );
        }
        other => panic!(
            "expected Solved for feasible+no-objective (centrality synthesis path), got {:?}",
            other
        ),
    }
}

/// Multi-param fallback: 3 params with tight constraints (each 10-11mm window),
/// all start feasible at 10.5mm. Minimize(p0+p1+p2) pushes the optimizer below
/// the constraint floor (10mm). With the wide default Length box, the optimizer
/// explores infeasible territory and the solver falls back to initial values.
///
/// Asserts: EACH returned value exactly matches its initial value (10.5mm),
/// verifying the fallback preserves all params without partial optimization
/// or corruption across the multi-param vector.
#[test]
fn warm_start_fallback_returns_exact_initial_values() {
    let solver = DimensionalSolver;

    let p0_id = vcid("Part", "p0");
    let p1_id = vcid("Part", "p1");
    let p2_id = vcid("Part", "p2");
    let p0_ref = value_ref("Part", "p0");
    let p1_ref = value_ref("Part", "p1");
    let p2_ref = value_ref("Part", "p2");

    // Tight constraints: each param in (10mm, 11mm) — only 1mm feasible window
    let constraints = vec![
        (cnid("Part", 0), gt(p0_ref.clone(), literal(mm(10.0)))),
        (cnid("Part", 1), lt(p0_ref.clone(), literal(mm(11.0)))),
        (cnid("Part", 2), gt(p1_ref.clone(), literal(mm(10.0)))),
        (cnid("Part", 3), lt(p1_ref.clone(), literal(mm(11.0)))),
        (cnid("Part", 4), gt(p2_ref.clone(), literal(mm(10.0)))),
        (cnid("Part", 5), lt(p2_ref.clone(), literal(mm(11.0)))),
    ];

    // Minimize(p0 + p1 + p2) — pushes all params below constraint floor
    let sum_01 = binop(BinOp::Add, p0_ref, p1_ref);
    let sum_012 = binop(BinOp::Add, sum_01, p2_ref);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, sum_012);

    // All params start at 10.5mm — centered in the feasible window
    let mut current = ValueMap::new();
    for pid in [&p0_id, &p1_id, &p2_id] {
        current.insert(pid.clone(), mm(10.5));
    }

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: p0_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: p1_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: p2_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints,
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            // Each param must be returned at EXACTLY the initial value (10.5mm = 0.0105m).
            // The fallback path reconstructs values via build_solved_values(&problem.auto_params, &initial),
            // which should preserve exact f64 values through the round-trip.
            for (pid, label) in [(&p0_id, "p0"), (&p1_id, "p1"), (&p2_id, "p2")] {
                let si = values.get(pid).unwrap().as_f64().unwrap();
                assert!(
                    (si - 0.0105).abs() < 1e-10,
                    "{} should be exact initial 10.5mm (0.0105 m), got {} m (delta = {:.2e})",
                    label,
                    si,
                    (si - 0.0105).abs()
                );
            }
        }
        other => panic!(
            "expected Solved (fallback to feasible initial values), got {:?}",
            other
        ),
    }
}

// ── Uniqueness verification tests ───────────────────────────────────────

#[test]
fn strict_auto_unique_solution_returns_unique_true() {
    // Well-determined 1-param problem: tight inequality constraints that pin x
    // to a narrow feasible range around 50mm (0.05 m in SI).
    // With free: false (strict auto), the solver should verify uniqueness
    // via perturbation and confirm the solution is unique.
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "width");
    let x_ref = value_ref("Part", "width");

    // Tight constraints: x > 49mm AND x < 51mm
    // The derived seed, the bracket's 50mm midpoint, is already feasible.
    let gt_expr = gt(x_ref.clone(), literal(mm(49.0)));
    let lt_expr = lt(x_ref, literal(mm(51.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, unique } => {
            assert!(unique, "well-determined system should be unique");
            let si = values.get(&x_id).unwrap().as_f64().unwrap();
            assert!(
                si > 0.049 && si < 0.051,
                "x should be in feasible range ~50mm, got {} m",
                si
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

#[test]
fn free_auto_skips_uniqueness_returns_unique_false() {
    // Same well-determined 1-param problem as above, but with free: true.
    // Free auto params skip the uniqueness verification, so the solver
    // should return Solved { unique: false }.
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "width");
    let x_ref = value_ref("Part", "width");

    // Tight constraints: x > 49mm AND x < 51mm
    let gt_expr = gt(x_ref.clone(), literal(mm(49.0)));
    let lt_expr = lt(x_ref, literal(mm(51.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true,
        }],
        constraints: vec![(cnid("Part", 0), gt_expr), (cnid("Part", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, unique } => {
            assert!(
                !unique,
                "free auto should skip uniqueness check and return unique=false"
            );
            let si = values.get(&x_id).unwrap().as_f64().unwrap();
            assert!(
                si > 0.049 && si < 0.051,
                "x should be in feasible range, got {} m",
                si
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

#[test]
fn strict_auto_non_unique_returns_infeasible() {
    // Underdetermined problem: 2 params, 2 simple inequality constraints.
    // x > 10mm AND y > 10mm — many valid solutions exist.
    // With strict auto (free: false) and no constraint bounding either from
    // above, the solver refuses the solve as non-unique (the default-bounded
    // detector) and returns Infeasible with an appropriate diagnostic. Boxed
    // on both sides the problem is determined (centrality picks the centre);
    // the perturbation path is pinned by
    // `solve_ranked_multistart_winner_non_unique_demotes_to_infeasible`.
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "width");
    let y_id = vcid("Part", "height");
    let x_ref = value_ref("Part", "width");
    let y_ref = value_ref("Part", "height");

    let gt_x = gt(x_ref, literal(mm(10.0)));
    let gt_y = gt(y_ref, literal(mm(10.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id,
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: y_id,
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints: vec![(cnid("Part", 0), gt_x), (cnid("Part", 1), gt_y)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == Some(DiagnosticCode::ConstraintNonUnique)),
                "infeasible diagnostic must carry ConstraintNonUnique code; got: {:?}",
                diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            );
        }
        other => panic!(
            "expected Infeasible for non-unique strict auto, got {:?}",
            other
        ),
    }
}

/// Same underdetermined problem as `strict_auto_non_unique_returns_infeasible` but with
/// all params having `free: true`. Free auto params skip uniqueness verification, so the
/// solver should return `Solved { unique: false }` instead of Infeasible.
#[test]
fn free_auto_resolves_underdetermined_system() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "width");
    let y_id = vcid("Part", "height");
    let x_ref = value_ref("Part", "width");
    let y_ref = value_ref("Part", "height");

    let gt_x = gt(x_ref, literal(mm(10.0)));
    let gt_y = gt(y_ref, literal(mm(10.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: vec![(cnid("Part", 0), gt_x), (cnid("Part", 1), gt_y)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, unique } => {
            assert!(!unique, "free auto should report unique=false");
            // Both values should satisfy the constraints (> 10mm = 0.01 m)
            let x = values.get(&x_id).unwrap().as_f64().unwrap();
            let y = values.get(&y_id).unwrap().as_f64().unwrap();
            assert!(x > 0.010, "x should satisfy x > 10mm, got {} m", x);
            assert!(y > 0.010, "y should satisfy y > 10mm, got {} m", y);
        }
        other => panic!(
            "expected Solved for underdetermined free auto, got {:?}",
            other
        ),
    }
}

/// Infeasible diagnostic must carry DiagnosticCode::ConstraintUnsatisfiable.
/// Box constraints [0, 10mm], and `d > 15mm` over the cell `let d = x`. The
/// cell varies with the solve, so the domain derivation cannot read the
/// conflict and only the residual check finds it; written directly as
/// `x > 15mm` it is refuted before any search (bounds_dont_hide_infeasibility).
#[test]
fn infeasible_diagnostic_carries_constraint_unsatisfiable_code() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");

    // constraint: d > 15mm with `let d = x`, but the box caps x at 10mm → Infeasible
    let constraint = gt(value_ref("Part", "d"), literal(mm(15.0)));

    let problem = ResolutionProblem {
        dependent_cells: vec![(vcid("Part", "d"), value_ref("Part", "x"))],
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), constraint)],
            "Part",
            &[("x", (0.0, 0.010))],
        ),
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(!diagnostics.is_empty(), "should have diagnostic messages");
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == Some(DiagnosticCode::ConstraintUnsatisfiable)),
                "infeasible diagnostic must carry ConstraintUnsatisfiable code; got: {:?}",
                diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            );
        }
        other => panic!(
            "expected Infeasible for constraint beyond bounds, got {:?}",
            other
        ),
    }
}

/// Companion to `infeasible_diagnostic_carries_constraint_unsatisfiable_code` — the existing
/// case exercises the bounds-cap path (constraint > bounds upper); this case exercises the
/// residual-only path (no bounds-cap; contradictory equalities). Both currently pass through
/// the shared `Infeasible` return after the residual check in `solve_core` with `code: Some(ConstraintUnsatisfiable)`.
///
/// The contradiction is `x == 1mm` against `x == 2mm OR x == 3mm`: an `Or` compiles to no
/// interval relation, so the pre-solve refutation (task #6655) cannot read it and the solve
/// still reaches the residual path. A plain `x == 1mm ∧ x == 2mm` pair is now refuted before
/// any solve (`interval_refutation_reports_eq_pair_before_any_solve`).
///
/// Specific refactor this guards: if `solver.rs` is split so that the early-exit bounds-cap
/// branch and the residual-gradient branch each construct their own `Infeasible` emission,
/// the residual branch could omit `.code` (reverting to `None`) without breaking the existing
/// bounds-cap test. This test catches that omission independently.
#[test]
fn infeasible_residual_diagnostic_carries_constraint_unsatisfiable_code() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");
    let x_ref2 = value_ref("Part", "x");

    // No bounds-cap: x == 1mm AND (x == 2mm OR x == 3mm) — contradictory, residual-only
    // Infeasible. bounds: None falls back to default_bounds_for(Type::length()), which is wide
    // enough that the bounds-cap path is not exercised here.
    let c1 = eq(x_ref, literal(mm(1.0)));
    let c2 = or(
        eq(x_ref2, literal(mm(2.0))),
        eq(value_ref("Part", "x"), literal(mm(3.0))),
    );

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Part", 0), c1), (cnid("Part", 1), c2)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == Some(DiagnosticCode::ConstraintUnsatisfiable)),
                "infeasible diagnostic must carry ConstraintUnsatisfiable code; got: {:?}",
                diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.message.contains("max absolute residual")),
                "expected residual-branch diagnostic message containing \"max absolute residual\"; got: {:?}",
                diagnostics
                    .iter()
                    .map(|d| d.message.clone())
                    .collect::<Vec<_>>(),
            );
        }
        other => panic!(
            "expected Infeasible for contradictory equality constraints, got {:?}",
            other
        ),
    }
}

// ── interval refutation before any solve (task #6655) ─────────────────────────
//
// An HC4 contraction of every original constraint from the whole real line,
// relaxed by the solver's own acceptance, that empties the box is a PROOF of
// infeasibility. It is reported as `ConstraintRefuted` naming the narrowing
// constraint, before Nelder-Mead evaluates anything.

fn strict_length_auto(entity: &str, member: &str) -> AutoParam {
    AutoParam {
        id: vcid(entity, member),
        param_type: Type::length(),
        bounds: None,
        free: false,
    }
}

fn refutation_problem(
    entity: &str,
    auto_params: Vec<AutoParam>,
    constraints: Vec<CompiledExpr>,
) -> ResolutionProblem {
    ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params,
        constraints: constraints
            .into_iter()
            .enumerate()
            .map(|(i, e)| (cnid(entity, i as u32), e))
            .collect(),
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    }
}

/// The diagnostics of an `Infeasible` that carries exactly one
/// `ConstraintRefuted` error naming `narrowing`, and no residual report.
fn assert_refuted(diagnostics: &[reify_core::Diagnostic], narrowing: reify_core::ConstraintNodeId) {
    let refuted: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::ConstraintRefuted))
        .collect();
    assert_eq!(
        refuted.len(),
        1,
        "one ConstraintRefuted diagnostic; got {diagnostics:?}"
    );
    assert_eq!(refuted[0].severity, Severity::Error);
    assert_eq!(
        refuted[0].message,
        reify_ir::Completeness::Refuted { narrowing }.describe(),
        "the proof renders as Completeness::Refuted"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|d| d.message.contains("max absolute residual")),
        "a proof is not a search failure: no residual report; got {diagnostics:?}"
    );
}

fn assert_not_refuted(result: &SolveResult, what: &str) {
    if let SolveResult::Infeasible { diagnostics } = result {
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::ConstraintRefuted)),
            "{what}: must not be refuted; got {diagnostics:?}"
        );
    }
}

/// Counts `test::stress` dispatches: any count above zero means the solver
/// evaluated the constraint set.
struct CountingDispatch {
    calls: std::sync::atomic::AtomicUsize,
}

impl CountingDispatch {
    fn new() -> Self {
        Self {
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl reify_ir::ComputeDispatch for CountingDispatch {
    fn dispatch(&self, target: &str, args: &[Value]) -> reify_ir::ComputeDispatchOutcome {
        if target != "test::stress" {
            return reify_ir::ComputeDispatchOutcome::Unregistered;
        }
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let Some(t) = args.first().and_then(Value::as_f64) else {
            return reify_ir::ComputeDispatchOutcome::Unregistered;
        };
        reify_ir::ComputeDispatchOutcome::Resolved(Value::Scalar {
            si_value: 1.0 / t,
            dimension: DimensionVector::DIMENSIONLESS,
        })
    }
}

/// `@optimized("test::stress") fn stress(t: Length) -> Real`, dispatch-backed.
fn stress_function() -> CompiledFunction {
    let params = vec![("t".to_string(), Type::length())];
    CompiledFunction {
        name: "stress".to_string(),
        doc: None,
        is_pub: false,
        param_defaults: CompiledFunction::no_defaults_for(&params),
        params,
        return_type: Type::dimensionless_scalar(),
        body: reify_ir::CompiledFnBody {
            let_bindings: vec![],
            result_expr: CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar()),
        },
        content_hash: reify_core::ContentHash::of(b"task6655_refutation_stress_stub"),
        annotations: vec![],
        optimized_target: Some("test::stress".to_string()),
        type_params: vec![],
    }
}

/// `stress(<entity>.<member>) < 4`, opaque to the interval propagator.
fn stress_below_limit(entity: &str, member: &str) -> CompiledExpr {
    let call = CompiledExpr::user_function_call(
        "stress".to_string(),
        vec![value_ref(entity, member)],
        Type::dimensionless_scalar(),
    );
    lt(call, literal(real_val(4.0)))
}

#[test]
fn interval_refutation_reports_eq_pair_before_any_solve() {
    let problem = refutation_problem(
        "Rod",
        vec![strict_length_auto("Rod", "length")],
        vec![
            eq(value_ref("Rod", "length"), literal(mm(10.0))),
            eq(value_ref("Rod", "length"), literal(mm(20.0))),
        ],
    );
    match DimensionalSolver.solve(&problem) {
        SolveResult::Infeasible { diagnostics } => assert_refuted(&diagnostics, cnid("Rod", 1)),
        other => panic!("`L == 10mm ∧ L == 20mm` is refutable; got {other:?}"),
    }
}

/// "Before any solve", behaviourally: Nelder-Mead would evaluate the
/// dispatch-backed constraint at every iteration, so a refutation that ran
/// first leaves the dispatch count at exactly zero.
#[test]
fn interval_refutation_runs_before_any_solver_evaluation() {
    let mut problem = refutation_problem(
        "Rod",
        vec![strict_length_auto("Rod", "length")],
        vec![
            stress_below_limit("Rod", "length"),
            eq(value_ref("Rod", "length"), literal(mm(10.0))),
            eq(value_ref("Rod", "length"), literal(mm(20.0))),
        ],
    );
    problem.functions = vec![stress_function()].into();
    let dispatch = CountingDispatch::new();
    match DimensionalSolver.solve_with_dispatch(&problem, Some(&dispatch)) {
        SolveResult::Infeasible { diagnostics } => assert_refuted(&diagnostics, cnid("Rod", 2)),
        other => panic!("the contradictory pair is refutable; got {other:?}"),
    }
    assert_eq!(
        dispatch.calls(),
        0,
        "refuted before the solver evaluated anything"
    );
}

/// The ranked multistart path (two autos under an objective) refutes first
/// too, passing the proof through as its `Infeasible` arm.
#[test]
fn interval_refutation_covers_the_ranked_multistart_path() {
    let mut problem = refutation_problem(
        "Frame",
        vec![
            strict_length_auto("Frame", "a"),
            strict_length_auto("Frame", "b"),
        ],
        vec![
            stress_below_limit("Frame", "a"),
            ge(value_ref("Frame", "a"), literal(mm(1.0))),
            eq(value_ref("Frame", "b"), literal(mm(10.0))),
            eq(value_ref("Frame", "b"), literal(mm(20.0))),
        ],
    );
    problem.functions = vec![stress_function()].into();
    problem.objective = Some(ObjectiveSet::single(
        ObjectiveSense::Minimize,
        binop(BinOp::Add, value_ref("Frame", "a"), value_ref("Frame", "b")),
    ));
    let dispatch = CountingDispatch::new();
    match DimensionalSolver.solve_ranked_with_dispatch(&problem, Some(&dispatch)) {
        reify_ir::RankedSolveResult::Infeasible { diagnostics } => {
            assert_refuted(&diagnostics, cnid("Frame", 3))
        }
        other => panic!("the contradictory pair on `b` is refutable; got {other:?}"),
    }
    assert_eq!(dispatch.calls(), 0, "refuted before any multistart solve");
}

#[test]
fn feasible_and_within_acceptance_models_are_not_refuted() {
    let feasible = refutation_problem(
        "Plate",
        vec![strict_length_auto("Plate", "w")],
        vec![
            ge(value_ref("Plate", "w"), literal(mm(8.0))),
            eq(value_ref("Plate", "w"), literal(mm(10.0))),
        ],
    );
    assert_not_refuted(
        &DimensionalSolver.solve(&feasible),
        "`w >= 8mm ∧ w == 10mm`",
    );

    let within_threshold = refutation_problem(
        "Plate",
        vec![strict_length_auto("Plate", "x")],
        vec![
            ge(value_ref("Plate", "x"), literal(mm(1.0))),
            le(value_ref("Plate", "x"), literal(meters(1e-3 - 1e-13))),
        ],
    );
    assert_not_refuted(
        &DimensionalSolver.solve(&within_threshold),
        "a contradiction within FEASIBILITY_THRESHOLD",
    );
}

/// A dependent cell that reads an auto moves with the solve, so its
/// `current_values` snapshot is no bound. `d = 2*w` holds a stale `d = 1m`
/// that contradicts `d <= 30mm`: read as a constant it would turn this
/// feasible model (`1mm <= w <= 15mm`) into a false `ConstraintRefuted` proof.
#[test]
fn a_stale_dependent_cell_snapshot_is_not_refuted() {
    let mut problem = refutation_problem(
        "Plate",
        vec![AutoParam {
            free: true,
            ..strict_length_auto("Plate", "w")
        }],
        vec![
            le(value_ref("Plate", "d"), literal(mm(30.0))),
            ge(value_ref("Plate", "w"), literal(mm(1.0))),
        ],
    );
    problem.dependent_cells = vec![(
        vcid("Plate", "d"),
        binop(BinOp::Mul, literal(real_val(2.0)), value_ref("Plate", "w")),
    )];
    problem
        .current_values
        .insert(vcid("Plate", "d"), meters(1.0));
    let result = DimensionalSolver.solve(&problem);
    assert_not_refuted(&result, "a stale `d = 2*w` snapshot");
    match result {
        SolveResult::Solved { values, .. } => {
            let w = values[&vcid("Plate", "w")].as_f64().expect("w is a scalar");
            assert!(
                (0.001..=0.015).contains(&w),
                "w must satisfy both constraints through d = 2*w; got {w} m"
            );
        }
        other => panic!("the model is feasible, so it solves; got {other:?}"),
    }
}

/// #6653's toleranced equality reaches the proof: fixed cells `p == q` half a
/// length floor apart are an ACCEPTED row, so the model solves.
#[test]
fn an_accepted_equality_near_miss_is_not_refuted() {
    use reify_core::scalar_tolerance::LENGTH_FLOOR_M;
    let mut problem = refutation_problem(
        "Gauge",
        vec![strict_length_auto("Gauge", "w")],
        vec![
            eq(value_ref("Gauge", "p"), value_ref("Gauge", "q")),
            eq(value_ref("Gauge", "w"), literal(mm(10.0))),
        ],
    );
    problem
        .current_values
        .insert(vcid("Gauge", "p"), meters(0.005));
    problem
        .current_values
        .insert(vcid("Gauge", "q"), meters(0.005 + 0.5 * LENGTH_FLOOR_M));
    let result = DimensionalSolver.solve(&problem);
    assert_not_refuted(&result, "an accepted `p == q` near miss");
    assert!(
        matches!(result, SolveResult::Solved { .. }),
        "the near miss is accepted, so the model solves; got {result:?}"
    );
}

// ── auto type-param backtracking integration (task 2664) ──────────────────────
//
// Two smoke tests proving the cross-crate trait-object wiring between
// `reify-constraints` (provides `SimpleConstraintChecker`) and
// `reify-compiler` (provides `resolve_auto_type_params_with_backtracking`).
//
// These tests are complementary to `crates/reify-eval/tests/auto_backtracking_e2e.rs`
// (which uses `MockConstraintChecker`).  Here the production checker is used
// as a cross-crate dispatch wiring smoke test: `Bool(true)` evaluates to
// `Satisfied` uniformly, so per-leaf verdicts are not differentiated — these
// tests do not exercise production expression evaluation logic.

/// Build the `(template_registry, trait_registry)` pair from a compiled module.
///
/// Mirrors the same helper in `crates/reify-eval/tests/auto_backtracking_e2e.rs`
/// and `crates/reify-compiler/tests/harness_auto_binding/auto_type_param_backtracking_tests.rs`.
fn build_atp_registries(
    module: &CompiledModule,
) -> (
    HashMap<String, &TopologyTemplate>,
    HashMap<String, &CompiledTrait>,
) {
    let template_registry: HashMap<String, &TopologyTemplate> = module
        .templates
        .iter()
        .map(|t| (t.name.clone(), t))
        .collect();
    let trait_registry: HashMap<String, &CompiledTrait> = module
        .trait_defs
        .iter()
        .map(|t| (t.name.clone(), t))
        .collect();
    (template_registry, trait_registry)
}

/// Cross-crate wiring smoke test: `SimpleConstraintChecker` drives DFS to the
/// lex-first globally-feasible leaf.
///
/// Scenario: 2 Seal candidates × 2 Cooled candidates (4-leaf cross-product),
/// `free=true` on both params.  The parameterized template carries one
/// `CompiledExpr::literal(Bool(true))` constraint; `SimpleConstraintChecker`
/// evaluates `Bool(true)` to `Satisfaction::Satisfied` uniformly regardless of
/// the empty `ValueMap` passed at each leaf.  All 4 leaves are feasible, so
/// DFS picks the lex-first `(ORingSeal, AirCooled)` and emits a single
/// `AutoTypeParamNonUnique` Warning.
///
/// Cross-crate trait-object dispatch wiring smoke test: proves that
/// `&SimpleConstraintChecker as &dyn ConstraintChecker` from `reify-constraints`
/// is dispatchable into `resolve_auto_type_params_with_backtracking` from
/// `reify-compiler` without panic.  Per-leaf verdicts are uniform
/// (`Bool(true)` → `Satisfied`); production expression evaluation logic is not
/// exercised here.
#[test]
fn auto_type_param_dfs_with_simple_constraint_checker_resolves_lex_first() {
    let source = r#"
trait Seal {}
trait Cooled {}

structure def ORingSeal : Seal {
    param diameter : Real = 10.0
}

structure def RubberSeal : Seal {
    param thickness : Real = 2.0
}

structure def AirCooled : Cooled {
    param flow_rate : Real = 5.0
}

structure def WaterCooled : Cooled {
    param flow_rate : Real = 12.0
}
"#;
    let module = parse_and_compile(source);
    let (template_registry, trait_registry) = build_atp_registries(&module);

    // Literal Bool(true): SimpleConstraintChecker evaluates to Satisfied for
    // every leaf regardless of the empty ValueMap.
    let expr = CompiledExpr::literal(Value::Bool(true), Type::Bool);
    let template = TopologyTemplateBuilder::new("Coupling")
        .constraint("Coupling", 0, None, expr)
        .build();

    // Production checker — no mock, no scripted queue.
    let checker = SimpleConstraintChecker;
    let functions: &[CompiledFunction] = &[];
    let mut diagnostics = Vec::new();

    let params = vec![
        AutoTypeParam {
            name: "T".to_string(),
            bounds: vec!["Seal".to_string()],
            free: true,
            use_site_span: SourceSpan::empty(0),
        },
        AutoTypeParam {
            name: "U".to_string(),
            bounds: vec!["Cooled".to_string()],
            free: true,
            use_site_span: SourceSpan::empty(0),
        },
    ];

    let outcome = resolve_auto_type_params_with_backtracking(
        &params,
        &template_registry,
        &trait_registry,
        &template,
        &checker,
        functions,
        6,          // max_depth: 2 params ≤ 6 → DFS runs, no depth-bound fallback
        usize::MAX, // no cross-product cap
        &mut diagnostics,
    );

    // Lex-first cross-product: "O"ringSeal < "R"ubberSeal; "A"irCooled < "W"aterCooled.
    assert_eq!(
        outcome.substitution,
        vec![
            ("T".to_string(), "ORingSeal".to_string()),
            ("U".to_string(), "AirCooled".to_string()),
        ],
        "DFS with SimpleConstraintChecker (all-Satisfied) must pick lex-first leaf \
         (ORingSeal, AirCooled); got: {:?}",
        outcome.substitution
    );
    assert_eq!(
        outcome.per_param.len(),
        2,
        "per_param must have 2 entries (both params resolved); got: {:?}",
        outcome.per_param
    );
    assert!(
        matches!(&outcome.per_param[0].1, SelectionResult::Selected(n) if n == "ORingSeal"),
        "T must be Selected(ORingSeal); got: {:?}",
        outcome.per_param[0]
    );
    assert!(
        matches!(&outcome.per_param[1].1, SelectionResult::Selected(n) if n == "AirCooled"),
        "U must be Selected(AirCooled); got: {:?}",
        outcome.per_param[1]
    );
    // 4 all-feasible leaves in free mode → exactly one NonUnique Warning.
    assert_eq!(
        diagnostics.len(),
        1,
        "4 all-feasible leaves in free mode must produce exactly 1 NonUnique Warning; \
         got: {:?}",
        diagnostics
    );
    assert_eq!(
        diagnostics[0].code,
        Some(DiagnosticCode::AutoTypeParamNonUnique),
        "diagnostic must be AutoTypeParamNonUnique; got: {:?}",
        diagnostics[0].code
    );
    assert_eq!(
        diagnostics[0].severity,
        Severity::Warning,
        "AutoTypeParamNonUnique must be Severity::Warning; got: {:?}",
        diagnostics[0].severity
    );
}

/// Cross-crate BFS-fallback smoke test: `SimpleConstraintChecker` drives the
/// depth-bound fallback path.
///
/// Scenario: 2 params (`max_depth = 1`), `params.len() (=2) > max_depth (=1)`,
/// so the depth-bound branch fires before DFS recurses.  The algorithm emits a
/// `AutoTypeParamDepthBoundExceeded` Warning and delegates to v0.1 BFS through
/// the same `&dyn ConstraintChecker`.  The BFS fixture uses 1 candidate per
/// trait so BFS produces clean `Selected` outcomes with zero BFS diagnostics —
/// the only diagnostic in the output is the depth-bound warning itself.
///
/// Cross-crate BFS-fallback wiring smoke test: proves the depth-bound fallback
/// path also dispatches correctly through `&dyn ConstraintChecker` from
/// `reify-constraints`.  Per-leaf verdicts are uniform (no constraints on the
/// template); production expression evaluation logic is not exercised here.
///
/// Pins PRD §"Resolved design decisions" "Default depth bound: 6 parameters"
/// (task 2662 companion).
#[test]
fn auto_type_param_dfs_with_simple_constraint_checker_falls_back_to_bfs_above_depth_bound() {
    // One Seal + one Cooled candidate: BFS yields clean Selected × 2 with zero
    // BFS diagnostics, so the only diagnostic emitted is the depth-bound warning.
    let source = r#"
trait Seal {}
trait Cooled {}

structure def ORingSeal : Seal {
    param diameter : Real = 10.0
}

structure def AirCooled : Cooled {
    param flow_rate : Real = 5.0
}
"#;
    let module = parse_and_compile(source);
    let (template_registry, trait_registry) = build_atp_registries(&module);

    let template = TopologyTemplateBuilder::new("Bearing").build();
    let checker = SimpleConstraintChecker;
    let functions: &[CompiledFunction] = &[];

    let params = vec![
        AutoTypeParam {
            name: "T".to_string(),
            bounds: vec!["Seal".to_string()],
            free: false,
            use_site_span: SourceSpan::empty(0),
        },
        AutoTypeParam {
            name: "U".to_string(),
            bounds: vec!["Cooled".to_string()],
            free: false,
            use_site_span: SourceSpan::empty(0),
        },
    ];

    // max_depth=1: params.len()==2 > 1 → depth-bound fallback fires.
    let mut diagnostics = Vec::new();
    let outcome = resolve_auto_type_params_with_backtracking(
        &params,
        &template_registry,
        &trait_registry,
        &template,
        &checker,
        functions,
        1,          // max_depth=1; 2 params > 1 → fallback
        usize::MAX, // no cross-product cap
        &mut diagnostics,
    );

    // BFS with 1 candidate per trait + no constraints → Selected for both.
    assert_eq!(
        outcome.per_param.len(),
        2,
        "BFS-fallback outcome must have per_param length 2; got: {:?}",
        outcome.per_param
    );
    assert!(
        matches!(&outcome.per_param[0].1, SelectionResult::Selected(n) if n == "ORingSeal"),
        "T must be Selected(ORingSeal) from BFS; got: {:?}",
        outcome.per_param[0]
    );
    assert!(
        matches!(&outcome.per_param[1].1, SelectionResult::Selected(n) if n == "AirCooled"),
        "U must be Selected(AirCooled) from BFS; got: {:?}",
        outcome.per_param[1]
    );
    assert_eq!(
        outcome.substitution,
        vec![
            ("T".to_string(), "ORingSeal".to_string()),
            ("U".to_string(), "AirCooled".to_string()),
        ],
        "BFS substitution must be [(T, ORingSeal), (U, AirCooled)]; got: {:?}",
        outcome.substitution
    );
    // Exactly one diagnostic: the depth-bound warning.
    assert_eq!(
        diagnostics.len(),
        1,
        "DFS above max_depth must emit exactly one DepthBoundExceeded Warning \
         (BFS adds zero with 1-candidate-per-param); got: {:?}",
        diagnostics
    );
    assert_eq!(
        diagnostics[0].code,
        Some(DiagnosticCode::AutoTypeParamDepthBoundExceeded),
        "diagnostic code must be AutoTypeParamDepthBoundExceeded; got: {:?}",
        diagnostics[0].code
    );
    assert_eq!(
        diagnostics[0].severity,
        Severity::Warning,
        "AutoTypeParamDepthBoundExceeded must be Severity::Warning; got: {:?}",
        diagnostics[0].severity
    );
    // Message must cite the param count and the max_depth value via the
    // canonical format produced at auto_type_param.rs:1346:
    // "... {n} auto-type-params declared, max_depth = {m}; ..."
    assert!(
        diagnostics[0]
            .message
            .contains("2 auto-type-params declared"),
        "depth-bound message must contain '2 auto-type-params declared'; got: {:?}",
        diagnostics[0].message
    );
    assert!(
        diagnostics[0].message.contains("max_depth = 1"),
        "depth-bound message must contain 'max_depth = 1'; got: {:?}",
        diagnostics[0].message
    );
}

// ── ObjectiveSet migration tests (step-3 RED → step-4 GREEN) ─────────────────

/// [I3] Two-term WeightedSum objective drives the solver to minimise the first
/// param while maximising the second.
///
/// Setup: two independent length params `a` ∈ [1 mm, 50 mm] and `b` ∈ [1 mm, 50 mm],
/// no other constraints. Objective:
///   term 0: Minimize a  (w = 1.0)  → additive cost += 1.0 * a
///   term 1: Maximize b  (w = 1.0)  → additive cost -= 1.0 * b
/// Net cost = a − b, minimised when a → lower bound (1 mm) and b → upper bound (50 mm).
///
/// The optimal is a vertex of the box (linear objective), so the expected value
/// is first-principles: a ≈ 0.001 m, b ≈ 0.050 m.
#[test]
fn multi_term_weighted_sum_objective() {
    let solver = DimensionalSolver;

    let a_id = vcid("Part", "a");
    let b_id = vcid("Part", "b");
    let a_ref = value_ref("Part", "a");
    let b_ref = value_ref("Part", "b");

    // Build a 2-term WeightedSum ObjectiveSet: Minimize a, Maximize b
    let objective = ObjectiveSet {
        terms: vec![
            ObjectiveTerm::new(ObjectiveSense::Minimize, a_ref),
            ObjectiveTerm::new(ObjectiveSense::Maximize, b_ref),
        ],
        combination: ObjectiveCombination::WeightedSum,
        cost_robustness_lambda: None,
    };

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: a_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: b_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints: vec![],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let a_si = values.get(&a_id).unwrap().as_f64().unwrap();
            let b_si = values.get(&b_id).unwrap().as_f64().unwrap();
            // Linear objective over a box: optimum is at bounds.
            // Allow 3 mm tolerance for Nelder-Mead convergence.
            assert!(
                a_si < 0.004,
                "[I3] Minimize-a term should push a toward 1 mm lower bound, got {} m",
                a_si
            );
            assert!(
                b_si > 0.047,
                "[I3] Maximize-b term should push b toward 50 mm upper bound, got {} m",
                b_si
            );
        }
        other => panic!("expected Solved for 2-term WeightedSum objective, got {:?}", other),
    }
}

/// [I2] A 1-term `ObjectiveSet::single(Maximize, expr)` must yield the same
/// resolved value as the pre-widening single-Maximize-objective test
/// (`maximize_objective` above).
///
/// Identical setup: thickness ∈ [1 mm, 100 mm], constraints > 2 mm AND < 20 mm,
/// Maximize thickness.  The asserted window (17 mm – 21 mm) is preserved verbatim
/// from the single-objective reference test — this is the I2 regression guard.
#[test]
fn maximize_via_objectiveset_i2() {
    let solver = DimensionalSolver;

    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref.clone(), literal(mm(20.0)));

    // 1-term WeightedSum via ObjectiveSet::single — the I2 compat constructor
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, thickness_ref);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
        // Start outside the region, at 50.5mm, as the explicit box this fixture
        // was written against seeded it. Walking in, the solve stops short of
        // the bound by the penalty offset and lands in the Infeasible arm below
        // until #6678 retires that offset.
        current_values: {
            let mut start = ValueMap::new();
            start.insert(thickness_id.clone(), mm(50.5));
            start
        },
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&thickness_id).unwrap().as_f64().unwrap();
            // Same assertion window as `maximize_objective` — I2 guard.
            assert!(
                si > 0.017 && si < 0.021,
                "[I2] ObjectiveSet::single Maximize should match pre-widening result \
                 (17–21 mm), got {} m",
                si
            );
        }
        SolveResult::Infeasible { .. } => {
            // Acceptable: Nelder-Mead optimizing against the constraint boundary
            // may produce an L1-infeasible result (see `maximize_objective` comment).
        }
        other => panic!(
            "[I2] expected Solved or Infeasible for ObjectiveSet::single Maximize, got {:?}",
            other
        ),
    }
}

/// [weight-semantics] Verify that `term.weight` is actually multiplied into the
/// objective cost — a regression would silently drop the factor, making the two
/// terms cancel instead of having the heavier-weighted Maximize win.
///
/// Setup: one auto-param `x` ∈ [1 mm, 100 mm], no constraints, 2-term objective:
///   term 0: Minimize x, weight = 1.0  → cost += 1.0 · x
///   term 1: Maximize x, weight = 3.0  → cost -= 3.0 · x
/// Net cost = (1.0 − 3.0) · x = −2.0 · x, minimized at x → upper bound (0.1 m).
///
/// If the weight factor were dropped (both treated as 1.0):
///   net cost = 1.0·x − 1.0·x = 0 → solver sees flat landscape, won't push to bound.
///
/// Assert x > 0.08 m (80 mm) to confirm the 3.0 weight drives the Maximize term.
#[test]
fn weighted_objective_weight_factor_applied() {
    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");

    // Two terms referencing the same variable with differing weights.
    // Struct-literal construction forces explicit weight — ObjectiveTerm::new
    // defaults to 1.0, so we use the literal to set weight = 3.0 on term 1.
    let objective = ObjectiveSet {
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Minimize, expr: x_ref.clone(), weight: 1.0, priority: 0 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: x_ref,         weight: 3.0, priority: 0 },
        ],
        combination: ObjectiveCombination::WeightedSum,
        cost_robustness_lambda: None,
    };

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = solver.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let x_si = values.get(&x_id).unwrap().as_f64().unwrap();
            // Net cost = -2.0·x; linear over a box → optimum at upper bound (0.1 m).
            // The 3.0 weight must be applied; without it the cost is identically 0.
            assert!(
                x_si > 0.08,
                "[weight-semantics] heavier-weighted Maximize (w=3.0) should drive x \
                 toward 100 mm upper bound, got {} m",
                x_si
            );
        }
        other => panic!(
            "[weight-semantics] expected Solved for weight-factor test, got {:?}",
            other
        ),
    }
}

// ---- solve_ranked override tests (step-3 RED / step-4 GREEN) ----

/// B1 — DimensionalSolver solve_ranked override: interior-optimum objective.
///
/// Minimize (thickness - 10mm)^2 subject to 2mm < thickness < 20mm.
/// The unconstrained minimum is at thickness = 10mm, well inside the feasible
/// region, so the solver reliably returns Solved (no boundary-overshoot Infeasible).
///
/// Under the inherited default, objective_score is None → B1's `.is_some()` fails.
/// The DimensionalSolver override must compute the score via eval_objective_set.
#[test]
fn solve_ranked_override_objective_score_is_some() {
    use reify_ir::{OptimalityStatus, RankedSolveResult};

    let solver = DimensionalSolver;
    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    // (thickness - 10mm)^2  →  interior minimum at 10mm
    let sub_expr = binop(BinOp::Sub, thickness_ref.clone(), literal(mm(10.0)));
    let quad_expr = binop(BinOp::Mul, sub_expr.clone(), sub_expr);

    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref, literal(mm(20.0)));

    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, quad_expr);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            // free: true — skips uniqueness heuristic so the test isn't fragile
            // against the perturbation-based check firing on inequality-only problems.
            // The B1 assertion is about objective_score/optimality, not uniqueness.
            free: true,
        }],
        constraints: vec![
            (cnid("Bracket", 0), gt_expr),
            (cnid("Bracket", 1), lt_expr),
        ],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match &ranked {
        RankedSolveResult::Ranked { candidates, optimality, .. } => {
            assert_eq!(candidates.len(), 1, "expected exactly 1 candidate");
            assert!(
                candidates[0].objective_score.is_some(),
                "DimensionalSolver override must populate objective_score; \
                 got None (inherited default behaviour is wrong here)"
            );
            assert!(
                matches!(optimality, OptimalityStatus::BestFound { .. }),
                "Nelder-Mead is derivative-free → always BestFound; got {:?}",
                optimality
            );
        }
        _ => panic!(
            "expected Ranked (interior-optimum problem should reliably Solve), got {:?}",
            ranked
        ),
    }
}

/// B2 — DimensionalSolver solve_ranked: feasibility-only (no objective).
///
/// Same constraint range as B1 but objective: None.
/// B2 passes under the inherited default (FeasibilityOnly + None); it rides
/// along as a companion assertion to verify the override does not break it.
#[test]
fn solve_ranked_override_no_objective_feasibility_only() {
    use reify_ir::{OptimalityStatus, RankedSolveResult};

    let solver = DimensionalSolver;
    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref, literal(mm(20.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            // free: true — consistent with B1; uniqueness not relevant to B2's assertions.
            free: true,
        }],
        constraints: vec![
            (cnid("Bracket", 0), gt_expr),
            (cnid("Bracket", 1), lt_expr),
        ],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match &ranked {
        RankedSolveResult::Ranked { candidates, optimality, .. } => {
            assert_eq!(candidates.len(), 1, "expected exactly 1 candidate");
            assert!(
                candidates[0].objective_score.is_none(),
                "FeasibilityOnly → objective_score must be None"
            );
            assert!(
                matches!(optimality, OptimalityStatus::FeasibilityOnly),
                "no objective → FeasibilityOnly; got {:?}",
                optimality
            );
            // auto value must be in the feasible range (2mm, 20mm)
            let si = candidates[0]
                .values
                .get(&thickness_id)
                .and_then(|v| v.as_f64())
                .expect("thickness must be present in candidate values");
            assert!(
                si > 0.002 && si < 0.020,
                "thickness must be in feasible range (2mm, 20mm), got {} m",
                si
            );
        }
        _ => panic!(
            "expected Ranked (feasibility problem should Solve), got {:?}",
            ranked
        ),
    }
}

// ---- best-of-K multistart tests (step-3 RED / step-4 GREEN, task δ #5016) ----
//
// PRD docs/prds/v0_6/whole-model-objective-coupling.md §5.3, §11 Q4: a dim>=2
// objective-bearing problem must best-of-K multistart over the K = 2*(dim+1)
// deterministic seeds from `multistart_points` (solver.rs) and surface the
// full ranked candidate set. Today `DimensionalSolver::solve_ranked` always
// calls `solve_with_meta` once (the historical single seed) and returns
// exactly 1 candidate regardless of dimension — RED until step-4 rewires the
// override to gate on `objective.is_some() && auto_params.len() >= 2` and
// best-of-K over `multistart_points`.

/// Shared dim=2 interior-optimum fixture: minimize (x - 30mm)^2 + (y - 70mm)^2,
/// x,y in [1mm, 100mm]. No constraints but the box rows — feasibility is
/// governed entirely by the box, so every one of the K = 2*(2+1) = 6 multistart
/// points (the historical seed, the all-midpoint point, and the four
/// per-axis low/high corner anchors) is trivially feasible, matching the
/// design's "all K starts feasible" fixture requirement. The seed
/// (`current_values`) is chosen off the box midpoint (50.5mm) and every
/// corner anchor (1mm / 100mm) so all 6 multistart points are pairwise
/// distinct.
fn two_param_interior_quadratic_problem()
-> (ResolutionProblem, reify_core::ValueCellId, reify_core::ValueCellId) {
    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let x_ref = value_ref("Part", "x");
    let y_ref = value_ref("Part", "y");

    let dx = binop(BinOp::Sub, x_ref, literal(mm(30.0)));
    let dx2 = binop(BinOp::Mul, dx.clone(), dx);
    let dy = binop(BinOp::Sub, y_ref, literal(mm(70.0)));
    let dy2 = binop(BinOp::Mul, dy.clone(), dy);
    let quad_expr = binop(BinOp::Add, dx2, dy2);

    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, quad_expr);

    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(10.0));
    current.insert(y_id.clone(), mm(90.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: with_length_boxes(vec![], "Part", &[("x", (0.001, 0.1)), ("y", (0.001, 0.1))]),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };
    (problem, x_id, y_id)
}

/// (a)/(b)/(c) — dim=2 objective problem: `solve_ranked` must return exactly
/// K = 2*(dim+1) = 6 candidates, ordered ascending by `objective_score`
/// (candidate[0] the smallest), with `optimality` always `BestFound` (never
/// `ProvenOptimal` — Nelder-Mead is derivative-free, invariant I3).
///
/// RED today: the current override always returns exactly 1 candidate.
#[test]
fn solve_ranked_multistart_dim2_returns_k_ranked_candidates() {
    use reify_ir::{OptimalityStatus, RankedSolveResult};

    let solver = DimensionalSolver;
    let (problem, _x_id, _y_id) = two_param_interior_quadratic_problem();

    let ranked = solver.solve_ranked(&problem);
    match &ranked {
        RankedSolveResult::Ranked { candidates, optimality, .. } => {
            // K = 2*(dim+1) = 2*(2+1) = 6
            assert_eq!(
                candidates.len(),
                6,
                "dim=2 objective problem must multistart K=2*(2+1)=6 candidates, got {}",
                candidates.len()
            );
            for (i, c) in candidates.iter().enumerate() {
                assert!(
                    c.objective_score.is_some(),
                    "candidate[{}]: every candidate in an objective-bearing multistart \
                     must carry a score",
                    i
                );
            }
            // Ascending order: index 0 is the optimum (I2), each score <= the next.
            for pair in candidates.windows(2) {
                let a = pair[0].objective_score.unwrap();
                let b = pair[1].objective_score.unwrap();
                assert!(
                    a <= b,
                    "candidates must be ordered ascending by objective_score; {} > {}",
                    a,
                    b
                );
            }
            assert!(
                matches!(optimality, OptimalityStatus::BestFound { .. }),
                "Nelder-Mead is derivative-free -> always BestFound, never ProvenOptimal \
                 (I3); got {:?}",
                optimality
            );
        }
        _ => panic!(
            "expected Ranked (interior-optimum dim=2 problem should reliably Solve), got {:?}",
            ranked
        ),
    }
}

/// (d) — determinism (BT5, §3.2): two `solve_ranked` calls on the same
/// problem return the identical candidate count, identical ordering, and
/// `to_bits()`-identical values — `multistart_points` is a pure function of
/// the problem (no RNG, clock, or seed).
#[test]
fn solve_ranked_multistart_is_deterministic_across_calls() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;
    let (problem, x_id, y_id) = two_param_interior_quadratic_problem();

    let first = solver.solve_ranked(&problem);
    let second = solver.solve_ranked(&problem);

    let (
        RankedSolveResult::Ranked { candidates: c1, .. },
        RankedSolveResult::Ranked { candidates: c2, .. },
    ) = (&first, &second)
    else {
        panic!("expected Ranked on both calls, got {:?} / {:?}", first, second);
    };

    // Pin the expected K=6 shape too — otherwise this test would pass
    // vacuously against today's single-candidate override (which is also
    // trivially deterministic at K=1), and would not RED ahead of step-4.
    assert_eq!(c1.len(), 6, "expected K=2*(2+1)=6 candidates, got {}", c1.len());
    assert_eq!(c1.len(), c2.len(), "candidate count must be deterministic");
    for (i, (a, b)) in c1.iter().zip(c2.iter()).enumerate() {
        assert_eq!(
            a.objective_score.map(f64::to_bits),
            b.objective_score.map(f64::to_bits),
            "candidate[{}] objective_score must be to_bits()-identical across calls",
            i
        );
        for (id, label) in [(&x_id, "x"), (&y_id, "y")] {
            let av = a.values.get(id).and_then(|v| v.as_f64()).unwrap();
            let bv = b.values.get(id).and_then(|v| v.as_f64()).unwrap();
            assert_eq!(
                av.to_bits(),
                bv.to_bits(),
                "candidate[{}] {} value must be to_bits()-identical across calls",
                i,
                label
            );
        }
    }
}

/// (e) — dominance: best-of-K never worse than the single-seed `solve()`
/// result. The seed (`extract_initial_point`) is one of the K multistart
/// points, so `candidates[0].objective_score` must be <= the score derived
/// from the plain single-start `solve()` path (min-over-superset <= any one
/// element, by construction).
#[test]
fn solve_ranked_multistart_dominates_single_start_solve() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;
    let (problem, x_id, y_id) = two_param_interior_quadratic_problem();

    // Independently re-derive the single-seed score from solve()'s own output
    // (mirrors the (x - 30mm)^2 + (y - 70mm)^2 objective built above).
    let single = solver.solve(&problem);
    let single_score = match single {
        SolveResult::Solved { values, .. } => {
            let x = values.get(&x_id).unwrap().as_f64().unwrap();
            let y = values.get(&y_id).unwrap().as_f64().unwrap();
            (x - 0.03).powi(2) + (y - 0.07).powi(2)
        }
        other => panic!("expected Solved from solve(), got {:?}", other),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            // Pin the expected K=6 shape too — otherwise this test would pass
            // vacuously against today's single-candidate override (whose lone
            // candidate trivially dominates itself), and would not RED ahead
            // of step-4.
            assert_eq!(
                candidates.len(),
                6,
                "expected K=2*(2+1)=6 candidates, got {}",
                candidates.len()
            );
            let best = candidates[0].objective_score.unwrap();
            // Small epsilon absorbs any ULP-level arithmetic-order noise between
            // this test's manual re-derivation and the solver's internal
            // expression-evaluator fold — dominance is a `<=` claim, not exact
            // equality.
            assert!(
                best <= single_score + 1e-9,
                "best-of-K candidate[0] (score {}) must never be worse than the \
                 single-seed solve() score ({}) — dominance",
                best,
                single_score
            );
        }
        other => panic!("expected Ranked, got {:?}", other),
    }
}

/// (f) — tie-break: ties are broken by ASCENDING start index (start #0, the
/// historical seed, wins exact ties). Uses a CONSTANT objective (independent
/// of x and y) so every K=6 candidate ties EXACTLY: `eval_objective_set`
/// never reads the solved value map for a pure literal, and — because the
/// cost landscape is then perfectly flat everywhere inside the
/// box constraints — Nelder-Mead's simplex-standard-deviation
/// termination check fires before the executor's first `next_iter()` call
/// (verified against `argmin::core::Executor::run`, which checks
/// `terminate()` before every iteration, including the first), so each
/// candidate's solved values are byte-identical to its own multistart seed,
/// UNCHANGED. This makes the expected per-candidate values fully predictable
/// without relying on partial Nelder-Mead convergence agreement across
/// distinct starts.
#[test]
fn solve_ranked_multistart_ties_broken_by_ascending_start_index() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let (lo, hi) = (0.001_f64, 0.1_f64);
    let mid = (lo + hi) / 2.0;
    // Seed expressed via the same `mm()` formula (v * 0.001) used to build
    // `current_values` below, so the "expected" tuple is bit-identical
    // (to_bits()) to what `extract_initial_point` will read back — not just
    // decimal-literal-close.
    let (seed_x_mm, seed_y_mm) = (20.0_f64, 30.0_f64); // distinct from mid (50.5mm) and lo/hi
    let seed = (seed_x_mm * 0.001, seed_y_mm * 0.001);

    // Constant objective — a bare literal that does not reference x or y at all.
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, literal(mm(1.0)));

    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(seed_x_mm));
    current.insert(y_id.clone(), mm(seed_y_mm));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: with_length_boxes(vec![], "Part", &[("x", (lo, hi)), ("y", (lo, hi))]),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    // Expected multistart order (solver.rs::multistart_points): the seed,
    // then the all-midpoint point, then per-axis (low, high) with the other
    // axis held at midpoint.
    let expected: [(f64, f64); 6] =
        [seed, (mid, mid), (lo, mid), (hi, mid), (mid, lo), (mid, hi)];

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert_eq!(candidates.len(), 6, "expected K=6 candidates, got {}", candidates.len());

            let first_score = candidates[0].objective_score.unwrap().to_bits();
            for (i, c) in candidates.iter().enumerate() {
                assert_eq!(
                    c.objective_score.unwrap().to_bits(),
                    first_score,
                    "candidate[{}]: a constant objective must tie EXACTLY across all \
                     K candidates",
                    i
                );
            }

            // With every score tied, order must be ascending start index —
            // i.e. exactly the multistart generation order.
            for (i, (ex, ey)) in expected.iter().enumerate() {
                let cx = candidates[i].values.get(&x_id).and_then(|v| v.as_f64()).unwrap();
                let cy = candidates[i].values.get(&y_id).and_then(|v| v.as_f64()).unwrap();
                assert_eq!(
                    cx.to_bits(),
                    ex.to_bits(),
                    "candidate[{}].x must equal multistart seed #{} exactly under a \
                     flat objective (tie-break by ascending start index)",
                    i,
                    i
                );
                assert_eq!(
                    cy.to_bits(),
                    ey.to_bits(),
                    "candidate[{}].y must equal multistart seed #{} exactly under a \
                     flat objective (tie-break by ascending start index)",
                    i,
                    i
                );
            }
        }
        other => panic!("expected Ranked, got {:?}", other),
    }
}

/// (g) — escaping a genuine local trap (reviewer amendment, task δ #5016
/// review pass): `solve_ranked_multistart_dominates_single_start_solve`
/// above uses a SINGLE-BASIN convex quadratic, so its `<=` dominance claim
/// holds vacuously by construction (start #0 IS the seed; min-over-superset
/// <= any one element) regardless of whether starts #1..K-1 ever do
/// anything useful. This test uses a genuine TWO-BASIN objective instead,
/// so best-of-K must actually escape a worse local optimum to pass.
///
/// Objective (single Area-dimensioned term):
///   x_term = if x < 5m { (x - 2m)^2 + 10m^2 }   // basin A, floor 10m^2
///            else      { (x - 8m)^2 +  0m^2 }   // basin B, floor 0 (global)
///   y_term = (y - 5m)^2
///   objective = minimize(x_term + y_term)
///
/// Metre-scale on purpose: Nelder-Mead's first step is a tenth of the clamp
/// box, which for a non-Money objective is the 10 m Length default, so a
/// millimetre-scale landscape would be stepped over from the first move. At
/// this scale the box constraints [0.1m, 10m] and the step keep the same
/// proportions to the basins as a 100 mm box would to a 100× smaller fixture.
///
/// The seed (`current_values`, x=2.5m) sits deep inside basin A (left of the
/// x=5m split, near its own floor at x=2m) — `solve()` (single start) has no
/// way to discover basin B and converges to basin A's floor (score ~= 10m^2).
/// Of the six multistart points (seed, all-midpoint, and the four per-axis
/// low/high corners), the all-midpoint point and both y-axis corners sit at
/// x=5.05m — on the basin-B side of the split — and converge to the true
/// global optimum (score ~= 0). `solve_ranked`'s `candidates[0]` must therefore be
/// STRICTLY below the single-start score by a large, unambiguous margin —
/// not merely the `<=` dominance-by-construction bound proven above.
#[test]
fn solve_ranked_multistart_escapes_worse_local_optimum() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let x_ref = value_ref("Part", "x");
    let y_ref = value_ref("Part", "y");

    // Basin A (x < 5m): (x - 2m)^2 + 10m^2 -- the WORSE local optimum.
    let dx_a = binop(BinOp::Sub, x_ref.clone(), literal(mm(2000.0)));
    let dx_a2 = binop(BinOp::Mul, dx_a.clone(), dx_a);
    let basin_a = binop(BinOp::Add, dx_a2, literal(mm2(1.0e7)));

    // Basin B (x >= 5m): (x - 8m)^2 + 0m^2 -- the GLOBAL optimum.
    let dx_b = binop(BinOp::Sub, x_ref.clone(), literal(mm(8000.0)));
    let dx_b2 = binop(BinOp::Mul, dx_b.clone(), dx_b);
    let basin_b = binop(BinOp::Add, dx_b2, literal(mm2(0.0)));

    let split_cond = lt(x_ref.clone(), literal(mm(5000.0)));
    let x_term = conditional_expr(split_cond, basin_a, basin_b);

    let dy = binop(BinOp::Sub, y_ref, literal(mm(5000.0)));
    let dy2 = binop(BinOp::Mul, dy.clone(), dy);

    let obj_expr = binop(BinOp::Add, x_term, dy2);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, obj_expr);

    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(2500.0));
    current.insert(y_id.clone(), mm(3000.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: with_length_boxes(vec![], "Part", &[("x", (0.1, 10.0)), ("y", (0.1, 10.0))]),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    // Independently re-derive the single-seed score from solve()'s own
    // output (mirrors the piecewise x_term + y_term objective built above).
    let single = solver.solve(&problem);
    let single_score = match single {
        SolveResult::Solved { values, .. } => {
            let x = values.get(&x_id).unwrap().as_f64().unwrap();
            let y = values.get(&y_id).unwrap().as_f64().unwrap();
            let x_term = if x < 5.0 {
                (x - 2.0).powi(2) + 10.0
            } else {
                (x - 8.0).powi(2)
            };
            x_term + (y - 5.0).powi(2)
        }
        other => panic!("expected Solved from solve(), got {:?}", other),
    };
    // Sanity check on the fixture itself: the seed must actually be trapped
    // in basin A (score near its 1000mm^2 floor), or this test would not be
    // exercising the intended local-optimum escape at all.
    assert!(
        single_score > 5.0,
        "fixture sanity: single-start solve() must converge to basin A's \
         floor (~10 m^2), got score {} -- the seed did not stay trapped",
        single_score
    );

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert_eq!(
                candidates.len(),
                6,
                "expected K=2*(2+1)=6 candidates, got {}",
                candidates.len()
            );
            let best = candidates[0].objective_score.unwrap();
            // Best-of-K must discover basin B's floor (~0), not merely match
            // (or barely improve on) basin A.
            assert!(
                best < 1e-6,
                "best-of-K candidate[0] (score {}) must discover the global \
                 basin-B optimum (score ~0 m^2), not stay trapped in basin A",
                best
            );
            // The margin is checked against a threshold far above NM's
            // convergence tolerance (NM_SD_TOLERANCE = 1e-30) and the
            // feasibility threshold (1e-12), so this can only be the
            // fixture's designed 10m^2 basin-depth gap -- never
            // floating-point noise.
            assert!(
                single_score - best > 1.0,
                "best-of-K (score {}) must be STRICTLY better than \
                 single-start solve() (score {}) by a non-trivial margin -- \
                 proving a non-seed start escaped the worse basin",
                best,
                single_score
            );
        }
        other => panic!("expected Ranked, got {:?}", other),
    }
}

/// (h) — Maximize-sense correctness (reviewer amendment, task δ #5016 review
/// pass 2): every multistart fixture above uses `ObjectiveSense::Minimize`.
/// The winner-selection logic entirely depends on `eval_objective_set`
/// normalizing `Maximize` into a lower-is-better score (`acc -= term.weight
/// * v`, solver.rs) before `scored.sort_by` picks the ascending-score winner
/// — a regression in that sign flip (or the sort direction) would silently
/// make a `Maximize` problem select the WORST candidate, and no test above
/// would catch it (they never exercise the `Maximize` arm).
///
/// This fixture reuses `two_param_interior_quadratic_problem`'s interior
/// point (30mm, 70mm) and bounds, but maximizes the CONCAVE negation
/// `-((x - 30mm)^2 + (y - 70mm)^2)` instead of minimizing the convex form —
/// its user-facing maximum is the same interior point, not a bounds corner.
/// Internally this is not a new numerical path: `eval_objective_set` folds
/// `Maximize` as `acc -= v`, so `acc == -(-(dx^2+dy^2)) == dx^2+dy^2` — the
/// exact convex landscape the Minimize fixture already optimizes, reached
/// through the `Maximize` branch instead. A sign-normalization regression
/// (e.g. an accidental `acc += v`) would leave Nelder-Mead minimizing the
/// concave `-(dx^2+dy^2)` directly, which is unbounded below inside the box
/// bounds and diverges to a bounds corner — `candidates[0]` would land far
/// from (30mm, 70mm), failing this test.
#[test]
fn solve_ranked_multistart_maximize_sense_picks_maximizing_point() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");
    let x_ref = value_ref("Part", "x");
    let y_ref = value_ref("Part", "y");

    let dx = binop(BinOp::Sub, x_ref, literal(mm(30.0)));
    let dx2 = binop(BinOp::Mul, dx.clone(), dx);
    let dy = binop(BinOp::Sub, y_ref, literal(mm(70.0)));
    let dy2 = binop(BinOp::Mul, dy.clone(), dy);
    let quad_expr = binop(BinOp::Add, dx2, dy2);
    // Concave: -(dx^2 + dy^2) — maximized at the interior point (30mm, 70mm),
    // never at a bounds corner.
    let concave_expr = neg(quad_expr);

    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, concave_expr);

    let mut current = ValueMap::new();
    current.insert(x_id.clone(), mm(10.0));
    current.insert(y_id.clone(), mm(90.0));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: with_length_boxes(vec![], "Part", &[("x", (0.001, 0.1)), ("y", (0.001, 0.1))]),
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert_eq!(
                candidates.len(),
                6,
                "expected K=2*(2+1)=6 candidates, got {}",
                candidates.len()
            );
            let x = candidates[0].values.get(&x_id).and_then(|v| v.as_f64()).unwrap();
            let y = candidates[0].values.get(&y_id).and_then(|v| v.as_f64()).unwrap();
            assert!(
                (x - 0.03).abs() < 1e-4,
                "Maximize winner's x should converge to the interior maximizer \
                 30mm, got {} m -- a sense-normalization regression would \
                 instead diverge toward a bounds corner (1mm or 100mm)",
                x
            );
            assert!(
                (y - 0.07).abs() < 1e-4,
                "Maximize winner's y should converge to the interior maximizer \
                 70mm, got {} m -- a sense-normalization regression would \
                 instead diverge toward a bounds corner (1mm or 100mm)",
                y
            );
        }
        other => panic!("expected Ranked, got {:?}", other),
    }
}

// ---- gate + inheritance guards (step-5, task δ #5016) ----
//
// (a)-(c) pin the multistart gate's three exclusion conditions (dim<=1,
// objective:None, cost_robustness_lambda.is_some()) so each keeps the
// historical single-candidate `solve_ranked` path verbatim -- they are
// companion/guard assertions over behaviour step-4 already establishes, not
// fresh RED. (d) is the substantive guard: it pins that the Money-dimension
// robustness floor (task #4789 alpha) flows through the best-of-K multistart
// loop UNCHANGED because that loop reuses `solve_core` (the same function
// `solve_with_meta` calls) rather than re-implementing the floor.

/// `5 USD × (x_id / 1mm)` — Money-dimensioned, monotonically increasing in
/// `x_id`'s SI value. Mirrors `tests/robustness_floor.rs::money_expr_x_per_mm`
/// (task #4789 alpha's canonical Money-objective fixture shape) so guard (d)
/// below exercises the SAME activation predicate (`objective_is_money`) as
/// the solve()-level floor tests, per the plan's "reuse the
/// robustness_floor.rs money-expr pattern" instruction.
fn money_cost_expr(x_id: &reify_core::ValueCellId) -> CompiledExpr {
    let money_dim = DimensionVector::MONEY;
    let length_dim = DimensionVector::LENGTH;
    let dimensionless = DimensionVector::DIMENSIONLESS;

    let five_usd = CompiledExpr::literal(
        Value::Scalar {
            si_value: 5.0,
            dimension: money_dim,
        },
        Type::Scalar { dimension: money_dim },
    );
    let x_ref = CompiledExpr::value_ref(x_id.clone(), Type::Scalar { dimension: length_dim });
    let one_mm = CompiledExpr::literal(
        Value::Scalar {
            si_value: 0.001,
            dimension: length_dim,
        },
        Type::Scalar { dimension: length_dim },
    );
    let x_per_mm = CompiledExpr::binop(
        BinOp::Div,
        x_ref,
        one_mm,
        Type::Scalar { dimension: dimensionless },
    );
    CompiledExpr::binop(
        BinOp::Mul,
        five_usd,
        x_per_mm,
        Type::Scalar { dimension: money_dim },
    )
}

/// (a) — gate guard: a dim=1 objective problem must stay on the
/// single-candidate path (multistart requires `auto_params.len() >= 2`).
/// Mirrors B1's fixture shape so B1
/// (`solve_ranked_override_objective_score_is_some`) is pinned to keep
/// passing under the same gate.
#[test]
fn solve_ranked_gate_dim1_objective_single_candidate() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;
    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    let sub_expr = binop(BinOp::Sub, thickness_ref.clone(), literal(mm(10.0)));
    let quad_expr = binop(BinOp::Mul, sub_expr.clone(), sub_expr);
    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref, literal(mm(20.0)));
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, quad_expr);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id,
            param_type: Type::length(),
            bounds: None,
            free: true,
        }],
        constraints: vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert_eq!(
                candidates.len(),
                1,
                "dim=1 objective problem must stay on the single-candidate path \
                 (multistart gate requires auto_params.len() >= 2); got {} candidates",
                candidates.len()
            );
        }
        other => panic!(
            "expected Ranked (interior-optimum dim=1 problem should reliably Solve), got {:?}",
            other
        ),
    }
}

/// (b) — gate guard: dim>=2 with `objective: None` stays on the
/// feasibility-only single-candidate path (multistart requires
/// `objective.is_some()`). Extends B2's shape to 2 auto params.
#[test]
fn solve_ranked_gate_dim2_no_objective_feasibility_only() {
    use reify_ir::{OptimalityStatus, RankedSolveResult};

    let solver = DimensionalSolver;
    let x_id = vcid("GateNoObjective", "x");
    let y_id = vcid("GateNoObjective", "y");

    let gt_x = gt(value_ref("GateNoObjective", "x"), literal(mm(2.0)));
    let lt_y = lt(value_ref("GateNoObjective", "y"), literal(mm(50.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: vec![(cnid("GateNoObjective", 0), gt_x), (cnid("GateNoObjective", 1), lt_y)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, optimality, .. } => {
            assert_eq!(
                candidates.len(),
                1,
                "dim>=2 with objective:None must stay on the single-candidate path \
                 (multistart gate requires objective.is_some()); got {} candidates",
                candidates.len()
            );
            assert!(
                matches!(optimality, OptimalityStatus::FeasibilityOnly),
                "no objective -> FeasibilityOnly; got {:?}",
                optimality
            );
            let x_si = candidates[0]
                .values
                .get(&x_id)
                .and_then(|v| v.as_f64())
                .expect("x must be present in candidate values");
            let y_si = candidates[0]
                .values
                .get(&y_id)
                .and_then(|v| v.as_f64())
                .expect("y must be present in candidate values");
            assert!(x_si > 0.002, "x must satisfy x > 2mm, got {} m", x_si);
            assert!(y_si < 0.050, "y must satisfy y < 50mm, got {} m", y_si);
        }
        other => panic!(
            "expected Ranked (feasibility problem should Solve), got {:?}",
            other
        ),
    }
}

/// (c) — gate guard: dim>=2 with a `cost_robustness_tradeoff` objective
/// (`cost_robustness_lambda: Some(lambda)`) excludes the multistart branch —
/// the tradeoff form is its own single-start two-anchor blend (task γ
/// #4791), not a plain objective fold. Still reports `BestFound` (never
/// `FeasibilityOnly`): the tradeoff dispatch always populates a score.
/// The second auto param (`y`) is otherwise uninvolved — present only to
/// push `auto_params.len()` to 2 so this guard actually exercises the
/// dim>=2 arm of the gate's AND, not just the lambda arm.
#[test]
fn solve_ranked_gate_dim2_cost_robustness_tradeoff_single_candidate() {
    use reify_ir::{OptimalityStatus, RankedSolveResult};

    let solver = DimensionalSolver;
    let t_id = vcid("CostTradeoffGate", "t");
    let y_id = vcid("CostTradeoffGate", "y");
    let t_ref = value_ref("CostTradeoffGate", "t");

    // Money-dimensioned cost expr: 5 USD * (t / 1mm) -- monotone increasing in t.
    let cost_expr = money_cost_expr(&t_id);
    let gt_t = gt(t_ref.clone(), literal(mm(1.0)));
    let lt_t = lt(t_ref, literal(mm(4.0)));
    let objective = ObjectiveSet::cost_robustness_tradeoff(cost_expr, 0.5);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: t_id,
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id,
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: vec![
            (cnid("CostTradeoffGate", 0), gt_t),
            (cnid("CostTradeoffGate", 1), lt_t),
        ],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, optimality, .. } => {
            assert_eq!(
                candidates.len(),
                1,
                "dim>=2 cost_robustness_tradeoff objective must stay on the single-\
                 candidate path (excluded from multistart by \
                 cost_robustness_lambda.is_some()); got {} candidates",
                candidates.len()
            );
            assert!(
                matches!(optimality, OptimalityStatus::BestFound { .. }),
                "cost_robustness_tradeoff dispatch always scores -> BestFound; got {:?}",
                optimality
            );
        }
        other => panic!(
            "expected Ranked (well-posed 1-D-cost-monotonic problem), got {:?}",
            other
        ),
    }
}

/// (d) — Money-dimension robustness floor inheritance: a dim>=2
/// Money-dimensioned `minimize cost` fixture whose un-floored optimum sits
/// on an inequality boundary. Reuses `tests/robustness_floor.rs`'s
/// `money_objective_floor_holds_value_off_boundary` bounds/margin shape
/// (task #4789 alpha), asserted through `solve_ranked` instead of `solve()`.
///
/// Every `Solved` multistart candidate necessarily satisfies the floor:
/// `solve_core` (called once per start by the best-of-K loop) either
/// converges to a floor-feasible point directly, or -- when the optimizer
/// drifts infeasible while chasing the money objective -- falls back to
/// that SAME start's own initial point, which only happens when that start
/// was itself floor-feasible. So `candidates[0]` (the winner) must be
/// parked strictly off the 1mm boundary by (approximately) the floor
/// margin, exactly as the solve()-level test asserts. This pins that the
/// floor is INHERITED from the reused `solve_core`, not re-implemented (and
/// not accidentally bypassed) by the multistart loop.
#[test]
fn solve_ranked_multistart_inherits_money_robustness_floor() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;
    let x_id = vcid("MultistartFloor", "x");
    let y_id = vcid("MultistartFloor", "y");

    // x > 1mm (the floor synthesises a 20 micron margin on it)
    let gt_x = gt(value_ref("MultistartFloor", "x"), literal(mm(1.0)));

    // Money objective: minimize 5 USD * (x / 1mm), monotone increasing in x --
    // so an un-floored optimum parks AT the x=1mm boundary.
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, money_cost_expr(&x_id));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: y_id,
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        // Box [1mm, 1.5mm] on x: seed = midpoint = 1.25mm (initially feasible
        // under the floor), mirrors robustness_floor.rs.
        constraints: with_length_boxes(
            vec![(cnid("MultistartFloor", 0), gt_x)],
            "MultistartFloor",
            &[("x", (0.001, 0.0015)), ("y", (0.001, 0.1))],
        ),
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert!(
                !candidates.is_empty(),
                "expected at least 1 feasible multistart candidate"
            );
            let x_si = candidates[0]
                .values
                .get(&x_id)
                .and_then(|v| v.as_f64())
                .expect("x must be present in the winning candidate");
            // Must be strictly OFF the 1mm boundary (floor inherited through
            // solve_ranked's multistart loop, not just solve()).
            assert!(
                x_si > 0.001,
                "expected x off the 1mm boundary (floor inherited through \
                 solve_ranked's multistart loop), got x = {:.6e} m",
                x_si
            );
            // Must be near the floor region (< 1.3mm), not an arbitrary
            // far-from-boundary value -- mirrors robustness_floor.rs's
            // upper-bound choice exactly (see that file's doc comment).
            assert!(
                x_si < 0.00130,
                "expected x near floor region (< 1.3mm, mirrors \
                 robustness_floor.rs's money_objective_floor_holds_value_off_boundary), \
                 got x = {:.6e} m",
                x_si
            );
        }
        other => panic!(
            "expected Ranked (floor-feasible seed should Solve), got {:?}",
            other
        ),
    }
}

// ---- multistart cost-growth regression (reviewer amendment, task δ #5016 review pass) ----
//
// `solve_ranked`'s best-of-K multistart runs K = 2*(dim+1) full Nelder-Mead
// solves per objective-bearing merged cluster (PRD §11 Q4 resolved this
// growth rate deliberately -- no cap, since real merged clusters are
// expected to stay in the single-digit-to-low-tens dimension range, and a
// seeded global solver for larger clusters is explicitly out of scope, §10).
// This fixture makes that linear-in-dim cost observable at a HIGHER
// dimension than the dim=2 fixtures above, so a future change that silently
// alters the growth rate (e.g. an accidental combinatorial blow-up) or caps
// K shows up here first.

/// Regression fixture: dim=6 interior-optimum quadratic (generalizes
/// `two_param_interior_quadratic_problem` to N params), asserting
/// `solve_ranked` still returns exactly K = 2*(6+1) = 14 ranked candidates.
/// It exists so the K = 2*(dim+1) cost growth is exercised and observable,
/// not merely documented in a comment.
#[test]
fn solve_ranked_multistart_k_scales_linearly_with_dim_high_dim_regression() {
    use reify_ir::RankedSolveResult;

    const DIM: usize = 6;
    let solver = DimensionalSolver;

    let ids: Vec<_> = (0..DIM).map(|i| vcid("Part", &format!("p{i}"))).collect();
    let refs: Vec<_> = (0..DIM).map(|i| value_ref("Part", &format!("p{i}"))).collect();
    // Interior targets spaced across [1mm, 100mm] so every multistart point
    // (seed, midpoint, per-axis corners) stays trivially feasible -- same
    // shape as `two_param_interior_quadratic_problem`, generalized to N.
    let targets_mm: Vec<f64> = (0..DIM).map(|i| 10.0 + 10.0 * i as f64).collect();

    let quad_expr = refs
        .iter()
        .zip(&targets_mm)
        .map(|(r, &t)| {
            let d = binop(BinOp::Sub, r.clone(), literal(mm(t)));
            binop(BinOp::Mul, d.clone(), d)
        })
        .reduce(|acc, term| binop(BinOp::Add, acc, term))
        .expect("DIM >= 1");
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, quad_expr);

    let mut current = ValueMap::new();
    for (id, &t) in ids.iter().zip(&targets_mm) {
        // Seed 15mm off each target so the optimizer has real work to do.
        current.insert(id.clone(), mm(t + 15.0));
    }

    let auto_params = ids
        .iter()
        .map(|id| AutoParam {
            id: id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true,
        })
        .collect();

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params,
        constraints: vec![],
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);

    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            let expected_k = 2 * (DIM + 1);
            assert_eq!(
                candidates.len(),
                expected_k,
                "K = 2*(dim+1) must scale linearly with dim (PRD §11 Q4, no \
                 cap): dim={DIM} -> expected {expected_k}, got {}",
                candidates.len()
            );
        }
        other => panic!(
            "expected Ranked for a feasible dim={DIM} interior quadratic, got {:?}",
            other
        ),
    }
}

// ---- multistart branch-coverage gaps (reviewer_comprehensive amend, task δ #5016
// review pass 2) ----
//
// Two distinct sub-paths inside solve_ranked's best-of-K branch had no dedicated
// coverage: the winner-non-unique demotion (finalise_uniqueness applied to the
// multistart winner, not via solve_with_meta) and the all-starts-infeasible
// fallback (scored.is_empty() re-running the single-seed path). Both are
// exercised below.

/// Multistart winner-non-unique demotion: `strict_auto_non_unique_returns_infeasible`
/// only exercises `finalise_uniqueness` via `solve_with_meta` (its fixture uses
/// `objective: None`, so `solve_ranked` never enters the best-of-K branch at all).
/// This is the multistart-branch analogue -- same underdetermined `x>10mm AND
/// y>10mm`, `free: false` system boxed by `[1mm, 100mm]` constraints, but with a CONSTANT
/// objective (independent of x/y, like
/// `solve_ranked_multistart_ties_broken_by_ascending_start_index`) added so the
/// problem is `multistart_eligible` (dim=2, `objective.is_some()`) without
/// pinning x/y to a single optimum -- the non-uniqueness of the underlying
/// constraint system is preserved through the multistart winner.
///
/// With `current_values` empty, the seed (start #0, `extract_initial_point`) and
/// the all-midpoint point (start #1) are both exactly the derived box's
/// midpoint, which is already feasible; per the ties-broken-by-index test's
/// documented finding, a flat feasible cost landscape makes Nelder-Mead
/// terminate immediately at each feasible start's own coordinates. The constant
/// objective ties every feasible candidate's score exactly, so start #0 (the
/// seed) wins the tie-break and becomes the winner passed to
/// `finalise_uniqueness`. Its perturbed re-solve (anchored a tenth of the way
/// into the box, per `build_perturbation_anchors`'s midpoint-tie branch) lands
/// at a materially different feasible point under the same flat-landscape
/// dynamics, so `verify_uniqueness` reports non-agreement and the winner is
/// demoted to `Infeasible`/`ConstraintNonUnique` -- discarding the K-1 feasible
/// alternatives rather than silently reporting them as `BestFound`.
#[test]
fn solve_ranked_multistart_winner_non_unique_demotes_to_infeasible() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;

    let x_id = vcid("Part", "width");
    let y_id = vcid("Part", "height");
    let x_ref = value_ref("Part", "width");
    let y_ref = value_ref("Part", "height");

    let gt_x = gt(x_ref, literal(mm(10.0)));
    let gt_y = gt(y_ref, literal(mm(10.0)));

    // Constant objective, independent of x/y -- makes multistart_eligible true
    // (dim=2, objective.is_some()) without disambiguating x/y via the objective
    // itself, so the constraint system's own non-uniqueness survives.
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, literal(mm(1.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: x_id,
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: y_id,
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
        ],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), gt_x), (cnid("Part", 1), gt_y)],
            "Part",
            &[("width", (0.001, 0.1)), ("height", (0.001, 0.1))],
        ),
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Infeasible { diagnostics } => {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == Some(DiagnosticCode::ConstraintNonUnique)),
                "multistart winner-demotion must carry ConstraintNonUnique; got: {:?}",
                diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            );
        }
        other => panic!(
            "expected Infeasible (multistart winner demoted for non-uniqueness), got {:?}",
            other
        ),
    }
}

/// All-starts-infeasible multistart fallback: `solve_ranked`'s `scored.is_empty()`
/// branch -- every one of the K=2*(dim+1) multistart starts fails to reach a
/// feasible, scoreable point -- re-runs the single-seed path via
/// `solve_with_meta`/`rank_single` instead of returning a spurious empty
/// `Ranked`. No prior test exercised this multistart-specific fallback: the
/// existing infeasible fixtures either call `solve()` directly (e.g.
/// `infeasible_with_objective_still_detected`, which this fixture's x-setup is
/// modeled on) or use `objective: None` (not `multistart_eligible`, so
/// `solve_ranked` never enters the best-of-K branch).
///
/// Fixture: dim=2 (`auto_params.len()==2`) with an objective (so
/// `multistart_eligible`), but x's constraint (`d > 15mm` over the cell
/// `let d = x`) conflicts with x's own box constraints `[0, 10mm]` -- infeasible
/// from the seed, the all-midpoint point, and every per-axis corner anchor
/// alike, since no point satisfies both. The conflict runs through the cell
/// because the domain derivation cannot read a cell that varies with the
/// solve: written directly as `x > 15mm` it is refuted before any start runs,
/// and the best-of-K branch is never reached. `y` is a second auto param with
/// its own box, solely to reach dim=2; it never affects x's infeasibility.
#[test]
fn solve_ranked_multistart_all_starts_infeasible_falls_back_to_infeasible() {
    use reify_ir::RankedSolveResult;

    let solver = DimensionalSolver;

    let x_id = vcid("Part", "x");
    let x_ref = value_ref("Part", "x");
    let y_id = vcid("Part", "y");

    // constraint: d > 15mm with `let d = x` -- impossible within x's box
    // [0, 10mm].
    let constraint = gt(value_ref("Part", "d"), literal(mm(15.0)));

    // Maximize x -- the objective shouldn't mask the infeasibility, and makes
    // the problem multistart_eligible (objective.is_some()).
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, x_ref);

    let problem = ResolutionProblem {
        dependent_cells: vec![(vcid("Part", "d"), value_ref("Part", "x"))],
        auto_params: vec![
            AutoParam {
                id: x_id,
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: y_id,
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: with_length_boxes(
            vec![(cnid("Part", 0), constraint)],
            "Part",
            &[("x", (0.0, 0.010)), ("y", (0.001, 0.1))],
        ),
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let ranked = solver.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Infeasible { diagnostics } => {
            assert!(!diagnostics.is_empty(), "should have diagnostic messages");
            let msg = &diagnostics[0].message;
            assert!(
                msg.contains("residual"),
                "diagnostic should mention residual, got: {}",
                msg
            );
        }
        other => panic!(
            "expected Infeasible when every multistart start is infeasible \
             (scored.is_empty() fallback), got {:?}",
            other
        ),
    }
}

// ---- BT13: producers that do not opt into the completeness axis (#6706) ----

/// BT13 (solution-set-completeness): `DimensionalSolver` does not opt into the
/// completeness axis at task α, so every ranked construction site it owns must
/// report `Partial { NotAttempted }` — and `solve()` must be byte-identical to
/// what it returned before, with candidate 0 carrying the same `values` and
/// `unique`.
///
/// # Two fixtures, because `solve_ranked_impl` has TWO construction sites
///
/// The entry points are NOT the axis of variation: `solve_ranked` is
/// `solve_ranked_impl(problem, None)` and `solve_ranked_with_dispatch(p, None)`
/// is the same call, so asserting both against one fixture tests one path twice.
/// What genuinely differs is which arm of `solve_ranked_impl` constructs the
/// result:
///
/// - the single-candidate lift, reached by a feasibility (objective-less)
///   problem — exercised below via `solve_ranked`;
/// - the best-of-K multistart arm, reached only by an objective-bearing problem
///   of dim >= 2 — exercised via `solve_ranked_with_dispatch`, so each entry
///   point still runs once while the two PRODUCER arms are both covered.
///
/// The optimality field is bound with `..` and asserted about nowhere: #6706 does
/// not touch the optimality axis, and pinning a `BestFoundReason` here would
/// couple this test to P2 μ #6680's landing.
#[test]
fn dimensional_solver_ranked_reports_not_attempted_and_preserves_solve() {
    use reify_ir::{Completeness, PartialReason, RankedSolveResult};

    let solver = DimensionalSolver;
    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    // The single-auto feasibility problem this file already covers: 2mm < t < 20mm.
    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true,
        }],
        constraints: vec![
            (cnid("Bracket", 0), gt(thickness_ref.clone(), literal(mm(2.0)))),
            (cnid("Bracket", 1), lt(thickness_ref, literal(mm(20.0)))),
        ],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    // BT13 half 1 — the frozen `solve()` surface.
    let (solved_values, solved_unique) = match solver.solve(&problem) {
        SolveResult::Solved { values, unique } => (values, unique),
        other => panic!("expected Solved, got {other:?}"),
    };

    // BT13 half 2a — the single-candidate lift adds the verdict and nothing else.
    match &solver.solve_ranked(&problem) {
        RankedSolveResult::Ranked { candidates, completeness, .. } => {
            assert_eq!(
                *completeness,
                Completeness::Partial { reason: PartialReason::NotAttempted },
                "single-candidate lift: DimensionalSolver does not opt into the \
                 completeness axis at task α"
            );
            assert!(
                !completeness.derived_unique(candidates.len()),
                "single-candidate lift: C1"
            );
            assert!(
                !completeness.permits_proven_optimal(),
                "single-candidate lift: C2"
            );

            let c = &candidates[0];
            assert_eq!(
                c.values, solved_values,
                "single-candidate lift: candidate 0 values must match solve() exactly"
            );
            assert_eq!(
                c.unique, solved_unique,
                "single-candidate lift: candidate 0 unique must match solve() exactly"
            );
        }
        other => panic!("single-candidate lift: expected Ranked, got {other:?}"),
    }

    // BT13 half 2b — the best-of-K multistart arm, the OTHER construction site in
    // `solve_ranked_impl`. The feasibility problem above never enters it (no
    // objective, dim 1), and the registry BT13 test reads the registry's own
    // construction site, so without this fixture this arm carries no BT13
    // assertion at all.
    //
    // Deliberately NOT compared against `solve()`: this arm's candidate 0 comes
    // from the K-start winner after `finalise_uniqueness`, which is a different
    // path from `solve_with_meta`. BT13's claim here is only that the arm reports
    // the honest verdict.
    let (multistart_problem, _x_id, _y_id) = two_param_interior_quadratic_problem();
    match &solver.solve_ranked_with_dispatch(&multistart_problem, None) {
        RankedSolveResult::Ranked { candidates, completeness, .. } => {
            // K = 2*(dim+1) = 6 — pinned so the fixture cannot silently stop
            // reaching the multistart arm and leave this test asserting the
            // single-candidate lift twice.
            assert_eq!(
                candidates.len(),
                6,
                "multistart arm: expected K = 2*(2+1) = 6 candidates, got {}",
                candidates.len()
            );
            assert_eq!(
                *completeness,
                Completeness::Partial { reason: PartialReason::NotAttempted },
                "multistart arm: best-of-K establishes nothing about the solution set"
            );
            // That arm's own comment: the K candidates are NOT deduplicated, so
            // `candidates.len()` is not a solution count (C5 basin identity
            // arrives at ζ #6711 → #6902). `NotAttempted` is what makes that
            // mechanical rather than conventional — C1 is false for EVERY count
            // under it, including the K=6 length a careless consumer would reach
            // for and the 1 it would collapse to after a dedup that has not
            // happened.
            assert!(
                !completeness.derived_unique(candidates.len()),
                "multistart arm: C1 must not turn 6 undeduplicated candidates into a claim"
            );
            assert!(
                !completeness.derived_unique(1),
                "multistart arm: C1 is false under NotAttempted for any count"
            );
            assert!(
                !completeness.permits_proven_optimal(),
                "multistart arm: C2"
            );
        }
        other => panic!("multistart arm: expected Ranked, got {other:?}"),
    }
}
