//! Tracing integration tests for DimensionalSolver.
//!
//! Verifies that the solver emits the expected tracing events at the correct
//! levels. Uses a custom tracing::Subscriber that counts events by level,
//! following the pattern established in concurrent_eval.rs.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use reify_constraints::DimensionalSolver;
use reify_test_support::*;
use reify_core::Type;
use reify_ir::{AutoParam, BinOp, ConstraintSolver, ObjectiveSense, ObjectiveSet, ResolutionProblem, SolveResult, ValueMap};

/// Build a tracing subscriber that counts DEBUG and WARN level events from
/// `reify_constraints` targets.
///
/// Returns `(subscriber, debug_counter, warn_counter)`.  The counters are
/// shared via [`Arc`] so callers can read them after the subscriber has been
/// removed.
///
/// This is a thin wrapper around [`CountingSubscriberBuilder`] from
/// `reify_test_support`.  It replaces the former hand-rolled `EventCounter`
/// subscriber that always returned `Id::from_u64(1)` from `new_span` (a
/// correctness bug when multiple spans are created concurrently).
fn event_counting_subscriber() -> (impl tracing::Subscriber, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (subscriber, counters) = CountingSubscriberBuilder::new()
        .target_prefix("reify_constraints")
        .count_level(tracing::Level::DEBUG)
        .count_level(tracing::Level::WARN)
        .build();

    let debug_count = Arc::clone(&counters[&tracing::Level::DEBUG]);
    let warn_count = Arc::clone(&counters[&tracing::Level::WARN]);

    (subscriber, debug_count, warn_count)
}

/// Trigger MaxItersReached + has_objective via a 20-param problem starting
/// infeasible. Asserts that exactly 1 debug-level event is emitted (the
/// consolidated "solver completed" event).
///
/// Uses initially_feasible=false to ensure the fallback debug event at the
/// "optimizer drifted infeasible" path cannot fire — isolating the test to
/// only the solver-completed debug event(s).
///
/// With the current code this FAILS because two separate debug! calls fire:
/// one generic "solver completed" and one conditional "solver hit iteration limit".
#[test]
fn consolidated_debug_event_on_max_iters_reached() {
    let (subscriber, debug_count, _warn_count) = event_counting_subscriber();

    let solver = DimensionalSolver;

    // 20 parameters starting infeasible → max_iters = MAX_ITERS = 5000.
    // Nelder-Mead in 20 dimensions with sd_tolerance=1e-15 cannot converge
    // in 5000 iters, forcing MaxItersReached.
    let n_params: usize = 20;

    let ids: Vec<_> = (0..n_params)
        .map(|i| vcid("Part", &format!("q{}", i)))
        .collect();
    let refs: Vec<_> = (0..n_params)
        .map(|i| value_ref("Part", &format!("q{}", i)))
        .collect();

    // Constraints: each param in [10mm, 50mm]
    let mut constraints = Vec::new();
    for (i, r) in refs.iter().enumerate() {
        constraints.push((
            cnid("Part", (i * 2) as u32),
            gt(r.clone(), literal(mm(10.0))),
        ));
        constraints.push((
            cnid("Part", (i * 2 + 1) as u32),
            lt(r.clone(), literal(mm(50.0))),
        ));
    }

    // Maximize(sum) — pushes all params toward upper bound
    let sum_expr = refs
        .iter()
        .skip(1)
        .fold(refs[0].clone(), |acc, r| binop(BinOp::Add, acc, r.clone()));
    let objective = ObjectiveSet::single(ObjectiveSense::Maximize, sum_expr);

    // All params start at 5mm — infeasible (below 10mm constraint).
    // This ensures initially_feasible=false, so the fallback debug cannot fire.
    let mut current = ValueMap::new();
    for id in &ids {
        current.insert(id.clone(), mm(5.0));
    }

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: ids
            .iter()
            .map(|id| AutoParam {
                id: id.clone(),
                param_type: Type::length(),
                free: false,
            })
            .collect(),
        constraints,
        current_values: current,
        objective: Some(objective),
        functions: vec![].into(),
    };

    let _result = tracing::subscriber::with_default(subscriber, || solver.solve(&problem));

    // After consolidation, should emit exactly 1 debug event for the solve path.
    // Before consolidation, the MaxItersReached + has_objective path emits 2
    // debug events (one "solver completed" and one "solver hit iteration limit").
    let debug = debug_count.load(Ordering::Relaxed);
    assert_eq!(
        debug, 1,
        "expected exactly 1 consolidated debug event for MaxItersReached path, got {}",
        debug
    );
}

