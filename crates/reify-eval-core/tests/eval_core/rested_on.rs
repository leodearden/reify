//! What a view-opener's trials rested on (contract 6, sixth bullet): a
//! solve is filed with the record of what its trials read outside the
//! substitution, found again where that record still holds, and run again
//! where it does not.

use std::ops::RangeInclusive;

use reify_eval_core::{
    Answer, Binding, Budget, Builder, Core, Cx, Declaration, Erased, Failure, Hash128, Input,
    InputKey, Kind, KindId, Outcome, Path, Produced, Ref, Snapshot, Step, Substitution,
};

use crate::toy::{self, Contented, Measure, Part, Shape, Solution, Solve, Watch};

/// What a test-local kind's read of the i64 at `name` gives it: the value,
/// or none where it reads absent; a failure makes it blocked by the ref.
async fn read_int(cx: &Cx, name: &str) -> Result<Option<i64>, Failure> {
    let r = Ref::binding(name);
    match cx.read::<i64>(&r).await {
        Outcome::Value(value) => Ok(Some(*value)),
        Outcome::Absent => Ok(None),
        Outcome::Failure(_) => Err(Failure::BlockedBy { at: r }),
    }
}

/// Reads the i64 at "x", then at "factor" and at "offset", and answers
/// x * factor + offset; a factor that reads absent is 1 and an offset 0.
/// Absent at "x" is its answer, and a failed read makes it blocked by the
/// ref it read. Its formula's factor and offset are often snapshot inputs.
struct Formula;

async fn formula(cx: &Cx) -> Result<Option<i64>, Failure> {
    let Some(x) = read_int(cx, "x").await? else {
        return Ok(None);
    };
    let factor = read_int(cx, "factor").await?.unwrap_or(1);
    let offset = read_int(cx, "offset").await?.unwrap_or(0);
    Ok(Some(x * factor + offset))
}

