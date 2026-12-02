//! The census of solves met inside another solve's trials (contract 6, a
//! view inside a view; leaf λ), from what the reference interpreter found
//! answering a snapshot's solve. A solve that ran trials of its own inside
//! a trial followed it: what it took in before its trials depended on the
//! trial's own supposition. A solve a trial deferred took in nothing that
//! did, and was answered where the trial's solve runs. Two solves that
//! each answer "cycle", a trial of each having deferred the other, are a
//! mutually dependent pair (contract 7.7).

use std::collections::BTreeSet;

use reify_eval_core::Failure;

use super::design::{ModelPath, ToyKind};
use super::expected::Expect;
use super::reach::Shape;
use super::reference::{Reference, Trial};

/// The shapes of nesting that the trials of the solve at `solve`, answered
/// in `reference`, reached.
pub fn shapes(reference: &mut Reference, solve: &ModelPath) -> BTreeSet<Shape> {
    let mut reached = BTreeSet::new();
    let mut deferred = BTreeSet::new();
    for trial in reference.trials(solve) {
        if follows(trial) {
            reached.insert(Shape::InnerSolveFollowedOuterTrial);
        }
        for deferral in trial.deferrals() {
            let answered = deferral.answer.as_ref();
            if answered.is_some_and(|answer| !matches!(answer.outcome, Expect::Failure(_))) {
                reached.insert(Shape::InnerSolveDeferred);
            }
            deferred.insert(deferral.path.clone());
        }
    }
    let mutual = deferred.iter().any(|other| {
        other != solve
            && is_cycle(reference, solve)
            && is_cycle(reference, other)
            && defers(reference, other, solve)
    });
    if mutual {
        reached.insert(Shape::MutuallyDependentSolves);
    }
    reached
}

/// Whether a solve answered in `trial` ran trials of its own there: what
/// it took in before its trials depended on the trial's own supposition.
/// A probe that did is another view-opener, not a solve this census
/// counts.
fn follows(trial: &Trial) -> bool {
    let mut inner = trial.reference().openers_tried();
    inner.any(|(opener, _)| {
        trial
            .answers()
            .any(|(path, answer)| path == opener && answer.node == Some(ToyKind::Solve))
    })
}

/// Whether the solve at `solve` answers "cycle" in `reference`.
fn is_cycle(reference: &mut Reference, solve: &ModelPath) -> bool {
    let answer = reference.answer(solve);
    answer.is_ok_and(|answer| answer.outcome == Expect::Failure(Failure::Cycle))
}

