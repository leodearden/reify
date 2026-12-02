#[cfg(test)]
mod tests {
    use reify_ir::{ResolutionProblem, ValueMap};

    use crate::test_support::{
        CountingDispatch, fea_binding_problem, joint_drive_dependent_cell_fixture, trial_model,
    };

    #[test]
    fn build_trial_values_inserts_auto_params() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, Value};

        let thickness_id = ValueCellId::new("Bracket", "thickness");
        let width_id = ValueCellId::new("Bracket", "width");

        // Base map has width=80mm
        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let params = vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: Some((0.001, 0.1)),
            free: false,
        }];

        let trial = build_trial_values(&trial_model(&base, &params, &[]), &[0.005]);

        // Auto param should be inserted with correct dimension
        let thickness = trial.get(&thickness_id).expect("thickness should exist");
        match thickness {
            &Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 0.005).abs() < 1e-15,
                    "si_value should be 0.005, got {}",
                    si_value
                );
                assert_eq!(dimension, DimensionVector::LENGTH);
            }
            other => panic!("expected Scalar, got {:?}", other),
        }

        // Non-auto value should be preserved
        let width = trial.get(&width_id).expect("width should be preserved");
        match width {
            &Value::Scalar { si_value, .. } => {
                assert!((si_value - 0.080).abs() < 1e-15, "width should be 0.080");
            }
            other => panic!("expected Scalar, got {:?}", other),
        }
    }

    #[test]
    fn build_trial_values_multi_param_regression() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, Value};

        let thickness_id = ValueCellId::new("Bracket", "thickness");
        let angle_id = ValueCellId::new("Bracket", "angle");
        let width_id = ValueCellId::new("Bracket", "width");

        // Base map has a pre-existing non-auto value (width=80mm)
        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let params = vec![
            AutoParam {
                id: thickness_id.clone(),
                param_type: Type::length(),
                bounds: Some((0.001, 0.1)),
                free: false,
            },
            AutoParam {
                id: angle_id.clone(),
                param_type: Type::angle(),
                bounds: Some((0.0, std::f64::consts::PI)),
                free: false,
            },
        ];

        let trial = build_trial_values(&trial_model(&base, &params, &[]), &[0.005, 1.2]);

        // First auto param: length with correct dimension
        let thickness = trial.get(&thickness_id).expect("thickness should exist");
        match thickness {
            &Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 0.005).abs() < 1e-15,
                    "thickness si_value should be 0.005, got {}",
                    si_value
                );
                assert_eq!(dimension, DimensionVector::LENGTH);
            }
            other => panic!("expected Scalar for thickness, got {:?}", other),
        }

        // Second auto param: angle with correct dimension
        let angle = trial.get(&angle_id).expect("angle should exist");
        match angle {
            &Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 1.2).abs() < 1e-15,
                    "angle si_value should be 1.2, got {}",
                    si_value
                );
                assert_eq!(dimension, DimensionVector::ANGLE);
            }
            other => panic!("expected Scalar for angle, got {:?}", other),
        }

        // Non-auto value should be preserved unchanged
        let width = trial.get(&width_id).expect("width should be preserved");
        match width {
            &Value::Scalar { si_value, .. } => {
                assert!(
                    (si_value - 0.080).abs() < 1e-15,
                    "width should remain 0.080, got {}",
                    si_value
                );
            }
            other => panic!("expected Scalar for width, got {:?}", other),
        }
    }

    #[test]
    fn build_trial_values_empty_params() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, ValueCellId};
        use reify_ir::Value;

        let width_id = ValueCellId::new("Bracket", "width");

        // Base map has one pre-existing value
        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        // Empty params slice — should return base unchanged
        let trial = build_trial_values(&trial_model(&base, &[], &[]), &[]);

        // Base value preserved
        let width = trial.get(&width_id).expect("width should be preserved");
        match width {
            &Value::Scalar { si_value, .. } => {
                assert!(
                    (si_value - 0.080).abs() < 1e-15,
                    "width should remain 0.080, got {}",
                    si_value
                );
            }
            other => panic!("expected Scalar for width, got {:?}", other),
        }
    }

    /// `TrialModel::from_problem` must wire the problem's autos, current values
    /// and `dependent_cells`: a model that dropped the cells would hand back
    /// `line_cost`'s stale base value (999.0) at every trial point. The other two
    /// inputs, `functions` and `dispatch`, are pinned by the next test.
    #[test]
    fn trial_model_from_problem_folds_the_problems_dependent_cells_at_the_trial_point() {
        use super::{TrialModel, build_trial_values};
        use reify_core::DimensionVector;
        use reify_ir::Value;

        let (auto_params, constraints, base, dependent_cells, objective) =
            joint_drive_dependent_cell_fixture();
        let q_id = auto_params[0].id.clone();
        let line_cost_id = dependent_cells[0].0.clone();
        let problem = ResolutionProblem {
            auto_params,
            constraints,
            current_values: base.clone(),
            objective: Some(objective),
            functions: vec![].into(),
            dependent_cells,
        };
        let model = TrialModel::from_problem(&problem, None);

        let mut line_costs = Vec::new();
        for q in [2.0_f64, 8.0_f64] {
            let values = build_trial_values(&model, &[q]);

            assert_eq!(
                values.get(&q_id),
                Some(&Value::Scalar {
                    si_value: q,
                    dimension: DimensionVector::DIMENSIONLESS,
                }),
                "the auto must hold the trial scalar with its declared dimension"
            );
            for (id, v) in base.iter() {
                if id != &line_cost_id {
                    assert_eq!(
                        values.get(id),
                        Some(v),
                        "base-only cell {id:?} must pass through"
                    );
                }
            }
            assert_eq!(values.len(), base.len() + 1, "only the auto may be added");

            // line_cost = unit_cost * q, with unit_cost = 0.5 USD in the fixture.
            let want = 0.5 * q;
            match values.get(&line_cost_id) {
                Some(&Value::Scalar {
                    si_value,
                    dimension,
                }) => {
                    assert!(
                        (si_value - want).abs() < 1e-12,
                        "line_cost at q={q} must be recomputed as 0.5*q = {want}, got \
                         {si_value} (999.0 means `from_problem` dropped the dependent cells)"
                    );
                    assert_eq!(dimension, DimensionVector::MONEY);
                    line_costs.push(si_value);
                }
                other => panic!("expected a Scalar at line_cost, got {other:?}"),
            }
        }
        assert_ne!(
            line_costs[0], line_costs[1],
            "the dependent cell must differ between the two trial points"
        );
    }

    /// `TrialModel::from_problem` must also wire the problem's `functions` and
    /// the caller's `dispatch`. The dependent cell here is `stress(t)`, an
    /// `@optimized` stub whose body is `Undef`: it folds to `K / t` only when the
    /// call finds `stress` among the functions AND the dispatcher answers its
    /// target. A model that dropped either input folds `Undef` instead.
    #[test]
    fn trial_model_from_problem_evaluates_dependent_cells_with_the_problems_functions_and_dispatch()
    {
        use super::{TrialModel, build_trial_values};
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{CompiledExpr, Value};
        use std::sync::atomic::AtomicUsize;

        let (t_id, mut problem) = fea_binding_problem();
        let stress_id = ValueCellId::new("Bracket", "stress");
        problem.current_values.insert(
            stress_id.clone(),
            Value::Scalar {
                si_value: 999.0,
                dimension: DimensionVector::DIMENSIONLESS,
            },
        );
        problem.dependent_cells = vec![(
            stress_id.clone(),
            CompiledExpr::user_function_call(
                "stress".to_string(),
                vec![CompiledExpr::value_ref(t_id, Type::length())],
                Type::dimensionless_scalar(),
            ),
        )];
        let dispatch = CountingDispatch {
            calls: AtomicUsize::new(0),
            k: 1.0,
        };
        let model = TrialModel::from_problem(&problem, Some(&dispatch));

        for t in [0.25_f64, 0.5_f64] {
            let want = 1.0 / t;
            match build_trial_values(&model, &[t]).get(&stress_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - want).abs() < 1e-12,
                    "stress at t={t} must fold to K/t = {want}, got {si_value} \
                     (999.0 means `from_problem` dropped the dependent cells)"
                ),
                other => panic!(
                    "stress at t={t} must fold to the dispatched Scalar {want}, got \
                     {other:?} (Undef means `from_problem` dropped `functions` or \
                     `dispatch`)"
                ),
            }
        }
    }

    /// The x ↔ auto_params mapping is positional, so an `x` of the wrong
    /// length names no point at all: it must be refused, not truncated to
    /// whichever autos happen to have a coordinate.
    #[test]
    #[should_panic(expected = "the mapping is positional")]
    fn build_trial_values_refuses_an_x_that_does_not_match_auto_params() {
        use super::build_trial_values;
        use reify_core::{Type, ValueCellId};
        use reify_ir::AutoParam;

        let params = vec![
            AutoParam {
                id: ValueCellId::new("Bracket", "thickness"),
                param_type: Type::length(),
                bounds: Some((0.001, 0.1)),
                free: false,
            },
            AutoParam {
                id: ValueCellId::new("Bracket", "angle"),
                param_type: Type::angle(),
                bounds: Some((0.0, std::f64::consts::PI)),
                free: false,
            },
        ];
        let base = ValueMap::new();

        let _ = build_trial_values(&trial_model(&base, &params, &[]), &[0.005]);
    }

    /// Assert two `ValueMap`s hold exactly the same keys bound to exactly the
    /// same values — the teeth behind BT-2's "byte-identical" claim (a
    /// per-key spot check would not catch an EXTRA key the fold inserted).
    #[track_caller]
    fn assert_same_value_map(actual: &ValueMap, expected: &ValueMap, ctx: &str) {
        assert_eq!(
            actual.len(),
            expected.len(),
            "{ctx}: key COUNT differs — actual {:?} vs expected {:?}",
            actual.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            expected.iter().map(|(k, _)| k).collect::<Vec<_>>(),
        );
        for (id, want) in expected.iter() {
            let got = actual
                .get(id)
                .unwrap_or_else(|| panic!("{ctx}: expected key {id:?} is missing"));
            assert_eq!(got, want, "{ctx}: value at {id:?} differs");
        }
    }

    /// BT-2 (PRD §6.2 second INVARIANT) — an empty `dependent_cells` leaves
    /// `build_trial_values` byte-identical to its pre-β 3-arg behaviour.
    ///
    /// This is the regression fence for every non-clustered solve, which is
    /// almost all of them: they must take exactly the path they took before.
    /// The three legacy `build_trial_values_*` tests above already witness the
    /// empty case per-key; this one adds whole-map equality, so an extra key
    /// leaking in from a future fold cannot slip through.
    #[test]
    fn empty_dependent_cells_leaves_build_trial_values_byte_identical() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, Value};

        let thickness_id = ValueCellId::new("Bracket", "thickness");
        let angle_id = ValueCellId::new("Bracket", "angle");
        let width_id = ValueCellId::new("Bracket", "width");

        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let params = vec![
            AutoParam {
                id: thickness_id.clone(),
                param_type: Type::length(),
                bounds: Some((0.001, 0.1)),
                free: false,
            },
            AutoParam {
                id: angle_id.clone(),
                param_type: Type::angle(),
                bounds: Some((0.0, std::f64::consts::PI)),
                free: false,
            },
        ];

        // Hand-built expectation: base ++ the trial autos, nothing else.
        let mut expected = base.clone();
        expected.insert(
            thickness_id,
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
        );
        expected.insert(
            angle_id,
            Value::Scalar {
                si_value: 1.2,
                dimension: DimensionVector::ANGLE,
            },
        );

        assert_same_value_map(
            &build_trial_values(&trial_model(&base, &params, &[]), &[0.005, 1.2]),
            &expected,
            "multi-param, empty dependent_cells",
        );

        // Empty params AND empty dependent_cells: the base map, untouched.
        assert_same_value_map(
            &build_trial_values(&trial_model(&base, &[], &[]), &[]),
            &base,
            "empty params, empty dependent_cells",
        );
    }

    /// The hostile auto-collision fixture shared by the three BT-2 collision
    /// tests below.
    ///
    /// Returns `(auto id, base values, auto params, dependent cells)` for a
    /// malformed `dependent_cells` list whose SOLE entry is keyed on the AUTO's
    /// own id — a list reify-eval's `build_dependent_cells` would never emit,
    /// since stage (a) drops autos by construction.  The entry evaluates to
    /// `unit_cost * unit_cost` = 0.5 * 0.5 = 0.25, which is neither trial point,
    /// so a clobber is unmistakable.
    ///
    /// One fixture, three tests: the unconditional helper-level test, and the
    /// two cfg-gated end-to-end siblings that drive `build_trial_values`. They
    /// must stay on the SAME hostile input or the profile halves stop being
    /// comparable.
    fn hostile_auto_collision_fixture() -> (
        reify_core::ValueCellId,
        ValueMap,
        Vec<reify_ir::AutoParam>,
        Vec<(reify_core::ValueCellId, reify_ir::CompiledExpr)>,
    ) {
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, BinOp, CompiledExpr, Value};

        let q_id = ValueCellId::new("Rivet", "quantity_produced");
        let unit_cost_id = ValueCellId::new("Rivet", "unit_cost");

        let mut base = ValueMap::new();
        base.insert(
            unit_cost_id.clone(),
            Value::Scalar {
                si_value: 0.5,
                dimension: DimensionVector::MONEY,
            },
        );

        let auto_params = vec![AutoParam {
            id: q_id.clone(),
            param_type: Type::dimensionless_scalar(),
            bounds: Some((1.0, 100.0)),
            free: true,
        }];

        let money = Type::Scalar {
            dimension: DimensionVector::MONEY,
        };
        let hostile = vec![(
            q_id.clone(),
            CompiledExpr::binop(
                BinOp::Mul,
                CompiledExpr::value_ref(unit_cost_id.clone(), money.clone()),
                CompiledExpr::value_ref(unit_cost_id, money),
                Type::dimensionless_scalar(),
            ),
        )];

        (q_id, base, auto_params, hostile)
    }

    /// BT-2 never-overwrite-auto INVARIANT — the half that is assertable in
    /// EVERY profile (task #5721 item 3).
    ///
    /// The collision contract has two halves: an ALARM (debug trips a
    /// `debug_assert!` so a reify-eval membership regression cannot reach
    /// production quietly) and a SKIP (the entry is passed over and the
    /// solver's own value survives, so a drifted list degrades rather than
    /// silently corrupting the point Nelder-Mead thinks it is evaluating).
    ///
    /// Before #5721 only the alarm was reachable under `cargo test`: the
    /// per-cell `debug_assert!(false, ...)` panicked at the FIRST collision, so
    /// every assertion about the skip lived downstream of an unconditional
    /// panic and was dead code in the debug profile — which is the profile a
    /// bare `cargo test -p reify-constraints` and every `DF_VERIFY_ROLE=task`
    /// verify run. The skip half was therefore only exercised at merge, where
    /// verify.sh's `--profile both` reaches release.
    ///
    /// [`super::fold_dependent_cells_skipping_collisions`] hoists the collision
    /// DECISION out from behind that assert and returns the skipped ids, so
    /// both halves become assertable here with NO cfg gate and NO
    /// `should_panic`:
    ///
    /// * the returned list is exactly the colliding id — this is where "the
    ///   alarm NAMES the offending cell" is actually pinned, in every profile.
    ///   (The `should_panic` substring never contained the cell name; only the
    ///   formatted message it is a substring of does.)
    /// * the map still holds the trial scalar, not the folded expression's
    ///   value — the release-side skip-and-preserve contract.
    ///
    /// The end-to-end wiring through the real `build_trial_values` call site
    /// stays pinned by the two cfg-gated siblings below; this test deliberately
    /// exercises the extracted helper instead, because that is the only way to
    /// observe the fold BODY running past a collision in a debug build.
    #[test]
    fn fold_skips_a_colliding_cell_and_keeps_the_solver_value_in_either_profile() {
        use reify_core::DimensionVector;
        use reify_ir::Value;

        let (q_id, base, _auto_params, hostile) = hostile_auto_collision_fixture();

        for trial in [2.0_f64, 8.0_f64] {
            // Mirror the state `build_trial_values` hands the fold: the base
            // cells, plus the trial auto already inserted.
            let mut values = base.clone();
            values.insert(
                q_id.clone(),
                Value::Scalar {
                    si_value: trial,
                    dimension: DimensionVector::DIMENSIONLESS,
                },
            );

            let skipped = super::fold_dependent_cells_skipping_collisions(
                &mut values,
                &hostile,
                &[],
                |id| id == &q_id,
                None,
            );

            assert_eq!(
                skipped,
                vec![q_id.clone()],
                "the fold must REPORT the colliding cell by id, so the debug \
                 alarm has something to name and a release build still has a \
                 seam a caller could observe; got {skipped:?}"
            );

            match values.get(&q_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - trial).abs() < 1e-12,
                    "the fold must NEVER overwrite an auto param's trial \
                     scalar: expected {trial}, got {si_value}. A dependent-cell \
                     id colliding with an auto id means upstream membership \
                     drifted; the trial point must still win (0.25 here would \
                     be the folded expression clobbering it)."
                ),
                other => panic!("expected a Scalar at the auto id, got {other:?}"),
            }
        }
    }

    /// BT-2 never-overwrite-auto INVARIANT (PRD §6.2 first INVARIANT) — the
    /// DEBUG half: the alarm must FIRE on the production path.
    ///
    /// Hands the fold a hostile/malformed `dependent_cells` list whose entry id
    /// COLLIDES with an auto param — a list reify-eval's `build_dependent_cells`
    /// would never emit, since stage (a) drops autos by construction. This
    /// guards against upstream membership DRIFT, not against today's contract,
    /// which is exactly why it must be enforced rather than assumed.
    ///
    /// Drives the REAL `build_trial_values` call site rather than the extracted
    /// helper, so what is pinned here is the end-to-end wiring: a membership
    /// regression reaching `build_trial_values` must trip the `debug_assert!`
    /// rather than pass quietly into production.
    ///
    /// What this pins, precisely: that the alarm fires, and that its message
    /// contains "collides with an auto param". It does NOT pin that the alarm
    /// NAMES the offending cell — `should_panic` matches a substring of the
    /// formatted message, and this substring never contained the cell name. The
    /// cell-naming, and the skip-and-preserve behaviour, are pinned in EVERY
    /// profile by
    /// `fold_skips_a_colliding_cell_and_keeps_the_solver_value_in_either_profile`
    /// above.
    ///
    /// One trial point suffices: the panic is unconditional on the collision,
    /// so looping would add nothing, and any assertion placed after the call
    /// would be unreachable. The surviving-trial-scalar half lives in the
    /// `#[cfg(not(debug_assertions))]` sibling below.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "collides with an auto param")]
    fn fold_collision_alarm_fires_on_the_production_path_in_debug() {
        use super::build_trial_values;

        let (_q_id, base, auto_params, hostile) = hostile_auto_collision_fixture();

        let _ = build_trial_values(&trial_model(&base, &auto_params, &hostile), &[2.0_f64]);
    }

    /// BT-2 never-overwrite-auto INVARIANT (PRD §6.2 first INVARIANT) — the
    /// RELEASE half: end-to-end, the trial scalar SURVIVES a collision.
    ///
    /// Same hostile fixture, same `build_trial_values` call site. In release
    /// there is no alarm, so the call runs to completion and the fold must have
    /// skipped the colliding entry rather than clobbering the auto with the
    /// expression's 0.25. Silently clobbering it would corrupt the point
    /// Nelder-Mead thinks it is evaluating, and the corruption would be
    /// invisible — the solver would report a solved auto it never actually
    /// tested.
    ///
    /// This is the profile `DF_VERIFY_ROLE=merge` reaches via verify.sh's
    /// `--profile both`; keeping this sibling is what stops the split from
    /// trading away coverage that exists today. The same skip-and-preserve
    /// contract is pinned at the helper level in EVERY profile by
    /// `fold_skips_a_colliding_cell_and_keeps_the_solver_value_in_either_profile`
    /// above — this sibling adds that the wiring THROUGH `build_trial_values`
    /// still delivers it.
    #[cfg(not(debug_assertions))]
    #[test]
    fn fold_keeps_the_trial_scalar_on_the_production_path_in_release() {
        use super::build_trial_values;
        use reify_ir::Value;

        let (q_id, base, auto_params, hostile) = hostile_auto_collision_fixture();

        for trial in [2.0_f64, 8.0_f64] {
            let values = build_trial_values(&trial_model(&base, &auto_params, &hostile), &[trial]);
            match values.get(&q_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - trial).abs() < 1e-12,
                    "the fold must NEVER overwrite an auto param's trial \
                     scalar: expected {trial}, got {si_value}. A dependent-cell \
                     id colliding with an auto id means upstream membership \
                     drifted; the trial point must still win."
                ),
                other => panic!("expected a Scalar at the auto id, got {other:?}"),
            }
        }
    }

    /// BT-7(b) (PRD §5 decision 5) — the solver-side half of the `@optimized`
    /// exclusion: a cell that reify-eval's membership rule left OUT of
    /// `dependent_cells` must keep its base value across every trial point.
    ///
    /// An `@optimized` cell's value comes from the compute-dispatch registry, and
    /// the contract is a MEMBERSHIP rule: reify-eval decides, once, which cells the
    /// solver may re-fold, and an `@optimized` cell is not one of them — its
    /// dispatched result is authoritative for the whole solve and must survive every
    /// trial point untouched. (Task #4880 note: `build_trial_values` no longer
    /// *inherently* lacks a registry — it now folds through [`ctx_with`], which can
    /// carry a `reify_ir::ComputeDispatch` hook. That does not weaken this test: the
    /// invariant asserted here is exclusion from `dependent_cells`, not the absence
    /// of a dispatcher.) The membership rule
    /// (asserted end-to-end by reify-eval's
    /// `dependent_cells_excludes_optimized_userfunctioncall_cell`) keeps it out
    /// of the list; THIS test pins the consequence at the fold: absent means
    /// frozen, with no bypass path back in.
    #[test]
    fn fold_leaves_cells_absent_from_dependent_cells_untouched() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, BinOp, CompiledExpr, Value};

        let q_id = ValueCellId::new("Rivet", "quantity_produced");
        let unit_cost_id = ValueCellId::new("Rivet", "unit_cost");
        let line_cost_id = ValueCellId::new("Rivet", "line_cost");
        // Stands in for an @optimized cell: excluded from `dependent_cells`,
        // its value having come from the compute-dispatch registry.
        let dispatched_id = ValueCellId::new("Rivet", "opt_cost");

        let money = Type::Scalar {
            dimension: DimensionVector::MONEY,
        };

        let mut base = ValueMap::new();
        base.insert(
            unit_cost_id.clone(),
            Value::Scalar {
                si_value: 0.5,
                dimension: DimensionVector::MONEY,
            },
        );
        base.insert(
            dispatched_id.clone(),
            Value::Scalar {
                si_value: 42.0,
                dimension: DimensionVector::MONEY,
            },
        );

        let auto_params = vec![AutoParam {
            id: q_id.clone(),
            param_type: Type::dimensionless_scalar(),
            bounds: Some((1.0, 100.0)),
            free: true,
        }];

        // Only the plain coupled cell is present — mirroring what membership
        // emits once the @optimized cell has been dropped.
        let dependent_cells = vec![(
            line_cost_id.clone(),
            CompiledExpr::binop(
                BinOp::Mul,
                CompiledExpr::value_ref(unit_cost_id, money.clone()),
                CompiledExpr::value_ref(q_id, Type::dimensionless_scalar()),
                money,
            ),
        )];

        for trial in [2.0_f64, 8.0_f64] {
            let values = build_trial_values(
                &trial_model(&base, &auto_params, &dependent_cells),
                &[trial],
            );

            match values.get(&dispatched_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - 42.0).abs() < 1e-12,
                    "a cell absent from `dependent_cells` must keep its base \
                     (compute-dispatched) value at trial q={trial}: expected \
                     42.0, got {si_value}"
                ),
                other => panic!("expected the dispatched Scalar, got {other:?}"),
            }

            // Sanity: the cell that IS listed did move, so the test is not
            // passing merely because the fold never ran.
            match values.get(&line_cost_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - 0.5 * trial).abs() < 1e-12,
                    "the LISTED cell must be recomputed at q={trial}: expected \
                     {}, got {si_value}",
                    0.5 * trial
                ),
                other => panic!("expected a Scalar at line_cost, got {other:?}"),
            }
        }
    }
}
