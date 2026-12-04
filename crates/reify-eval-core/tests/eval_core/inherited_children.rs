//! Inheriting a node whose body declared children (contract 7.1, 4.4):
//! what a new snapshot answers at and under such a node is what a fresh
//! evaluation answers, and a kept declarer and its children cost no work
//! where nothing they read changed. The kinds here are this module's own
//! (PRD 5.4), each counted apart.

use reify_eval_core::{
    Answer, Binding, Builder, Core, Cx, Declaration, Hash128, Input, InputKey, Kind, KindId, Link,
    Outcome, Path, Produced, Ref, Request, Snapshot, Space, Step, Wanted,
};

use crate::toy::{
    self, Call, Calls, Cell, Contented, Members, Scope, edited, fresh_i64, live_i64, told_i64,
    with_changed,
};

/// The space of the child a peak check declares.
const CHECK_SPACE: Space = Space::Named("inherited_children.check");

/// The step of the child X a peak check declares.
fn x_step() -> Step {
    Step::chain(CHECK_SPACE, [Link::Site(1)])
}

/// Answers the i64 it reads at "peak".
struct Peak;

impl Kind for Peak {
    type Out = i64;
    const ID: KindId = KindId("inherited_children.peak");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(cx.read::<i64>(&Ref::binding("peak")).await)
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// `ok = if flag then X.peak < 400 else true`: reads the bool at "flag";
/// true declares X, a peak of 300, at `x_step`, reads it and answers
/// whether it is under 400; false answers true. Its content is the same
/// either way.
struct PeakCheck;

impl Kind for PeakCheck {
    type Out = bool;
    const ID: KindId = KindId("inherited_children.peak_check");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<bool> {
        Produced::Outcome(match cx.read::<bool>(&Ref::binding("flag")).await {
            Outcome::Value(flag) if *flag => {
                let x = Declaration::new(Peak::ID).bind("peak", toy::constant(300));
                match cx.child::<i64>(x_step(), x).await {
                    Outcome::Value(peak) => Outcome::of(*peak < 400),
                    Outcome::Absent => Outcome::Absent,
                    Outcome::Failure(failure) => Outcome::Failure(failure),
                }
            }
            Outcome::Value(_) => Outcome::of(true),
            other => other,
        })
    }

    fn content(out: &bool) -> Option<Hash128> {
        Some(out.content())
    }
}

/// `if then else false`: reads the bool at "if"; true answers the bool at
/// "then", false answers false without reading it.
struct Either;

impl Kind for Either {
    type Out = bool;
    const ID: KindId = KindId("inherited_children.either");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<bool> {
        Produced::Outcome(match cx.read::<bool>(&Ref::binding("if")).await {
            Outcome::Value(holds) if *holds => cx.read::<bool>(&Ref::binding("then")).await,
            Outcome::Value(_) => Outcome::of(false),
            other => other,
        })
    }

