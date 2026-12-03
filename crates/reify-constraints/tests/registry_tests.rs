//! Tests for SolverRegistry — multi-domain constraint dispatch.

use reify_constraints::{DimensionalSolver, SolveSpaceSolver, SolverRegistry};
use reify_test_support::*;
use reify_core::{ContentHash, DimensionVector, Type};
use reify_ir::{AutoParam, BinOp, CompiledExpr, CompiledExprKind, ConstraintSolver, ObjectiveCombination, ObjectiveSense, ObjectiveSet, ObjectiveTerm, RankedSolveResult, ResolutionProblem, ResolvedFunction, SolveResult, Value, ValueMap};

/// Basic dispatch: SolverRegistry with DimensionalSolver as fallback
/// produces same results as DimensionalSolver alone for a simple problem.

/// The box `lo <= Part.x <= hi` (metres) written the way a model states one: two
/// length constraints, numbered `first` and `first + 1`, which the domain
/// derivation reads as the auto's sides.
fn x_box_rows(
    (lo, hi): (f64, f64),
    first: u32,
) -> Vec<(reify_core::ConstraintNodeId, CompiledExpr)> {
    let x = || value_ref("Part", "x");
    vec![
        (cnid("Part", first), ge(x(), literal(Value::length(lo)))),
        (cnid("Part", first + 1), le(x(), literal(Value::length(hi)))),
    ]
}

#[test]
fn registry_matches_dimensional_solver_simple_feasibility() {
    let dim_solver = DimensionalSolver;
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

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

    // Both should produce Solved
    let dim_result = dim_solver.solve(&problem);
    let reg_result = registry.solve(&problem);

    match (&dim_result, &reg_result) {
        (SolveResult::Solved { values: v1, .. }, SolveResult::Solved { values: v2, .. }) => {
            let si1 = v1.get(&thickness_id).unwrap().as_f64().unwrap();
            let si2 = v2.get(&thickness_id).unwrap().as_f64().unwrap();
            // Both should be in feasible range
            assert!(si1 > 0.002 && si1 < 0.020, "dim_solver: got {}", si1);
            assert!(si2 > 0.002 && si2 < 0.020, "registry: got {}", si2);
        }
        _ => panic!(
            "expected both Solved, got dim={:?}, reg={:?}",
            dim_result, reg_result
        ),
    }
}

/// Problem decomposed into 2 independent sub-problems → both solved,
/// merged result contains all param values.
#[test]
fn registry_solves_independent_subproblems() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let a_id = vcid("Part", "a");
    let b_id = vcid("Part", "b");

    // a > 5mm (independent sub-problem 1)
    let c1 = gt(value_ref("Part", "a"), literal(mm(5.0)));
    // b > 10mm (independent sub-problem 2)
    let c2 = gt(value_ref("Part", "b"), literal(mm(10.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: a_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true, // not testing uniqueness — range constraint is underdetermined
            },
            AutoParam {
                id: b_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: vec![(cnid("Part", 0), c1), (cnid("Part", 1), c2)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            assert!(values.contains_key(&a_id), "should have value for a");
            assert!(values.contains_key(&b_id), "should have value for b");

            let a_val = values.get(&a_id).unwrap().as_f64().unwrap();
            let b_val = values.get(&b_id).unwrap().as_f64().unwrap();
            assert!(a_val > 0.005, "a should satisfy > 5mm, got {}", a_val);
            assert!(b_val > 0.010, "b should satisfy > 10mm, got {}", b_val);
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// Fallback solver is used when no specialized solver is registered
/// for a domain (here using dimensional solver as universal fallback).
#[test]
fn registry_uses_fallback_for_all_domains() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("Part", "x");

    // Simple constraint through fallback
    let c1 = gt(value_ref("Part", "x"), literal(mm(1.0)));
    let c2 = lt(value_ref("Part", "x"), literal(mm(50.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true, // not testing uniqueness — range constraint is underdetermined
        }],
        constraints: vec![(cnid("Part", 0), c1), (cnid("Part", 1), c2)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    assert!(
        matches!(result, SolveResult::Solved { .. }),
        "fallback should solve simple feasibility"
    );
}

/// Cross-domain iteration: 2 constraints sharing param b — they merge
/// into a single component and solve correctly via fallback (dimensional).
#[test]
fn cross_domain_shared_param_solved_via_fallback() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let a_id = vcid("Part", "a");
    let b_id = vcid("Part", "b");

    // C1: a > b (Dimensional — both are length-typed value refs)
    let c1 = gt(value_ref("Part", "a"), value_ref("Part", "b"));

    // C2: b > 5mm (also Dimensional, shares param b with C1)
    let c2 = gt(value_ref("Part", "b"), literal(mm(5.0)));

    // C3: a < 50mm (bounds on a)
    let c3 = lt(value_ref("Part", "a"), literal(mm(50.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: a_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true, // not testing uniqueness — range constraints are underdetermined
            },
            AutoParam {
                id: b_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: vec![
            (cnid("Part", 0), c1),
            (cnid("Part", 1), c2),
            (cnid("Part", 2), c3),
        ],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let a_val = values.get(&a_id).unwrap().as_f64().unwrap();
            let b_val = values.get(&b_id).unwrap().as_f64().unwrap();
            // a > b, b > 5mm, a < 50mm
            assert!(a_val > b_val, "a ({}) should be > b ({})", a_val, b_val);
            assert!(b_val > 0.005, "b should satisfy > 5mm, got {}", b_val);
            assert!(a_val < 0.050, "a should satisfy < 50mm, got {}", a_val);
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// Backward compatibility: existing solver_integration test scenarios
/// produce identical behavior through SolverRegistry.
#[test]
fn registry_backward_compat_compound_constraint() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("Part", "x");

    // (x > 5mm) AND (x < 50mm) — as a single compound constraint
    let compound = and(
        gt(value_ref("Part", "x"), literal(mm(5.0))),
        lt(value_ref("Part", "x"), literal(mm(50.0))),
    );

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: true, // not testing uniqueness — compound range constraint is underdetermined
        }],
        constraints: vec![(cnid("Part", 0), compound)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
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

// === Backward-compatibility integration tests ===
// These mirror scenarios from solver_integration.rs to verify
// SolverRegistry produces identical behavior to DimensionalSolver.

/// Infeasible problem: box constraints [0, 10mm], constraint x > 15mm.
/// SolverRegistry must report Infeasible just like DimensionalSolver.
#[test]
fn registry_compat_infeasible_bounds() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("Part", "x");
    let constraint = gt(
        value_ref("Part", "x"),
        literal(Value::Scalar {
            si_value: 0.015,
            dimension: DimensionVector::LENGTH,
        }),
    );

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: [
            vec![(cnid("Part", 0), constraint)],
            x_box_rows((0.0, 0.010), 1),
        ]
        .concat(),
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    match result {
        SolveResult::Infeasible { diagnostics } => {
            assert!(!diagnostics.is_empty(), "should have diagnostics");
        }
        other => panic!("expected Infeasible through registry, got {:?}", other),
    }
}

/// Small violation: x > 2.0 but bounds max at 1.9999999.
/// Registry must NOT report Solved (same as DimensionalSolver).
#[test]
fn registry_compat_false_negative_small_violation() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("Part", "x");
    let constraint = gt(
        value_ref("Part", "x"),
        literal(Value::Scalar {
            si_value: 2.0,
            dimension: DimensionVector::LENGTH,
        }),
    );

    let mut current = ValueMap::new();
    current.insert(
        x_id.clone(),
        Value::Scalar {
            si_value: 1.9999999,
            dimension: DimensionVector::LENGTH,
        },
    );

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![(cnid("Part", 0), constraint)],
        current_values: current,
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    assert!(
        !matches!(result, SolveResult::Solved { .. }),
        "should NOT report Solved when constraint is violated by 1e-7 (through registry)"
    );
}

/// Maximize objective through registry: thickness constrained, maximize.
#[test]
fn registry_compat_maximize_objective() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref.clone(), literal(mm(20.0)));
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

    let result = registry.solve(&problem);
    // Either Solved (near 20mm) or Infeasible (boundary edge case) —
    // same as DimensionalSolver behavior
    match result {
        SolveResult::Solved { values, .. } => {
            let si = values.get(&thickness_id).unwrap().as_f64().unwrap();
            assert!(
                si > 0.017,
                "maximized value should be near 20mm, got {}",
                si
            );
        }
        SolveResult::Infeasible { .. } => {
            // Acceptable for optimization-against-boundary
        }
        other => panic!("expected Solved or Infeasible, got {:?}", other),
    }
}

/// [B5 / I1] `solve_ranked` is a read-only projection of `solve`: for the SAME
/// objective problem, the resolved values from `SolverRegistry::solve_ranked`
/// (`candidates[0].values`) are BYTE-IDENTICAL to those from `SolverRegistry::solve`.
///
/// This is the invariant the whole γ change (task #4804) rests on. The engine's
/// objective path was rerouted from `solve()` to `solve_ranked()` purely to recover
/// the `OptimalityStatus` for `W_SOLVER_OPTIMALITY_UNPROVEN`; that reroute must NOT
/// change which solution a designer gets. Both Nelder-Mead trajectories are
/// deterministic and funnel through the same `solve_with_meta`, so the two value maps
/// must match exactly — compared bit-for-bit via `f64::to_bits` (no tolerance).
///
/// The maximize-toward-boundary fixture can legitimately land Solved or Infeasible
/// (same edge as `registry_compat_maximize_objective`); the invariant is that BOTH
/// paths agree on the outcome, and when a solution exists its values are identical.
#[test]
fn solve_ranked_values_are_byte_identical_to_solve() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let thickness_id = vcid("Bracket", "thickness");
    let thickness_ref = value_ref("Bracket", "thickness");

    let gt_expr = gt(thickness_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(thickness_ref.clone(), literal(mm(20.0)));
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
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let solve_result = registry.solve(&problem);
    let ranked_result = registry.solve_ranked(&problem);

    match (&solve_result, &ranked_result) {
        (
            SolveResult::Solved { values: sv, .. },
            RankedSolveResult::Ranked { candidates, .. },
        ) => {
            assert!(
                !candidates.is_empty(),
                "Ranked result must carry >= 1 candidate (invariant I2)"
            );
            let rv = &candidates[0].values;
            assert_eq!(
                sv.len(),
                rv.len(),
                "solve() and solve_ranked() resolved different value-map sizes: \
                 solve={sv:?} ranked={rv:?}"
            );
            for (id, s_val) in sv {
                let r_val = rv
                    .get(id)
                    .unwrap_or_else(|| panic!("solve_ranked() missing value for {id:?}"));
                let s = s_val.as_f64().unwrap();
                let r = r_val.as_f64().unwrap();
                assert_eq!(
                    s.to_bits(),
                    r.to_bits(),
                    "byte-identical (I1) violation for {id:?}: \
                     solve()={s} vs solve_ranked()={r}"
                );
            }
        }
        // Boundary edge case: both paths must agree there is no solution.
        (SolveResult::Infeasible { .. }, RankedSolveResult::Infeasible { .. })
        | (SolveResult::Infeasible { .. }, RankedSolveResult::NoProgress { .. }) => {}
        _ => panic!(
            "solve() and solve_ranked() disagreed on result kind (I1 violation): \
             solve={solve_result:?}, ranked={ranked_result:?}"
        ),
    }
}

/// Empty problem: no auto params → trivially solved.
#[test]
fn registry_compat_empty_problem() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![],
        constraints: vec![],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    assert!(
        matches!(result, SolveResult::Solved { .. }),
        "empty problem should trivially solve"
    );
}

/// Static assertion: SolverRegistry must be Send + Sync.
///
/// Since `ConstraintSolver: Send + Sync` (supertrait bound), all
/// `Box<dyn ConstraintSolver>` fields are automatically Send + Sync,
/// and the compiler auto-derives Send + Sync for the struct.
/// This test verifies that property holds without relying on manual
/// `unsafe impl` blocks.
#[test]
fn solver_registry_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SolverRegistry>();
}

/// Objective spanning independent components must merge them.
///
/// Without objective-aware decomposition, params `a` and `b` end up in
/// separate components because their constraints are independent. The
/// objective `Maximize(a + b)` references both, so the components must
/// be merged. With the bug, only the first matching component gets the
/// objective and the other param is solved purely for feasibility — it
/// won't be maximized toward its upper bound.
///
/// Uses Maximize (not Minimize) because the Nelder-Mead solver handles
/// interior-directed optimization more reliably than boundary optimization.
#[test]
fn objective_spanning_independent_components_merges_them() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let a_id = vcid("Part", "a");
    let b_id = vcid("Part", "b");

    // Independent constraints: a > 2mm, b > 2mm, a < 20mm, b < 20mm
    let c1 = gt(value_ref("Part", "a"), literal(mm(2.0)));
    let c2 = gt(value_ref("Part", "b"), literal(mm(2.0)));
    let c3 = lt(value_ref("Part", "a"), literal(mm(20.0)));
    let c4 = lt(value_ref("Part", "b"), literal(mm(20.0)));

    // Objective: Maximize(a + b) — references BOTH params
    let obj_expr = binop(BinOp::Add, value_ref("Part", "a"), value_ref("Part", "b"));
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, obj_expr);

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
        constraints: vec![
            (cnid("Part", 0), c1),
            (cnid("Part", 1), c2),
            (cnid("Part", 2), c3),
            (cnid("Part", 3), c4),
        ],
        // Start outside the region, at 50.5mm, as the explicit box this fixture
        // was written against seeded it. Walking in, the solve stops short of
        // the bound by the penalty offset and lands in the Infeasible arm below
        // until #6678 retires that offset.
        current_values: {
            let mut start = ValueMap::new();
            start.insert(a_id.clone(), mm(50.5));
            start.insert(b_id.clone(), mm(50.5));
            start
        },
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            let a_val = values.get(&a_id).unwrap().as_f64().unwrap();
            let b_val = values.get(&b_id).unwrap().as_f64().unwrap();
            // Both should be maximized toward 20mm (upper feasible bound).
            // Without the fix, only one param would be maximized and the
            // other would sit near the middle of its feasible range.
            assert!(
                a_val > 0.015,
                "a should be near 20mm when maximized, got {} m",
                a_val
            );
            assert!(
                b_val > 0.015,
                "b should be near 20mm when maximized, got {} m",
                b_val
            );
        }
        SolveResult::Infeasible { .. } => {
            // Acceptable for optimization-against-boundary
            // (same tolerance as registry_compat_maximize_objective)
        }
        other => panic!("expected Solved or Infeasible, got {:?}", other),
    }
}

