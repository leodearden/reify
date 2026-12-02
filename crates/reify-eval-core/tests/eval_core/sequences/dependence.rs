//! Which paths of one trial depended on a substitution, by the meaning of
//! contract 6.

mod tests {
    use std::collections::BTreeSet;

    use super::super::design::*;
    use super::super::reference::{Reference, Trial};
    use super::depended;

    /// The path `steps` down from the root r, each step named.
    fn at(steps: &[&str]) -> ModelPath {
        path("r", steps.iter().map(|name| step(name)))
    }

    /// A binding to the place `steps` down from the declarer, each named.
    fn read(steps: &[&str]) -> Bind {
        declarer(steps.iter().map(|name| step(name)))
    }

    fn set<const N: usize>(paths: [ModelPath; N]) -> BTreeSet<ModelPath> {
        paths.into_iter().collect()
    }

    /// The root r, a scope over "r.m" holding `held`, with `others`.
    fn under_r<'a>(
        held: impl IntoIterator<Item = (&'a str, Decl)>,
        others: impl IntoIterator<Item = (Key, Val)>,
    ) -> Inputs {
        let held = members(held.into_iter().map(|(name, decl)| (step(name), decl)));
        let mut all = inputs([(root("r"), declaration(scope("r.m"))), (named("r.m"), held)]);
        all.extend(others);
        all
    }

    /// A problem of the one candidate `parts`, with `constraints`
    /// constraints.
    fn one_candidate(parts: &[i64], constraints: u64) -> Val {
        problem(
            [parts.iter().map(|part| Part::Int(*part)).collect()],
            constraints,
        )
    }

    /// What depended on the trial's own substitution.
    fn own(trial: &Trial) -> BTreeSet<ModelPath> {
        depended(trial.reference(), &trial.own_seeds())
    }

    /// What depended on any substitution the trial is under, its own or
    /// one of a trial it is inside.
    fn any(trial: &Trial) -> BTreeSet<ModelPath> {
        depended(trial.reference(), &trial.any_seeds())
    }

    /// What depended on its own substitution in each trial the solve at r/s
    /// ran on `inputs`.
    fn own_per_trial(inputs: Inputs) -> Vec<BTreeSet<ModelPath>> {
        let solve = at(&["s"]);
        let mut reference = Reference::new(inputs);
        reference.answer(&solve).expect("the design is valid");
        reference.trials(&solve).iter().map(own).collect()
    }

    #[test]
    fn an_unknown_that_exists_depended_and_one_below_a_false_guard_did_not() {
        let inputs = under_r(
            [
                (
                    "s",
                    solve(
                        input("problem"),
                        [read(&["n"]), read(&["g", "x"])],
                        [read(&["k"]), read(&["kx"])],
                    ),
                ),
                ("n", solved_int(read(&["s"]), 0)),
                ("g", guard(constant(flag(false)), "g.m")),
                ("k", cell([read(&["n"])])),
                ("kx", cell([read(&["g", "x"])])),
            ],
            [
                (named("g.m"), members([(step("x"), cell([]))])),
                (named("problem"), one_candidate(&[1, 2], 2)),
            ],
        );
        assert_eq!(
            own_per_trial(inputs),
            vec![set([at(&["n"]), at(&["k"])])],
            "g/x is supposed but not declared in the trial, so neither it nor kx, which reads \
             it, depended"
        );
    }

    #[test]
    fn a_child_a_call_declared_before_its_run_depended_did_not_depend() {
        let mut over_n = call([input("t")], input("sites"));
        over_n.bindings.insert(String::from("x"), read(&["n"]));
        let child = |site: u64| at(&["call"]).child(call_step(&[site], None));
        let inputs = under_r(
            [
                ("s", solve(input("problem"), [read(&["n"])], [read(&["k"])])),
                ("n", solved_int(read(&["s"]), 0)),
                ("call", over_n),
                (
                    "k",
                    cell([
                        read(&["call"]),
                        declarer([step("call"), call_step(&[1], None)]),
                    ]),
                ),
            ],
            [
                (named("t"), int(0)),
                (
                    named("sites"),
                    calls_value([
                        site(&[1], false, 0, cell([])),
                        site(
                            &[2],
                            false,
                            0,
                            decl(ToyKind::Cell, [("1", passed("x", []))]),
                        ),
                        site(&[3], false, 0, cell([])),
                    ]),
                ),
                (named("problem"), one_candidate(&[1], 1)),
            ],
        );
        let own = own_per_trial(inputs);
        assert_eq!(
            own,
            vec![set([
                at(&["n"]),
                at(&["call"]),
                child(2),
                child(3),
                at(&["k"])
            ])],
            "[2] read n through the call's x; [3] was declared after the run read [2]"
        );
        assert!(
            !own[0].contains(&child(1)),
            "[1] was declared before the run depended, not because its call depended later"
        );
    }