impl Kind for Formula {
    type Out = i64;
    const ID: KindId = KindId("rested_on.formula");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match formula(cx).await {
            Ok(Some(value)) => Outcome::of(value),
            Ok(None) => Outcome::Absent,
            Err(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// `x * factor + offset`, with each binding as given; `None` leaves it
/// unbound.
fn formula_of(x: Binding, factor: Option<Binding>, offset: Option<Binding>) -> Declaration {
    let declaration = Declaration::new(Formula::ID).bind("x", x);
    let declaration = match factor {
        Some(factor) => declaration.bind("factor", factor),
        None => declaration,
    };
    match offset {
        Some(offset) => declaration.bind("offset", offset),
        None => declaration,
    }
}

/// Reads the bool at "flag", then the i64 at "then" where it holds and at
/// "else" where it does not, and answers what that read gave. Absent at
/// "flag" is its answer, and a failed read makes it blocked by its ref.
struct Choose;

async fn chosen(cx: &Cx) -> Result<Option<i64>, Failure> {
    let flag = Ref::binding("flag");
    let holds = match cx.read::<bool>(&flag).await {
        Outcome::Value(holds) => *holds,
        Outcome::Absent => return Ok(None),
        Outcome::Failure(_) => return Err(Failure::BlockedBy { at: flag }),
    };
    read_int(cx, if holds { "then" } else { "else" }).await
}

impl Kind for Choose {
    type Out = i64;
    const ID: KindId = KindId("rested_on.choose");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match chosen(cx).await {
            Ok(Some(value)) => Outcome::of(value),
            Ok(None) => Outcome::Absent,
            Err(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// `if flag then then_ else else_`.
fn choose(flag: Binding, then_: Binding, else_: Binding) -> Declaration {
    Declaration::new(Choose::ID)
        .bind("flag", flag)
        .bind("then", then_)
        .bind("else", else_)
}

/// The toy solve, its solved kinds, the toy structure kinds and this
/// file's kinds.
fn with_rested_on_kinds() -> Builder {
    toy::with_solve()
        .kind::<Formula>()
        .and_then(|builder| builder.kind::<Choose>())
        .expect("distinct kinds")
}

/// As `with_rested_on_kinds`, with the toy shape and measure.
fn with_shapes() -> Builder {
    with_rested_on_kinds()
        .kind::<Shape>()
        .and_then(|builder| builder.kind::<Measure>())
        .expect("distinct kinds")
}

/// A problem of one int unknown, tried at each of `values` in order, with
/// `constraints` constraints.
fn ints(values: impl IntoIterator<Item = i64>, constraints: u64) -> toy::Problem {
    toy::problem(
        values.into_iter().map(|value| vec![Part::Int(value)]),
        constraints,
    )
}

/// A toy solve of the problem at input `problem` over the unknown at
/// sibling `unknown`, whose constraints are the siblings `constraints`.
fn solve_over(problem: &str, unknown: &[&str], constraints: &[&[&str]]) -> Declaration {
    toy::solve(
        toy::input(problem),
        [toy::sibling(unknown)],
        constraints.iter().map(|steps| toy::sibling(steps)),
    )
}

/// The int part of the solution `answer` holds.
fn solved(answer: Answer<Erased>) -> i64 {
    match toy::value_of::<Solution>(answer).0.as_slice() {
        [Part::Int(value)] => *value,
        other => panic!("a solution of one int, not {other:?}"),
    }
}

/// The answers at `paths` to one request for them on `snapshot`, run until
/// no section is.
fn run_to_rest(core: &mut Core, snapshot: &Snapshot, paths: &[&Path]) -> Vec<Answer<Erased>> {
    let request = core.evaluate(
        snapshot,
        toy::demand(paths.iter().copied()),
        Budget::unlimited(),
    );
    core.run();
    let events = core.take_events();
    paths
        .iter()
        .map(|path| toy::answer_at(&events, &request, path))
        .collect()
}

/// The answers at `paths` of a fresh core built with `kinds`, on `inputs`.
fn fresh(kinds: fn() -> Builder, inputs: &[(InputKey, Input)], paths: &[&Path]) -> Vec<String> {
    let mut core = toy::ungated(kinds(), &Watch::default());
    let snapshot = core.snapshot(inputs.iter().cloned());
    rendered(run_to_rest(&mut core, &snapshot, paths))
}

/// Answers, rendered so that two cores' answers compare.
fn rendered(answers: Vec<Answer<Erased>>) -> Vec<String> {
    answers
        .into_iter()
        .map(|answer| match answer.clone().downcast::<Solution>() {
            Answer::Final(Outcome::Value(solution)) => format!("{solution:?}"),
            _ => match answer.downcast::<i64>() {
                Answer::Final(Outcome::Value(value)) => format!("{value}"),
                other => format!("{other:?}"),
            },
        })
        .collect()
}

/// `inputs` with each of `changed` set.
fn edited(
    inputs: &[(InputKey, Input)],
    changed: impl IntoIterator<Item = (InputKey, Input)>,
) -> Vec<(InputKey, Input)> {
    let mut inputs = inputs.to_vec();
    for (key, input) in changed {
        inputs.retain(|(held, _)| *held != key);
        inputs.push((key, input));
    }
    inputs
}

/// The members of a scope of model (1) of the first test: an unknown u, a
/// toy solve minimising it with u >= 0 and u + other >= 10, and those two
/// constraints. `other` is a plain member, a cell of that value; with
/// none, it is the scope's own binding, read through a passed-along one.
fn solve_members(other: Option<i64>) -> toy::Members {
    let at_least_ten =
        |other: Binding| toy::cell_over([toy::sibling(&["u"]), other, toy::constant(-10)]);
    let mut members = vec![
        ("solve", solve_over("problem", &["u"], &[&["c0"], &["c1"]])),
        ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
        ("c0", toy::cell_over([toy::sibling(&["u"])])),
    ];
    match other {
        Some(value) => members.extend([
            ("other", toy::cell_over([toy::constant(value)])),
            ("c1", at_least_ten(toy::sibling(&["other"]))),
        ]),
        None => members.push(("c1", at_least_ten(Binding::Passed(Ref::binding("other"))))),
    }
    toy::members(members)
}

/// Model (1) of the first test: scopes a1 and a2 of root, other being 5
/// in a1 and 2 in a2. With `argument`, other is each scope's own binding
/// and both scopes have one source of members; without, each scope's
/// source holds other as a plain member.
fn two_scopes(argument: bool) -> Vec<(InputKey, Input)> {
    let scopes = [("a1", 5), ("a2", 2)];
    if argument {
        return sibling_instances(Argument::Constant, &scopes);
    }
    let mut inputs = vec![toy::named("problem", ints(0..=10, 2))];
    for (name, other) in scopes {
        inputs.push(toy::named(
            &format!("{name}.members"),
            solve_members(Some(other)),
        ));
    }
    let declared = scopes.map(|(name, _)| (name, toy::scope(&format!("{name}.members"))));
    let [members, root] = toy::root_scope("root", toy::members(declared));
    inputs.extend([members, root]);
    inputs
}

/// What each sibling instance of `sibling_instances` binds as its argument
/// other.
#[derive(Debug, Clone, Copy)]
enum Argument {
    /// A constant of its value.
    Constant,
    /// Root's member w1, w2, ... in the instances' order, a cell over a
    /// constant of its value.
    MemberTarget,
}

/// Model (1) with other as an argument: scopes `name` of root for each of
/// `scopes`, all over one source of members, "shared.members", each
/// binding other to its value as `argument` says.
fn sibling_instances(argument: Argument, scopes: &[(&str, i64)]) -> Vec<(InputKey, Input)> {
    let mut declared = Vec::new();
    for (at, (name, other)) in scopes.iter().enumerate() {
        let binding = match argument {
            Argument::Constant => toy::constant(*other),
            Argument::MemberTarget => {
                let target = format!("w{}", at + 1);
                let binding = toy::sibling(&[target.as_str()]);
                declared.push((target, toy::cell_over([toy::constant(*other)])));
                binding
            }
        };
        let scope = toy::scope("shared.members").bind("other", binding);
        declared.push((name.to_string(), scope));
    }
    let declared = declared
        .iter()
        .map(|(name, declaration)| (name.as_str(), declaration.clone()));
    let [members, root] = toy::root_scope("root", toy::members(declared));
    vec![
        members,
        root,
        toy::named("shared.members", solve_members(None)),
        toy::named("problem", ints(0..=10, 2)),
    ]
}

/// Two places demanded one after the other on one core, each in a request
/// of its own, as `one_after_the_other` gives them.
struct Demanded {
    /// Each place's answer, rendered.
    answers: Vec<String>,
    /// What a fresh core answers at each place on its own request's inputs.
    fresh: Vec<String>,
    /// The Solve body runs of the core after both.
    solve_runs: u64,
}

/// Demands `first` alone on a snapshot of `inputs`, then `second` alone,
/// on one core built with `with_rested_on_kinds`: on the same snapshot, or
/// on one of `inputs` with `edit` set where it is given.
fn one_after_the_other(
    inputs: &[(InputKey, Input)],
    [first, second]: [&Path; 2],
    edit: Option<(InputKey, Input)>,
) -> Demanded {
    let mut core = with_rested_on_kinds().build();
    let snapshot = core.snapshot(inputs.iter().cloned());
    let first_answer = toy::answer_alone(&mut core, &snapshot, first);
    let (second_inputs, second_snapshot) = match edit {
        Some(changed) => {
            let changed = edited(inputs, [changed]);
            let snapshot = core.snapshot(changed.iter().cloned());
            (changed, snapshot)
        }
        None => (inputs.to_vec(), snapshot),
    };
    let second_answer = toy::answer_alone(&mut core, &second_snapshot, second);
    Demanded {
        answers: rendered(vec![first_answer, second_answer]),
        fresh: [
            fresh(with_rested_on_kinds, inputs, &[first]),
            fresh(with_rested_on_kinds, &second_inputs, &[second]),
        ]
        .concat(),
        solve_runs: core.counters().body_runs(Solve::ID),
    }
}

#[test]
fn a_stored_solve_is_not_found_at_a_sibling_instance_whose_argument_differs() {
    let (a1, a2) = (
        toy::below("root", &["a1", "u"]),
        toy::below("root", &["a2", "u"]),
    );
    let expected = |path: &Path| String::from(if *path == a1 { "5" } else { "8" });
    for argument in [Argument::Constant, Argument::MemberTarget] {
        let inputs = sibling_instances(argument, &[("a1", 5), ("a2", 2)]);
        for (order_name, order) in [("a1 then a2", [&a1, &a2]), ("a2 then a1", [&a2, &a1])] {
            for (case, edit) in [
                ("on one snapshot", None),
                (
                    "across an unrelated edit",
                    Some(toy::named("unrelated", 1_i64)),
                ),
            ] {
                let case = format!("other as {argument:?}, {order_name}, {case}");
                let demanded = one_after_the_other(&inputs, order, edit);
                assert_eq!(demanded.answers, demanded.fresh, "{case}");
                assert_eq!(demanded.answers, order.map(expected), "{case}");
                assert_eq!(
                    demanded.solve_runs, 2,
                    "{case}: the second place's own solve ran"
                );
            }
        }
    }
}

#[test]
fn a_stored_solve_is_found_at_a_sibling_instance_whose_declaration_agrees() {
    let inputs = sibling_instances(Argument::Constant, &[("a1", 5), ("a2", 2), ("a3", 5)]);
    let (a1, a3) = (
        toy::below("root", &["a1", "u"]),
        toy::below("root", &["a3", "u"]),
    );
    let demanded = one_after_the_other(&inputs, [&a1, &a3], None);
    assert_eq!(demanded.answers, demanded.fresh);
    assert_eq!(demanded.answers, ["5", "5"]);
    assert_eq!(
        demanded.solve_runs, 1,
        "a3's declaration is a1's, so a1's solve is found at a3"
    );
}

/// Model (2) of the first test: a toy solve minimising t with t >= w / 10,
/// where w is a cell over the input "w".
fn tenth_of_w(w: i64) -> Vec<(InputKey, Input)> {
    let minus_tenth = toy::divided(toy::cell_over([toy::sibling(&["w"])]), toy::constant(-10));
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["t"], &[&["c"]])),
            ("t", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("w", toy::cell(&["w"])),
            ("minus_tenth", minus_tenth),
            (
                "c",
                toy::cell_over([toy::sibling(&["t"]), toy::sibling(&["minus_tenth"])]),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("w", w),
        toy::named("problem", ints(0..=10, 1)),
    ]
}

#[test]
fn solve_rests_on_ordinary_values_its_constraints_read_under_trial() {
    let (a1, a2) = (
        toy::below("root", &["a1", "u"]),
        toy::below("root", &["a2", "u"]),
    );
    let expected = |path: &Path| String::from(if *path == a1 { "5" } else { "8" });
    for argument in [false, true] {
        let inputs = two_scopes(argument);
        for (order_name, order) in [("a1 then a2", [&a1, &a2]), ("a2 then a1", [&a2, &a1])] {
            let case = format!("{order_name}, other as an argument: {argument}");
            let demanded = one_after_the_other(&inputs, order, None);
            assert_eq!(demanded.answers, demanded.fresh, "{case}");
            assert_eq!(demanded.answers, order.map(expected), "{case}");
        }
    }

    let mut core = with_rested_on_kinds().build();
    let t = toy::member("t");
    let snapshot = core.snapshot(tenth_of_w(40));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &t)),
        4
    );
    let snapshot = core.snapshot(tenth_of_w(60));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &t)),
        6
    );
}

#[test]
fn a_solve_is_found_in_the_store_after_an_edit_it_did_not_rest_on() {
    let mut core = with_rested_on_kinds().build();
    let t = toy::member("t");
    let inputs = tenth_of_w(40);
    let snapshot = core.snapshot(inputs.clone());
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &t)),
        4
    );
    assert_eq!(core.counters().body_runs(Solve::ID), 1);

    let snapshot = core.snapshot(edited(&inputs, [toy::named("unrelated", 1_i64)]));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &t)),
        4
    );
    assert_eq!(
        core.counters().body_runs(Solve::ID),
        1,
        "nothing the trials rested on changed, so the solve is found in the store"
    );

    let snapshot = core.snapshot(edited(&inputs, [toy::named("w", 60_i64)]));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &t)),
        6
    );
    assert_eq!(core.counters().body_runs(Solve::ID), 2);
}