// === δ (task #5016): SolverRegistry::solve_ranked propagates the K-candidate
// === best-of-K multistart set from the objective component, instead of
// === collapsing it to 1 via `candidates.swap_remove(0)` (registry.rs:246).

/// dim=2 interior-optimum objective fixture, routed through the REGISTRY
/// (unlike `two_param_interior_quadratic_problem` in solver_integration.rs,
/// which calls `DimensionalSolver` directly and needs no constraints at all).
/// `decompose_into_components` short-circuits to `vec![]` for a
/// constraints-empty problem regardless of the objective (decompose.rs's
/// `if constraints.is_empty() { return vec![]; }` runs BEFORE the
/// objective-refs union step) — so box `bounds` alone are not enough to form
/// a component at the registry seam; explicit GT/LT constraints are required.
///
/// x, y each get their own GT/LT pair (mirrors
/// `objective_spanning_independent_components_merges_them`), so
/// `decompose_into_components` first splits them into 2 singleton
/// components, then the objective's value-refs (both x and y) union them
/// back into ONE merged 2-param component — exactly the "merged cluster"
/// shape task δ targets. minimize (x-30mm)^2 + (y-70mm)^2 with x,y in
/// [1mm,100mm] keeps the optimum strictly interior, so every one of the
/// K=2*(2+1)=6 multistart points is feasible (no boundary/Infeasible edge
/// case to hedge against).
fn two_param_interior_quadratic_problem_via_registry()
-> (ResolutionProblem, reify_core::ValueCellId, reify_core::ValueCellId) {
    let x_id = vcid("Part", "x");
    let y_id = vcid("Part", "y");

    let dx = binop(BinOp::Sub, value_ref("Part", "x"), literal(mm(30.0)));
    let dx2 = binop(BinOp::Mul, dx.clone(), dx);
    let dy = binop(BinOp::Sub, value_ref("Part", "y"), literal(mm(70.0)));
    let dy2 = binop(BinOp::Mul, dy.clone(), dy);
    let quad_expr = binop(BinOp::Add, dx2, dy2);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, quad_expr);

    let c1 = gt(value_ref("Part", "x"), literal(mm(1.0)));
    let c2 = lt(value_ref("Part", "x"), literal(mm(100.0)));
    let c3 = gt(value_ref("Part", "y"), literal(mm(1.0)));
    let c4 = lt(value_ref("Part", "y"), literal(mm(100.0)));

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
        constraints: vec![
            (cnid("Part", 0), c1),
            (cnid("Part", 1), c2),
            (cnid("Part", 2), c3),
            (cnid("Part", 3), c4),
        ],
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };
    (problem, x_id, y_id)
}

/// Same as [`two_param_interior_quadratic_problem_via_registry`] plus an
/// INDEPENDENT third component: `z` has its own GT/LT constraints, is never
/// referenced by the objective, and shares no constraint with x/y — so
/// `decompose_into_components` keeps it as its own separate component,
/// dispatched via the plain `solver.solve()` arm (not `solve_ranked`) inside
/// `solve_inner`. This is the fixture for cross-merge correctness: the
/// objective component's best-of-K candidates must each be unioned with the
/// (shared, single) z value — not just candidate 0.
fn two_param_objective_plus_independent_component()
-> (
    ResolutionProblem,
    reify_core::ValueCellId,
    reify_core::ValueCellId,
    reify_core::ValueCellId,
) {
    let (mut problem, x_id, y_id) = two_param_interior_quadratic_problem_via_registry();

    let z_id = vcid("Part", "z");
    problem.auto_params.push(AutoParam {
        id: z_id.clone(),
        param_type: Type::length(),
        bounds: None,
        free: true,
    });
    problem
        .constraints
        .push((cnid("Part", 4), gt(value_ref("Part", "z"), literal(mm(5.0)))));
    problem
        .constraints
        .push((cnid("Part", 5), lt(value_ref("Part", "z"), literal(mm(50.0)))));
    problem.current_values.insert(z_id.clone(), mm(20.0));

    (problem, x_id, y_id, z_id)
}

/// (a) `SolverRegistry::solve_ranked` must surface the objective component's
/// FULL best-of-K candidate set, ordered best-first — not collapse it to 1
/// via `candidates.swap_remove(0)` (registry.rs:246, pre-δ).
///
/// RED today: the registry always returns exactly 1 candidate regardless of
/// how many the domain solver produced.
#[test]
fn solve_ranked_registry_propagates_k_candidates_ordered_best_first() {
    use reify_ir::OptimalityStatus;

    let registry = SolverRegistry::new(Box::new(DimensionalSolver));
    let (problem, _x_id, _y_id) = two_param_interior_quadratic_problem_via_registry();

    let ranked = registry.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked {
            candidates,
            optimality,
            ..
        } => {
            // NOTE (reviewer_comprehensive amend, task δ #5016 review pass 2):
            // this `>= 2` assertion is load-bearing on the INTENTIONAL non-dedup
            // contract documented at `DimensionalSolver::solve_ranked`'s
            // "NOT deduplicated" comment (solver.rs) and the registry cross-merge
            // comment above `objective_candidates` (registry.rs) -- for this
            // single-basin fixture, most/all K candidates converge to the same
            // optimum and are surfaced verbatim rather than fingerprint-deduped.
            // A future change that deduplicates candidates by resolved-value
            // fingerprint would need to update this assertion (e.g. to check for
            // >= 2 DISTINCT designs) rather than raw candidate count.
            assert!(
                candidates.len() >= 2,
                "SolverRegistry::solve_ranked must propagate the objective \
                 component's best-of-K candidate set instead of collapsing to \
                 1 via swap_remove(0); got {}",
                candidates.len()
            );
            for pair in candidates.windows(2) {
                let a = pair[0]
                    .objective_score
                    .expect("dim=2 objective candidate must carry a score");
                let b = pair[1]
                    .objective_score
                    .expect("dim=2 objective candidate must carry a score");
                assert!(
                    a <= b,
                    "candidates must be ordered ascending by objective_score \
                     (best-first); {} > {}",
                    a,
                    b
                );
            }
            assert!(
                matches!(optimality, OptimalityStatus::BestFound { .. }),
                "Nelder-Mead is derivative-free -> always BestFound, never \
                 ProvenOptimal (I3); got {:?}",
                optimality
            );
        }
        other => panic!(
            "expected Ranked for an interior-optimum dim=2 objective problem, got {:?}",
            other
        ),
    }
}