/// Whether a trial of the solve at `solve` in `reference` deferred the
/// solve at `other`.
fn defers(reference: &Reference, solve: &ModelPath, other: &ModelPath) -> bool {
    let trials = reference.trials(solve).iter();
    trials
        .flat_map(Trial::deferrals)
        .any(|deferral| deferral.path == *other)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::design::*;
    use super::super::generator::gate_cases;
    use super::super::reach::Shape;
    use super::super::reference::Reference;
    use super::shapes;

    /// The shapes this census counts.
    const NESTING: [Shape; 3] = [
        Shape::InnerSolveFollowedOuterTrial,
        Shape::MutuallyDependentSolves,
        Shape::InnerSolveDeferred,
    ];

    fn at(steps: &[&str]) -> ModelPath {
        path("r", steps.iter().map(|name| step(name)))
    }

    /// What the census finds for each of `solves`, answered in that order
    /// in a reference over `design`.
    fn census(design: Inputs, solves: &[&[&str]]) -> BTreeSet<Shape> {
        let mut reference = Reference::new(design);
        let mut found = BTreeSet::new();
        for solve in solves {
            let solve = at(solve);
            reference.answer(&solve).expect("the design is valid");
            found.extend(shapes(&mut reference, &solve));
        }
        found
    }

    /// Root scope `r` over the members `held`, beside the named ints
    /// `ints`.
    fn r(held: Val, ints: &[(&str, i64)]) -> Inputs {
        let mut design = inputs([(root("r"), declaration(scope("r.m"))), (named("r.m"), held)]);
        design.extend(ints.iter().map(|(name, value)| (named(name), int(*value))));
        design
    }

    /// A problem over the int `candidates`, with one constraint.
    fn over(candidates: impl IntoIterator<Item = i64>) -> Val {
        problem(candidates.into_iter().map(|n| vec![Part::Int(n)]), 1)
    }

    /// A solve of the problem input `problem` over the sibling `unknown`,
    /// constrained by the sibling `constraint`.
    fn solve_of(problem: &str, unknown: &str, constraint: &str) -> Decl {
        solve(
            input(problem),
            [declarer([step(unknown)])],
            [declarer([step(constraint)])],
        )
    }

    /// The solve s of n over 4, 3 and 2, whose constraint reads
    /// elems/[0]/m, beside elems, a collection counting n whose element
    /// holds the solve t of m over 0 to 5, whose constraint reads m and
    /// the count passed down to it.
    fn following() -> Inputs {
        let held = members([
            (step("s"), solve_of("outer", "n", "k")),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (
                step("elems"),
                collection(declarer([step("n")]), input("el")),
            ),
            (
                step("k"),
                cell([
                    declarer([step("elems"), index(0), step("m")]),
                    input("minus"),
                ]),
            ),
        ]);
        let mut element = scope("el.m");
        element
            .bindings
            .insert(String::from("count"), passed("count", []));
        let element_members = members([
            (step("t"), solve_of("inner", "m", "q")),
            (step("m"), solved_int(declarer([step("t")]), 0)),
            (
                step("q"),
                cell([declarer([step("m")]), passed("count", []), input("off")]),
            ),
        ]);
        let mut design = r(held, &[("minus", -2), ("off", -5)]);
        design.insert(named("el"), declaration(element));
        design.insert(named("el.m"), element_members);
        design.insert(named("outer"), over([4, 3, 2]));
        design.insert(named("inner"), over(0..=5));
        design
    }

    /// The solve s of n, whose constraint reads n and d/j, beside the
    /// scope d holding the solve t of j, whose constraint reads only j.
    fn deferring() -> Inputs {
        let held = members([
            (step("s"), solve_of("outer", "n", "k")),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (step("d"), scope("d.m")),
            (
                step("k"),
                cell([
                    declarer([step("n")]),
                    declarer([step("d"), step("j")]),
                    input("minus"),
                ]),
            ),
        ]);
        let d = members([
            (step("t"), solve_of("inner", "j", "c")),
            (step("j"), solved_int(declarer([step("t")]), 0)),
            (step("c"), cell([declarer([step("j")]), input("minus_j")])),
        ]);
        let mut design = r(held, &[("minus", -5), ("minus_j", -2)]);
        design.insert(named("d.m"), d);
        design.insert(named("outer"), over(1..=3));
        design.insert(named("inner"), over(1..=3));
        design
    }

    /// The solves a and b, each constrained by a cell over the other's
    /// unknown.
    fn mutual() -> Inputs {
        let pair = |own: &str, other: &str| {
            let (unknown, constraint) = (format!("{own}u"), format!("k{own}"));
            [
                (step(own), solve_of("problem", &unknown, &constraint)),
                (step(&unknown), solved_int(declarer([step(own)]), 0)),
                (
                    step(&constraint),
                    cell([declarer([step(&format!("{other}u"))])]),
                ),
            ]
        };
        let held = members(pair("a", "b").into_iter().chain(pair("b", "a")));
        let mut design = r(held, &[]);
        design.insert(named("problem"), over(1..=2));
        design
    }

    /// The solve s of n, whose constraint reads only n: one view deep.
    fn one_view_deep() -> Inputs {
        let held = members([
            (step("s"), solve_of("problem", "n", "k")),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (step("k"), cell([declarer([step("n")]), input("minus")])),
        ]);
        let mut design = r(held, &[("minus", -3)]);
        design.insert(named("problem"), over([1, 4, 7]));
        design
    }

    #[test]
    fn a_solve_whose_trials_hold_a_solve_that_follows_them_reaches_that_shape_alone() {
        let found = census(following(), &[&["s"]]);
        assert_eq!(found, BTreeSet::from([Shape::InnerSolveFollowedOuterTrial]));
    }

    #[test]
    fn a_solve_whose_trials_defer_a_solve_reaches_that_shape_alone() {
        let found = census(deferring(), &[&["s"]]);
        assert_eq!(found, BTreeSet::from([Shape::InnerSolveDeferred]));
        let found = census(deferring(), &[&["d", "t"], &["s"]]);
        assert_eq!(
            found,
            BTreeSet::from([Shape::InnerSolveDeferred]),
            "the inner solve answered first, its own trials hold no solve"
        );
    }

    #[test]
    fn two_solves_each_deferring_the_other_reach_that_shape_alone() {
        for solves in [[["a"], ["b"]], [["b"], ["a"]]] {
            let solves = solves.each_ref().map(|solve| solve.as_slice());
            let found = census(mutual(), &solves);
            assert_eq!(
                found,
                BTreeSet::from([Shape::MutuallyDependentSolves]),
                "{solves:?}"
            );
        }
    }

    #[test]
    fn a_solve_one_view_deep_reaches_no_shape_of_nesting() {
        assert_eq!(census(one_view_deep(), &[&["s"]]), BTreeSet::new());
    }

    /// Every shape of nesting is reached by some solve the gate's cases
    /// answer in a snapshot, as G0's census would count it.
    #[test]
    fn the_gate_cases_reach_every_shape_of_nesting() {
        let mut reached = BTreeSet::new();
        for (seed, case) in gate_cases() {
            let demanded: BTreeSet<_> = case.demanded().collect();
            for inputs in case.snapshots() {
                let mut reference = Reference::new(inputs);
                for path in &demanded {
                    let answered = reference.answer(path);
                    answered.unwrap_or_else(|invalid| panic!("seed {seed}: {invalid:?}"));
                }
                let openers: Vec<ModelPath> = reference
                    .openers_tried()
                    .map(|(opener, _)| opener.clone())
                    .collect();
                let solves = openers.into_iter().filter(|opener| {
                    let answer = reference.answer(opener);
                    answer.is_ok_and(|answer| answer.node == Some(ToyKind::Solve))
                });
                let solves: Vec<ModelPath> = solves.collect();
                for solve in &solves {
                    reached.extend(shapes(&mut reference, solve));
                }
            }
        }
        let missing: Vec<_> = NESTING
            .iter()
            .filter(|shape| !reached.contains(shape))
            .collect();
        assert!(
            missing.is_empty(),
            "the gate's cases never reach {missing:?}"
        );
    }
}