    #[test]
    fn a_member_reading_a_passed_argument_on_the_trial_depended_and_its_scope_did_not() {
        let mut sub = scope("sub.m");
        sub.bindings.insert(String::from("arg"), read(&["n"]));
        let inputs = under_r(
            [
                (
                    "s",
                    solve(input("problem"), [read(&["n"])], [read(&["sub", "m"])]),
                ),
                ("n", solved_int(read(&["s"]), 0)),
                ("sub", sub),
            ],
            [
                (
                    named("sub.m"),
                    members([(step("m"), cell([passed("arg", [])]))]),
                ),
                (named("problem"), one_candidate(&[1], 1)),
            ],
        );
        assert_eq!(
            own_per_trial(inputs),
            vec![set([at(&["n"]), at(&["sub", "m"])])]
        );
    }

    #[test]
    fn both_nodes_of_a_ring_through_the_unknown_depended_whichever_is_read_first() {
        for first in [["a", "b"], ["b", "a"]] {
            let inputs = under_r(
                [
                    (
                        "s",
                        solve(
                            input("problem"),
                            [read(&["n"])],
                            first.map(|name| read(&[name])),
                        ),
                    ),
                    ("n", solved_int(read(&["s"]), 0)),
                    ("a", cell([read(&["n"]), read(&["b"])])),
                    ("b", cell([read(&["a"])])),
                ],
                [(named("problem"), one_candidate(&[1], 2))],
            );
            assert_eq!(
                own_per_trial(inputs),
                vec![set([at(&["n"]), at(&["a"]), at(&["b"])])],
                "{first:?} read first"
            );
        }
    }

    #[test]
    fn a_constraint_of_an_inner_trial_reading_only_the_outer_unknown_depended_only_on_the_outer_substitution()
     {
        let mut element = scope("elem.m");
        element
            .bindings
            .insert(String::from("arg"), passed("count", []));
        let q = |steps: &[&str]| {
            let mut path = at(&["elems"]).child(index(0));
            path.steps.extend(steps.iter().map(|name| step(name)));
            path
        };
        let inputs = under_r(
            [
                (
                    "s",
                    solve(
                        input("problem"),
                        [read(&["n"])],
                        [declarer([step("elems"), index(0), step("k")])],
                    ),
                ),
                ("n", solved_int(read(&["s"]), 0)),
                ("elems", collection(read(&["n"]), input("elem"))),
            ],
            [
                (named("elem"), declaration(element)),
                (
                    named("elem.m"),
                    members([
                        (
                            step("q"),
                            solve(input("q.problem"), [read(&["k"])], [read(&["c"])]),
                        ),
                        (step("k"), solved_int(read(&["q"]), 0)),
                        (step("c"), cell([passed("arg", [])])),
                    ]),
                ),
                (named("problem"), one_candidate(&[1], 1)),
                (named("q.problem"), one_candidate(&[5], 1)),
            ],
        );
        let solve = at(&["s"]);
        let mut reference = Reference::new(inputs);
        reference.answer(&solve).expect("the design is valid");
        let [outer] = reference.trials(&solve) else {
            panic!("one outer trial")
        };
        let [inner] = outer.reference().trials(&q(&["q"])) else {
            panic!("q follows the outer trial, opening one trial inside it")
        };
        let constraint = q(&["c"]);
        assert!(
            any(inner).contains(&constraint),
            "c read n, which the outer trial supposes"
        );
        assert!(
            !own(inner).contains(&constraint),
            "c read nothing q's own trial supposes"
        );
    }

    #[test]
    fn a_solve_the_trial_deferred_did_not_depend_on_it() {
        let inputs = under_r(
            [
                ("s", solve(input("problem"), [read(&["n"])], [read(&["c"])])),
                ("n", solved_int(read(&["s"]), 0)),
                ("c", cell([read(&["n"]), read(&["d", "k"])])),
                ("d", scope("d.m")),
            ],
            [
                (
                    named("d.m"),
                    members([
                        (step("k"), solved_int(read(&["ds"]), 0)),
                        (
                            step("ds"),
                            solve(input("dp"), [read(&["k"])], [read(&["dc"])]),
                        ),
                        (step("dc"), cell([read(&["k"])])),
                    ]),
                ),
                (named("problem"), one_candidate(&[1], 1)),
                (named("dp"), one_candidate(&[5], 1)),
            ],
        );
        let solve = at(&["s"]);
        let mut reference = Reference::new(inputs);
        reference.answer(&solve).expect("the design is valid");
        let [trial] = reference.trials(&solve) else {
            panic!("one trial")
        };
        let deferred: Vec<&ModelPath> = trial.deferrals().iter().map(|at| &at.path).collect();
        assert_eq!(deferred, [&at(&["d", "ds"])], "the trial deferred d/ds");
        assert_eq!(
            own(trial),
            set([at(&["n"]), at(&["c"])]),
            "d/ds and d/k answer as in the snapshot"
        );
    }
}