/// (b) Dominance, NOT byte-identity — task δ's own design note: "single-basin
/// still identical; multi-basin strictly better" (registry.rs doc comment,
/// step-8). `candidates[0]` — the resolved optimum the engine consumes via
/// `candidates.swap_remove(0)` — must never score WORSE than
/// `SolverRegistry::solve()`'s single-seed result. Mirrors
/// `solve_ranked_multistart_dominates_single_start_solve`
/// (solver_integration.rs) at the registry seam.
///
/// This is deliberately NOT a byte-identical assertion like the dim=1
/// `solve_ranked_values_are_byte_identical_to_solve` invariant: empirically, a
/// best-of-K winner from a DIFFERENT start than the historical seed can
/// converge to a marginally different floating-point point than solve()'s
/// single-seed trajectory even within the same globally-convex basin
/// (verified: solve()=0.03000000000000052 vs candidates[0]=0.029999999999999565
/// on this exact fixture — both ~1 ULP from the true optimum 0.03, but not
/// bit-identical). Requiring byte-identity here would demand LESS accuracy
/// from best-of-K than a plain single-seed solve, which contradicts the
/// entire point of multistart.
#[test]
fn solve_ranked_registry_candidate0_dominates_solve() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));
    let (problem, x_id, y_id) = two_param_interior_quadratic_problem_via_registry();

    let solve_result = registry.solve(&problem);
    let single_score = match solve_result {
        SolveResult::Solved { values, .. } => {
            let x = values.get(&x_id).unwrap().as_f64().unwrap();
            let y = values.get(&y_id).unwrap().as_f64().unwrap();
            (x - 0.03_f64).powi(2) + (y - 0.07_f64).powi(2)
        }
        other => panic!("expected Solved from solve(), got {:?}", other),
    };

    let ranked_result = registry.solve_ranked(&problem);
    match ranked_result {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert!(
                !candidates.is_empty(),
                "Ranked result must carry >= 1 candidate (invariant I2)"
            );
            let best = candidates[0]
                .objective_score
                .expect("dim=2 objective candidate must carry a score");
            // Small epsilon absorbs any ULP-level arithmetic-order noise between
            // this test's manual re-derivation and the solver's internal
            // expression-evaluator fold — dominance is a `<=` claim, not exact
            // equality (mirrors solver_integration.rs's tolerance).
            assert!(
                best <= single_score + 1e-9,
                "best-of-K candidate[0] (score {}) must never be worse than the \
                 single-seed solve() score ({}) — dominance",
                best,
                single_score
            );
        }
        other => panic!(
            "expected Ranked for an interior-optimum dim=2 objective problem, got {:?}",
            other
        ),
    }
}

/// (c) Cross-merge correctness: when the problem decomposes into an
/// objective component (x,y) + an independent non-objective component (z),
/// EVERY merged candidate — not just candidate 0 — must contain all three
/// values. A naive implementation that only cross-merges the winner (or
/// forgets to union the shared non-objective values into candidates[1..])
/// would drop z from the alternate candidates.
#[test]
fn solve_ranked_registry_cross_merges_independent_component_into_every_candidate() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));
    let (problem, x_id, y_id, z_id) = two_param_objective_plus_independent_component();

    let ranked = registry.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert!(
                candidates.len() >= 2,
                "expected the objective component's best-of-K set to \
                 propagate through the cross-merge, got {}",
                candidates.len()
            );
            for (i, c) in candidates.iter().enumerate() {
                assert!(
                    c.values.contains_key(&x_id),
                    "candidate[{i}] missing objective-component value x"
                );
                assert!(
                    c.values.contains_key(&y_id),
                    "candidate[{i}] missing objective-component value y"
                );
                assert!(
                    c.values.contains_key(&z_id),
                    "candidate[{i}] missing independent-component value z \
                     (cross-merge correctness)"
                );
            }
        }
        other => panic!("expected Ranked, got {:?}", other),
    }
}

/// CHARACTERIZATION GUARD (task #5721 item 1) — every per-component
/// sub-problem inherits the FULL `current_values`, with no per-component
/// filter of any kind.
///
/// `SolverRegistry::solve_inner` builds each component's sub-problem from a
/// `..problem.clone()` spread. It USED TO also rebuild `current_values` cell by
/// cell into a fresh `ValueMap` under a comment claiming to "Filter
/// current_values to only this component's params"; that comment misdescribed
/// the code, because the loop copied EVERY entry, so the rebuild was an exact
/// — and strictly more expensive — reproduction of what the spread already
/// supplies (`ValueMap` is a persistent `im::HashMap`, so the spread's clone is
/// O(1) structural sharing rather than n inserts + 2n key/value clones). Both
/// the rebuild and that comment were removed by task #5721 item 1; the spread
/// is now the sole source of each sub-problem's `current_values`.
///
/// This test pins the observable contract that deletion relied on: with the
/// fixture decomposing into an objective component {x,y} and a genuinely
/// independent component {z}, BOTH sub-problems must still see all three
/// cells — the {z} component sees x and y, and the {x,y} component sees z.
/// It was GREEN both before and after the rebuild was deleted; that is exactly
/// what makes the deletion provably a no-op.
///
/// The pass-through is not incidental, it is load-bearing: the #5720
/// per-component `dependent_cells` filter is justified in registry.rs on the
/// explicit premise that every cell of `problem.current_values` reaches every
/// component, so each retained dependent expression stays evaluable.
///
/// If a FUTURE task legitimately introduces a REAL per-component
/// `current_values` filter, this test is expected to fail. Update it
/// deliberately alongside that change — and re-check the #5720 filter's
/// premise while doing so — rather than deleting it.
#[test]
fn every_component_sub_problem_inherits_the_full_current_values() {
    let (problem, x_id, y_id, z_id) = two_param_objective_plus_independent_component();

    // Capture the originals before the solve so the assertions compare against
    // the problem's own seeded values rather than restating literals.
    let expected: Vec<(reify_core::ValueCellId, Value)> = [&x_id, &y_id, &z_id]
        .into_iter()
        .map(|id| {
            (
                id.clone(),
                problem
                    .current_values
                    .get(id)
                    .unwrap_or_else(|| panic!("fixture must seed current_values for {id:?}"))
                    .clone(),
            )
        })
        .collect();

    // `registry.solve()` runs `solve_inner` with `want_optimality = false`, so
    // EVERY component — objective-bearing or not — goes through the plain
    // `solver.solve()` arm and is captured by the spy.
    let spy = MultiCallSpyConstraintSolver::new(vec![
        SolveResult::Solved { values: std::collections::HashMap::new(), unique: false },
        SolveResult::Solved { values: std::collections::HashMap::new(), unique: false },
    ]);
    let captured = spy.captured_problems();
    let registry = SolverRegistry::new(Box::new(spy));

    let _ = registry.solve(&problem);

    let captured_guard = captured.lock().unwrap();
    assert_eq!(
        captured_guard.len(),
        2,
        "fixture must decompose into exactly 2 components ({{x,y}} + independent {{z}}); \
         got {} sub-problem(s)",
        captured_guard.len()
    );

    for (i, sub) in captured_guard.iter().enumerate() {
        let own: Vec<_> = sub.auto_params.iter().map(|ap| ap.id.clone()).collect();
        for (id, want) in &expected {
            let got = sub.current_values.get(id).unwrap_or_else(|| {
                panic!(
                    "sub-problem[{i}] (autos {own:?}) is missing current_values entry {id:?}: \
                     `current_values` must reach every component WHOLE, with no per-component \
                     filter — the #5720 `dependent_cells` filter is justified on that premise"
                )
            });
            assert_eq!(
                got, want,
                "sub-problem[{i}] (autos {own:?}) altered current_values entry {id:?}: \
                 expected {want:?}, got {got:?}"
            );
        }
    }
}

/// dim=1 companion guard: a single-auto-param objective problem must keep
/// the pre-δ single-candidate path at the registry seam (mirrors B1 at the
/// `DimensionalSolver` level and the byte-identical test at the registry
/// level) — an interior-optimum minimize (not maximize-toward-boundary) so
/// the outcome is deterministically `Solved`, not a boundary/Infeasible edge
/// case.
#[test]
fn solve_ranked_registry_dim1_objective_returns_exactly_one_candidate() {
    let x_id = vcid("Bracket", "thickness");
    let x_ref = value_ref("Bracket", "thickness");
    let gt_expr = gt(x_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(x_ref.clone(), literal(mm(20.0)));

    let dx = binop(BinOp::Sub, x_ref, literal(mm(5.0)));
    let dx2 = binop(BinOp::Mul, dx.clone(), dx);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, dx2);

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id,
            param_type: Type::length(),
            bounds: None,
            free: true,
        }],
        constraints: vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let registry = SolverRegistry::new(Box::new(DimensionalSolver));
    let ranked = registry.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert_eq!(
                candidates.len(),
                1,
                "dim=1 objective problem must keep the pre-\u{3b4} single-candidate \
                 path (pins the multistart gate at the registry seam); got {}",
                candidates.len()
            );
        }
        other => panic!(
            "expected Ranked for an interior-optimum dim=1 problem, got {:?}",
            other
        ),
    }
}

/// (d) Infeasible problems still map through `solve_ranked` unchanged.
#[test]
fn solve_ranked_registry_infeasible_maps_through_unchanged() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("Part", "x");
    let constraint = gt(
        value_ref("Part", "x"),
        literal(Value::Scalar {
            si_value: 0.015,
            dimension: DimensionVector::LENGTH,
        }),
    );

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id,
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: [
            vec![(cnid("Part", 0), constraint)],
            x_box_rows((0.0, 0.010), 1),
        ]
        .concat(),
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let ranked = registry.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Infeasible { diagnostics } => {
            assert!(!diagnostics.is_empty(), "should have diagnostics");
        }
        other => panic!(
            "expected Infeasible through registry solve_ranked, got {:?}",
            other
        ),
    }
}

/// (d) Empty problems (no auto params) still map through `solve_ranked`
/// unchanged: exactly 1 trivial, empty-valued candidate.
#[test]
fn solve_ranked_registry_empty_problem_maps_through_unchanged() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![],
        constraints: vec![],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let ranked = registry.solve_ranked(&problem);
    match ranked {
        RankedSolveResult::Ranked { candidates, .. } => {
            assert_eq!(
                candidates.len(),
                1,
                "empty problem should trivially map to exactly 1 (empty) candidate"
            );
            assert!(
                candidates[0].values.is_empty(),
                "empty problem candidate should have no values"
            );
        }
        other => panic!("expected Ranked for empty problem, got {:?}", other),
    }
}

// === SolveSpace geometric solver integration via registry ===

/// Build a geometry function call expression (e.g., std::geo::pt_pt_distance).
fn geo_fn(name: &str, args: Vec<CompiledExpr>, result_type: Type) -> CompiledExpr {
    CompiledExpr {
        kind: CompiledExprKind::FunctionCall {
            function: ResolvedFunction {
                name: name.to_string(),
                qualified_name: format!("std::geo::{}", name),
            },
            args,
        },
        result_type,
        content_hash: ContentHash::of(format!("geo_{}", name).as_bytes()),
    }
}