/// Cells flag, m = if flag then x else the input "m.else", and c = (m <=
/// 10); a toy solve over x, solved in x, whose constraint is c.
fn else_literal(otherwise: i64) -> Vec<(InputKey, Input)> {
    let at_most_ten = formula_of(
        toy::sibling(&["m"]),
        Some(toy::constant(-1)),
        Some(toy::constant(10)),
    );
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["x"], &[&["c"]])),
            ("x", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "m",
                choose(
                    toy::input("flag"),
                    toy::sibling(&["x"]),
                    toy::input("m.else"),
                ),
            ),
            ("c", at_most_ten),
        ]),
    );
    vec![
        members,
        root,
        toy::named("flag", false),
        toy::named("m.else", otherwise),
        toy::named("problem", ints(1..=5, 1)),
    ]
}

#[test]
fn rests_on_member_with_changed_content_invalidates_stored_solve() {
    let solve = toy::member("solve");
    let mut core = with_rested_on_kinds().build();
    let snapshot = core.snapshot(else_literal(5));
    assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 1);

    let snapshot = core.snapshot(else_literal(15));
    let answer = rendered(vec![toy::answer_alone(&mut core, &snapshot, &solve)]);
    assert_eq!(
        answer,
        fresh(with_rested_on_kinds, &else_literal(15), &[&solve])
    );
    assert_eq!(
        toy::failed(toy::answer_alone(&mut core, &snapshot, &solve)),
        Failure::OfKind {
            kind: Solve::ID,
            code: toy::NO_CANDIDATE_HOLDS
        }
    );
}

/// The members of a scope `name` of root: a toy solve minimising u with
/// y >= 100, where y = u * the input "`name`.y" and the constraint's
/// offset is the input "`name`.c".
fn scaled_scope(name: &str) -> (InputKey, Input) {
    let y = formula_of(
        toy::sibling(&["u"]),
        Some(toy::input(&format!("{name}.y"))),
        None,
    );
    let c = formula_of(
        toy::sibling(&["y"]),
        None,
        Some(toy::input(&format!("{name}.c"))),
    );
    toy::named(
        &format!("{name}.members"),
        toy::members([
            ("solve", solve_over("problem", &["u"], &[&["c"]])),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("y", y),
            ("c", c),
        ]),
    )
}

/// Root scopes "`name`" for each of `scopes`, with its factor, each a
/// scaled scope; its constraint offsets are equal.
fn scaled(scopes: &[(&str, i64)]) -> Vec<(InputKey, Input)> {
    let declared = scopes
        .iter()
        .map(|(name, _)| (*name, toy::scope(&format!("{name}.members"))));
    let [members, root] = toy::root_scope("root", toy::members(declared));
    let mut inputs = vec![members, root, toy::named("problem", ints(1..=60, 1))];
    for (name, factor) in scopes {
        inputs.push(scaled_scope(name));
        inputs.push(toy::named(&format!("{name}.y"), *factor));
        inputs.push(toy::named(&format!("{name}.c"), -100_i64));
    }
    inputs
}

#[test]
fn solve_rests_on_inputs_its_trial_nodes_read_after_edit_and_across_places() {
    let (a, b) = (
        toy::below("root", &["A", "u"]),
        toy::below("root", &["B", "u"]),
    );
    let mut core = with_rested_on_kinds().build();
    let snapshot = core.snapshot(scaled(&[("A", 2)]));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &a)),
        50
    );
    let snapshot = core.snapshot(scaled(&[("A", 4)]));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &a)),
        25
    );

    let inputs = scaled(&[("A", 2), ("B", 4)]);
    let expected = |path: &Path| String::from(if *path == a { "50" } else { "25" });
    for (order_name, order) in [("A then B", [&a, &b]), ("B then A", [&b, &a])] {
        let demanded = one_after_the_other(&inputs, order, None);
        assert_eq!(demanded.answers, demanded.fresh, "{order_name}");
        assert_eq!(demanded.answers, order.map(expected), "{order_name}");
    }
}

/// A toy solve over u with u + m >= 10, where m = if the input
/// "m.measures" then k else the input "m0", and k is a toy measure of the
/// toy shape K, whose side is the input "side".
fn measured_member(measures: bool) -> Vec<(InputKey, Input)> {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["u"], &[&["c"]])),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "m",
                choose(
                    toy::input("m.measures"),
                    toy::sibling(&["k"]),
                    toy::input("m0"),
                ),
            ),
            ("k", toy::measure(toy::sibling(&["K"]))),
            ("K", toy::shape("side")),
            (
                "c",
                toy::cell_over([
                    toy::sibling(&["u"]),
                    toy::sibling(&["m"]),
                    toy::constant(-10),
                ]),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("m.measures", measures),
        toy::named("m0", 3_i64),
        toy::named("side", 2_i64),
        toy::named("problem", ints(0..=20, 1)),
    ]
}

#[test]
fn rests_on_check_evaluates_members_as_ordinary_answers_of_the_snapshot() {
    let (solve, m) = (toy::member("solve"), toy::member("m"));
    let mut core = toy::ungated(with_shapes(), &Watch::default());
    let snapshot = core.snapshot(measured_member(false));
    let [answer] = <[_; 1]>::try_from(run_to_rest(&mut core, &snapshot, &[&solve])).expect("one");
    assert_eq!(solved(answer), 7);

    let snapshot = core.snapshot(measured_member(true));
    let solve_answer = rendered(run_to_rest(&mut core, &snapshot, &[&solve]));
    let m_answer = rendered(run_to_rest(&mut core, &snapshot, &[&m]));
    let expected = fresh(with_shapes, &measured_member(true), &[&solve, &m]);
    assert_eq!(
        [solve_answer, m_answer].concat(),
        expected,
        "the member and the solve answer as a fresh evaluation of the snapshot does"
    );
}

/// A toy solve over u, minimising it, whose constraint is the cell c =
/// (u * k >= 10) that the toy guard gc declares under the condition
/// "use"; k is a toy measure of the toy shape K, whose side is the input
/// "mesh". The guard's members read u and k through its own bindings.
fn guarded_constraint(using: bool, mesh: i64) -> Vec<(InputKey, Input)> {
    let c = formula_of(
        Binding::Passed(Ref::binding("u")),
        Some(Binding::Passed(Ref::binding("k"))),
        Some(toy::constant(-10)),
    );
    let gc = toy::guard(toy::input("use"), "gc.members")
        .bind("u", toy::sibling(&["u"]))
        .bind("k", toy::sibling(&["k"]));
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["u"], &[&["gc", "c"]])),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("gc", gc),
            ("k", toy::measure(toy::sibling(&["K"]))),
            ("K", toy::shape("mesh")),
        ]),
    );
    vec![
        members,
        root,
        toy::named("use", using),
        toy::named("mesh", mesh),
        toy::named("gc.members", toy::members([("c", c)])),
        toy::named("problem", ints(1..=5, 1)),
    ]
}

#[test]
fn rests_on_check_stops_at_first_changed_member_in_first_read_order() {
    let solve = toy::member("solve");
    let mut core = toy::ungated(with_shapes(), &Watch::default());
    let snapshot = core.snapshot(guarded_constraint(true, 2));
    let [answer] = <[_; 1]>::try_from(run_to_rest(&mut core, &snapshot, &[&solve])).expect("one");
    assert_eq!(solved(answer), 2);
    let (shapes, solves) = (
        core.counters().body_runs(Shape::ID),
        core.counters().body_runs(Solve::ID),
    );

    let snapshot = core.snapshot(guarded_constraint(false, 3));
    let [answer] = <[_; 1]>::try_from(run_to_rest(&mut core, &snapshot, &[&solve])).expect("one");
    assert_eq!(solved(answer), 1, "the guarded constraint is absent");
    assert_eq!(
        core.counters().body_runs(Shape::ID) - shapes,
        0,
        "the check stops at the guard, read before the measure of K"
    );
    assert_eq!(core.counters().body_runs(Solve::ID) - solves, 1);
}