/// Regression guard: a normal successful solve (single-param feasibility)
/// should emit zero warn-level events. If a future change accidentally
/// adds a warn! to the normal solve path, this test catches it.
#[test]
fn normal_solve_emits_zero_warns() {
    let (subscriber, _debug_count, warn_count) = event_counting_subscriber();

    let solver = DimensionalSolver;

    let x_id = vcid("Bracket", "thickness");
    let x_ref = value_ref("Bracket", "thickness");

    // thickness > 2mm AND thickness < 20mm
    let gt_expr = gt(x_ref.clone(), literal(mm(2.0)));
    let lt_expr = lt(x_ref, literal(mm(20.0)));

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id.clone(),
            param_type: Type::length(),
            free: false,
        }],
        constraints: vec![(cnid("Bracket", 0), gt_expr), (cnid("Bracket", 1), lt_expr)],
        current_values: ValueMap::new(),
        objective: None,
        functions: vec![].into(),
    };

    let result = tracing::subscriber::with_default(subscriber, || solver.solve(&problem));

    // Normal solve must not emit any warns
    let warns = warn_count.load(Ordering::Relaxed);
    assert_eq!(
        warns, 0,
        "normal successful solve should emit 0 warns, got {}",
        warns
    );

    // Sanity: the solve should actually succeed
    assert!(
        matches!(result, SolveResult::Solved { .. }),
        "expected Solved, got {:?}",
        result
    );
}

/// Regression check: verify that `event_counting_subscriber()` (backed by
/// `CountingSubscriberBuilder`) does NOT count debug/warn events from foreign
/// (non-reify_constraints) targets.  This guards against flaky count
/// assertions when argmin or other transitive dependencies emit their own
/// tracing events during a solve.
#[test]
fn event_counter_ignores_foreign_targets() {
    let (subscriber, debug_count, warn_count) = event_counting_subscriber();

    tracing::subscriber::with_default(subscriber, || {
        // Emit events that mimic argmin internals — these should be ignored.
        tracing::debug!(target: "argmin::core", "foreign debug event");
        tracing::warn!(target: "argmin::solver::neldermead", "foreign warn event");
        // Also test a completely unrelated target
        tracing::debug!(target: "tokio::runtime", "another foreign debug");
    });

    let debugs = debug_count.load(Ordering::Relaxed);
    let warns = warn_count.load(Ordering::Relaxed);

    assert_eq!(
        debugs, 0,
        "EventCounter should ignore debug events from foreign targets, got {}",
        debugs
    );
    assert_eq!(
        warns, 0,
        "EventCounter should ignore warn events from foreign targets, got {}",
        warns
    );
}

fn nan_length() -> reify_ir::Value {
    meters(f64::NAN)
}

/// The executor.run() error path, reached through a NaN seed: every simplex
/// vertex is NaN (`build_simplex`'s clamp keeps a NaN), so the bound penalty
/// `(val − val.clamp(lo, hi))²` and the cost are NaN, and argmin's NelderMead
/// errors with "Reached unreachable point". The reason must carry that error
/// as "solver error: ...".
#[test]
fn executor_error_returns_no_progress_with_reason() {
    let x_id = vcid("Part", "x");
    let mut current = ValueMap::new();
    current.insert(x_id.clone(), nan_length());

    let problem = ResolutionProblem {
        dependent_cells: Vec::new(),
        auto_params: vec![AutoParam {
            id: x_id,
            param_type: Type::length(),
            free: false,
        }],
        constraints: vec![(
            cnid("Part", 0),
            gt(value_ref("Part", "x"), literal(mm(1.0))),
        )],
        current_values: current,
        objective: None,
        functions: vec![].into(),
    };

    match DimensionalSolver.solve(&problem) {
        SolveResult::NoProgress { reason } => assert!(
            reason.starts_with("solver error: "),
            "executor error reason should start with 'solver error: ', got: {reason}"
        ),
        other => panic!("a NaN seed must reach the executor-error path; got {other:?}"),
    }
}

/// A NaN-valued bound constraint is a typed failure, never a panic: no clamp
/// box is built from it, and the solve reports NoProgress or Infeasible.
#[test]
fn a_nan_bound_is_a_typed_failure_never_a_panic() {
    let x = || value_ref("Part", "x");
    let mut five_mm_seed = ValueMap::new();
    five_mm_seed.insert(vcid("Part", "x"), mm(5.0));
    let cases = [
        (
            "free x > NaN m",
            true,
            vec![gt(x(), literal(nan_length()))],
            ValueMap::new(),
        ),
        (
            "strict x > NaN m",
            false,
            vec![gt(x(), literal(nan_length()))],
            ValueMap::new(),
        ),
        (
            "free x < NaN m and x > 1mm",
            true,
            vec![and(
                lt(x(), literal(nan_length())),
                gt(x(), literal(mm(1.0))),
            )],
            ValueMap::new(),
        ),
        (
            "free x > NaN m from a 5mm seed",
            true,
            vec![gt(x(), literal(nan_length()))],
            five_mm_seed,
        ),
    ];
    for (label, free, constraints, current_values) in cases {
        let problem = ResolutionProblem {
            dependent_cells: Vec::new(),
            auto_params: vec![AutoParam {
                id: vcid("Part", "x"),
                param_type: Type::length(),
                free,
            }],
            constraints: constraints
                .into_iter()
                .zip(0..)
                .map(|(expr, index)| (cnid("Part", index), expr))
                .collect(),
            current_values,
            objective: None,
            functions: vec![].into(),
        };
        match catch_unwind(AssertUnwindSafe(|| DimensionalSolver.solve(&problem))) {
            Ok(SolveResult::NoProgress { .. } | SolveResult::Infeasible { .. }) => {}
            Ok(other) => panic!("{label}: expected NoProgress or Infeasible; got {other:?}"),
            Err(_) => panic!("{label}: the solve panicked"),
        }
    }
}