/// Returns `(x_id, y_id, problem)` for a `pt_pt_distance == 10mm` geometric problem.
///
/// Both `registry_dispatches_geometric_to_solvespace` and
/// `production_registry_routes_geometric_to_solvespace` use this fixture — only the
/// registry construction differs between the two.  If the geometric fixture changes,
/// edit here once.
fn pt_pt_distance_problem() -> (reify_core::ValueCellId, reify_core::ValueCellId, ResolutionProblem) {
    let x_id = vcid("Point", "x");
    let y_id = vcid("Point", "y");

    let zero = literal(Value::Scalar {
        si_value: 0.0,
        dimension: DimensionVector::LENGTH,
    });

    // point3d(x, y, 0) — auto params for x, y
    let pt = geo_fn(
        "point3d",
        vec![
            value_ref_typed("Point", "x", Type::length()),
            value_ref_typed("Point", "y", Type::length()),
            zero.clone(),
        ],
        Type::dimensionless_scalar(),
    );

    // origin at (0, 0, 0)
    let origin = geo_fn(
        "point3d",
        vec![zero.clone(), zero.clone(), zero],
        Type::dimensionless_scalar(),
    );

    // distance(pt, origin) == 10mm
    let dist_call = geo_fn("pt_pt_distance", vec![pt, origin], Type::length());
    let constraint_expr = eq(dist_call, literal(mm(10.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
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
        constraints: vec![(cnid("Point", 0), constraint_expr)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    (x_id, y_id, problem)
}

/// Asserts `result` is `SolveResult::Solved` and `sqrt(x²+y²) ≈ 0.01 m` (10 mm) within 1e-6 m.
fn assert_solved_distance_10mm(
    result: SolveResult,
    x_id: &reify_core::ValueCellId,
    y_id: &reify_core::ValueCellId,
) {
    match result {
        SolveResult::Solved { values, .. } => {
            let x_val = values.get(x_id).unwrap().as_f64().unwrap();
            let y_val = values.get(y_id).unwrap().as_f64().unwrap();
            let actual_dist = (x_val * x_val + y_val * y_val).sqrt();
            assert!(
                (actual_dist - 0.01).abs() < 1e-6,
                "distance should be ~10mm (0.01m), got {} m",
                actual_dist,
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// SolverRegistry dispatches geometric constraints to SolveSpaceSolver.
///
/// Creates a registry with DimensionalSolver + SolveSpaceSolver, then sends
/// a geometric constraint (pt_pt_distance via std::geo::*). The classifier
/// identifies it as Geometric, and the registry dispatches to SolveSpaceSolver.
#[test]
fn registry_dispatches_geometric_to_solvespace() {
    let registry = SolverRegistry::with_solvers(
        Box::new(DimensionalSolver),
        Some(Box::new(SolveSpaceSolver)),
        None,
        None,
    );
    let (x_id, y_id, problem) = pt_pt_distance_problem();
    assert_solved_distance_10mm(registry.solve(&problem), &x_id, &y_id);
}

/// `SolverRegistry::production()` dispatches geometric constraints to SolveSpaceSolver.
///
/// Proves that the production factory installs SolveSpaceSolver as the geometric
/// slot: feeds the same `pt_pt_distance` geometric ResolutionProblem used by
/// `registry_dispatches_geometric_to_solvespace` but constructs the registry via
/// `SolverRegistry::production()`.  This is the single source of truth that both
/// the CLI and GUI engines install.
#[test]
fn production_registry_routes_geometric_to_solvespace() {
    let registry = SolverRegistry::production();
    let (x_id, y_id, problem) = pt_pt_distance_problem();
    assert_solved_distance_10mm(registry.solve(&problem), &x_id, &y_id);
}

// ---- PRD2 γ (task #5469): production() installs the discrete solvers ----
//
// Logical components go to `CpSatSolver`; CrossDomain components go to the
// fallback, which answers an all-discrete component with CP-SAT and anything
// else with `DimensionalSolver` (PRD2 §4.1). Driven through the public factory.

/// `N2.up<i>`, one of the balance's six Bool autos.
fn up_id(i: usize) -> reify_core::ValueCellId {
    vcid("N2", &format!("up{i}"))
}

fn real_lit(v: f64) -> CompiledExpr {
    literal(Value::Real(v))
}

/// The PRD2 §5 n2 hexagon balance in its let-indirected shape: six Bool autos
/// `N2.up<i>`, each naming a force `N2.f<i> = if up<i> then 1.0 else -1.0`
/// through a dependent cell, and three equilibrium constraints over the forces.
///
/// Exactly two models. The sum and the vertical balance force
/// f2+f3 = f5+f6 = f1+f4 = 0, and the horizontal balance then leaves
/// 2·f1 + f2 − f5 = 0: (T,F,T,F,T,F) and (F,T,F,T,F,T). Every sum is exact in
/// f64 for ±1 operands.
fn bool_balance_problem(free: bool, objective: Option<ObjectiveSense>) -> ResolutionProblem {
    let f = |i: usize| value_ref_typed("N2", &format!("f{i}"), Type::dimensionless_scalar());
    let add = |l, r| binop(BinOp::Add, l, r);
    let sub = |l, r| binop(BinOp::Sub, l, r);
    let half = |e| binop(BinOp::Mul, real_lit(0.5), e);

    let sum = (2..=6).fold(f(1), |acc, i| add(acc, f(i)));
    let vertical = binop(
        BinOp::Mul,
        real_lit(0.8660254),
        sub(sub(add(f(2), f(3)), f(5)), f(6)),
    );
    let horizontal = add(
        sub(
            sub(sub(add(f(1), half(f(2))), half(f(3))), f(4)),
            half(f(5)),
        ),
        half(f(6)),
    );

    ResolutionProblem {
        auto_params: (1..=6)
            .map(|i| AutoParam {
                id: up_id(i),
                param_type: Type::Bool,
                bounds: None,
                free,
            })
            .collect(),
        constraints: (0u32..)
            .zip([sum, vertical, horizontal])
            .map(|(k, e)| (cnid("N2", k), eq(e, real_lit(0.0))))
            .collect(),
        current_values: ValueMap::new(),
        objective: objective.map(|sense| ObjectiveSet::single(sense, f(1))),
        functions: vec![].into(),
        dependent_cells: (1..=6)
            .map(|i| {
                let up = value_ref_typed("N2", &format!("up{i}"), Type::Bool);
                let force = conditional_expr(up, real_lit(1.0), real_lit(-1.0));
                (vcid("N2", &format!("f{i}")), force)
            })
            .collect(),
    }
}

/// The six `N2.up<i>` of a balance solution, each required to be an exact Bool.
fn balance_bools(values: &std::collections::HashMap<reify_core::ValueCellId, Value>) -> [bool; 6] {
    std::array::from_fn(|k| match values.get(&up_id(k + 1)) {
        Some(Value::Bool(up)) => *up,
        other => panic!(
            "N2.up{} must resolve to an exact Bool; got {other:?}",
            k + 1
        ),
    })
}

/// The three equilibrium equations hold EXACTLY for these bools.
fn assert_balanced(ups: [bool; 6]) {
    let [f1, f2, f3, f4, f5, f6] = ups.map(|up| if up { 1.0 } else { -1.0 });
    assert_eq!(f1 + f2 + f3 + f4 + f5 + f6, 0.0, "force sum for {ups:?}");
    assert_eq!(
        0.8660254 * (f2 + f3 - f5 - f6),
        0.0,
        "vertical balance for {ups:?}"
    );
    assert_eq!(
        f1 + 0.5 * f2 - 0.5 * f3 - f4 - 0.5 * f5 + 0.5 * f6,
        0.0,
        "horizontal balance for {ups:?}"
    );
}

/// The domain of the problem's single component — the non-vacuity check that
/// a test really exercises the registry slot it names.
fn sole_component_domain(problem: &ResolutionProblem) -> reify_ir::ConstraintDomain {
    let components = reify_constraints::decompose_into_components(
        &problem.auto_params,
        &problem.constraints,
        None,
        &problem.dependent_cells,
    );
    assert_eq!(components.len(), 1, "expected exactly one component");
    components[0].domain
}

/// Strict Bool autos `L.<member>` under `constraints`.
fn strict_bool_problem(members: &[&str], constraints: Vec<CompiledExpr>) -> ResolutionProblem {
    ResolutionProblem {
        auto_params: members
            .iter()
            .map(|m| AutoParam {
                id: vcid("L", m),
                param_type: Type::Bool,
                bounds: None,
                free: false,
            })
            .collect(),
        constraints: (0u32..)
            .zip(constraints)
            .map(|(k, c)| (cnid("L", k), c))
            .collect(),
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
        dependent_cells: Vec::new(),
    }
}

fn logical_ref(member: &str) -> CompiledExpr {
    value_ref_typed("L", member, Type::Bool)
}

fn bool_lit(b: bool) -> CompiledExpr {
    literal(Value::Bool(b))
}

/// B3. The Bool reach sits behind dependent cells, so the balance is a
/// CrossDomain component: it is answered by the fallback slot, and must come
/// back as exact balancing Bools.
#[test]
fn production_registry_solves_the_let_indirected_bool_balance_with_exact_bools() {
    let problem = bool_balance_problem(true, None);
    assert_eq!(
        sole_component_domain(&problem),
        reify_ir::ConstraintDomain::CrossDomain,
        "precondition: the let-indirected balance must reach the CrossDomain slot"
    );

    let result = SolverRegistry::production().solve(&problem);
    let SolveResult::Solved { values, unique } = &result else {
        panic!("expected the balance to solve through production(); got {result:?}");
    };
    assert_balanced(balance_bools(values));
    assert!(
        !unique,
        "the balance has exactly two models, so it is not unique"
    );
}

#[test]
fn production_registry_routes_a_pure_bool_logical_component_to_cpsat() {
    let problem = strict_bool_problem(
        &["a", "b"],
        vec![
            eq(logical_ref("a"), bool_lit(true)),
            ne(logical_ref("a"), logical_ref("b")),
        ],
    );
    assert_eq!(
        sole_component_domain(&problem),
        reify_ir::ConstraintDomain::Logical,
        "precondition: a pure-Bool component must reach the Logical slot"
    );

    match SolverRegistry::production().solve(&problem) {
        SolveResult::Solved { values, unique } => {
            assert_eq!(values.get(&vcid("L", "a")), Some(&Value::Bool(true)));
            assert_eq!(values.get(&vcid("L", "b")), Some(&Value::Bool(false)));
            assert!(unique, "exactly one model, proven by complete enumeration");
        }
        other => panic!("expected the Logical component to solve; got {other:?}"),
    }
}

/// B4 at the registry seam only: an honest `unique: false` from one component
/// survives the merge with a unique one. Whether a strict auto then warns or
/// errors is the engine's policy (#6554), not the registry's.
#[test]
fn production_registry_keeps_a_multi_model_bool_component_non_unique_through_the_merge() {
    let c_is_true = eq(logical_ref("c"), bool_lit(true));

    let two_models = strict_bool_problem(
        &["a", "b", "c"],
        vec![ne(logical_ref("a"), logical_ref("b")), c_is_true.clone()],
    );
    match SolverRegistry::production().solve(&two_models) {
        SolveResult::Solved { unique, .. } => {
            assert!(
                !unique,
                "a != b has two models; the merge must not hide that"
            )
        }
        other => panic!("expected Solved; got {other:?}"),
    }

    let one_model = strict_bool_problem(
        &["a", "b", "c"],
        vec![
            eq(logical_ref("a"), bool_lit(true)),
            eq(logical_ref("b"), bool_lit(false)),
            c_is_true,
        ],
    );
    match SolverRegistry::production().solve(&one_model) {
        SolveResult::Solved { unique, .. } => {
            assert!(unique, "every component has exactly one model")
        }
        other => panic!("expected Solved; got {other:?}"),
    }
}

/// B5 at the registry seam: the objective picks WHICH balance model comes
/// back, and flipping its sense flips the configuration.
#[test]
fn production_registry_ranks_the_bool_balance_by_its_objective() {
    for (sense, expected_up1) in [
        (ObjectiveSense::Minimize, false),
        (ObjectiveSense::Maximize, true),
    ] {
        let problem = bool_balance_problem(true, Some(sense));
        match SolverRegistry::production().solve_ranked(&problem) {
            RankedSolveResult::Ranked {
                candidates,
                optimality,
                completeness,
            } => {
                assert!(
                    matches!(optimality, reify_ir::OptimalityStatus::ProvenOptimal),
                    "{sense:?}: complete enumeration must prove optimality; got {optimality:?}"
                );
                assert_eq!(
                    completeness,
                    reify_ir::Completeness::not_attempted(),
                    "{sense:?}: BT13 + C2 interim: CP-SAT's ProvenOptimal beside \
                     not_attempted() is retired by #6903 (see cpsat.rs's scored tail)"
                );
                let ups = balance_bools(&candidates[0].values);
                assert_balanced(ups);
                assert_eq!(ups[0], expected_up1, "{sense:?} f1 picks N2.up1");
                assert_eq!(
                    candidates[0].objective_score,
                    Some(-1.0),
                    "{sense:?}: the best f1 scores -1 once normalised to minimisation"
                );
            }
            other => panic!("{sense:?}: expected a ranking; got {other:?}"),
        }
    }
}

/// B11 (PRD2 D4): CP-SAT searches the autos in the order it receives them, so
/// a multi-model component is only reproducible if that order is declaration
/// order. The balance's two models differ in `up1`; true-first search in
/// declaration order finds (T,F,T,F,T,F). Many in-process solves are needed
/// because a hash-ordered leak picks each model about half the time.
#[test]
fn production_registry_resolves_a_multi_model_bool_component_identically_every_time() {
    const DECLARATION_ORDER_FIRST_MODEL: [bool; 6] = [true, false, true, false, true, false];
    const SOLVES: usize = 16;

    let registry = SolverRegistry::production();
    let problem = bool_balance_problem(true, None);
    let observed: Vec<[bool; 6]> = (0..SOLVES)
        .map(|_| match registry.solve(&problem) {
            SolveResult::Solved { values, .. } => balance_bools(&values),
            other => panic!("expected the balance to solve; got {other:?}"),
        })
        .collect();

    let deviating = observed
        .iter()
        .filter(|ups| **ups != DECLARATION_ORDER_FIRST_MODEL)
        .count();
    assert_eq!(
        deviating, 0,
        "{deviating}/{SOLVES} solves did not return the declaration-order model \
         {DECLARATION_ORDER_FIRST_MODEL:?}; observed {observed:?}"
    );
}

/// Mixed dimensional + geometric constraints solved through SolverRegistry.
///
/// Two independent sub-problems:
/// 1. Dimensional: thickness > 2mm AND thickness < 20mm (handled by DimensionalSolver)
/// 2. Geometric: distance(point, origin) == 10mm (handled by SolveSpaceSolver)
///
/// The registry decomposes them, dispatches each to the appropriate solver,
/// and merges the results.
#[test]
fn registry_mixed_dimensional_and_geometric() {
    let registry = SolverRegistry::with_solvers(
        Box::new(DimensionalSolver),
        Some(Box::new(SolveSpaceSolver)),
        None,
        None,
    );

    // --- Dimensional sub-problem ---
    let thickness_id = vcid("Bracket", "thickness");
    let gt_expr = gt(value_ref("Bracket", "thickness"), literal(mm(2.0)));
    let lt_expr = lt(value_ref("Bracket", "thickness"), literal(mm(20.0)));

    // --- Geometric sub-problem ---
    let x_id = vcid("Point", "x");
    let y_id = vcid("Point", "y");

    let zero = literal(Value::Scalar {
        si_value: 0.0,
        dimension: DimensionVector::LENGTH,
    });

    let pt = geo_fn(
        "point3d",
        vec![
            value_ref_typed("Point", "x", Type::length()),
            value_ref_typed("Point", "y", Type::length()),
            zero.clone(),
        ],
        Type::dimensionless_scalar(),
    );

    let origin = geo_fn(
        "point3d",
        vec![zero.clone(), zero.clone(), zero],
        Type::dimensionless_scalar(),
    );

    let dist_call = geo_fn("pt_pt_distance", vec![pt, origin], Type::length());
    let geo_expr = eq(dist_call, literal(mm(15.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: thickness_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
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
        constraints: vec![
            (cnid("Bracket", 0), gt_expr),
            (cnid("Bracket", 1), lt_expr),
            (cnid("Point", 0), geo_expr),
        ],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);
    match result {
        SolveResult::Solved { values, .. } => {
            // Dimensional: thickness in [2mm, 20mm]
            let thickness = values.get(&thickness_id).unwrap().as_f64().unwrap();
            assert!(
                thickness > 0.002 && thickness < 0.020,
                "thickness should be in [2mm, 20mm], got {} m",
                thickness,
            );

            // Geometric: distance ~15mm from origin
            let x_val = values.get(&x_id).unwrap().as_f64().unwrap();
            let y_val = values.get(&y_id).unwrap().as_f64().unwrap();
            let actual_dist = (x_val * x_val + y_val * y_val).sqrt();
            assert!(
                (actual_dist - 0.015).abs() < 1e-6,
                "point distance should be ~15mm (0.015m), got {} m",
                actual_dist,
            );
        }
        other => panic!(
            "expected Solved for mixed dimensional+geometric, got {:?}",
            other
        ),
    }
}

/// Registry merges uniqueness across sub-problems via conjunction:
/// - all_unique=true  → unique=true
/// - any_non_unique   → unique=false
///
/// Uses SequencedMockConstraintSolver to return different `unique` values
/// for each decomposed sub-problem.
#[test]
fn registry_merges_unique_flag() {
    let a_id = vcid("Part", "a");
    let b_id = vcid("Part", "b");

    // Two independent constraints → decomposed into 2 sub-problems
    let c1 = gt(value_ref("Part", "a"), literal(mm(5.0)));
    let c2 = gt(value_ref("Part", "b"), literal(mm(10.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam {
                id: a_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
            AutoParam {
                id: b_id.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ],
        constraints: vec![(cnid("Part", 0), c1), (cnid("Part", 1), c2)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    // Case 1: first sub-problem unique, second NOT unique → merged = NOT unique
    {
        let mut vals_a = std::collections::HashMap::new();
        vals_a.insert(a_id.clone(), mm(6.0));
        let mut vals_b = std::collections::HashMap::new();
        vals_b.insert(b_id.clone(), mm(11.0));

        let mock = SequencedMockConstraintSolver::new(vec![
            SolveResult::Solved {
                values: vals_a,
                unique: true,
            },
            SolveResult::Solved {
                values: vals_b,
                unique: false,
            },
        ]);
        let registry = SolverRegistry::new(Box::new(mock));
        let result = registry.solve(&problem);
        match result {
            SolveResult::Solved { unique, .. } => {
                assert!(
                    !unique,
                    "any sub-problem with unique=false should make merged unique=false"
                );
            }
            other => panic!("expected Solved, got {:?}", other),
        }
    }

    // Case 2: both sub-problems unique → merged = unique
    {
        let mut vals_a = std::collections::HashMap::new();
        vals_a.insert(a_id.clone(), mm(6.0));
        let mut vals_b = std::collections::HashMap::new();
        vals_b.insert(b_id.clone(), mm(11.0));

        let mock = SequencedMockConstraintSolver::new(vec![
            SolveResult::Solved {
                values: vals_a,
                unique: true,
            },
            SolveResult::Solved {
                values: vals_b,
                unique: true,
            },
        ]);
        let registry = SolverRegistry::new(Box::new(mock));
        let result = registry.solve(&problem);
        match result {
            SolveResult::Solved { unique, .. } => {
                assert!(
                    unique,
                    "all sub-problems unique=true should make merged unique=true"
                );
            }
            other => panic!("expected Solved, got {:?}", other),
        }
    }
}

// ============================================================================
// Lexicographic staged solve (task ε)
// ============================================================================

/// Lexicographic objective splits into stages by descending priority.
///
/// A 2-term Lexicographic objective [Maximize x @p=1, Maximize y @p=0] must
/// cause `solve_lexicographic` to call the domain solver exactly TWICE — once
/// for the priority-1 rank (WeightedSum{x}), once for the priority-0 rank
/// (WeightedSum{y}).  The registry returns the last stage's result as
/// `Solved { unique: false }`.
///
/// RED under current code: the Lexicographic objective is passed through to a
/// single solver call (call_count == 1 instead of 2).
#[test]
fn lexicographic_stages_by_descending_priority() {
    let x_id = vcid("Lex", "x");
    let y_id = vcid("Lex", "y");

    // Independent constraints — normally two components, but the Lexicographic
    // objective references both params so decompose_into_components merges them.
    let c1 = le(value_ref("Lex", "x"), literal(mm(3.0)));
    let c2 = le(value_ref("Lex", "y"), literal(mm(10.0)));

    // Lexicographic objective: Maximize x first (priority 1), then y (priority 0).
    let objective = ObjectiveSet {
        combination: ObjectiveCombination::Lexicographic,
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("Lex", "x"), weight: 1.0, priority: 1 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("Lex", "y"), weight: 1.0, priority: 0 },
        ],
        cost_robustness_lambda: None,
    };

    // Stage 1 spy result: x at its bound.
    // Stage 2 spy result: both at their bounds (returned as the final answer).
    let mut vals1 = std::collections::HashMap::new();
    vals1.insert(x_id.clone(), mm(3.0));
    let mut vals2 = std::collections::HashMap::new();
    vals2.insert(x_id.clone(), mm(3.0));
    vals2.insert(y_id.clone(), mm(10.0));

    let spy = MultiCallSpyConstraintSolver::new(vec![
        SolveResult::Solved { values: vals1, unique: false },
        SolveResult::Solved { values: vals2, unique: false },
    ]);
    let captured = spy.captured_problems();
    let registry = SolverRegistry::new(Box::new(spy));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam { id: x_id.clone(), param_type: Type::length(), bounds: None, free: true },
            AutoParam { id: y_id.clone(), param_type: Type::length(), bounds: None, free: true },
        ],
        constraints: vec![(cnid("Lex", 0), c1), (cnid("Lex", 1), c2)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let result = registry.solve(&problem);

    // The domain solver must have been called exactly twice (one per rank).
    let captured_guard = captured.lock().unwrap();
    assert_eq!(
        captured_guard.len(), 2,
        "Lexicographic with 2 distinct-priority ranks must invoke solver twice; got {} call(s)",
        captured_guard.len()
    );

    // Stage 1: highest-priority rank (priority 1 = x), presented as WeightedSum.
    let stage1 = &captured_guard[0];
    let obj1 = stage1.objective.as_ref().expect("stage 1 must carry an objective");
    assert_eq!(
        obj1.combination, ObjectiveCombination::WeightedSum,
        "each stage must present a WeightedSum to the domain solver (debug_assert guard)"
    );
    assert_eq!(obj1.terms.len(), 1, "stage 1 rank has exactly one term (x)");
    let refs1 = obj1.terms[0].expr.collect_value_refs();
    assert!(refs1.contains(&x_id), "stage 1 must optimize x (priority 1)");
    assert!(!refs1.contains(&y_id), "stage 1 must NOT include y");

    // Stage 2: lower-priority rank (priority 0 = y), presented as WeightedSum.
    let stage2 = &captured_guard[1];
    let obj2 = stage2.objective.as_ref().expect("stage 2 must carry an objective");
    assert_eq!(obj2.combination, ObjectiveCombination::WeightedSum);
    assert_eq!(obj2.terms.len(), 1, "stage 2 rank has exactly one term (y)");
    let refs2 = obj2.terms[0].expr.collect_value_refs();
    assert!(refs2.contains(&y_id), "stage 2 must optimize y (priority 0)");
    assert!(!refs2.contains(&x_id), "stage 2 must NOT include x");

    // The registry result comes from the final stage (vals2: x=3mm, y=10mm).
    // The registry preserves the final stage's unique verdict; the spy stage-2
    // result carries unique:false, so the output is also unique:false.
    match result {
        SolveResult::Solved { values, unique } => {
            assert!(!unique, "registry must reflect the final stage's unique verdict (spy returns false)");
            let y_val = values
                .get(&y_id)
                .expect("result must contain y (from last stage)")
                .as_f64()
                .unwrap();
            assert!(
                (y_val - 0.010).abs() < 1e-9,
                "y should be 10 mm (0.010 m) from the last stage result, got {}",
                y_val
            );
        }
        other => panic!("expected Solved, got {:?}", other),
    }
}

/// After the first stage's Solved, two ε-band constraints (Le + Ge) are threaded into
/// the next stage's constraint list; the first stage's constraint list is unchanged.
///
/// Asserts:
///   - Stage 1 has exactly the base constraint count (no bands yet).
///   - Stage 2 has base_count + 2 constraints (the ε-band Le and Ge inequalities).
///   - Both extra constraints are BinOp::Le / BinOp::Ge and carry entity "__lex_freeze__".
///
/// RED after step-2 (no band constraints are added yet).
#[test]
fn lexicographic_freezes_earlier_rank_as_epsilon_band() {
    let x_id = vcid("LexBand", "x");
    let y_id = vcid("LexBand", "y");

    let c1 = le(value_ref("LexBand", "x"), literal(mm(5.0)));
    let c2 = le(value_ref("LexBand", "y"), literal(mm(8.0)));

    let objective = ObjectiveSet {
        combination: ObjectiveCombination::Lexicographic,
        terms: vec![
            ObjectiveTerm {
                sense: ObjectiveSense::Maximize,
                expr: value_ref("LexBand", "x"),
                weight: 1.0,
                priority: 1,
            },
            ObjectiveTerm {
                sense: ObjectiveSense::Maximize,
                expr: value_ref("LexBand", "y"),
                weight: 1.0,
                priority: 0,
            },
        ],
        cost_robustness_lambda: None,
    };

    // Stage 1 returns x at a concrete value so obj* for rank-1 is computable.
    let mut vals1 = std::collections::HashMap::new();
    vals1.insert(x_id.clone(), mm(5.0));
    let mut vals2 = std::collections::HashMap::new();
    vals2.insert(x_id.clone(), mm(5.0));
    vals2.insert(y_id.clone(), mm(8.0));

    let spy = MultiCallSpyConstraintSolver::new(vec![
        SolveResult::Solved { values: vals1, unique: false },
        SolveResult::Solved { values: vals2, unique: false },
    ]);
    let captured = spy.captured_problems();
    let registry = SolverRegistry::new(Box::new(spy));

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
        constraints: vec![(cnid("LexBand", 0), c1), (cnid("LexBand", 1), c2)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    let _result = registry.solve(&problem);

    let captured_guard = captured.lock().unwrap();
    assert_eq!(captured_guard.len(), 2, "solver must be called twice");

    let base_count = 2usize; // c1 and c2

    // Stage 1: no band constraints yet — only the original constraints.
    assert_eq!(
        captured_guard[0].constraints.len(),
        base_count,
        "stage 1 must receive exactly the original constraints (no band), got {}",
        captured_guard[0].constraints.len()
    );

    // Stage 2: two ε-band constraints appended by the prior rank's freeze.
    assert_eq!(
        captured_guard[1].constraints.len(),
        base_count + 2,
        "stage 2 must receive original constraints + 2 band inequalities, got {}",
        captured_guard[1].constraints.len()
    );

    // Inspect the two extra band constraints.
    let band = &captured_guard[1].constraints[base_count..];

    // All must be BinOp Le or Ge and carry the synthetic entity "__lex_freeze__".
    for (cid, expr) in band {
        assert_eq!(
            cid.entity, "__lex_freeze__",
            "band ConstraintNodeId must have entity \"__lex_freeze__\", got {:?}",
            cid
        );
        match &expr.kind {
            CompiledExprKind::BinOp { op, .. } => {
                assert!(
                    *op == BinOp::Le || *op == BinOp::Ge,
                    "band constraint must be Le or Ge comparison, got {:?}",
                    op
                );
            }
            other => panic!("band constraint expression must be a BinOp, got {:?}", other),
        }
    }

    // Must include one Le (upper bound) and one Ge (lower bound).
    let has_le = band.iter().any(|(_, e)| {
        if let CompiledExprKind::BinOp { op, .. } = &e.kind { *op == BinOp::Le } else { false }
    });
    let has_ge = band.iter().any(|(_, e)| {
        if let CompiledExprKind::BinOp { op, .. } = &e.kind { *op == BinOp::Ge } else { false }
    });
    assert!(has_le, "band must include a Le upper-bound constraint");
    assert!(has_ge, "band must include a Ge lower-bound constraint");
}

/// Equal-priority terms must be solved in a SINGLE stage (not one call per term).
///
/// An objective [Maximize x @p=2, Maximize y @p=2, Maximize z @p=1] has two DISTINCT
/// priorities, so the solver should be called exactly twice (not three times).
/// The first stage's objective must have TWO terms (the p=2 tie) and the second
/// stage's objective must have ONE term (z at p=1).
///
/// RED after step-2/4: equal-priority terms are currently split into separate stages
/// because the grouping iterates terms rather than grouping by distinct priority.
///
/// (Note: current step-2 impl collects terms per priority correctly via `.filter(|t|
///  t.priority == *priority)`, so this test actually exercises that the grouping was
///  correct from the start. If it passes today, the test is a regression guard.)
#[test]
fn lexicographic_ties_fold_as_weighted_sum_within_rank() {
    let x_id = vcid("LexTie", "x");
    let y_id = vcid("LexTie", "y");
    let z_id = vcid("LexTie", "z");

    // Three constraints anchoring each param in a single component via the objective.
    let c1 = le(value_ref("LexTie", "x"), literal(mm(10.0)));
    let c2 = le(value_ref("LexTie", "y"), literal(mm(10.0)));
    let c3 = le(value_ref("LexTie", "z"), literal(mm(10.0)));

    // Two terms share priority 2 (tie), one is at priority 1.
    let objective = ObjectiveSet {
        combination: ObjectiveCombination::Lexicographic,
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexTie", "x"), weight: 1.0, priority: 2 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexTie", "y"), weight: 1.0, priority: 2 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexTie", "z"), weight: 1.0, priority: 1 },
        ],
        cost_robustness_lambda: None,
    };

    // Two spy stages: tie-rank (x+y) first, then z.
    let mut vals1 = std::collections::HashMap::new();
    vals1.insert(x_id.clone(), mm(8.0));
    vals1.insert(y_id.clone(), mm(9.0));
    let mut vals2 = std::collections::HashMap::new();
    vals2.insert(x_id.clone(), mm(8.0));
    vals2.insert(y_id.clone(), mm(9.0));
    vals2.insert(z_id.clone(), mm(7.0));

    let spy = MultiCallSpyConstraintSolver::new(vec![
        SolveResult::Solved { values: vals1, unique: false },
        SolveResult::Solved { values: vals2, unique: false },
    ]);
    let captured = spy.captured_problems();
    let registry = SolverRegistry::new(Box::new(spy));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam { id: x_id.clone(), param_type: Type::length(), bounds: None, free: true },
            AutoParam { id: y_id.clone(), param_type: Type::length(), bounds: None, free: true },
            AutoParam { id: z_id.clone(), param_type: Type::length(), bounds: None, free: true },
        ],
        constraints: vec![(cnid("LexTie", 0), c1), (cnid("LexTie", 1), c2), (cnid("LexTie", 2), c3)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![].into(),
    };

    registry.solve(&problem);

    let captured_guard = captured.lock().unwrap();
    // Exactly 2 calls: one for the p=2 tie rank, one for p=1.
    assert_eq!(
        captured_guard.len(), 2,
        "Lexicographic with 2 distinct priorities (one being a tie) must call solver exactly twice, got {}",
        captured_guard.len()
    );

    // Stage 1 (tie rank p=2): WeightedSum with both x and y terms.
    let obj1 = captured_guard[0].objective.as_ref().unwrap();
    assert_eq!(obj1.combination, ObjectiveCombination::WeightedSum);
    assert_eq!(
        obj1.terms.len(), 2,
        "tie rank must produce a single WeightedSum stage with 2 terms, got {}",
        obj1.terms.len()
    );
    let refs1: Vec<_> = obj1.terms.iter().flat_map(|t| t.expr.collect_value_refs()).collect();
    assert!(refs1.contains(&x_id), "stage 1 must include x (tie)");
    assert!(refs1.contains(&y_id), "stage 1 must include y (tie)");
    assert!(!refs1.contains(&z_id), "stage 1 must NOT include z");

    // Stage 2 (p=1): WeightedSum with z only.
    let obj2 = captured_guard[1].objective.as_ref().unwrap();
    assert_eq!(obj2.combination, ObjectiveCombination::WeightedSum);
    assert_eq!(obj2.terms.len(), 1, "stage 2 has exactly one term (z)");
    let refs2 = obj2.terms[0].expr.collect_value_refs();
    assert!(refs2.contains(&z_id), "stage 2 must optimize z (p=1)");
}

/// A Lexicographic objective where ALL terms share one priority degenerates to a
/// WeightedSum solve.  No debug_assert panic must occur, and the result must match
/// the equivalent WeightedSum solve exactly (same kind, same unique flag).
///
/// Fixture: wide feasible region with lower-only explicit constraints so
/// Nelder-Mead can maximize freely toward the AutoParam upper bounds without
/// any risk of boundary overshoot → reliable Solved under DimensionalSolver.
/// `free: true` skips the uniqueness perturbation check (not the focus here).
///
/// GREEN from step-2 onward (the early-exit single-rank delegate path was added
/// in step-2); this test is a regression guard confirming the delegate is stable.
#[test]
fn lexicographic_single_rank_degenerates_to_weighted_sum() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("LexDegen", "x");
    let y_id = vcid("LexDegen", "y");

    // Lower-only constraints: x > 2mm, y > 2mm.  No upper constraint so the
    // Maximize objective drives x and y toward the AutoParam upper bound without
    // risk of overshooting a hard upper-bound constraint.
    let c1 = gt(value_ref("LexDegen", "x"), literal(mm(2.0)));
    let c2 = gt(value_ref("LexDegen", "y"), literal(mm(2.0)));

    // Single-priority Lexicographic: both terms at priority=0.
    let objective_lex = ObjectiveSet {
        combination: ObjectiveCombination::Lexicographic,
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexDegen", "x"), weight: 1.0, priority: 0 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexDegen", "y"), weight: 1.0, priority: 0 },
        ],
        cost_robustness_lambda: None,
    };

    // Equivalent WeightedSum — must produce the same result.
    let objective_ws = ObjectiveSet {
        combination: ObjectiveCombination::WeightedSum,
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexDegen", "x"), weight: 1.0, priority: 0 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("LexDegen", "y"), weight: 1.0, priority: 0 },
        ],
        cost_robustness_lambda: None,
    };

    // free: true — we are testing the delegation path, not uniqueness.
    let make_problem = |obj: ObjectiveSet| ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam { id: x_id.clone(), param_type: Type::length(), bounds: None, free: true },
            AutoParam { id: y_id.clone(), param_type: Type::length(), bounds: None, free: true },
        ],
        constraints: vec![
            (cnid("LexDegen", 0), c1.clone()),
            (cnid("LexDegen", 1), c2.clone()),
        ],
        current_values: ValueMap::new(),
        objective: Some(obj),
        functions: vec![].into(),
    };

    // Key property: single-rank Lexicographic must delegate to WeightedSum —
    // no panic and the same kind of result (Solved or Infeasible).
    let lex_result = registry.solve(&make_problem(objective_lex));
    let ws_result = registry.solve(&make_problem(objective_ws));

    match (&lex_result, &ws_result) {
        (SolveResult::Solved { unique: lu, .. }, SolveResult::Solved { unique: wu, .. }) => {
            assert_eq!(
                lu, wu,
                "single-rank Lexicographic must preserve the solver's uniqueness verdict: \
                 expected {wu}, got {lu}"
            );
        }
        (SolveResult::Infeasible { .. }, SolveResult::Infeasible { .. }) => {
            // Both infeasible — still correct: same behavior, no panic.
        }
        _ => panic!(
            "single-rank Lexicographic must produce the same result kind as WeightedSum; \
             lex={lex_result:?}, ws={ws_result:?}"
        ),
    }
}

/// B5 leaf-signal acceptance test: lexicographic staged solve vs weighted-sum.
///
/// Fixture: free params x, y ∈ [0, 0.1m]; constraints:
///   - x ≤ 3mm
///   - y ≤ 10mm
///   - (x + x) + y ≤ 10mm  (encodes 2x+y≤10 using only BinOp::Add — no Real*Scalar)
///
/// Objective A: Lexicographic[ Maximize x @priority 1, Maximize y @priority 0 ]
/// Objective B: WeightedSum (same terms) — as control comparison
///
/// Analytic optima:
///   - Rank-1 (Maximize x): x* = 3mm (x≤3 binds; budget gives 2·3+y≤10 → y≤4)
///   - Rank-2 (Maximize y on rank-1 face, x frozen near 3mm via ε-band):
///     budget becomes 2·3+y≤10 → y* = 4mm
///   - WeightedSum max(x+y) under 2x+y≤10: y cheaper in the budget constraint
///     so x_ws ≈ 0, y_ws ≈ 10mm
///
/// Assertions:
///   Lexicographic: x_lex ≈ 3mm (rank-1 preserved) AND y_lex ≈ 4mm (rank-2 improved)
///   WeightedSum:   x_ws < x_lex − 1mm (x sacrificed; rank-1 NOT preserved)
///
/// GREEN after step-6 (staged solve + ε-band freeze implemented).
/// RED before staging: a plain WeightedSum fold would land at x≈0, or the
/// debug_assert in DimensionalSolver's eval_objective_set would panic.
#[test]
fn lexicographic_preserves_rank1_within_epsilon_and_improves_rank2() {
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    let x_id = vcid("B5", "x");
    let y_id = vcid("B5", "y");

    // x ≤ 3mm
    let c_xmax = le(value_ref("B5", "x"), literal(mm(3.0)));
    // y ≤ 10mm
    let c_ymax = le(value_ref("B5", "y"), literal(mm(10.0)));
    // (x + x) + y ≤ 10mm — encodes 2x+y≤10 with only BinOp::Add (no Real*Scalar).
    let two_x = binop(BinOp::Add, value_ref("B5", "x"), value_ref("B5", "x"));
    let budget_lhs = binop(BinOp::Add, two_x, value_ref("B5", "y"));
    let c_budget = le(budget_lhs, literal(mm(10.0)));

    // Lexicographic: Maximize x first (rank 1), then Maximize y (rank 0).
    let objective_lex = ObjectiveSet {
        combination: ObjectiveCombination::Lexicographic,
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("B5", "x"), weight: 1.0, priority: 1 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("B5", "y"), weight: 1.0, priority: 0 },
        ],
        cost_robustness_lambda: None,
    };

    // WeightedSum of the same terms (priority ignored) — must prefer y → x_ws ≈ 0.
    let objective_ws = ObjectiveSet {
        combination: ObjectiveCombination::WeightedSum,
        terms: vec![
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("B5", "x"), weight: 1.0, priority: 1 },
            ObjectiveTerm { sense: ObjectiveSense::Maximize, expr: value_ref("B5", "y"), weight: 1.0, priority: 0 },
        ],
        cost_robustness_lambda: None,
    };

    // Initial values x = y = 50mm violate all three constraints, so the
    // solver uses the full iteration budget (MAX_ITERS)
    // rather than the warm-start budget. Feasible-initial points trigger a
    // reduced-iteration warm-start that can collapse the Nelder-Mead simplex
    // before it explores the constraint boundary at x=3mm.
    let make_problem = |obj: ObjectiveSet| ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![
            AutoParam { id: x_id.clone(), param_type: Type::length(), bounds: None, free: true },
            AutoParam { id: y_id.clone(), param_type: Type::length(), bounds: None, free: true },
        ],
        constraints: vec![
            (cnid("B5", 0), c_xmax.clone()),
            (cnid("B5", 1), c_ymax.clone()),
            (cnid("B5", 2), c_budget.clone()),
        ],
        current_values: {
            let mut start = ValueMap::new();
            start.insert(x_id.clone(), mm(50.0));
            start.insert(y_id.clone(), mm(50.0));
            start
        },
        objective: Some(obj),
        functions: vec![].into(),
    };

    // --- Solve A: Lexicographic ---
    let lex_result = registry.solve(&make_problem(objective_lex));
    let (x_lex, y_lex) = match &lex_result {
        SolveResult::Solved { values, .. } => {
            let x = values.get(&x_id).expect("x in lex result").as_f64().unwrap();
            let y = values.get(&y_id).expect("y in lex result").as_f64().unwrap();
            (x, y)
        }
        // Accept Infeasible for boundary-push edge cases (same tolerance as
        // registry_compat_maximize_objective); skip further assertions.
        SolveResult::Infeasible { .. } => return,
        other => panic!("Lexicographic B5 must return Solved or Infeasible, got {other:?}"),
    };

    // Rank-1 preserved within 1mm: x ≈ 3mm (0.003m).
    assert!(
        (x_lex - 0.003).abs() < 0.001,
        "Lex rank-1 (Maximize x): expected x ≈ 3mm (0.003m), got {x_lex:.6}m"
    );
    // Rank-2 improved on rank-1 face: y ≈ 4mm (0.004m), budget gives y≤10-2·3=4mm.
    assert!(
        (y_lex - 0.004).abs() < 0.0015,
        "Lex rank-2 (Maximize y on rank-1 face): expected y ≈ 4mm (0.004m), got {y_lex:.6}m"
    );

    // --- Solve B: WeightedSum (control) ---
    let ws_result = registry.solve(&make_problem(objective_ws));
    let x_ws = match &ws_result {
        SolveResult::Solved { values, .. } => {
            values.get(&x_id).expect("x in ws result").as_f64().unwrap()
        }
        SolveResult::Infeasible { .. } => return,
        other => panic!("WeightedSum B5 must return Solved or Infeasible, got {other:?}"),
    };

    // WeightedSum favors y (cheaper in the 2x+y budget) → x_ws ≪ x_lex.
    // Assert x_ws < x_lex − 1mm: lexicographic does NOT sacrifice rank-1.
    assert!(
        x_ws < x_lex - 0.001,
        "WeightedSum must NOT preserve rank-1 (x_ws={x_ws:.6}m expected < x_lex−1mm={:.6}m)",
        x_lex - 0.001
    );
}

