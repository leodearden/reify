//! Children a running body declares (contract 7.1, 7.5, 7.6): each at the
//! path below its declarer at the step the body chose, answered with its
//! own outcome, shared like any node and reachable by path.

use std::collections::BTreeMap;

use reify_eval_core::{
    Answer, Binding, Budget, Core, Cx, Declaration, Erased, Event, Failure, Hash128, Input,
    InputKey, Kind, KindId, Limit, Outcome, Path, Produced, Ref, RequestError, Snapshot, Space,
    Step, StepKey, Turn, Wanted,
};

use crate::toy::{self, Call, Calls, Cell, Contented, Members};

/// A cell child given its argument at "0".
fn plain_cell() -> Declaration {
    Declaration::new(Cell::ID)
}

/// The inputs of root scope R with `members`, beside `others`.
fn scope_r(
    members: impl IntoIterator<Item = (&'static str, Declaration)>,
    others: impl IntoIterator<Item = (InputKey, Input)>,
) -> Vec<(InputKey, Input)> {
    let mut inputs: Vec<_> = others.into_iter().collect();
    inputs.extend(toy::root_scope("R", toy::members(members)));
    inputs
}

/// The path of the child of R/`member` at `step`.
fn child_of(member: &str, step: Step) -> Path {
    toy::below("R", &[member]).child(step)
}

/// The answers to a fresh request for `paths` on `snapshot`, as i64s.
fn i64s(core: &mut Core, snapshot: &Snapshot, paths: &[&Path]) -> Vec<Answer<i64>> {
    toy::answers_to(core, snapshot, paths)
        .into_iter()
        .map(Answer::downcast)
        .collect()
}

fn value(value: i64) -> Answer<i64> {
    Answer::Final(Outcome::of(value))
}

fn absent() -> Answer<i64> {
    Answer::Final(Outcome::Absent)
}

fn failure(failure: Failure) -> Answer<i64> {
    Answer::Final(Outcome::Failure(failure))
}

/// The inputs of a call R/call over the loads named `terms`, whose one
/// site [1] declares a cell per term.
fn looping_call(terms: &[&str], loads: [i64; 3]) -> Vec<(InputKey, Input)> {
    let call = toy::call(
        terms.iter().map(|term| toy::input(term)),
        toy::input("calls"),
    );
    let calls = Calls(vec![toy::site(&[1], true, 0, plain_cell())]);
    let [l0, l1, l2] = loads;
    scope_r(
        [("call", call)],
        [
            toy::named("calls", calls),
            toy::named("l0", l0),
            toy::named("l1", l1),
            toy::named("l2", l2),
        ],
    )
}

#[test]
fn children_declared_in_a_loop_get_distinct_paths() {
    let mut core = toy::with_calls().build();
    let call = toy::below("R", &["call"]);
    let children: Vec<Path> = (0..3)
        .map(|index| child_of("call", toy::call_step(&[1], Some(index))))
        .collect();
    let paths: Vec<&Path> = [&call].into_iter().chain(&children).collect();

    let snapshot = core.snapshot(looping_call(&["l0", "l1", "l2"], [10, 20, 30]));
    assert_eq!(
        i64s(&mut core, &snapshot, &paths),
        [value(120), value(10), value(20), value(30)]
    );
    let (cells, calls) = (
        core.counters().body_runs(Cell::ID),
        core.counters().body_runs(Call::ID),
    );
    assert_eq!((cells, calls), (3, 1));

    let edited = core.snapshot(looping_call(&["l0", "l1", "l2"], [10, 25, 30]));
    assert_eq!(
        i64s(&mut core, &edited, &paths),
        [value(130), value(10), value(25), value(30)]
    );
    assert_eq!(core.counters().body_runs(Cell::ID), cells + 1);
    assert_eq!(core.counters().body_runs(Call::ID), calls + 1);

    let reordered = core.snapshot(looping_call(&["l2", "l1", "l0"], [10, 25, 30]));
    assert_eq!(
        i64s(&mut core, &reordered, &paths),
        [value(130), value(30), value(25), value(10)]
    );
    assert_eq!(core.counters().body_runs(Cell::ID), cells + 1);
}

/// The inputs of a call R/call over the loads named `terms`, whose sites
/// [1, 7] and [2, 7] each declare a cell, the second given `offset`.
fn two_sites(terms: &[&str], each: bool, offset: i64) -> Vec<(InputKey, Input)> {
    let call = toy::call(
        terms.iter().map(|term| toy::input(term)),
        toy::input("calls"),
    );
    let calls = Calls(vec![
        toy::site(&[1, 7], each, 0, plain_cell()),
        toy::site(&[2, 7], each, offset, plain_cell()),
    ]);
    scope_r(
        [("call", call)],
        [
            toy::named("calls", calls),
            toy::named("l0", 1_i64),
            toy::named("l1", 2_i64),
            toy::named("l2", 4_i64),
        ],
    )
}

#[test]
fn one_inner_call_site_reached_from_two_outer_calls_gets_two_paths() {
    let mut core = toy::with_calls().build();
    let (first, second) = (
        child_of("call", toy::call_step(&[1, 7], None)),
        child_of("call", toy::call_step(&[2, 7], None)),
    );

    let snapshot = core.snapshot(two_sites(&["l0", "l1"], false, 100));
    assert_eq!(
        i64s(&mut core, &snapshot, &[&first, &second]),
        [value(3), value(103)]
    );
    let cells = core.counters().body_runs(Cell::ID);
    assert_eq!(cells, 2);

    let edited = core.snapshot(two_sites(&["l0", "l1"], false, 200));
    assert_eq!(
        i64s(&mut core, &edited, &[&first, &second]),
        [value(3), value(203)]
    );
    assert_eq!(core.counters().body_runs(Cell::ID), cells + 1);

    let at = |sites: &[u64], index| child_of("call", toy::call_step(sites, Some(index)));
    let looping = [
        at(&[1, 7], 0),
        at(&[1, 7], 2),
        at(&[2, 7], 1),
        at(&[2, 7], 2),
    ];
    let looping: Vec<&Path> = looping.iter().collect();
    let snapshot = core.snapshot(two_sites(&["l0", "l1", "l2"], true, 0));
    assert_eq!(
        i64s(&mut core, &snapshot, &looping),
        [value(1), value(4), value(2), value(4)]
    );
    let filtered = core.snapshot(two_sites(&["l0", "l2"], true, 0));
    assert_eq!(
        i64s(&mut core, &filtered, &looping),
        [value(1), absent(), value(4), absent()]
    );
}

#[test]
fn a_child_a_body_declares_on_one_branch_answers_absent_on_the_other() {
    let mut core = toy::with_calls().build();
    let inputs = |when: bool| {
        let call =
            toy::call([toy::input("five")], toy::input("calls")).bind("when", toy::input("w"));
        let calls = Calls(vec![toy::site(&[1], false, 1, plain_cell())]);
        scope_r(
            [("call", call)],
            [
                toy::named("calls", calls),
                toy::named("five", 5_i64),
                toy::named("w", when),
            ],
        )
    };
    let call = toy::below("R", &["call"]);
    let child = child_of("call", toy::call_step(&[1], None));

    let snapshot = core.snapshot(inputs(false));
    assert_eq!(
        i64s(&mut core, &snapshot, &[&call, &child]),
        [value(5), absent()]
    );
    let snapshot = core.snapshot(inputs(true));
    assert_eq!(
        i64s(&mut core, &snapshot, &[&call, &child]),
        [value(11), value(6)]
    );
}

#[test]
fn a_body_declared_child_demanded_before_its_parent_ran_answers_the_child() {
    let mut core = toy::with_calls().build();
    let call = toy::call([toy::input("five")], toy::input("calls"));
    let calls = Calls(vec![toy::site(&[1], false, 1, plain_cell())]);
    let snapshot = core.snapshot(scope_r(
        [("call", call)],
        [toy::named("calls", calls), toy::named("five", 5_i64)],
    ));
    let child = child_of("call", toy::call_step(&[1], None));

    assert_eq!(i64s(&mut core, &snapshot, &[&child]), [value(6)]);
    assert_eq!(core.counters().body_runs(Call::ID), 1);
}

/// A space of the test's own, beside the default one.
const OWN: Space = Space::Named("test.children.own");

/// Declares the member "a" by its value, a cell over the constant 1, and,
/// by its body, a child at "a" in its own space: a cell over the constant 2.
struct Both;

/// A cell over the constant `value`.
fn constant_cell(value: i64) -> Declaration {
    toy::cell_over([Binding::Constant(toy::input_of(value))])
}

impl Kind for Both {
    type Out = Members;
    const ID: KindId = KindId("test.both");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Members> {
        let own = Step::new(OWN, StepKey::Name("a".into()));
        Produced::Outcome(match cx.child::<i64>(own, constant_cell(2)).await {
            Outcome::Value(_) => Outcome::of(toy::members([("a", constant_cell(1))])),
            Outcome::Failure(failure) => Outcome::Failure(failure),
            Outcome::Absent => Outcome::Absent,
        })
    }

    fn content(out: &Members) -> Option<Hash128> {
        Some(out.content())
    }

    fn declares(out: &Members, step: &Step) -> Option<Declaration> {
        out.0.get(step).cloned()
    }

    fn steps(out: &Members) -> impl Iterator<Item = Step> {
        out.0.keys().cloned()
    }
}

#[test]
fn a_body_declared_child_and_a_member_with_equal_keys_in_two_spaces_are_two_paths() {
    let mut core = toy::with_calls()
        .kind::<Both>()
        .expect("a kind of the test's own")
        .build();
    let snapshot = core.snapshot(scope_r([("both", Declaration::new(Both::ID))], []));
    let (member, child) = (
        child_of("both", Step::named("a")),
        child_of("both", Step::new(OWN, StepKey::Name("a".into()))),
    );

    assert_eq!(
        i64s(&mut core, &snapshot, &[&member, &child]),
        [value(1), value(2)]
    );
}

/// The inputs of a ring through a body-declared child: X reads P/s, P
/// declares s, and the child reads X through P's binding "x".
fn ring_through_a_child() -> Vec<(InputKey, Input)> {
    let s = toy::call_step(&[1], None);
    let x = toy::cell_over([Binding::Declarer(vec![Step::named("P"), s])]);
    let child = toy::cell_over([Binding::Passed(Ref::binding("x"))]);
    let mut site = toy::site(&[1], false, 0, child);
    site.argument = String::from("given");
    let p = toy::call([], toy::input("calls")).bind("x", toy::sibling(&["X"]));
    scope_r(
        [("X", x), ("P", p)],
        [toy::named("calls", Calls(vec![site]))],
    )
}

#[test]
fn a_ring_through_a_body_declared_child_leaves_its_declarer_off_the_ring() {
    let s = toy::call_step(&[1], None);
    let (x, p, child) = (
        toy::below("R", &["X"]),
        toy::below("R", &["P"]),
        child_of("P", s.clone()),
    );
    let expected = [
        failure(Failure::Cycle),
        failure(toy::blocked_by_child(s)),
        failure(Failure::Cycle),
    ];

    for first in [&x, &p] {
        let mut core = toy::with_calls().build();
        let snapshot = core.snapshot(ring_through_a_child());
        i64s(&mut core, &snapshot, &[first]);
        let answers = i64s(&mut core, &snapshot, &[&x, &p, &child]);
        assert_eq!(answers, expected, "{first:?} demanded first");
    }
}

/// The space of the step `ScopeFirst` and `ChildWithX` declare their
/// child at.
const RUN_DECLARED: Space = Space::Named("test.children.run_declared");

/// The step `ScopeFirst` and `ChildWithX` declare their child at.
fn declared_step() -> Step {
    Step::new(RUN_DECLARED, StepKey::Name("c".into()))
}

/// The members of the scope `ScopeFirst` declares: m, a cell over the
/// constant 7.
fn seven() -> Members {
    toy::members([("m", toy::cell_over([toy::constant(7)]))])
}

/// Declares, at `declared_step`, a scope whose members are `seven`, and
/// reads it; then answers the i64 at "x" plus one. A failure or absence of
/// either read is its answer.
struct ScopeFirst;

impl Kind for ScopeFirst {
    type Out = i64;
    const ID: KindId = KindId("test.scope_first");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let scope = Declaration::new(toy::Scope::ID)
            .bind("members", Binding::Constant(toy::input_of(seven())));
        match cx.child::<Members>(declared_step(), scope).await {
            Outcome::Value(_) => {}
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
        }
        Produced::Outcome(match cx.read::<i64>(&Ref::binding("x")).await {
            Outcome::Value(x) => Outcome::of(*x + 1),
            other => other,
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Answers the i64 at "y", or 0 where that read fails.
struct OrZero;

impl Kind for OrZero {
    type Out = i64;
    const ID: KindId = KindId("test.or_zero");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match cx.read::<i64>(&Ref::binding("y")).await {
            Outcome::Failure(_) => Outcome::of(0),
            other => other,
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Declares, at `declared_step`, an `OrZero` given its own "y", and reads
/// that child and the i64 at "x" in one read; answers their sum, or the
/// first failure or absence.
struct ChildWithX;

impl Kind for ChildWithX {
    type Out = i64;
    const ID: KindId = KindId("test.child_with_x");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let child = Declaration::new(OrZero::ID).bind("y", Binding::Passed(Ref::binding("y")));
        let wanted = [
            Wanted::child(declared_step(), child),
            Wanted::Ref(Ref::binding("x")),
        ];
        let mut sum = 0;
        for read in cx.read_all::<i64>(&wanted).await {
            match read {
                Outcome::Value(value) => sum += *value,
                other => return Produced::Outcome(other),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

fn with_run_declared() -> Core {
    toy::with_calls()
        .kind::<ScopeFirst>()
        .and_then(|builder| builder.kind::<OrZero>())
        .and_then(|builder| builder.kind::<ChildWithX>())
        .expect("kinds of the test's own")
        .build()
}

/// The inputs of R/P, a `ScopeFirst` whose "x" is its sibling X, declared
/// `x`, beside `others`.
fn scope_first(
    x: Declaration,
    others: impl IntoIterator<Item = (InputKey, Input)>,
) -> Vec<(InputKey, Input)> {
    let p = Declaration::new(ScopeFirst::ID).bind("x", toy::sibling(&["X"]));
    scope_r([("P", p), ("X", x)], others)
}

/// On one core, asks for the member m of R/P's scope child c before P is
/// asked for and after; on another, only after. On both, P answers
/// `declarer`, and c and m their own values each time.
fn a_member_below_a_run_declared_child_answers_alike(
    inputs: impl Fn() -> Vec<(InputKey, Input)>,
    declarer: Answer<i64>,
) {
    let p = toy::below("R", &["P"]);
    let c = p.child(declared_step());
    let m = c.child(Step::named("m"));
    for asked_before in [true, false] {
        let mut core = with_run_declared();
        let snapshot = core.snapshot(inputs());
        if asked_before {
            assert_eq!(i64s(&mut core, &snapshot, &[&m]), [value(7)]);
        }
        assert_eq!(
            i64s(&mut core, &snapshot, &[&p]),
            std::slice::from_ref(&declarer),
            "m asked before: {asked_before}"
        );
        let answers = toy::answers_to(&mut core, &snapshot, &[&m, &c]);
        assert_eq!(
            (
                answers[0].clone().downcast::<i64>(),
                answers[1].clone().downcast::<Members>(),
            ),
            (value(7), Answer::Final(Outcome::of(seven()))),
            "m asked before: {asked_before}"
        );
    }
}

#[test]
fn a_member_below_a_body_declared_child_answers_alike_whether_asked_before_or_after_its_declarer_ends_on_a_ring()
 {
    let ring = || scope_first(toy::cell_over([toy::sibling(&["P"])]), []);
    a_member_below_a_run_declared_child_answers_alike(ring, failure(Failure::Cycle));
}

#[test]
fn a_member_below_a_body_declared_child_answers_alike_whether_asked_before_or_after_its_declarer_fails()
 {
    let dividing = || {
        scope_first(
            toy::divided(toy::cell(&["one"]), toy::input("zero")),
            [toy::named("one", 1_i64), toy::named("zero", 0_i64)],
        )
    };
    let division_by_zero = failure(Failure::OfKind {
        kind: Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    });
    a_member_below_a_run_declared_child_answers_alike(dividing, division_by_zero);
}

/// The inputs of R/P, a `ChildWithX` whose "x" is X, a cell over P, a ring,
/// and whose "y" is Y, which with Z makes a second ring.
fn two_rings() -> Vec<(InputKey, Input)> {
    let p = Declaration::new(ChildWithX::ID)
        .bind("x", toy::sibling(&["X"]))
        .bind("y", toy::sibling(&["Y"]));
    let over = |sibling: &str| toy::cell_over([toy::sibling(&[sibling])]);
    scope_r(
        [
            ("P", p),
            ("X", over("P")),
            ("Y", over("Z")),
            ("Z", over("Y")),
        ],
        [],
    )
}

#[test]
fn a_child_declared_by_the_read_its_declarer_awaited_when_it_ended_on_a_ring_answers_alike_in_either_order()
 {
    let p = toy::below("R", &["P"]);
    let c = p.child(declared_step());
    for c_first in [true, false] {
        let mut core = with_run_declared();
        let snapshot = core.snapshot(two_rings());
        let (first, second) = if c_first { (&c, &p) } else { (&p, &c) };
        let firstly = i64s(&mut core, &snapshot, &[first]);
        let secondly = i64s(&mut core, &snapshot, &[second]);
        let (at_c, at_p) = if c_first {
            (firstly, secondly)
        } else {
            (secondly, firstly)
        };
        assert_eq!(
            (at_c, at_p),
            (vec![value(0)], vec![failure(Failure::Cycle)]),
            "c asked first: {c_first}"
        );
    }
}

/// Answers the sum of the i64s at "k", "o" and "y", read in one read, a
/// failure counting as zero; absent where one is absent.
struct SumOrZero;

impl Kind for SumOrZero {
    type Out = i64;
    const ID: KindId = KindId("test.sum_or_zero");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let wanted = ["k", "o", "y"].map(|name| Wanted::Ref(Ref::binding(name)));
        let mut sum = 0;
        for read in cx.read_all::<i64>(&wanted).await {
            match read {
                Outcome::Value(value) => sum += *value,
                Outcome::Failure(_) => {}
                Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Reads the i64 at "offset"; then declares, at `declared_step`, a
/// `SumOrZero` given its own "k" and "y" and that offset as a constant
/// "o", and reads that child and the i64 at "x" in one read; answers their
/// sum, or the first failure or absence.
struct OffsetChildWithX;

impl Kind for OffsetChildWithX {
    type Out = i64;
    const ID: KindId = KindId("test.offset_child_with_x");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let offset = match cx.read::<i64>(&Ref::binding("offset")).await {
            Outcome::Value(offset) => *offset,
            other => return Produced::Outcome(other),
        };
        let child = Declaration::new(SumOrZero::ID)
            .bind("k", Binding::Passed(Ref::binding("k")))
            .bind("o", Binding::Constant(toy::input_of(offset)))
            .bind("y", Binding::Passed(Ref::binding("y")));
        let wanted = [
            Wanted::child(declared_step(), child),
            Wanted::Ref(Ref::binding("x")),
        ];
        let mut sum = 0;
        for read in cx.read_all::<i64>(&wanted).await {
            match read {
                Outcome::Value(value) => sum += *value,
                other => return Produced::Outcome(other),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

fn with_late_child_under_trials() -> Core {
    toy::with_solve()
        .kind::<OrZero>()
        .and_then(|builder| builder.kind::<SumOrZero>())
        .and_then(|builder| builder.kind::<OffsetChildWithX>())
        .expect("kinds of the test's own")
        .build()
}

/// The inputs of a toy solve over k, tried at 1 to 6 in order, whose
/// constraints are the members named `constraints`. R/P is an
/// `OffsetChildWithX` given the input "offset" = `offset`, on a ring with
/// X; P's child c reads Y, on a ring with Z. The constraint c0 reads P,
/// and c1 reads c, k + `offset`. Under each trial P reads the offset, which
/// does not depend on k, before declaring c. Offset 0 solves k = 1, and
/// offset -4 solves k = 4.
fn solve_over_a_child_of_an_offset_reader(
    constraints: &[&str],
    offset: i64,
) -> Vec<(InputKey, Input)> {
    let p = Declaration::new(OffsetChildWithX::ID)
        .bind("offset", toy::input("offset"))
        .bind("k", toy::sibling(&["k"]))
        .bind("x", toy::sibling(&["X"]))
        .bind("y", toy::sibling(&["Y"]));
    let candidates = (1..=6).map(|k| vec![toy::Part::Int(k)]);
    let p_s_child = Binding::Declarer(vec![Step::named("P"), declared_step()]);
    let over = |sibling: &str| toy::cell_over([toy::sibling(&[sibling])]);
    let solve = toy::solve(
        toy::input("problem"),
        [toy::sibling(&["k"])],
        constraints
            .iter()
            .map(|constraint| toy::sibling(&[constraint])),
    );
    scope_r(
        [
            ("solve", solve),
            ("k", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("P", p),
            ("X", over("P")),
            ("Y", over("Z")),
            ("Z", over("Y")),
            (
                "c0",
                Declaration::new(OrZero::ID).bind("y", toy::sibling(&["P"])),
            ),
            ("c1", toy::cell_over([p_s_child])),
        ],
        [
            toy::named(
                "problem",
                toy::problem(candidates, constraints.len() as u64),
            ),
            toy::named("offset", offset),
        ],
    )
}

/// Solves `solve_over_a_child_of_an_offset_reader` over `constraints` at
/// offset 0, where P's child runs `child_runs` times, then at offset -4 on
/// the same core, which must answer as a fresh core does and run the solve
/// again: the offset P read before declaring the child that c1 depended on
/// changed, and P, which did not depend on k, left nothing that holds it.
fn a_stored_solve_over_a_child_of_an_offset_reader_is_not_found_after_an_edit_to_the_offset(
    constraints: &[&str],
    child_runs: u64,
) {
    let k = toy::below("R", &["k"]);
    let mut core = with_late_child_under_trials();
    let snapshot = core.snapshot(solve_over_a_child_of_an_offset_reader(constraints, 0));
    assert_eq!(i64s(&mut core, &snapshot, &[&k]), [value(1)]);
    assert_eq!(core.counters().body_runs(toy::Solve::ID), 1);
    assert_eq!(
        core.counters().body_runs(SumOrZero::ID),
        child_runs,
        "the runs of P's child under the trial k = 1: the precondition of this case"
    );

    let edited = solve_over_a_child_of_an_offset_reader(constraints, -4);
    let snapshot = core.snapshot(edited.clone());
    let answer = i64s(&mut core, &snapshot, &[&k]);
    let mut fresh = with_late_child_under_trials();
    let fresh_snapshot = fresh.snapshot(edited);
    assert_eq!(answer, i64s(&mut fresh, &fresh_snapshot, &[&k]));
    assert_eq!(answer, [value(4)]);
    assert_eq!(core.counters().body_runs(toy::Solve::ID), 2);
}

/// c1 alone reads P's child: P runs only to declare it, and is dropped as
/// it does, so the child runs once, as P declared it.
#[test]
fn a_stored_solve_is_not_found_after_an_edit_to_what_a_child_s_declarer_read_before_it_was_dropped_declaring_it()
 {
    a_stored_solve_over_a_child_of_an_offset_reader_is_not_found_after_an_edit_to_the_offset(
        &["c1"],
        1,
    );
}

/// c0 reads P first: P answers "cycle" while its child still waits on Y,
/// and the child, unanswered, is dropped, so c0 holds at 0. c1 then asks
/// for the child, which runs again after P ended, as P declared it.
#[test]
fn a_stored_solve_is_not_found_after_an_edit_to_what_a_child_s_declarer_read_before_it_ended_on_a_ring()
 {
    a_stored_solve_over_a_child_of_an_offset_reader_is_not_found_after_an_edit_to_the_offset(
        &["c0", "c1"],
        2,
    );
}

/// The inputs of R/P, a call whose one site [1] declares a cell given the
/// call's sum, five, plus one.
fn one_child() -> Vec<(InputKey, Input)> {
    let p = toy::call([toy::input("five")], toy::input("calls"));
    let calls = Calls(vec![toy::site(&[1], false, 1, plain_cell())]);
    scope_r(
        [("P", p)],
        [toy::named("calls", calls), toy::named("five", 5_i64)],
    )
}

#[test]
fn a_body_declared_child_past_the_depth_setting_answers_too_deep() {
    let mut core = toy::with_calls().build();
    let mut inputs = one_child();
    inputs.push(toy::limit(Limit::Depth, 1));
    let snapshot = core.snapshot(inputs);
    let s = toy::call_step(&[1], None);
    let (p, child) = (toy::below("R", &["P"]), child_of("P", s.clone()));

    assert_eq!(
        i64s(&mut core, &snapshot, &[&p, &child]),
        [
            failure(toy::blocked_by_child(s)),
            failure(Failure::TooDeep { limit: 1 }),
        ]
    );
}

#[test]
fn a_body_declared_child_is_charged_to_the_paths_budget() {
    let p = toy::below("R", &["P"]);
    let ended = |events: &[Event]| -> Vec<RequestError> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Ended { error, .. } => Some(error.clone()),
                _ => None,
            })
            .collect()
    };

    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(one_child());
    let (request, events) = toy::evaluate_within(&mut core, &snapshot, &[&p], Budget::paths(3));
    assert!(ended(&events).is_empty(), "{events:?}");
    assert_eq!(
        toy::answer_at(&events, &request, &p).downcast::<i64>(),
        value(11)
    );
    assert_eq!(core.counters().paths_resolved(), 3);

    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(one_child());
    let (request, events) = toy::evaluate_within(&mut core, &snapshot, &[&p], Budget::paths(2));
    assert_eq!(
        ended(&events),
        [RequestError::PathsBudgetExhausted { budget: 2 }]
    );
    assert!(toy::answers(&events, request.id()).is_empty(), "{events:?}");
}

/// A resource of its own for each `N`.
struct Kernel<const N: usize>;

/// Makes, on resource `Kernel<N>`, the i64 at "side" times `N + 1`.
struct Made<const N: usize>;

impl<const N: usize> Kind for Made<N> {
    type Out = i64;
    const ID: KindId = KindId(["test.made.0", "test.made.1", "test.made.2"][N]);
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let side = match cx.read::<i64>(&Ref::binding("side")).await {
            Outcome::Value(side) => *side,
            other => return Produced::Outcome(other),
        };
        let factor = i64::try_from(N + 1).expect("a small factor");
        let made = cx
            .exclusive(move |_: &mut Kernel<N>, _| side * factor)
            .await;
        Produced::Outcome(Outcome::of(made))
    }
}

/// Declares one `Made` child on each of the three kernels, in one
/// `read_all`, and answers the sum of what they make.
struct Three;

impl Kind for Three {
    type Out = i64;
    const ID: KindId = KindId("test.three");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let made = |kind: KindId| Declaration::new(kind).bind("side", toy::input("side"));
        let step = |index| Step::new(Space::Named("test.three"), StepKey::Index(index));
        let children = [
            Wanted::child(step(0), made(Made::<0>::ID)),
            Wanted::child(step(1), made(Made::<1>::ID)),
            Wanted::child(step(2), made(Made::<2>::ID)),
        ];
        let mut sum = 0;
        for read in cx.read_all::<i64>(&children).await {
            match read {
                Outcome::Value(value) => sum += *value,
                other => return Produced::Outcome(other),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }
}

#[test]
fn three_children_declared_in_one_read_all_on_three_resources_start_before_the_parent_resumes() {
    let builder = reify_eval_core::Builder::new()
        .kind::<Three>()
        .and_then(|builder| builder.kind::<Made<0>>())
        .and_then(|builder| builder.kind::<Made<1>>())
        .and_then(|builder| builder.kind::<Made<2>>())
        .expect("distinct kinds");
    let mut core = builder.build();
    core.add_resource(|| Kernel::<0>);
    core.add_resource(|| Kernel::<1>);
    core.add_resource(|| Kernel::<2>);
    let snapshot = core.snapshot([
        toy::named("side", 2_i64),
        toy::root("T", Declaration::new(Three::ID)),
    ]);
    let at = toy::at("T");

    let request = core.evaluate(&snapshot, toy::demand([&at]), Budget::unlimited());
    assert_eq!(core.turn(), Turn::SectionsRunning(3));
    assert_eq!(core.counters().sections(), 3);
    let told: Vec<(Path, Answer<Erased>)> = toy::answers(&core.take_events(), request.id());
    assert!(told.is_empty(), "{told:?}");

    core.run();
    let answer = toy::the_answer(&core.take_events(), &request, &at);
    assert_eq!(answer.downcast::<i64>(), value(12));
    assert_eq!(core.counters().body_runs(Three::ID), 1);
}

/// The space of `Twice`'s one child step.
const TWICE: Space = Space::Named("test.twice");

/// The step `Twice` declares both its declarations at.
fn twice_step() -> Step {
    Step::new(TWICE, StepKey::Index(0))
}

/// Declares the declaration at "first", then the one at "second", both at
/// `twice_step`: in two requests, or in one `read_all` where "together"
/// reads true. It answers the sum of the two reads.
struct Twice;

impl Kind for Twice {
    type Out = i64;
    const ID: KindId = KindId("test.twice");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let first = cx.read::<Declaration>(&Ref::binding("first")).await;
        let second = cx.read::<Declaration>(&Ref::binding("second")).await;
        let (Outcome::Value(first), Outcome::Value(second)) = (first, second) else {
            return Produced::Outcome(Outcome::Absent);
        };
        let together = cx.read::<bool>(&Ref::binding("together")).await;
        let reads = if matches!(together, Outcome::Value(together) if *together) {
            let both = [
                Wanted::Child(twice_step(), first),
                Wanted::Child(twice_step(), second),
            ];
            cx.read_all::<i64>(&both).await
        } else {
            vec![
                cx.child::<i64>(twice_step(), (*first).clone()).await,
                cx.child::<i64>(twice_step(), (*second).clone()).await,
            ]
        };
        let mut sum = 0;
        for read in reads {
            match read {
                Outcome::Value(value) => sum += *value,
                other => return Produced::Outcome(other),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// The inputs of two identical `Twice` members of R, P and Q, declaring
/// cells over `first` and `second`, together or not.
fn twice(first: i64, second: i64, together: bool) -> Vec<(InputKey, Input)> {
    let member = || {
        Declaration::new(Twice::ID)
            .bind("first", toy::input("first"))
            .bind("second", toy::input("second"))
            .bind("together", toy::input("together"))
    };
    scope_r(
        [("P", member()), ("Q", member())],
        [
            toy::named("first", constant_cell(first)),
            toy::named("second", constant_cell(second)),
            toy::named("together", together),
        ],
    )
}

fn with_twice() -> Core {
    toy::with_calls()
        .kind::<Twice>()
        .expect("a kind of the test's own")
        .build()
}

#[test]
fn the_same_declaration_at_one_step_twice_in_one_run_is_one_child() {
    for together in [false, true] {
        let mut core = with_twice();
        let snapshot = core.snapshot(twice(7, 7, together));
        let (p, child) = (toy::below("R", &["P"]), child_of("P", twice_step()));

        assert_eq!(
            i64s(&mut core, &snapshot, &[&p, &child]),
            [value(14), value(7)],
            "together: {together}"
        );
        assert_eq!(
            core.counters().body_runs(Cell::ID),
            1,
            "together: {together}"
        );
    }
}

#[test]
fn two_declarations_at_one_step_in_one_run_fail_the_run() {
    let conflict = || failure(Failure::ConflictingChild { step: twice_step() });
    for together in [false, true] {
        let mut core = with_twice();
        let snapshot = core.snapshot(twice(7, 8, together));
        let (p, child) = (toy::below("R", &["P"]), child_of("P", twice_step()));

        let first_declared = if together { conflict() } else { value(7) };
        assert_eq!(
            i64s(&mut core, &snapshot, &[&p, &child]),
            [conflict(), first_declared],
            "together: {together}"
        );
        if together {
            let runs = core.counters().body_runs(Twice::ID);
            let q = toy::below("R", &["Q"]);
            assert_eq!(i64s(&mut core, &snapshot, &[&q]), [conflict()]);
            assert_eq!(core.counters().body_runs(Twice::ID), runs, "stored");
        }
    }
}

/// The inputs of R with identical members c1 and c2, each a scope whose
/// member "result" is a call over the input "a" with `calls`, and of an
/// input nothing reads, "unrelated".
fn shared_calls(a: i64, calls: Calls, unrelated: i64) -> Vec<(InputKey, Input)> {
    let result = toy::call([toy::input("a")], toy::input("calls"));
    let inner = toy::members([("result", result)]);
    scope_r(
        [("c1", toy::scope("inner")), ("c2", toy::scope("inner"))],
        [
            toy::named("inner", inner),
            toy::named("a", a),
            toy::named("calls", calls),
            toy::named("unrelated", unrelated),
        ],
    )
}

fn result_of(member: &str) -> Path {
    toy::below("R", &[member, "result"])
}

#[test]
fn body_declared_child_is_shared_and_resolvable_without_rerunning_its_parent() {
    let calls = || Calls(vec![toy::site(&[1], false, 0, plain_cell())]);
    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(shared_calls(4, calls(), 0));
    let (first, second) = (result_of("c1"), result_of("c2"));

    assert_eq!(i64s(&mut core, &snapshot, &[&first]), [value(8)]);
    assert_eq!(i64s(&mut core, &snapshot, &[&second]), [value(8)]);
    assert_eq!(core.counters().body_runs(Cell::ID), 1);
    assert_eq!(core.counters().body_runs(Call::ID), 1);

    let child = second.child(toy::call_step(&[1], None));
    assert_eq!(i64s(&mut core, &snapshot, &[&child]), [value(4)]);
    let edited = core.snapshot(shared_calls(4, calls(), 1));
    assert_eq!(i64s(&mut core, &edited, &[&child]), [value(4)]);
    assert_eq!(core.counters().body_runs(Call::ID), 1);
    assert_eq!(core.counters().body_runs(Cell::ID), 1);
}

#[test]
fn an_identical_parent_s_lookup_declares_its_children_so_their_paths_hold() {
    let calls = Calls(vec![toy::site(&[1], true, 0, plain_cell())]);
    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(shared_calls(4, calls, 0));
    let second = result_of("c2");
    let children: Vec<Path> = (0..2)
        .map(|index| second.child(toy::call_step(&[1], Some(index))))
        .collect();

    assert_eq!(i64s(&mut core, &snapshot, &[&result_of("c1")]), [value(8)]);
    assert_eq!(
        i64s(&mut core, &snapshot, &[&children[0], &children[1], &second]),
        [value(4), absent(), value(8)]
    );
    assert_eq!(core.counters().body_runs(Call::ID), 1);
}

#[test]
fn an_identical_parent_of_a_run_that_conflicted_across_two_requests_finds_the_stored_failure() {
    let mut core = with_twice();
    let snapshot = core.snapshot(twice(7, 8, false));
    let (p, q) = (toy::below("R", &["P"]), toy::below("R", &["Q"]));
    let conflict = || failure(Failure::ConflictingChild { step: twice_step() });

    assert_eq!(i64s(&mut core, &snapshot, &[&p]), [conflict()]);
    let runs = core.counters().body_runs(Twice::ID);
    assert_eq!(
        i64s(&mut core, &snapshot, &[&q, &child_of("Q", twice_step())]),
        [conflict(), value(7)]
    );
    assert_eq!(core.counters().body_runs(Twice::ID), runs);
}

/// The inputs of R/v, a call over the constant 0 whose one site [1]
/// declares a call of its own recipe given its sum plus one, under the
/// depth setting `depth`.
fn recursion(depth: u64) -> Vec<(InputKey, Input)> {
    let callee = Declaration::new(Call::ID).bind("calls", Binding::Passed(Ref::binding("calls")));
    let calls = Calls(vec![toy::site(&[1], false, 1, callee)]);
    let v = toy::call(
        [Binding::Constant(toy::input_of(0_i64))],
        toy::input("calls"),
    );
    scope_r(
        [("v", v)],
        [toy::named("calls", calls), toy::limit(Limit::Depth, depth)],
    )
}

/// Loops, one unit of work at a time, until it has done the work the i64
/// at "work" allows, and answers that it is out of work.
struct Spin;

/// The code of `Spin`'s failure.
const OUT_OF_WORK: &str = "out of work";

impl Kind for Spin {
    type Out = i64;
    const ID: KindId = KindId("test.spin");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let work = match cx.read::<i64>(&Ref::binding("work")).await {
            Outcome::Value(work) => *work,
            other => return Produced::Outcome(other),
        };
        let mut done = 0;
        loop {
            if done >= work {
                let out = Failure::OfKind {
                    kind: Spin::ID,
                    code: OUT_OF_WORK,
                };
                return Produced::Outcome(Outcome::Failure(out));
            }
            done += 1;
        }
    }
}

#[test]
fn unbounded_body_declared_recursion_stops_at_the_depth_limit_with_one_failure() {
    const LIMIT: u64 = 5;
    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(recursion(LIMIT));
    let s = toy::call_step(&[1], None);
    let chain: Vec<Path> = (1..=LIMIT + 1)
        .scan(toy::below("R", &["v"]), |at, _| {
            let here = at.clone();
            *at = at.child(s.clone());
            Some(here)
        })
        .collect();

    assert_eq!(
        i64s(&mut core, &snapshot, &[&chain[0]]),
        [failure(toy::blocked_by_child(s.clone()))]
    );
    let limit = usize::try_from(LIMIT).expect("a small limit");
    assert_eq!(core.counters().body_runs(Call::ID), LIMIT);
    let mut expected = vec![failure(toy::blocked_by_child(s)); limit];
    expected.push(failure(Failure::TooDeep { limit: LIMIT }));
    let paths: Vec<&Path> = chain.iter().collect();
    assert_eq!(i64s(&mut core, &snapshot, &paths), expected);
    let mut stored = BTreeMap::new();
    let _ = core.selected_store(|result| {
        *stored.entry(result.kind()).or_insert(0) += 1;
        true
    });
    assert_eq!(
        stored,
        BTreeMap::from([(Call::ID, limit), (toy::Scope::ID, 1)]),
        "a result for each call and none for the path too deep"
    );

    let mut core = toy::with_calls()
        .kind::<Spin>()
        .expect("a kind of the test's own")
        .build();
    let spin = || Declaration::new(Spin::ID).bind("work", toy::input("work"));
    let snapshot = core.snapshot(scope_r(
        [("a", spin()), ("b", spin())],
        [toy::named("work", 1000_i64)],
    ));
    let out_of_work = || {
        failure(Failure::OfKind {
            kind: Spin::ID,
            code: OUT_OF_WORK,
        })
    };
    let (a, b) = (toy::below("R", &["a"]), toy::below("R", &["b"]));
    assert_eq!(i64s(&mut core, &snapshot, &[&a]), [out_of_work()]);
    assert_eq!(i64s(&mut core, &snapshot, &[&b]), [out_of_work()]);
    assert_eq!(core.counters().body_runs(Spin::ID), 1);
}

/// The inputs of R with identical members c1 and c2 as `shared_calls`,
/// each call over the input "a" = 4 declaring three cells at sites [1],
/// [2] and [3], given 4, 5 and 6, under the children setting `children`.
fn three_sites(children: u64) -> Vec<(InputKey, Input)> {
    let calls = Calls(
        (0..3)
            .map(|site: u64| {
                let offset = i64::try_from(site).expect("a small offset");
                toy::site(&[site + 1], false, offset, plain_cell())
            })
            .collect(),
    );
    let mut inputs = shared_calls(4, calls, 0);
    inputs.push(toy::limit(Limit::ChildrenPerNode, children));
    inputs
}

#[test]
fn children_per_node_counts_the_children_a_body_declares() {
    let looping = |children| {
        let mut inputs = looping_call(&["l0", "l1", "l2"], [10, 20, 30]);
        inputs.push(toy::limit(Limit::ChildrenPerNode, children));
        inputs
    };
    let call = toy::below("R", &["call"]);
    let looped: Vec<Path> = (0..3)
        .map(|index| child_of("call", toy::call_step(&[1], Some(index))))
        .collect();
    let paths: Vec<&Path> = [&call].into_iter().chain(&looped).collect();

    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(looping(2));
    assert_eq!(
        i64s(&mut core, &snapshot, &paths),
        [
            failure(Failure::TooManyChildren { limit: 2 }),
            value(10),
            value(20),
            value(30),
        ]
    );
    let snapshot = core.snapshot(looping(3));
    assert_eq!(
        i64s(&mut core, &snapshot, &paths),
        [value(120), value(10), value(20), value(30)]
    );

    let mut core = toy::with_calls().build();
    let snapshot = core.snapshot(three_sites(2));
    let (first, second) = (result_of("c1"), result_of("c2"));
    let found: Vec<Path> = (1..=3)
        .map(|site| second.child(toy::call_step(&[site], None)))
        .collect();
    let too_many = || failure(Failure::TooManyChildren { limit: 2 });
    assert_eq!(i64s(&mut core, &snapshot, &[&first]), [too_many()]);
    let paths: Vec<&Path> = [&second].into_iter().chain(&found).collect();
    assert_eq!(
        i64s(&mut core, &snapshot, &paths),
        [too_many(), value(4), value(5), value(6)]
    );
    assert_eq!(core.counters().body_runs(Call::ID), 1, "found, not run");
    let snapshot = core.snapshot(three_sites(3));
    assert_eq!(i64s(&mut core, &snapshot, &[&second]), [value(19)]);
    assert_eq!(core.counters().body_runs(Call::ID), 1);
}

/// Declares the member "a" by its value and, by its body, a child at that
/// same step: both a cell over the constant 1.
struct Same;

impl Kind for Same {
    type Out = Members;
    const ID: KindId = KindId("test.same");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Members> {
        let child = cx.child::<i64>(Step::named("a"), constant_cell(1)).await;
        Produced::Outcome(match child {
            Outcome::Value(_) => Outcome::of(toy::members([("a", constant_cell(1))])),
            Outcome::Failure(failure) => Outcome::Failure(failure),
            Outcome::Absent => Outcome::Absent,
        })
    }

    fn content(out: &Members) -> Option<Hash128> {
        Some(out.content())
    }

    fn declares(out: &Members, step: &Step) -> Option<Declaration> {
        out.0.get(step).cloned()
    }

    fn steps(out: &Members) -> impl Iterator<Item = Step> {
        out.0.keys().cloned()
    }
}

#[test]
fn children_per_node_counts_a_step_both_a_body_and_its_result_declare_once() {
    let mut core = toy::with_calls()
        .kind::<Same>()
        .and_then(|builder| builder.kind::<Both>())
        .expect("kinds of the test's own")
        .build();
    let snapshot = core.snapshot([
        toy::root("S", Declaration::new(Same::ID)),
        toy::root("B", Declaration::new(Both::ID)),
        toy::limit(Limit::ChildrenPerNode, 1),
    ]);
    let (same, both) = (toy::at("S"), toy::at("B"));

    let answers: Vec<Answer<Members>> = toy::answers_to(&mut core, &snapshot, &[&same, &both])
        .into_iter()
        .map(Answer::downcast)
        .collect();
    assert_eq!(
        answers,
        [
            Answer::Final(Outcome::of(toy::members([("a", constant_cell(1))]))),
            Answer::Final(Outcome::Failure(Failure::TooManyChildren { limit: 1 })),
        ],
        "same declares one step by its body and its result; both declares two steps with equal keys"
    );
    assert_eq!(
        i64s(&mut core, &snapshot, &[&same.child(Step::named("a"))]),
        [value(1)]
    );
}