/// A toy solve over x, minimising it, with x + c >= 8, where c = if the
/// input "flag" then x else 5 and x is solved.
fn reads_its_reader(flag: bool) -> Vec<(InputKey, Input)> {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["x"], &[&["k"]])),
            ("x", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "c",
                choose(toy::input("flag"), toy::sibling(&["x"]), toy::constant(5)),
            ),
            (
                "k",
                toy::cell_over([
                    toy::sibling(&["x"]),
                    toy::sibling(&["c"]),
                    toy::constant(-8),
                ]),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("flag", flag),
        toy::named("problem", ints(1..=8, 1)),
    ]
}

#[test]
fn rests_on_check_that_waits_on_a_running_reader_misses_instead_of_cycling() {
    let (x, c) = (toy::member("x"), toy::member("c"));
    for order in [[&x, &c], [&c, &x]] {
        let mut core = with_rested_on_kinds().build();
        let snapshot = core.snapshot(reads_its_reader(false));
        let answers = toy::answers_to(&mut core, &snapshot, &[&x, &c]);
        let values: Vec<i64> = answers.into_iter().map(toy::value_of::<i64>).collect();
        assert_eq!(values, vec![3, 5]);

        let snapshot = core.snapshot(reads_its_reader(true));
        let answers = toy::answers_to(&mut core, &snapshot, &order);
        let values: Vec<i64> = answers.into_iter().map(toy::value_of::<i64>).collect();
        assert_eq!(values, vec![4, 4], "{order:?}: no cycle");
    }

    let (solve, y) = (toy::member("solve"), toy::member("y"));
    let paths = [&solve, &y, &c];
    let mut core = with_rested_on_kinds().build();
    let snapshot = core.snapshot(reads_the_solve(false));
    let answers = rendered(run_to_rest(&mut core, &snapshot, &paths));
    assert_eq!(
        answers,
        fresh(with_rested_on_kinds, &reads_the_solve(false), &paths)
    );
    let runs = core.counters().body_runs(Solve::ID);

    let snapshot = core.snapshot(reads_the_solve(true));
    let answers = rendered(run_to_rest(&mut core, &snapshot, &paths));
    assert_eq!(
        answers,
        fresh(with_rested_on_kinds, &reads_the_solve(true), &paths),
        "the check's member c comes to read the lookup's own path through y"
    );
    assert_eq!(
        core.counters().body_runs(Solve::ID) - runs,
        1,
        "the check misses and the body runs: the cycle answered is the body's own, not the check's"
    );
}

/// As `reads_its_reader`, with c = if the input "flag" then y else 5,
/// where y reads the solve's answer but is not one of its unknowns: with
/// the flag set, a check of the stored solve waits on the lookup itself,
/// and the solve's body then meets a real cycle through y.
fn reads_the_solve(flag: bool) -> Vec<(InputKey, Input)> {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["x"], &[&["k"]])),
            ("x", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("y", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "c",
                choose(toy::input("flag"), toy::sibling(&["y"]), toy::constant(5)),
            ),
            (
                "k",
                toy::cell_over([
                    toy::sibling(&["x"]),
                    toy::sibling(&["c"]),
                    toy::constant(-8),
                ]),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("flag", flag),
        toy::named("problem", ints(1..=8, 1)),
    ]
}

/// Cell n over the input "n0", z = if the input "g" then 5 else n + 1, and
/// c = (z <= 3); a toy solve tries n := 1..8 through its views and returns
/// the first for which c holds.
fn comes_to_depend(g: bool) -> Vec<(InputKey, Input)> {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["n"], &[&["c"]])),
            ("n", toy::cell(&["n0"])),
            (
                "n_plus_one",
                toy::cell_over([toy::sibling(&["n"]), toy::constant(1)]),
            ),
            (
                "z",
                choose(
                    toy::input("g"),
                    toy::constant(5),
                    toy::sibling(&["n_plus_one"]),
                ),
            ),
            (
                "c",
                formula_of(
                    toy::sibling(&["z"]),
                    Some(toy::constant(-1)),
                    Some(toy::constant(3)),
                ),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("n0", 4_i64),
        toy::named("g", g),
        toy::named("problem", ints(1..=8, 1)),
    ]
}

#[test]
fn stored_solve_is_not_found_when_a_rested_on_member_comes_to_depend_on_a_substituted_path() {
    let solve = toy::member("solve");
    let mut core = with_rested_on_kinds().build();
    let snapshot = core.snapshot(comes_to_depend(true));
    assert_eq!(
        toy::failed(toy::answer_alone(&mut core, &snapshot, &solve)),
        Failure::OfKind {
            kind: Solve::ID,
            code: toy::NO_CANDIDATE_HOLDS
        }
    );
    let runs = core.counters().body_runs(Solve::ID);

    let snapshot = core.snapshot(comes_to_depend(false));
    assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 1);
    assert_eq!(
        core.counters().body_runs(Solve::ID) - runs,
        1,
        "c now depends on n under the trial, so the stored failure does not apply"
    );
}

/// As `with_rested_on_kinds`, with the toy call.
fn with_calls() -> Builder {
    with_rested_on_kinds()
        .kind::<toy::Call>()
        .expect("distinct kinds")
}

/// The input "calls": one site at [1], not looping, declaring a toy cell
/// given the call's sum plus `offset`.
fn calls(offset: i64) -> (InputKey, Input) {
    let site = toy::site(&[1], false, offset, Declaration::new(toy::Cell::ID));
    toy::named("calls", toy::Calls(vec![site]))
}

/// The child that the member "call" of the bound node's declarer declares
/// at its one site.
fn a_call_s_child() -> Binding {
    Binding::Declarer(vec![Step::named("call"), toy::call_step(&[1], None)])
}

/// A toy solve over k, tried at each of `candidates` in order, whose one
/// constraint c0 reads the child of a call over k, never the call itself:
/// the child is k + offset, so c0 = k + offset - 3. Offset 0 solves k = 3,
/// offset 5 solves k = 1, and offset -5 holds at no candidate in 1..=4.
/// The call answers k plus its child, 6 at k = 3 and offset 0.
fn solve_over_a_call_s_child(
    offset: i64,
    candidates: RangeInclusive<i64>,
) -> Vec<(InputKey, Input)> {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["k"], &[&["c0"]])),
            ("k", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "call",
                toy::call([toy::sibling(&["k"])], toy::input("calls")),
            ),
            ("c0", toy::cell_over([toy::constant(-3), a_call_s_child()])),
        ]),
    );
    vec![
        members,
        root,
        toy::named("problem", ints(candidates, 1)),
        calls(offset),
    ]
}

#[test]
fn a_stored_solve_is_not_found_after_an_edit_to_what_a_dropped_call_read_under_its_trials() {
    let (solve, call) = (toy::member("solve"), toy::member("call"));
    let inputs = solve_over_a_call_s_child(0, 1..=4);
    for offset in [5, -5] {
        let mut core = with_calls().build();
        let snapshot = core.snapshot(inputs.clone());
        assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 3);
        assert_eq!(core.counters().body_runs(Solve::ID), 1);
        let call_runs = core.counters().body_runs(toy::Call::ID);
        assert_eq!(
            toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &call)),
            6
        );
        assert_eq!(
            core.counters().body_runs(toy::Call::ID),
            call_runs + 1,
            "the trial k = 3 dropped the call as it declared the child c0 read, so no run \
             of it there was filed: the precondition of this case"
        );

        let changed = edited(&inputs, [calls(offset)]);
        let snapshot = core.snapshot(changed.iter().cloned());
        let answer = rendered(vec![toy::answer_alone(&mut core, &snapshot, &solve)]);
        assert_eq!(
            answer,
            fresh(with_calls, &changed, &[&solve]),
            "offset {offset}"
        );
        assert_eq!(
            core.counters().body_runs(Solve::ID),
            2,
            "offset {offset}: the call's sites, which a dropped call read under the trials, changed"
        );
    }
}