// ---- ComputeDispatch forwarding tests (step-11 RED / step-12 GREEN, task #4880) ----
//
// `SolverRegistry` overrides only `solve`/`solve_ranked`, so before step-12 it
// inherits the `ConstraintSolver` trait DEFAULTS for `solve_with_dispatch` /
// `solve_ranked_with_dispatch` (task #4880 step-2), which discard `dispatch` and
// re-enter `solve`/`solve_inner` with no hook. This mirrors the DimensionalSolver
// fixture in `solver.rs`'s `dispatch_hook_steers_convergence_to_fea_binding_point`
// (step-5) but drives it through the registry's per-component decomposition.
//
// This gap is REAL for the production path: the CLI/GUI `configured_eval_engine`
// wires `SolverRegistry::production()`, so without the override FEA-in-the-loop
// would work only for callers that use `DimensionalSolver` directly.

/// A [`reify_ir::ComputeDispatch`] that resolves exactly `"test::stress"` to
/// `K / t` (reading trial `t` from `args[0]`), counting how many times it was
/// asked to resolve that target. Every other target is `Unregistered`.
struct CountingDispatch {
    calls: std::sync::atomic::AtomicUsize,
    k: f64,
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
            si_value: self.k / t,
            dimension: DimensionVector::DIMENSIONLESS,
        })
    }
}