    fn content(out: &bool) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Answers whether the i64 at "load" is over 100.
struct Detailed;

impl Kind for Detailed {
    type Out = bool;
    const ID: KindId = KindId("inherited_children.detailed");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<bool> {
        Produced::Outcome(match cx.read::<i64>(&Ref::binding("load")).await {
            Outcome::Value(load) => Outcome::of(*load > 100),
            Outcome::Absent => Outcome::Absent,
            Outcome::Failure(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &bool) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Answers the i64 at "load" times 7: an expensive analysis.
struct Fea;

impl Kind for Fea {
    type Out = i64;
    const ID: KindId = KindId("inherited_children.fea");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match cx.read::<i64>(&Ref::binding("load")).await {
            Outcome::Value(load) => Outcome::of(*load * 7),
            other => other,
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A fea over the input "load".
fn fea() -> Declaration {
    Declaration::new(Fea::ID).bind("load", toy::input("load"))
}

/// `r = if detailed then fea else load / 2`: reads the bool at "detailed";
/// true declares a fea over the input "load" at the step "fea" and answers
/// it; false answers the i64 at "load" halved.
struct Analysis;

impl Kind for Analysis {
    type Out = i64;
    const ID: KindId = KindId("inherited_children.analysis");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match cx.read::<bool>(&Ref::binding("detailed")).await {
            Outcome::Value(detailed) if *detailed => {
                cx.child::<i64>(Step::named("fea"), fea()).await
            }
            Outcome::Value(_) => match cx.read::<i64>(&Ref::binding("load")).await {
                Outcome::Value(load) => Outcome::of(*load / 2),
                other => other,
            },
            Outcome::Absent => Outcome::Absent,
            Outcome::Failure(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// The space of the scope a maker declares.
const MADE_SPACE: Space = Space::Named("inherited_children.made");

/// The step of the scope a maker declares.
fn made_step() -> Step {
    Step::chain(MADE_SPACE, [Link::Site(1)])
}

/// Declares, at `made_step`, a scope whose members are the input
/// "made.members" and whose binding b is the maker's own b, passed along;
/// answers how many members it has.
struct Maker;

impl Kind for Maker {
    type Out = i64;
    const ID: KindId = KindId("inherited_children.maker");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let made = toy::scope("made.members").bind("b", Binding::Passed(Ref::binding("b")));
        Produced::Outcome(match cx.child::<Members>(made_step(), made).await {
            Outcome::Value(members) => {
                Outcome::of(i64::try_from(members.0.len()).expect("few members"))
            }
            Outcome::Absent => Outcome::Absent,
            Outcome::Failure(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// The space of the children a fan declares.
const FAN_SPACE: Space = Space::Named("inherited_children.fan");

/// The step of a fan's `i`th child.
fn fan_step(i: u64) -> Step {
    Step::chain(FAN_SPACE, [Link::Iteration(i)])
}

/// A fan's `i`th child: a cell over the input `x{i}`, divided by the
/// input "hundred".
fn fan_child(i: u64) -> Declaration {
    toy::divided(toy::cell(&[&format!("x{i}")]), toy::input("hundred"))
}

/// Reads the i64 at "pre", then the count at "n"; declares that many
/// children, the `i`th a `fan_child(i)` at `fan_step(i)`, reading them in
/// one read; and answers pre plus their sum.
struct Fan;

impl Kind for Fan {
    type Out = i64;
    const ID: KindId = KindId("inherited_children.fan");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let pre = match cx.read::<i64>(&Ref::binding("pre")).await {
            Outcome::Value(pre) => *pre,
            other => return Produced::Outcome(other),
        };
        let count = match cx.read::<i64>(&Ref::binding("n")).await {
            Outcome::Value(count) => u64::try_from(*count).unwrap_or(0),
            other => return Produced::Outcome(other),
        };
        let children: Vec<Wanted> = (0..count)
            .map(|i| Wanted::child(fan_step(i), fan_child(i)))
            .collect();
        let mut total = pre;
        for child in cx.read_all::<i64>(&children).await {
            match child {
                Outcome::Value(value) => total += *value,
                Outcome::Absent => {}
                failure @ Outcome::Failure(_) => return Produced::Outcome(failure),
            }
        }
        Produced::Outcome(Outcome::of(total))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A builder with the toy cells, scopes and calls and every kind of this
/// module.
fn builder() -> Builder {
    toy::with_calls()
        .kind::<Peak>()
        .and_then(|builder| builder.kind::<PeakCheck>())
        .and_then(|builder| builder.kind::<Either>())
        .and_then(|builder| builder.kind::<Detailed>())
        .and_then(|builder| builder.kind::<Fea>())
        .and_then(|builder| builder.kind::<Analysis>())
        .and_then(|builder| builder.kind::<Maker>())
        .and_then(|builder| builder.kind::<Fan>())
        .expect("this module's kind ids are its own")
}

fn value<T: Send + Sync + 'static>(value: T) -> Answer<T> {
    Answer::Final(Outcome::of(value))
}

fn absent<T>() -> Answer<T> {
    Answer::Final(Outcome::Absent)
}

/// A peak check over the input "flag".
fn peak_check() -> Declaration {
    Declaration::new(PeakCheck::ID).bind("flag", toy::input("flag"))
}

/// The path of ok's child X.
fn x() -> Path {
    toy::member("ok").child(x_step())
}

/// Root scope "root" whose member ok is a peak check over the input flag,
/// set to `flag`.
fn ok_design(flag: bool) -> Vec<(InputKey, Input)> {
    let mut inputs = vec![toy::named("flag", flag)];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([("ok", peak_check())]),
    ));
    inputs
}

/// What a request for ok and X was told.
#[derive(Debug, PartialEq)]
struct OkAndX {
    ok: Answer<bool>,
    x: Answer<i64>,
}

/// A request for ok and X on `snapshot`, run to idle and left live for
/// the caller to end, with what it was told.
fn ok_and_x(core: &mut Core, snapshot: &Snapshot) -> (Request, OkAndX) {
    let (ok, x) = (toy::member("ok"), x());
    let (request, events) = toy::evaluate_to_idle(core, snapshot, &[&ok, &x]);
    let told = OkAndX {
        ok: toy::answer_at(&events, &request, &ok).downcast(),
        x: toy::answer_at(&events, &request, &x).downcast(),
    };
    (request, told)
}

/// What a fresh core tells a request for ok and X on a snapshot of
/// `inputs`.
fn fresh_ok_and_x(inputs: Vec<(InputKey, Input)>) -> OkAndX {
    let mut fresh = builder().build();
    let snapshot = fresh.snapshot(inputs);
    ok_and_x(&mut fresh, &snapshot).1
}

/// The catalogue entry: S1 (flag true) declares X; S2 flips flag, so ok's
/// run declares no X and answers true, as before. X is absent in S2.
#[test]
fn child_a_rerun_body_stops_declaring_becomes_absent() {
    let mut core = builder().build();
    let s1 = core.snapshot(ok_design(true));
    let (first, told) = ok_and_x(&mut core, &s1);
    let declared = OkAndX {
        ok: value(true),
        x: value(300),
    };
    assert_eq!(told, declared, "S1's ok declares X");

    let s2 = edited(&s1, [toy::named("flag", false)]);
    let (second, told) = ok_and_x(&mut core, &s2);
    let undeclared = OkAndX {
        ok: value(true),
        x: absent(),
    };
    assert_eq!(told, undeclared, "S2's ok declares no X");
    assert_eq!(told, fresh_ok_and_x(ok_design(false)));
    core.end(first);
    core.end(second);
}

/// The catalogue entry: as `child_a_rerun_body_stops_declaring_becomes_absent`,
/// but S0 (flag false) put ok's answer without X in the store, so S2 finds
/// ok there rather than running its body. X is still absent in S2.
#[test]
fn child_of_a_parent_answered_from_the_store_is_absent_when_not_declared() {
    let mut core = builder().build();
    let ok = toy::member("ok");
    let s0 = core.snapshot(ok_design(false));
    let (zeroth, _) = toy::evaluate_to_idle(&mut core, &s0, &[&ok]);
    let s1 = edited(&s0, [toy::named("flag", true)]);
    let (first, told) = ok_and_x(&mut core, &s1);
    assert_eq!(told.x, value(300), "S1's ok declares X");
    core.end(zeroth);

    let runs = core.counters().body_runs(PeakCheck::ID);
    let s2 = edited(&s1, [toy::named("flag", false)]);
    let (second, told) = ok_and_x(&mut core, &s2);
    assert_eq!(
        core.counters().body_runs(PeakCheck::ID),
        runs,
        "S2 finds ok in the store"
    );
    let undeclared = OkAndX {
        ok: value(true),
        x: absent(),
    };
    assert_eq!(told, undeclared, "the stored ok declares no X");
    assert_eq!(told, fresh_ok_and_x(ok_design(false)));
    core.end(first);
    core.end(second);
}

/// The catalogue entry: S1 (flag false) answers X absent; S2 flips flag,
/// so ok's run declares X and answers true, as before. X is found in S2.
#[test]
fn child_appearing_at_a_path_already_answered_absent_is_found() {
    let mut core = builder().build();
    let s1 = core.snapshot(ok_design(false));
    let (first, told) = ok_and_x(&mut core, &s1);
    let undeclared = OkAndX {
        ok: value(true),
        x: absent(),
    };
    assert_eq!(told, undeclared, "S1's ok declares no X");

    let s2 = edited(&s1, [toy::named("flag", true)]);
    let (second, told) = ok_and_x(&mut core, &s2);
    let declared = OkAndX {
        ok: value(true),
        x: value(300),
    };
    assert_eq!(told, declared, "X is the peak, and ok is unchanged");
    assert_eq!(told, fresh_ok_and_x(ok_design(true)));
    core.end(first);
    core.end(second);
}

/// Root scope "root" with detailed, over the input load set to `load`,
/// and r, an analysis reading detailed.
fn analysis_design(load: i64) -> Vec<(InputKey, Input)> {
    let detailed = Declaration::new(Detailed::ID).bind("load", toy::input("load"));
    let r = Declaration::new(Analysis::ID)
        .bind("detailed", toy::sibling(&["detailed"]))
        .bind("load", toy::input("load"));
    let mut inputs = vec![toy::named("load", load)];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([("detailed", detailed), ("r", r)]),
    ));
    inputs
}

/// The catalogue entry (PRD 13.1 point 1 for a declared child): S1 (load
/// 150) runs r's fea child; S2 (load 50) flips detailed and changes what
/// fea read. r is re-checked before fea and leaves fea's branch, so fea's
/// body does not run for S2, and fea's path, passed over, is absent in S2.
#[test]
fn branch_left_by_an_edit_is_not_evaluated_before_its_reader_is_rechecked() {
    let mut core = builder().build();
    let r = toy::member("r");
    let s1 = core.snapshot(analysis_design(150));
    let (first, answer) = live_i64(&mut core, &s1, &r);
    assert_eq!(answer, value(1050), "r is its fea child");
    let fea_runs = core.counters().body_runs(Fea::ID);

    let s2 = edited(&s1, [toy::named("load", 50_i64)]);
    let (second, answer) = live_i64(&mut core, &s2, &r);
    assert_eq!(answer, value(25), "r is load / 2");
    assert_eq!(
        core.counters().body_runs(Fea::ID),
        fea_runs,
        "fea's body does not run for S2"
    );
    let fresh = fresh_i64(builder(), analysis_design(50), std::slice::from_ref(&r));
    assert_eq!(fresh, [25], "a fresh core's answer");

    let fea = r.child(Step::named("fea"));
    let (later, answer) = live_i64(&mut core, &s2, &fea);
    assert_eq!(answer, absent(), "S2's r declares no fea");
    assert_eq!(core.counters().body_runs(Fea::ID), fea_runs);
    core.end(first);
    core.end(second);
    core.end(later);
}

/// A child kept without its declarer: S1 (flag true) demands X alone, and
/// S2 flips flag. X is absent in S2, as a fresh core answers.
#[test]
fn a_child_demanded_without_its_declarer_answers_as_the_declarer_now_declares() {
    let mut core = builder().build();
    let x = x();
    let s1 = core.snapshot(ok_design(true));
    let (first, answer) = live_i64(&mut core, &s1, &x);
    assert_eq!(answer, value(300), "S1's ok declares X");

    let s2 = edited(&s1, [toy::named("flag", false)]);
    let (second, answer) = live_i64(&mut core, &s2, &x);
    assert_eq!(answer, absent(), "S2's ok declares no X");
    assert_eq!(answer, fresh_ok_and_x(ok_design(false)).x);
    core.end(first);
    core.end(second);
}

/// Root scope "root" with ok over the input flag, set to `flag`; either =
/// if flag then ok else false; and w, a cell over ok's child X.
fn ok_read_by_a_branch(flag: bool) -> Vec<(InputKey, Input)> {
    let either = Declaration::new(Either::ID)
        .bind("if", toy::input("flag"))
        .bind("then", toy::sibling(&["ok"]));
    let w = toy::cell_over([Binding::Declarer(vec![Step::named("ok"), x_step()])]);
    let mut inputs = vec![toy::named("flag", flag)];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([("ok", peak_check()), ("either", either), ("w", w)]),
    ));
    inputs
}

/// What a request for either, w and X was told.
#[derive(Debug, PartialEq)]
struct BranchAndChild {
    either: Answer<bool>,
    w: Answer<i64>,
    x: Answer<i64>,
}

/// A request for either, w and X on `snapshot`, run to idle and left live
/// for the caller to end, with what it was told.
fn branch_and_child(core: &mut Core, snapshot: &Snapshot) -> (Request, BranchAndChild) {
    let (either, w, x) = (toy::member("either"), toy::member("w"), x());
    let (request, events) = toy::evaluate_to_idle(core, snapshot, &[&either, &w, &x]);
    let told = BranchAndChild {
        either: toy::answer_at(&events, &request, &either).downcast(),
        w: toy::answer_at(&events, &request, &w).downcast(),
        x: toy::answer_at(&events, &request, &x).downcast(),
    };
    (request, told)
}

/// A child whose declarer no reader needs any more: either leaves the
/// branch that read ok on the edit that flips flag, while w, kept, reads
/// ok's child X. X and w answer as a fresh core does.
#[test]
fn a_child_whose_declarer_its_reader_left_answers_as_a_fresh_core_does() {
    let mut core = builder().build();
    let (either, w) = (toy::member("either"), toy::member("w"));
    let s1 = core.snapshot(ok_read_by_a_branch(true));
    let (first, events) = toy::evaluate_to_idle(&mut core, &s1, &[&either, &w]);
    assert_eq!(
        toy::value_of::<i64>(toy::answer_at(&events, &first, &w)),
        300
    );

    let s2 = edited(&s1, [toy::named("flag", false)]);
    let (second, told) = branch_and_child(&mut core, &s2);
    let left = BranchAndChild {
        either: value(false),
        w: value(0),
        x: absent(),
    };
    assert_eq!(told, left, "S2's ok declares no X");
    let mut fresh = builder().build();
    let snapshot = fresh.snapshot(ok_read_by_a_branch(false));
    assert_eq!(told, branch_and_child(&mut fresh, &snapshot).1);
    core.end(first);
    core.end(second);
}

/// R's members: p1 = 5, p2 = 7, and maker, whose binding b is `b`.
fn maker_members(b: Binding) -> Members {
    toy::members([
        ("p1", toy::cell(&["five"])),
        ("p2", toy::cell(&["seven"])),
        ("maker", Declaration::new(Maker::ID).bind("b", b)),
    ])
}

/// Root scope R with `maker_members(b)`; the scope maker's run declares
/// has the member m, a cell over the scope's binding b, which the scope
/// passes along from maker's own.
fn passed_through_a_made_scope(b: Binding) -> Vec<(InputKey, Input)> {
    let m = toy::cell_over([Binding::Passed(Ref::binding("b"))]);
    let mut inputs = vec![
        toy::named("five", 5_i64),
        toy::named("seven", 7_i64),
        toy::named("made.members", toy::members([("m", m)])),
    ];
    inputs.extend(toy::root_scope("R", maker_members(b)));
    inputs
}

/// A member of a scope a run declared, whose binding the scope passes
/// along from a binding of its declarer: re-pointing the declarer's
/// binding re-points the member, although the scope's own declaration and
/// the declarer's content are unchanged.
#[test]
fn repointing_a_binding_passed_through_a_declared_child_reaches_its_member() {
    let mut core = builder().build();
    let m = toy::below("R", &["maker"])
        .child(made_step())
        .child(Step::named("m"));
    let s1 = core.snapshot(passed_through_a_made_scope(toy::sibling(&["p1"])));
    let (first, answer) = live_i64(&mut core, &s1, &m);
    assert_eq!(answer, value(5), "m reads R/p1");

    let [members, _] = toy::root_scope("R", maker_members(toy::sibling(&["p2"])));
    let s2 = edited(&s1, [members]);
    let (second, answer) = live_i64(&mut core, &s2, &m);
    assert_eq!(answer, value(7), "m reads R/p2 now");
    let fresh = fresh_i64(
        builder(),
        passed_through_a_made_scope(toy::sibling(&["p2"])),
        std::slice::from_ref(&m),
    );
    assert_eq!(fresh, [7], "a fresh core's answer");
    core.end(first);
    core.end(second);
}

/// Maker kept and inherited, with m: maker's binding b names an input,
/// which m reads through its passed binding. Re-pointing b answers maker
/// again with the same content and record of children and another
/// declaration, which m reads only through that binding, a back read that
/// keeps nothing, and nothing else m reads changes: the walk must make m
/// dirty for the declaration.
#[test]
fn a_kept_declarer_s_changed_declaration_reaches_the_member_its_child_passes_it_to() {
    let mut core = builder().build();
    let maker = toy::below("R", &["maker"]);
    let m = maker.child(made_step()).child(Step::named("m"));
    let demand = [maker.clone(), m.clone()];
    let s1 = core.snapshot(passed_through_a_made_scope(toy::input("five")));
    let (first, events) = toy::evaluate_to_idle(&mut core, &s1, &[&maker, &m]);
    assert_eq!(told_i64(&events, &first, &demand), [1, 5], "m reads five");

    let [members, _] = toy::root_scope("R", maker_members(toy::input("seven")));
    let s2 = edited(&s1, [members]);
    let (second, events) = toy::evaluate_to_idle(&mut core, &s2, &[&maker, &m]);
    let told = told_i64(&events, &second, &demand);
    assert_eq!(told, [1, 7], "m reads seven now");
    let s2_inputs = passed_through_a_made_scope(toy::input("seven"));
    let fresh = fresh_i64(builder(), s2_inputs, &demand);
    assert_eq!(told, fresh, "a fresh core's answers");
    core.end(first);
    core.end(second);
}

/// R's members: call, a toy call whose one child, at call step [1], is a
/// fea over the input load, set to `load`; and other, a cell over the
/// input one.
fn a_call_beside_a_cell(load: i64) -> Vec<(InputKey, Input)> {
    let calls = Calls(vec![toy::site(&[1], false, 0, fea())]);
    let mut inputs = vec![
        toy::named("load", load),
        toy::named("one", 1_i64),
        toy::named("calls", calls),
    ];
    inputs.extend(toy::root_scope(
        "R",
        toy::members([
            ("call", toy::call([], toy::input("calls"))),
            ("other", toy::cell(&["one"])),
        ]),
    ));
    inputs
}

/// Once the only request that wanted a call and its child is ended,
/// nothing kept reads either: the two do not keep each other. An edit of
/// what the child read then costs its kind no body run, while a request
/// on another path stays live.
#[test]
fn a_call_and_its_child_are_not_kept_by_one_another() {
    let mut core = builder().build();
    let call = toy::below("R", &["call"]);
    let child = call.child(toy::call_step(&[1], None));
    let other = toy::below("R", &["other"]);
    let s1 = core.snapshot(a_call_beside_a_cell(10));
    let (wanting, events) = toy::evaluate_to_idle(&mut core, &s1, &[&call, &child]);
    assert_eq!(
        toy::value_of::<i64>(toy::answer_at(&events, &wanting, &call)),
        70
    );
    let (staying, _) = toy::evaluate_to_idle(&mut core, &s1, &[&other]);
    core.end(wanting);

    let fea_runs = core.counters().body_runs(Fea::ID);
    let s2 = edited(&s1, [toy::named("load", 20_i64)]);
    let (request, events) = toy::evaluate_to_idle(&mut core, &s2, &[&other]);
    assert_eq!(
        core.counters().body_runs(Fea::ID),
        fea_runs,
        "nothing wants the child in S2"
    );
    let others = std::slice::from_ref(&other);
    assert_eq!(
        told_i64(&events, &request, others),
        fresh_i64(builder(), a_call_beside_a_cell(20), others)
    );
    core.end(staying);
    core.end(request);
}

/// R's members: call, a toy call over the input a whose one child, at call
/// step [1], is a cell; and maker, whose run declares a scope with the
/// member leaf, a cell over a. The input "unrelated" is read by nothing.
fn calls_and_a_maker(unrelated: i64) -> Vec<(InputKey, Input)> {
    let calls = Calls(vec![toy::site(&[1], false, 0, Declaration::new(Cell::ID))]);
    let mut inputs = vec![
        toy::named("a", 1_i64),
        toy::named("unrelated", unrelated),
        toy::named("calls", calls),
        toy::named("made.members", toy::members([("leaf", toy::cell(&["a"]))])),
    ];
    inputs.extend(toy::root_scope(
        "R",
        toy::members([
            ("call", toy::call([toy::input("a")], toy::input("calls"))),
            ("maker", Declaration::new(Maker::ID)),
        ]),
    ));
    inputs
}

/// The work a core did: paths resolved, body runs of every kind
/// `calls_and_a_maker` and `fan_inputs` declare, store lookups and index
/// entries touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Work {
    resolved: u64,
    runs: u64,
    lookups: u64,
    touched: u64,
}

impl Work {
    fn of(core: &Core) -> Self {
        let counters = core.counters();
        let kinds = [Cell::ID, Scope::ID, Call::ID, Maker::ID, Fan::ID];
        Self {
            resolved: counters.paths_resolved(),
            runs: kinds.iter().map(|kind| counters.body_runs(*kind)).sum(),
            lookups: counters.store_lookups(),
            touched: counters.index_entries_touched(),
        }
    }

    fn since(self, before: Work) -> Work {
        Work {
            resolved: self.resolved - before.resolved,
            runs: self.runs - before.runs,
            lookups: self.lookups - before.lookups,
            touched: self.touched - before.touched,
        }
    }
}

/// The work of the first request on S2 demanding `demand`, on a core that
/// first answered `demand` on S1, and the i64s that request was told. S1
/// is `calls_and_a_maker`; S2 is S1 with only "unrelated" changed. With
/// `keep`, S1's request is still live when S2's is made, so S2 inherits
/// what is kept; otherwise it was ended first, and S2 inherits nothing.
fn after_an_unrelated_edit(demand: &[Path], keep: bool) -> (Work, Vec<i64>) {
    let mut core = builder().build();
    let demanded: Vec<&Path> = demand.iter().collect();
    let s1 = core.snapshot(calls_and_a_maker(1));
    let (first, _) = toy::evaluate_to_idle(&mut core, &s1, &demanded);
    let first = if keep {
        Some(first)
    } else {
        core.end(first);
        None
    };
    let before = Work::of(&core);
    let s2 = edited(&s1, [toy::named("unrelated", 2_i64)]);
    let (second, events) = toy::evaluate_to_idle(&mut core, &s2, &demanded);
    let work = Work::of(&core).since(before);
    let told = told_i64(&events, &second, demand);
    core.end(second);
    if let Some(first) = first {
        core.end(first);
    }
    (work, told)
}

/// Contract 7.1 and 4.4: a kept call and the child its run declared are
/// inherited, and confirmed with no work where nothing they read changed.
/// A path under a scope a run declared, demanded alone, is inherited too:
/// it costs S2 fewer resolutions than a snapshot that inherited nothing,
/// though the run that declared the scope, which nothing kept reads, is
/// answered again to declare it.
#[test]
fn a_kept_call_and_its_child_are_inherited_and_confirmed_without_work() {
    let call = toy::below("R", &["call"]);
    let child = call.child(toy::call_step(&[1], None));
    let (work, told) = after_an_unrelated_edit(&[call, child], true);
    assert_eq!(told, [2, 1], "call is a + its child, given a");
    assert_eq!(
        (work.resolved, work.runs, work.lookups),
        (0, 0, 0),
        "S2 confirms both with no work: {work:?}"
    );

    let leaf = toy::below("R", &["maker"])
        .child(made_step())
        .child(Step::named("leaf"));
    let leaves = std::slice::from_ref(&leaf);
    let (inheriting, told) = after_an_unrelated_edit(leaves, true);
    assert_eq!(told, [1], "leaf is a");
    let (inheriting_nothing, _) = after_an_unrelated_edit(leaves, false);
    assert!(
        inheriting.resolved < inheriting_nothing.resolved,
        "leaf is inherited: {inheriting:?} against {inheriting_nothing:?}"
    );
}

/// The sizes of fan the growth test is asserted at.
const FAN_SIZES: [usize; 2] = [100, 1000];

/// Root scope R whose member fan is a fan over the inputs pre = 0 and n =
/// `count`, with hundred = 100 and each x_i = 100 i + 30, so that child i
/// answers i.
fn fan_inputs(count: usize) -> Vec<(InputKey, Input)> {
    let fan = Declaration::new(Fan::ID)
        .bind("pre", toy::input("pre"))
        .bind("n", toy::input("n"));
    let size = i64::try_from(count).expect("sizes are small");
    let mut inputs = vec![
        toy::named("pre", 0_i64),
        toy::named("n", size),
        toy::named("hundred", 100_i64),
    ];
    inputs.extend((0..size).map(|i| toy::named(&format!("x{i}"), 100 * i + 30)));
    inputs.extend(toy::root_scope("R", toy::members([("fan", fan)])));
    inputs
}

/// The work for S2 when a fan of `count` children, kept, is edited by
/// `changed`, with the fan demanded and, beside it, its children
/// `children`; its answers in S2 are a fresh core's.
fn work_after_a_fan_edit(count: usize, children: &[u64], changed: &[(InputKey, Input)]) -> Work {
    let mut core = builder().build();
    let fan = toy::below("R", &["fan"]);
    let mut demand = vec![fan.clone()];
    demand.extend(children.iter().map(|i| fan.child(fan_step(*i))));
    let demanded: Vec<&Path> = demand.iter().collect();
    let inputs = fan_inputs(count);
    let s1 = core.snapshot(inputs.clone());
    let (first, _) = toy::evaluate_to_idle(&mut core, &s1, &demanded);
    let before = Work::of(&core);
    let s2 = edited(&s1, changed.iter().cloned());
    let (second, events) = toy::evaluate_to_idle(&mut core, &s2, &demanded);
    let work = Work::of(&core).since(before);
    let fresh = fresh_i64(builder(), with_changed(&inputs, changed), &demand);
    assert_eq!(told_i64(&events, &second, &demand), fresh, "N = {count}");
    core.end(first);
    core.end(second);
    work
}

/// Contract 11 (G1) for a node whose run declared N children: an edit
/// inside one child, or to what the declarer read before its children,
/// costs work that does not grow with N. A child that answers alike costs
/// no lookup, touch or run that grows with N; a child that answers
/// otherwise, and a declarer run again, cost no store lookup that grows
/// with N, each unchanged child being confirmed by a re-check rather than
/// looked up afresh (the declarer, run again, reads all N, so its touches
/// may grow).
#[test]
fn an_edit_inside_a_call_with_n_children_costs_work_independent_of_n() {
    type Part = (&'static str, fn(&Work) -> u64);
    let lookups: Part = ("store lookups", |work| work.lookups);
    let touched: Part = ("entries touched", |work| work.touched);
    let runs: Part = ("body runs", |work| work.runs);
    let edits: [(&str, (InputKey, Input), Vec<Part>); 3] = [
        (
            "a child answering alike",
            toy::named("x0", 31_i64),
            vec![lookups, touched, runs],
        ),
        (
            "a child answering otherwise",
            toy::named("x0", -1000_i64),
            vec![lookups],
        ),
        (
            "what the declarer read before its children",
            toy::named("pre", 7_i64),
            vec![lookups],
        ),
    ];
    for (what, change, parts) in edits {
        let changed = [change];
        let works = FAN_SIZES.map(|count| work_after_a_fan_edit(count, &[], &changed));
        for (part, of) in parts {
            let at_each = works.map(|work| of(&work));
            assert!(
                at_each.iter().all(|at| *at == at_each[0]),
                "{what}: {part} grow with N: {at_each:?} at N = {FAN_SIZES:?}"
            );
        }
    }
}

/// Contract 7.1 (O2): a fan of two children kept with its first child,
/// both demanded, and an edit inside that child that leaves its answer
/// alike. The walk re-checks the child for its demand, and the child
/// awaits its declarer for its own declaration; the declarer's re-check,
/// reaching its read of the child with every read before it as it was,
/// declares the child again as recorded. So the edit costs the
/// resolutions, body runs and store lookups it costs with the fan alone
/// demanded, where the walk re-checks the child on the fan's behalf: the
/// child alone is resolved, looked up and run, and the fan is confirmed
/// without being looked up. Only the fan's own re-check touches more.
#[test]
fn a_declarer_re_checked_for_its_demanded_child_declares_that_child_again() {
    let changed = [toy::named("x0", 31_i64)];
    let fan_alone = work_after_a_fan_edit(2, &[], &changed);
    let with_child = work_after_a_fan_edit(2, &[0], &changed);
    let costs = |work: &Work| (work.resolved, work.runs, work.lookups);
    assert_eq!(
        costs(&with_child),
        costs(&fan_alone),
        "resolutions, body runs and store lookups: {with_child:?} against {fan_alone:?}"
    );
}

/// R's members: top, a toy call over the input when, whose one child, at
/// call step [1], is a toy call whose one child, at call step [1], is a
/// cell over the input c = 5; and w, a cell over that grandchild.
fn a_grandchild_read_beside_its_declarers(when: bool) -> Vec<(InputKey, Input)> {
    let site = |callee: Declaration| toy::CallSite {
        sites: vec![1],
        each: false,
        offset: 0,
        argument: String::from("given"),
        callee,
    };
    let inner = Calls(vec![site(toy::cell(&["c"]))]);
    let middle = toy::call([], toy::input("inner"));
    let outer = Calls(vec![site(middle)]);
    let top = toy::call([], toy::input("outer")).bind("when", toy::input("when"));
    let step = toy::call_step(&[1], None);
    let w = toy::cell_over([Binding::Declarer(vec![
        Step::named("top"),
        step.clone(),
        step,
    ])]);
    let mut inputs = vec![
        toy::named("when", when),
        toy::named("c", 5_i64),
        toy::named("inner", inner),
        toy::named("outer", outer),
    ];
    inputs.extend(toy::root_scope("R", toy::members([("top", top), ("w", w)])));
    inputs
}

/// A child whose declarer's run stops declaring it leaves the index once
/// that declarer's new answer is filed, as nothing else keeps it, before
/// the walk can make it dirty. Its own child, kept by w, back-reads it, so
/// the walk must re-check that grandchild: absent now, as a fresh core
/// answers, and so is w's term.
#[test]
fn a_kept_grandchild_under_a_child_no_longer_declared_is_absent() {
    let mut core = builder().build();
    let top = toy::below("R", &["top"]);
    let w = toy::below("R", &["w"]);
    let demand = [top.clone(), w.clone()];
    let s1 = core.snapshot(a_grandchild_read_beside_its_declarers(true));
    let (first, events) = toy::evaluate_to_idle(&mut core, &s1, &[&top, &w]);
    assert_eq!(
        told_i64(&events, &first, &demand),
        [5, 5],
        "top and w are c"
    );
    let s2 = edited(&s1, [toy::named("when", false)]);
    let (second, events) = toy::evaluate_to_idle(&mut core, &s2, &[&top, &w]);
    let told = told_i64(&events, &second, &demand);
    assert_eq!(told, [0, 0], "top declares nothing, and w's term is absent");
    let fresh = fresh_i64(
        builder(),
        a_grandchild_read_beside_its_declarers(false),
        &demand,
    );
    assert_eq!(told, fresh, "a fresh core's answers");
    core.end(first);
    core.end(second);
}