#[test]
fn a_stored_solve_is_not_found_after_an_edit_to_what_a_dropped_lookup_read_under_its_trials() {
    let (solve, call) = (toy::member("solve"), toy::member("call"));
    let mut core = with_calls().build();
    let snapshot = core.snapshot(solve_over_a_call_s_child(0, 1..=4));
    assert_eq!(
        toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &call)),
        6
    );
    let call_runs = core.counters().body_runs(toy::Call::ID);

    let snapshot = core.snapshot(solve_over_a_call_s_child(0, 3..=4));
    assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 3);
    assert_eq!(
        core.counters().body_runs(toy::Call::ID),
        call_runs,
        "under the trial k = 3 the call is a lookup that follows the run filed at k = 3"
    );
    let solve_runs = core.counters().body_runs(Solve::ID);

    let inputs = solve_over_a_call_s_child(-5, 3..=4);
    let snapshot = core.snapshot(inputs.clone());
    let answer = rendered(vec![toy::answer_alone(&mut core, &snapshot, &solve)]);
    assert_eq!(answer, fresh(with_calls, &inputs, &[&solve]));
    assert_eq!(
        core.counters().body_runs(Solve::ID),
        solve_runs + 1,
        "the call's sites, which a dropped lookup read under the trials, changed"
    );
}

#[test]
fn a_solve_over_a_call_s_child_is_found_in_the_store_after_an_unrelated_edit() {
    let solve = toy::member("solve");
    let mut core = with_calls().build();
    let inputs = solve_over_a_call_s_child(0, 1..=4);
    let snapshot = core.snapshot(inputs.clone());
    assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 3);

    let snapshot = core.snapshot(edited(&inputs, [toy::named("unrelated", 1_i64)]));
    assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 3);
    assert_eq!(
        core.counters().body_runs(Solve::ID),
        1,
        "nothing the trials rested on changed, so the solve is found in the store"
    );
}

/// A model of the probe of instance arguments whose solve's one constraint
/// is a call's child: its inputs, the solved path demanded and the call's
/// path.
struct CallProbe {
    model: &'static str,
    inputs: Vec<(InputKey, Input)>,
    solved: Path,
    call: Path,
}

/// D (`binding_of_the_root`) with a call's child as the constraint: the
/// root binds k to the input `key`, and its call adds u and k passed along,
/// so the child is u + k + `offset`. The call's passed hop ends at the
/// root, so only the call reads the root's declaration.
fn binding_of_the_root_read_by_a_call(key: &str, offset: i64) -> CallProbe {
    let members = toy::members([
        (
            "solve",
            toy::solve(
                toy::input("problem"),
                [toy::sibling(&["u"])],
                [a_call_s_child()],
            ),
        ),
        ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
        (
            "call",
            toy::call(
                [toy::sibling(&["u"]), Binding::Passed(Ref::binding("k"))],
                toy::input("calls"),
            ),
        ),
    ]);
    CallProbe {
        model: "D",
        inputs: probed(vec![
            toy::root("root", instance("root", [("k", toy::input(key))])),
            toy::named("root.members", members),
            toy::named("k1", 4_i64),
            toy::named("k2", 7_i64),
            calls(offset),
        ]),
        solved: toy::member("u"),
        call: toy::member("call"),
    }
}

/// E (`constraint_as_argument`) with a call's child as the constraint:
/// root/slot binds limit to the child of root's call, which reads slot/u,
/// so the child is slot/u + `offset`.
fn constraint_as_argument_from_a_call(offset: i64) -> CallProbe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot", instance("slot", [("limit", a_call_s_child())])),
            (
                "call",
                toy::call([toy::sibling(&["slot", "u"])], toy::input("calls")),
            ),
        ]),
    );
    CallProbe {
        model: "E",
        inputs: probed(vec![
            members,
            root,
            slot_with_constraint_argument(),
            calls(offset),
        ]),
        solved: toy::below("root", &["slot", "u"]),
        call: toy::member("call"),
    }
}

/// F (`unknown_as_argument`) with a call's child as the constraint: slot's
/// call reads slot's argument x passed along, so the child is x +
/// `offset`.
fn unknown_as_argument_read_by_a_call(offset: i64) -> CallProbe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot", instance("slot", [("x", toy::sibling(&["x"]))])),
            ("x", toy::solved_int(toy::sibling(&["slot", "solve"]), 0)),
        ]),
    );
    let slot = toy::members([
        (
            "solve",
            toy::solve(
                toy::input("problem"),
                [Binding::Passed(Ref::binding("x"))],
                [a_call_s_child()],
            ),
        ),
        (
            "call",
            toy::call([Binding::Passed(Ref::binding("x"))], toy::input("calls")),
        ),
    ]);
    CallProbe {
        model: "F",
        inputs: probed(vec![
            members,
            root,
            toy::named("slot.members", slot),
            calls(offset),
        ]),
        solved: toy::member("x"),
        call: toy::below("root", &["slot", "call"]),
    }
}

/// The probe's solved path answered alone on a snapshot of `inputs`,
/// rendered.
fn solved_alone(core: &mut Core, inputs: &[(InputKey, Input)], probe: &CallProbe) -> String {
    let snapshot = core.snapshot(inputs.iter().cloned());
    let answer = toy::answer_alone(core, &snapshot, &probe.solved);
    rendered(vec![answer]).remove(0)
}

#[test]
fn a_solve_whose_constraint_is_a_call_s_child_reading_an_instance_argument_is_found_in_the_store_after_an_unrelated_edit()
 {
    for probe in [
        binding_of_the_root_read_by_a_call("k1", -10),
        constraint_as_argument_from_a_call(-6),
        unknown_as_argument_read_by_a_call(-6),
    ] {
        let model = probe.model;
        let expected = fresh(with_calls, &probe.inputs, &[&probe.solved]).remove(0);
        assert_eq!(expected, "6", "{model}");

        let mut core = with_calls().build();
        assert_eq!(
            solved_alone(&mut core, &probe.inputs, &probe),
            expected,
            "{model}"
        );
        assert_eq!(core.counters().body_runs(Solve::ID), 1, "{model}");
        let call_runs = core.counters().body_runs(toy::Call::ID);
        let snapshot = core.snapshot(probe.inputs.iter().cloned());
        toy::answer_alone(&mut core, &snapshot, &probe.call);
        assert_eq!(
            core.counters().body_runs(toy::Call::ID),
            call_runs + 1,
            "{model}: the trial that held dropped the call as it declared the child the solve \
             read, so no run of it there was filed: the precondition of this case"
        );

        let mut core = with_calls().build();
        let unrelated = edited(&probe.inputs, [toy::named("unrelated", 1_i64)]);
        for inputs in [&probe.inputs, &unrelated] {
            assert_eq!(solved_alone(&mut core, inputs, &probe), expected, "{model}");
        }
        assert_eq!(
            core.counters().body_runs(Solve::ID),
            1,
            "{model}: nothing the trials rested on changed, so the solve is found in the store"
        );
    }
}

#[test]
fn a_stored_solve_over_a_call_s_child_reading_an_instance_argument_is_not_found_after_an_edit_to_what_the_dropped_call_read()
 {
    for (case, base, changed, expected) in [
        (
            "D, the root binds k to k2",
            binding_of_the_root_read_by_a_call("k1", -10),
            binding_of_the_root_read_by_a_call("k2", -10),
            "3",
        ),
        (
            "D, the call's child is offset by -9",
            binding_of_the_root_read_by_a_call("k1", -10),
            binding_of_the_root_read_by_a_call("k1", -9),
            "5",
        ),
        (
            "E, the call's child is offset by -3",
            constraint_as_argument_from_a_call(-6),
            constraint_as_argument_from_a_call(-3),
            "3",
        ),
        (
            "F, the call's child is offset by -3",
            unknown_as_argument_read_by_a_call(-6),
            unknown_as_argument_read_by_a_call(-3),
            "3",
        ),
    ] {
        let mut core = with_calls().build();
        assert_eq!(solved_alone(&mut core, &base.inputs, &base), "6", "{case}");
        let answer = solved_alone(&mut core, &changed.inputs, &changed);
        assert_eq!(
            vec![answer.clone()],
            fresh(with_calls, &changed.inputs, &[&changed.solved]),
            "{case}"
        );
        assert_eq!(answer, expected, "{case}");
        assert_eq!(
            core.counters().body_runs(Solve::ID),
            2,
            "{case}: what the dropped call read under the trials changed"
        );
    }
}

/// Reads the i64 at "x" and answers it: a node of its own kind, so that
/// its body runs are counted apart.
struct Relay;