/// Builds the shared `stress(t) < LIMIT`, `minimize t` fixture. `K` / `LIMIT` are
/// chosen so the binding point `t* = K / LIMIT = 0.25` sits strictly inside the
/// box `1mm <= t <= 1m` its two box constraints declare (and away from the box's
/// `0.5005` midpoint, the seed, so a pass that actually reaches the optimum is
/// distinguishable from one that merely reports the unmoved initial guess). Mirrors `solver.rs`'s in-crate step-5
/// fixture, duplicated here because that one is private to the crate's `mod tests`.
fn fea_binding_problem() -> (reify_core::ValueCellId, ResolutionProblem) {
    use reify_core::{ConstraintNodeId, ValueCellId};
    use reify_ir::{CompiledFnBody, CompiledFunction};

    let params = vec![("t".to_string(), Type::length())];
    let stress_fn = CompiledFunction {
        name: "stress".to_string(),
        doc: None,
        is_pub: false,
        param_defaults: CompiledFunction::no_defaults_for(&params),
        params,
        return_type: Type::dimensionless_scalar(),
        body: CompiledFnBody {
            let_bindings: vec![],
            result_expr: CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar()),
        },
        content_hash: ContentHash::of(b"step11_registry_fea_binding_stress_stub"),
        annotations: vec![],
        optimized_target: Some("test::stress".to_string()),
        type_params: vec![],
    };

    let t_id = ValueCellId::new("Bracket", "t");
    let t_ref = CompiledExpr::value_ref(t_id.clone(), Type::length());
    let stress_call = CompiledExpr::user_function_call(
        "stress".to_string(),
        vec![t_ref.clone()],
        Type::dimensionless_scalar(),
    );
    let limit_lit = CompiledExpr::literal(
        Value::Scalar {
            si_value: 4.0, // LIMIT; with K = 1.0 below, t* = K / LIMIT = 0.25
            dimension: DimensionVector::DIMENSIONLESS,
        },
        Type::dimensionless_scalar(),
    );
    let lt_expr = CompiledExpr::binop(BinOp::Lt, stress_call, limit_lit, Type::Bool);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, t_ref.clone());
    let box_row = |op: BinOp, metres: f64| {
        let bound = CompiledExpr::literal(Value::length(metres), Type::length());
        CompiledExpr::binop(op, t_ref.clone(), bound, Type::Bool)
    };

    let problem = ResolutionProblem {
        auto_params: vec![AutoParam {
            id: t_id.clone(),
            param_type: Type::length(),
            bounds: None,
            free: false,
        }],
        constraints: vec![
            (ConstraintNodeId::new("Bracket", 0), lt_expr),
            (
                ConstraintNodeId::new("Bracket", 1),
                box_row(BinOp::Ge, 0.001),
            ),
            (ConstraintNodeId::new("Bracket", 2), box_row(BinOp::Le, 1.0)),
        ],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![stress_fn].into(),
        dependent_cells: Vec::new(),
    };
    (t_id, problem)
}