impl Kind for Relay {
    type Out = i64;
    const ID: KindId = KindId("rested_on.relay");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match read_int(cx, "x").await {
            Ok(Some(value)) => Outcome::of(value),
            Ok(None) => Outcome::Absent,
            Err(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// The toy solve, except that each value it supposes has a content other
/// than the one the solved node's result will have: its value only.
struct ValueOnlySolve;

impl Kind for ValueOnlySolve {
    type Out = Solution;
    const ID: KindId = KindId("rested_on.value_only_solve");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Solution> {
        let problem = match cx.read::<toy::Problem>(&Ref::binding("problem")).await {
            Outcome::Value(problem) => problem,
            other => panic!("the test's problem is a value, and is {other:?}"),
        };
        for candidate in &problem.candidates {
            let [Part::Int(value)] = candidate.as_slice() else {
                panic!("the test's candidates are one int each");
            };
            let content = Hash128::of_bytes(format!("value only {value}").as_bytes());
            let supposed = Outcome::of(Input::of(*value, content));
            let view = cx.suppose(Substitution::of([(Ref::binding("u0"), supposed)]));
            let held = match view.read::<i64>(&Ref::binding("c0")).await.outcome {
                Outcome::Value(value) => *value >= 0,
                Outcome::Absent => true,
                Outcome::Failure(_) => false,
            };
            if held {
                return Produced::Outcome(Outcome::of(Solution(candidate.clone())));
            }
        }
        Produced::Outcome(Outcome::Absent)
    }

    fn content(out: &Solution) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A solve of kind `solve` over u, solved in u, whose constraint is c =
/// r - 3 with r a relay of u between them.
fn relayed(solve: KindId) -> Vec<(InputKey, Input)> {
    let solve = Declaration::new(solve)
        .bind("problem", toy::input("problem"))
        .bind("u0", toy::sibling(&["u"]))
        .bind("c0", toy::sibling(&["c"]));
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "r",
                Declaration::new(Relay::ID).bind("x", toy::sibling(&["u"])),
            ),
            (
                "c",
                toy::cell_over([toy::sibling(&["r"]), toy::constant(-3)]),
            ),
        ]),
    );
    vec![members, root, toy::named("problem", ints(1..=5, 1))]
}

#[test]
fn final_state_finds_trial_results_when_solver_substitutes_final_content() {
    let builder = || {
        with_rested_on_kinds()
            .kind::<Relay>()
            .and_then(|builder| builder.kind::<ValueOnlySolve>())
            .expect("distinct kinds")
    };
    let (solve, r, c) = (toy::member("solve"), toy::member("r"), toy::member("c"));
    for (kind, runs_in_final_state) in [(Solve::ID, 0), (ValueOnlySolve::ID, 1)] {
        let mut core = builder().build();
        let snapshot = core.snapshot(relayed(kind));
        assert_eq!(solved(toy::answer_alone(&mut core, &snapshot, &solve)), 3);
        let relays = core.counters().body_runs(Relay::ID);

        let answers = toy::answers_to(&mut core, &snapshot, &[&r, &c]);
        let values: Vec<i64> = answers.into_iter().map(toy::value_of::<i64>).collect();
        assert_eq!(values, vec![3, 0]);
        assert_eq!(
            core.counters().body_runs(Relay::ID) - relays,
            runs_in_final_state,
            "{kind:?}: the final state finds what the trial at the final point computed \
             only where the solve supposed the content its result gives"
        );
    }
}

/// A toy solve over u, minimising it, with u + m >= 10, where m is a cell
/// over the input "m".
fn reads_m(m: i64) -> Vec<(InputKey, Input)> {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["u"], &[&["c"]])),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("m", toy::cell(&["m"])),
            (
                "c",
                toy::cell_over([
                    toy::sibling(&["u"]),
                    toy::sibling(&["m"]),
                    toy::constant(-10),
                ]),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("m", m),
        toy::named("problem", ints(0..=10, 1)),
    ]
}

/// Scopes p0, p1, … of root, one per value in `values`, each with the
/// same toy solve over its own u, with u + m >= 10, where m is a cell of
/// that value.
fn solves_at_places(values: &[i64]) -> Vec<(InputKey, Input)> {
    let names: Vec<String> = (0..values.len()).map(|at| format!("p{at}")).collect();
    let declared = names
        .iter()
        .map(|name| (name.as_str(), toy::scope(&format!("{name}.members"))));
    let [members, root] = toy::root_scope("root", toy::members(declared));
    let mut inputs = vec![members, root, toy::named("problem", ints(0..=10, 1))];
    for (name, value) in names.iter().zip(values) {
        let place = toy::members([
            ("solve", solve_over("problem", &["u"], &[&["c"]])),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("m", toy::cell_over([toy::constant(*value)])),
            (
                "c",
                toy::cell_over([
                    toy::sibling(&["u"]),
                    toy::sibling(&["m"]),
                    toy::constant(-10),
                ]),
            ),
        ]);
        inputs.push(toy::named(&format!("{name}.members"), place));
    }
    inputs
}

/// How many Solve bodies a core keeping `alternatives` records per prefix
/// runs answering u as m goes through `values`, one snapshot each. An
/// unrelated input counts the edits, so that no two snapshots are the
/// same snapshot (contract 3.1) and each answer comes through the store.
fn solve_runs_through(alternatives: usize, values: &[i64]) -> u64 {
    let mut core = with_rested_on_kinds()
        .rested_on_alternatives(alternatives)
        .build();
    let u = toy::member("u");
    for (edit, m) in (0_i64..).zip(values) {
        let inputs = edited(&reads_m(*m), [toy::named("edit", edit)]);
        let snapshot = core.snapshot(inputs);
        assert_eq!(
            toy::value_of::<i64>(toy::answer_alone(&mut core, &snapshot, &u)),
            10 - m
        );
    }
    core.counters().body_runs(Solve::ID)
}

#[test]
fn change_and_change_back_refinds_a_view_opening_node() {
    assert_eq!(
        solve_runs_through(2, &[3, 5, 3]),
        2,
        "no Solve body runs on the way back"
    );

    let values = [1, 4, 6];
    let mut core = with_rested_on_kinds()
        .rested_on_alternatives(values.len())
        .build();
    let places: Vec<Path> = (0..values.len())
        .map(|at| toy::below("root", &[&format!("p{at}"), "u"]))
        .collect();
    let inputs = solves_at_places(&values);
    let snapshot = core.snapshot(inputs.clone());
    for (place, m) in places.iter().zip(values) {
        let answer = toy::answer_alone(&mut core, &snapshot, place);
        assert_eq!(toy::value_of::<i64>(answer), 10 - m);
    }
    let runs = core.counters().body_runs(Solve::ID);
    let snapshot = core.snapshot(edited(&inputs, [toy::named("unrelated", 1_i64)]));
    for (place, m) in places.iter().zip(values) {
        let answer = toy::answer_alone(&mut core, &snapshot, place);
        assert_eq!(toy::value_of::<i64>(answer), 10 - m);
    }
    assert_eq!(
        core.counters().body_runs(Solve::ID),
        runs,
        "each place finds its own alternative"
    );
}

#[test]
fn a_rested_on_alternative_past_the_setting_displaces_the_oldest() {
    assert_eq!(
        solve_runs_through(1, &[3, 5, 3]),
        3,
        "the record for 5 displaced the one for 3"
    );
    assert_eq!(solve_runs_through(2, &[3, 5, 3]), 2);
}

/// A model of the probe of instance arguments: its inputs, the solved path
/// demanded, and that path's answer.
struct Probe {
    model: &'static str,
    inputs: Vec<(InputKey, Input)>,
    solved: Path,
    answer: i64,
}

/// `inputs` with the problem of every probe: one int unknown tried at
/// 0..=10, with one constraint.
fn probed(mut inputs: Vec<(InputKey, Input)>) -> Vec<(InputKey, Input)> {
    inputs.push(toy::named("problem", ints(0..=10, 1)));
    inputs
}