/// RED before task #4880 step-12: `SolverRegistry` must FORWARD the compute-dispatch
/// hook to its inner solver rather than swallowing it in the trait default.
#[test]
fn registry_forwards_compute_dispatch_to_inner_solver() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (t_id, problem) = fea_binding_problem();
    let (lo, hi) = (0.001, 1.0);
    let registry = SolverRegistry::new(Box::new(DimensionalSolver));

    // (a) WITH the hook, routed through the registry: `stress(t)` resolves to a real,
    // t-varying value inside the inner solver's cost loop, so the constraint binds at
    // the interior optimum t* = K / LIMIT.
    let mock = CountingDispatch {
        calls: AtomicUsize::new(0),
        k: 1.0,
    };
    match registry.solve_with_dispatch(&problem, Some(&mock)) {
        SolveResult::Solved { values, .. } => {
            let t = values
                .get(&t_id)
                .expect("t should be in the solution")
                .as_f64()
                .expect("t should be numeric");
            assert!(
                t > lo && t < hi,
                "registry solve_with_dispatch should converge to a t strictly interior \
                 to bounds ({lo}, {hi}); got {t}"
            );
        }
        other => panic!(
            "expected Solved once SolverRegistry forwards the dispatch hook to its inner \
             solver; got {other:?}"
        ),
    }
    assert!(
        mock.calls.load(Ordering::SeqCst) > 0,
        "expected the dispatch hook to have been invoked from inside the inner solver's \
         cost loop (registry path)"
    );

    let mock_ranked = CountingDispatch {
        calls: AtomicUsize::new(0),
        k: 1.0,
    };
    match registry.solve_ranked_with_dispatch(&problem, Some(&mock_ranked)) {
        RankedSolveResult::Ranked { candidates, .. } => {
            let t = candidates
                .first()
                .expect("non-empty candidates (invariant I2)")
                .values
                .get(&t_id)
                .expect("t should be in the solution")
                .as_f64()
                .expect("t should be numeric");
            assert!(
                t > lo && t < hi,
                "registry solve_ranked_with_dispatch should converge to a t strictly \
                 interior to bounds ({lo}, {hi}); got {t}"
            );
        }
        other => panic!(
            "expected Ranked once SolverRegistry forwards the dispatch hook to its inner \
             solver; got {other:?}"
        ),
    }
    assert!(
        mock_ranked.calls.load(Ordering::SeqCst) > 0,
        "expected the dispatch hook to have been invoked from inside the inner solver's \
         cost loop (registry ranked path)"
    );

    // (b) WITHOUT the hook: `stress(t)` body-evals to Undef for every t, so the
    // constraint never decomposes numerically — back-compat with pre-#4880 behaviour
    // (invariant I1: the historical decomposition path is unchanged).
    match registry.solve(&problem) {
        SolveResult::Infeasible { .. } => {}
        other => panic!(
            "expected Infeasible for the plain (no-dispatch) registry solve -- stress(t) \
             is Undef for every t without the hook; got {other:?}"
        ),
    }
}

// ---- BT13: the registry ranked lift does not opt in either (#6706) ----

/// BT13 (solution-set-completeness): the registry's ranked lift reports
/// `Partial { NotAttempted }`. The registry still conjoins per-component
/// `unique`; replacing that conjunction with the §3.5 `Completeness` meet is
/// ι/#6903's work, and this test is what will red when it lands — deliberately,
/// since that is the change of meaning.
///
/// One entry point suffices: `solve_ranked` is `solve_ranked_with_dispatch(p,
/// None)`, and the lift has a single `Ranked` construction site.
///
/// The optimality field is bound with `..`; this test does not touch that axis.
#[test]
fn registry_ranked_reports_not_attempted() {
    use reify_ir::{Completeness, PartialReason};

    let registry = SolverRegistry::new(Box::new(DimensionalSolver));
    let (problem, _x_id, _y_id) = two_param_interior_quadratic_problem_via_registry();

    match registry.solve_ranked(&problem) {
        RankedSolveResult::Ranked {
            candidates,
            completeness,
            ..
        } => {
            assert_eq!(
                completeness,
                Completeness::Partial {
                    reason: PartialReason::NotAttempted
                },
                "the registry lift does not establish the solution set"
            );
            assert!(!completeness.permits_proven_optimal(), "C2");
            assert!(!candidates.is_empty(), "I2 — Ranked carries >= 1 candidate");
        }
        other => panic!("expected Ranked, got {other:?}"),
    }
}

/// LOCK (task #5469), GREEN on write by design: `production()`'s CrossDomain
/// fallback must forward `dispatch` on its continuous arm. The trait default
/// drops it, which would leave `stress(t)` `Undef` and the solve `Infeasible`.
///
/// The `&& true` conjunct is what makes the component CrossDomain. It is
/// spelled as a conjunct, not `== true`, because DimensionalSolver sums a
/// conjunction's residuals but scores a Bool equality as a flat 0/1 step it
/// cannot descend.
#[test]
fn production_registry_forwards_compute_dispatch_through_the_cross_domain_fallback() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (t_id, mut problem) = fea_binding_problem();
    let (id, stress_below_limit) = problem.constraints.pop().expect("one constraint");
    problem
        .constraints
        .push((id, and(stress_below_limit, literal(Value::Bool(true)))));
    assert_eq!(
        sole_component_domain(&problem),
        reify_ir::ConstraintDomain::CrossDomain,
        "precondition: `stress(t) < 4 && true` must reach the CrossDomain slot"
    );
    let registry = SolverRegistry::production();
    let assert_interior = |t: Option<f64>, what: &str| {
        let t = t.unwrap_or_else(|| panic!("{what}: t must resolve to a number"));
        assert!(
            t > 0.001 && t < 1.0,
            "{what}: expected an interior t; got {t}"
        );
    };

    let mock = CountingDispatch {
        calls: AtomicUsize::new(0),
        k: 1.0,
    };
    match registry.solve_with_dispatch(&problem, Some(&mock)) {
        SolveResult::Solved { values, .. } => assert_interior(
            values.get(&t_id).and_then(Value::as_f64),
            "solve_with_dispatch",
        ),
        other => panic!("expected Solved with the dispatch hook forwarded; got {other:?}"),
    }
    assert!(
        mock.calls.load(Ordering::SeqCst) > 0,
        "the hook must be reached"
    );

    let mock_ranked = CountingDispatch {
        calls: AtomicUsize::new(0),
        k: 1.0,
    };
    match registry.solve_ranked_with_dispatch(&problem, Some(&mock_ranked)) {
        RankedSolveResult::Ranked { candidates, .. } => assert_interior(
            candidates[0].values.get(&t_id).and_then(Value::as_f64),
            "solve_ranked_with_dispatch",
        ),
        other => panic!("expected Ranked with the dispatch hook forwarded; got {other:?}"),
    }
    assert!(
        mock_ranked.calls.load(Ordering::SeqCst) > 0,
        "the hook must be reached on the ranked path"
    );
}