/// A scope over the members at the input "`name`.members", with
/// `bindings`.
fn instance(
    name: &str,
    bindings: impl IntoIterator<Item = (&'static str, Binding)>,
) -> Declaration {
    bindings.into_iter().fold(
        toy::scope(&format!("{name}.members")),
        |instance, (name, binding)| instance.bind(name, binding),
    )
}

/// The members of slot in A and A2: a toy solve minimising u with u +
/// width >= 10, where width is slot's argument, read through a passed-along
/// binding.
fn slot_reading_width() -> (InputKey, Input) {
    toy::named(
        "slot.members",
        toy::members([
            ("solve", solve_over("problem", &["u"], &[&["c1"]])),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
            (
                "c1",
                toy::cell_over([
                    toy::sibling(&["u"]),
                    Binding::Passed(Ref::binding("width")),
                    toy::constant(-10),
                ]),
            ),
        ]),
    )
}

/// A: a sub root/slot whose argument width is bound to its declarer's
/// member w = 4; the solve inside slot reads it in its constraint. Stored:
/// the passed hop ends at root, whose answer is a member.
fn argument_in_slot() -> Probe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot", instance("slot", [("width", toy::sibling(&["w"]))])),
            ("w", toy::cell_over([toy::constant(4)])),
        ]),
    );
    Probe {
        model: "A",
        inputs: probed(vec![members, root, slot_reading_width()]),
        solved: toy::below("root", &["slot", "u"]),
        answer: 6,
    }
}

/// A2: A one level deeper, slot and w being members of root/outer.
/// Stored, as A is.
fn argument_in_slot_one_level_deeper() -> Probe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([("outer", toy::scope("outer.members"))]),
    );
    let outer = toy::members([
        ("slot", instance("slot", [("width", toy::sibling(&["w"]))])),
        ("w", toy::cell_over([toy::constant(4)])),
    ]);
    Probe {
        model: "A2",
        inputs: probed(vec![
            members,
            root,
            toy::named("outer.members", outer),
            slot_reading_width(),
        ]),
        solved: toy::below("root", &["outer", "slot", "u"]),
        answer: 6,
    }
}

/// B: a solve over root/w whose only constraint, root/slot/c = width - 3,
/// reads w as slot's argument width. Stored: the passed hop ends at root,
/// whose answer is a member.
fn outer_solve_through_argument() -> Probe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("problem", &["w"], &[&["slot", "c"]])),
            ("w", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("slot", instance("slot", [("width", toy::sibling(&["w"]))])),
        ]),
    );
    let slot = toy::members([(
        "c",
        toy::cell_over([Binding::Passed(Ref::binding("width")), toy::constant(-3)]),
    )]);
    Probe {
        model: "B",
        inputs: probed(vec![members, root, toy::named("slot.members", slot)]),
        solved: toy::member("w"),
        answer: 3,
    }
}

/// C (PRD 13.2 row 30): as B, the argument passed on two levels: root/outer
/// binds a to w, its member inner binds b to its own a passed along, and
/// inner/c = b - 3 is the solve's constraint. Stored: each passed hop ends
/// at a declarer whose parent's answer is a member.
fn argument_passed_on_two_levels() -> Probe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            (
                "solve",
                solve_over("problem", &["w"], &[&["outer", "inner", "c"]]),
            ),
            ("w", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("outer", instance("outer", [("a", toy::sibling(&["w"]))])),
        ]),
    );
    let outer = toy::members([(
        "inner",
        instance("inner", [("b", Binding::Passed(Ref::binding("a")))]),
    )]);
    let inner = toy::members([(
        "c",
        toy::cell_over([Binding::Passed(Ref::binding("b")), toy::constant(-3)]),
    )]);
    Probe {
        model: "C",
        inputs: probed(vec![
            members,
            root,
            toy::named("outer.members", outer),
            toy::named("inner.members", inner),
        ]),
        solved: toy::member("w"),
        answer: 3,
    }
}

#[test]
fn a_solve_reading_instance_arguments_is_found_in_the_store_after_an_unrelated_edit() {
    for probe in [
        argument_in_slot(),
        argument_in_slot_one_level_deeper(),
        outer_solve_through_argument(),
        argument_passed_on_two_levels(),
        binding_of_the_root(),
        binding_of_the_root_passed_on(),
        constraint_as_argument(),
        unknown_as_argument(),
    ] {
        assert_eq!(
            solve_runs_before_and_after_an_unrelated_edit(&probe),
            [1, 1],
            "{}: the argument is pinned by a member, so the solve is found in the store",
            probe.model
        );
    }
}

/// The members of a scope whose own binding k is 4: a toy solve minimising
/// u with u + k >= 10, k read through a passed-along binding.
fn reading_k() -> toy::Members {
    toy::members([
        ("solve", solve_over("problem", &["u"], &[&["c"]])),
        ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
        (
            "c",
            toy::cell_over([
                toy::sibling(&["u"]),
                Binding::Passed(Ref::binding("k")),
                toy::constant(-10),
            ]),
        ),
    ])
}

/// The root whose own declaration binds k to the input "k" = 4.
fn binding_k(members: toy::Members) -> Vec<(InputKey, Input)> {
    vec![
        toy::root("root", instance("root", [("k", toy::input("k"))])),
        toy::named("root.members", members),
        toy::named("k", 4_i64),
    ]
}

/// D: the root's own declaration binds k, read through a passed-along
/// binding by the solve's constraint. Stored: the passed hop ends at a
/// root, whose declaration is a member that pins the binding. The shape of
/// reify-eval-instances' declarations.rs `member`, whose MEMBER_KINDS
/// binding is passed down from the root's Input binding.
fn binding_of_the_root() -> Probe {
    Probe {
        model: "D",
        inputs: probed(binding_k(reading_k())),
        solved: toy::member("u"),
        answer: 6,
    }
}

/// D2: D's k passed on through root/slot, which binds its own k to the
/// root's passed along; the solve and its constraint are slot's. Stored
/// as D: the second hop ends at the root, whose declaration is a member.
fn binding_of_the_root_passed_on() -> Probe {
    let root = toy::members([(
        "slot",
        instance("slot", [("k", Binding::Passed(Ref::binding("k")))]),
    )]);
    let mut inputs = binding_k(root);
    inputs.push(toy::named("slot.members", reading_k()));
    Probe {
        model: "D2",
        inputs: probed(inputs),
        solved: toy::below("root", &["slot", "u"]),
        answer: 6,
    }
}

/// Roots r1, r2 and r3 of one source of members, `reading_k`, each binding
/// k to an input: r1 and r3 to "k1" = 4, r2 to "k2" = 7.
fn roots_binding_k() -> Vec<(InputKey, Input)> {
    let root =
        |name: &str, key: &str| toy::root(name, instance("shared", [("k", toy::input(key))]));
    probed(vec![
        root("r1", "k1"),
        root("r2", "k2"),
        root("r3", "k1"),
        toy::named("k1", 4_i64),
        toy::named("k2", 7_i64),
        toy::named("shared.members", reading_k()),
    ])
}

#[test]
fn a_solve_reading_a_root_binding_is_found_under_another_root_only_where_its_declaration_agrees() {
    let inputs = roots_binding_k();
    let [r1, r2, r3] = ["r1", "r2", "r3"].map(|root| toy::below(root, &["u"]));
    let expected = |path: &Path| String::from(if *path == r2 { "3" } else { "6" });
    for (order_name, order) in [("r1 then r2", [&r1, &r2]), ("r2 then r1", [&r2, &r1])] {
        let demanded = one_after_the_other(&inputs, order, None);
        assert_eq!(demanded.answers, demanded.fresh, "{order_name}");
        assert_eq!(demanded.answers, order.map(expected), "{order_name}");
        assert_eq!(
            demanded.solve_runs, 2,
            "{order_name}: the roots' declarations differ, so the second root's own solve ran"
        );
    }
    let demanded = one_after_the_other(&inputs, [&r1, &r3], None);
    assert_eq!(demanded.answers, demanded.fresh);
    assert_eq!(demanded.answers, ["6", "6"]);
    assert_eq!(
        demanded.solve_runs, 1,
        "r3's declaration is r1's, so r1's solve is found under r3"
    );
}

/// Root r and root q's member x, both declared as one scope over
/// `reading_k` that binds k to j passed along. On the root r that binding
/// names nothing, so k reads absent, c is absent and holds, and r/u is 0;
/// at x it walks on to q, which binds j to the input "j" = 4, so q/x/u is
/// 6.
fn passed_on_a_root_and_below_one() -> Vec<(InputKey, Input)> {
    let passing_j = || instance("shared", [("k", Binding::Passed(Ref::binding("j")))]);
    probed(vec![
        toy::root("r", passing_j()),
        toy::root("q", instance("q", [("j", toy::input("j"))])),
        toy::named("q.members", toy::members([("x", passing_j())])),
        toy::named("j", 4_i64),
        toy::named("shared.members", reading_k()),
    ])
}

#[test]
fn a_stored_solve_resting_on_a_root_declaration_is_not_found_where_that_node_is_no_root() {
    let inputs = passed_on_a_root_and_below_one();
    let (r, x) = (toy::below("r", &["u"]), toy::below("q", &["x", "u"]));
    let expected = |path: &Path| String::from(if *path == r { "0" } else { "6" });
    for (order_name, order) in [("r then q/x", [&r, &x]), ("q/x then r", [&x, &r])] {
        let demanded = one_after_the_other(&inputs, order, None);
        assert_eq!(demanded.answers, demanded.fresh, "{order_name}");
        assert_eq!(demanded.answers, order.map(expected), "{order_name}");
        assert_eq!(
            demanded.solve_runs, 2,
            "{order_name}: r is a root and x is not, so neither's solve is found at the other"
        );
    }
}

/// The members of slot in E: a toy solve over u whose one constraint is
/// slot's argument limit, read through a passed-along binding, and u.
fn slot_with_constraint_argument() -> (InputKey, Input) {
    toy::named(
        "slot.members",
        toy::members([
            (
                "solve",
                toy::solve(
                    toy::input("problem"),
                    [toy::sibling(&["u"])],
                    [Binding::Passed(Ref::binding("limit"))],
                ),
            ),
            ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
        ]),
    )
}

/// E: the solve's constraint is a sub argument: root/slot binds limit to
/// root/c = slot/u - 6, and slot's solve binds its constraint to limit
/// passed along. Stored: the solve's own read through its view walks
/// through slot, whose declaration is a member.
fn constraint_as_argument() -> Probe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot", instance("slot", [("limit", toy::sibling(&["c"]))])),
            (
                "c",
                toy::cell_over([toy::sibling(&["slot", "u"]), toy::constant(-6)]),
            ),
        ]),
    );
    Probe {
        model: "E",
        inputs: probed(vec![members, root, slot_with_constraint_argument()]),
        solved: toy::below("root", &["slot", "u"]),
        answer: 6,
    }
}

/// E at two sibling slots of root: slot1 binds limit to c1 = slot1/u - 6,
/// slot2 to c2 = slot2/u - 3.
fn sibling_slots_binding_constraints() -> Vec<(InputKey, Input)> {
    let slot = |constraint: &str| instance("slot", [("limit", toy::sibling(&[constraint]))]);
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot1", slot("c1")),
            ("slot2", slot("c2")),
            (
                "c1",
                toy::cell_over([toy::sibling(&["slot1", "u"]), toy::constant(-6)]),
            ),
            (
                "c2",
                toy::cell_over([toy::sibling(&["slot2", "u"]), toy::constant(-3)]),
            ),
        ]),
    );
    probed(vec![members, root, slot_with_constraint_argument()])
}

#[test]
fn a_stored_solve_whose_constraint_is_an_argument_is_not_found_at_a_sibling_binding_another() {
    let inputs = sibling_slots_binding_constraints();
    let (slot1, slot2) = (
        toy::below("root", &["slot1", "u"]),
        toy::below("root", &["slot2", "u"]),
    );
    let expected = |path: &Path| String::from(if *path == slot1 { "6" } else { "3" });
    for (order_name, order) in [
        ("slot1 then slot2", [&slot1, &slot2]),
        ("slot2 then slot1", [&slot2, &slot1]),
    ] {
        for (case, edit) in [
            ("on one snapshot", None),
            (
                "across an unrelated edit",
                Some(toy::named("unrelated", 1_i64)),
            ),
        ] {
            let case = format!("{order_name}, {case}");
            let demanded = one_after_the_other(&inputs, order, edit);
            assert_eq!(demanded.answers, demanded.fresh, "{case}");
            assert_eq!(demanded.answers, order.map(expected), "{case}");
            assert_eq!(
                demanded.solve_runs, 2,
                "{case}: the slots bind their constraints otherwise, so the second slot's own \
                 solve ran"
            );
        }
    }
}

/// F: the solve's unknown is a sub argument: root/slot binds x to root/x,
/// solved by slot's solve, which binds its unknown to x passed along; its
/// constraint slot/c = x - 6 reads x so too. Stored: the substitution's
/// ref walks through slot, whose declaration is a member, compared first.
fn unknown_as_argument() -> Probe {
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot", instance("slot", [("x", toy::sibling(&["x"]))])),
            ("x", toy::solved_int(toy::sibling(&["slot", "solve"]), 0)),
        ]),
    );
    let slot = toy::members([
        (
            "solve",
            toy::solve(
                toy::input("problem"),
                [Binding::Passed(Ref::binding("x"))],
                [toy::sibling(&["c"])],
            ),
        ),
        (
            "c",
            toy::cell_over([Binding::Passed(Ref::binding("x")), toy::constant(-6)]),
        ),
    ]);
    Probe {
        model: "F",
        inputs: probed(vec![members, root, toy::named("slot.members", slot)]),
        solved: toy::member("x"),
        answer: 6,
    }
}

/// Sibling slots of root over one source of members: a toy solve whose
/// unknown is slot's argument x passed along and whose constraint is c =
/// z - 6, with cells z and w of 0. slot1 binds x to its own z, so its view
/// supposes z and it solves at 6; slot2 binds x to its own w, so its c
/// reads its z, 0, on every trial and no candidate holds.
fn sibling_slots_supposing_other_places() -> Vec<(InputKey, Input)> {
    let slot = toy::members([
        (
            "solve",
            toy::solve(
                toy::input("problem"),
                [Binding::Passed(Ref::binding("x"))],
                [toy::sibling(&["c"])],
            ),
        ),
        ("z", toy::cell_over([toy::constant(0)])),
        ("w", toy::cell_over([toy::constant(0)])),
        (
            "c",
            toy::cell_over([toy::sibling(&["z"]), toy::constant(-6)]),
        ),
    ]);
    let supposing =
        |slot: &str, unknown: &str| instance("slot", [("x", toy::sibling(&[slot, unknown]))]);
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot1", supposing("slot1", "z")),
            ("slot2", supposing("slot2", "w")),
        ]),
    );
    probed(vec![members, root, toy::named("slot.members", slot)])
}

#[test]
fn a_stored_solve_whose_unknown_is_an_argument_is_not_found_at_a_sibling_supposing_another_place() {
    let inputs = sibling_slots_supposing_other_places();
    let (slot1, slot2) = (
        toy::below("root", &["slot1", "solve"]),
        toy::below("root", &["slot2", "solve"]),
    );
    for (order_name, order) in [
        ("slot1 then slot2", [&slot1, &slot2]),
        ("slot2 then slot1", [&slot2, &slot1]),
    ] {
        let demanded = one_after_the_other(&inputs, order, None);
        assert_eq!(demanded.answers, demanded.fresh, "{order_name}");
        assert_ne!(
            demanded.answers[0], demanded.answers[1],
            "{order_name}: the slots' views suppose different places"
        );
        assert_eq!(
            demanded.solve_runs, 2,
            "{order_name}: the slots bind their unknowns otherwise, so the second slot's own \
             solve ran"
        );
    }
}

/// The Solve body runs of one core after it answers the probe's solved
/// path on its inputs, and again on them edited by an unrelated input;
/// each answer is the probe's, as a fresh core's is.
fn solve_runs_before_and_after_an_unrelated_edit(probe: &Probe) -> [u64; 2] {
    let mut core = with_rested_on_kinds().build();
    let unrelated = edited(&probe.inputs, [toy::named("unrelated", 1_i64)]);
    [&probe.inputs, &unrelated].map(|inputs| {
        let snapshot = core.snapshot(inputs.iter().cloned());
        let answer = rendered(run_to_rest(&mut core, &snapshot, &[&probe.solved]));
        assert_eq!(
            answer,
            fresh(with_rested_on_kinds, inputs, &[&probe.solved]),
            "{}",
            probe.model
        );
        assert_eq!(answer, [probe.answer.to_string()], "{}", probe.model);
        core.counters().body_runs(Solve::ID)
    })
}
