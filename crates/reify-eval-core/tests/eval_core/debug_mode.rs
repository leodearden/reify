//! The debug mode (contract 4.4, PRD 5.5 check 3): every final answer the
//! core tells is re-derived from the snapshot's index by following the
//! stored chain, and a disagreement is told as an event. It costs nothing
//! the counters G1 asserts on can see.

use reify_eval_core::{
    Answer, Binding, Builder, Core, Cx, Declaration, Event, Failure, Hash128, Input, InputKey,
    Kind, KindId, Limit, Outcome, Path, Produced, Ref, Request, Snapshot, Space, Step, StepKey,
    Wanted,
};

use crate::toy::{self, Cell, Collection, Contented, Guard, Scope};

/// Members of root scope "root" of every structural kind: cells, one
/// reading another; a scope; a guard that is absent and one that is
/// present; a collection; a picker; and a divided cell.
fn every_structure() -> Vec<(InputKey, Input)> {
    let mut inputs = vec![
        toy::named("one", 1_i64),
        toy::named("two", 2_i64),
        toy::named("three", 3_i64),
        toy::named("six", 6_i64),
        toy::named("no", false),
        toy::named("yes", true),
        toy::named("element", toy::cell(&["one"])),
        toy::named("sc.members", toy::members([("m", toy::cell(&["one"]))])),
        toy::named("g.members", toy::members([("x", toy::cell(&["two"]))])),
    ];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([
            ("c1", toy::cell(&["one"])),
            (
                "c2",
                toy::cell_over([toy::sibling(&["c1"]), toy::input("two")]),
            ),
            ("sc", toy::scope("sc.members")),
            ("g_absent", toy::guard(toy::input("no"), "g.members")),
            ("g_present", toy::guard(toy::input("yes"), "g.members")),
            ("n", toy::cell(&["three"])),
            (
                "coll",
                toy::collection(toy::sibling(&["n"]), toy::input("element")),
            ),
            (
                "pick",
                toy::picker(toy::sibling(&["c1"]), toy::sibling(&["coll"])),
            ),
            ("div", toy::divided(toy::cell(&["six"]), toy::input("two"))),
        ]),
    ));
    inputs
}

/// The paths demanded of `every_structure`: each stored answer, and the
/// absent member of the absent guard, settled from its declaration.
fn demanded() -> Vec<Path> {
    let element = |i: u64| toy::member("coll").child(Step::index(i));
    vec![
        toy::member("c1"),
        toy::member("c2"),
        toy::below("root", &["sc", "m"]),
        toy::member("g_absent"),
        toy::below("root", &["g_absent", "x"]),
        toy::below("root", &["g_present", "x"]),
        toy::member("coll"),
        element(0),
        element(2),
        toy::member("pick"),
        toy::member("div"),
    ]
}

/// What a run of `sequence` shows: how many final answers were told, the
/// disagreements told, and the counters.
#[derive(Debug, PartialEq)]
struct Seen {
    finals: u64,
    disagreed: Vec<String>,
    body_runs: [u64; 4],
    store_lookups: u64,
    paths_resolved: u64,
    index_entries_touched: u64,
    answers_rederived: u64,
}

impl Seen {
    fn of(core: &Core, events: &[Event], requests: &[&Request]) -> Self {
        let finals = requests
            .iter()
            .flat_map(|request| toy::answers(events, request.id()))
            .filter(|(_, answer)| matches!(answer, Answer::Final(_)))
            .count();
        let disagreed = events
            .iter()
            .filter(|event| matches!(event, Event::Disagreed { .. }))
            .map(|event| format!("{event:?}"))
            .collect();
        let counters = core.counters();
        Self {
            finals: u64::try_from(finals).expect("few answers"),
            disagreed,
            body_runs: [Cell::ID, Scope::ID, Guard::ID, Collection::ID]
                .map(|kind| counters.body_runs(kind)),
            store_lookups: counters.store_lookups(),
            paths_resolved: counters.paths_resolved(),
            index_entries_touched: counters.index_entries_touched(),
            answers_rederived: counters.answers_rederived(),
        }
    }
}

/// S1 of `every_structure` with every demanded path, left live; then S2,
/// with "two" edited, evaluated with the same demand while S1's request is
/// live, so that S2 inherits.
fn sequence(builder: Builder) -> Seen {
    let mut core = builder.build();
    let paths = demanded();
    let paths: Vec<&Path> = paths.iter().collect();
    let s1: Snapshot = core.snapshot(every_structure());
    let (first, mut events) = toy::evaluate_to_idle(&mut core, &s1, &paths);
    let s2 = s1.edit([(InputKey::named("two"), Some(toy::input_of(4_i64)))]);
    let (second, more) = toy::evaluate_to_idle(&mut core, &s2, &paths);
    events.extend(more);
    let seen = Seen::of(&core, &events, &[&first, &second]);
    core.end(first);
    core.end(second);
    seen
}

#[test]
fn the_debug_mode_rederives_every_stored_answer_it_gives_and_agrees() {
    let debugged = sequence(toy::with_every_kind().debug_mode());
    assert_eq!(debugged.disagreed, Vec::<String>::new(), "no disagreement");
    let told = u64::try_from(2 * demanded().len()).expect("few paths");
    assert_eq!(debugged.finals, told, "every demanded path is told, twice");
    assert_eq!(
        debugged.answers_rederived, told,
        "each answer told is stored or settled from its declaration, and re-derived"
    );

    let plain = sequence(toy::with_every_kind());
    assert_eq!(plain.answers_rederived, 0, "off, nothing is re-derived");
    assert_eq!(
        Seen {
            answers_rederived: 0,
            ..debugged
        },
        plain,
        "the debug mode moves no other counter"
    );
}

/// A ring ringa, ringb; a member deeper than the depth setting allows; and
/// a solve, whose run opens a view.
fn facts_about_paths() -> (Vec<(InputKey, Input)>, Vec<Path>) {
    let over_ring = |other: &str| toy::cell_over([toy::sibling(&[other]), toy::input("one")]);
    let problem = toy::problem((1..=5).map(|value| vec![toy::Part::Int(value)]), 1);
    let mut inputs = vec![
        toy::named("one", 1_i64),
        toy::named("u0", 0_i64),
        toy::named("shift", -3_i64),
        toy::named("problem", problem),
        toy::named("deep.members", toy::members([("m", toy::cell(&["one"]))])),
        toy::limit(Limit::Depth, 1),
    ];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([
            ("ringa", over_ring("ringb")),
            ("ringb", over_ring("ringa")),
            ("deep", toy::scope("deep.members")),
            (
                "solve",
                toy::solve(
                    toy::input("problem"),
                    [toy::sibling(&["u"])],
                    [toy::sibling(&["k"])],
                ),
            ),
            ("u", toy::cell(&["u0"])),
            (
                "k",
                toy::cell_over([toy::sibling(&["u"]), toy::input("shift")]),
            ),
        ]),
    ));
    let paths = vec![
        toy::member("ringa"),
        toy::below("root", &["deep", "m"]),
        toy::member("solve"),
    ];
    (inputs, paths)
}

#[test]
fn the_debug_mode_gives_no_verdict_on_answers_that_are_facts_about_paths() {
    let mut core = toy::with_every_kind().debug_mode().build();
    let (inputs, paths) = facts_about_paths();
    let snapshot = core.snapshot(inputs);
    let paths: Vec<&Path> = paths.iter().collect();
    let (request, events) = toy::evaluate_to_idle(&mut core, &snapshot, &paths);
    let seen = Seen::of(&core, &events, &[&request]);
    assert_eq!(seen.disagreed, Vec::<String>::new());
    assert_eq!(seen.finals, 3, "a cycle, a failure too deep and a solution");
    assert_eq!(seen.answers_rederived, 0, "none is re-derived");
    core.end(request);
}

/// R's member call, whose run declares a cell child at a call site and
/// awaits it: the child is answered, and told, while the call's run still
/// goes on, so its declaration is re-derived from that run's, not from an
/// answer of its parent's.
#[test]
fn the_debug_mode_rederives_a_child_a_running_body_declared() {
    let mut core = toy::with_every_kind().debug_mode().build();
    let calls = toy::Calls(vec![toy::site(&[1], false, 0, toy::cell(&["a"]))]);
    let mut inputs = vec![toy::named("a", 1_i64), toy::named("calls", calls)];
    inputs.extend(toy::root_scope(
        "R",
        toy::members([("call", toy::call([toy::input("a")], toy::input("calls")))]),
    ));
    let snapshot = core.snapshot(inputs);
    let call = toy::below("R", &["call"]);
    let paths = [call.child(toy::call_step(&[1], None)), call];
    let (request, events) = toy::evaluate_to_idle(&mut core, &snapshot, &[&paths[0], &paths[1]]);
    let seen = Seen::of(&core, &events, &[&request]);
    assert_eq!(seen.disagreed, Vec::<String>::new());
    assert_eq!((seen.finals, seen.answers_rederived), (2, 2));
    core.end(request);
}

/// The step `ChildAndX` declares its child at.
fn child_step() -> Step {
    Step::new(Space::Named("test.debug_mode"), StepKey::Name("c".into()))
}

/// Declares, at `child_step`, a cell over the constant 2, and reads the
/// i64 at "x": both in one read where the bool at "together" is true, the
/// child first otherwise. Answers their sum, or the first failure or
/// absence.
struct ChildAndX;

impl Kind for ChildAndX {
    type Out = i64;
    const ID: KindId = KindId("test.child_and_x");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let child = toy::cell_over([toy::constant(2)]);
        let x = Ref::binding("x");
        let reads = match cx.read::<bool>(&Ref::binding("together")).await {
            Outcome::Value(together) if *together => {
                let both = [Wanted::child(child_step(), child), Wanted::Ref(x)];
                cx.read_all::<i64>(&both).await
            }
            Outcome::Value(_) => vec![
                cx.child::<i64>(child_step(), child).await,
                cx.read::<i64>(&x).await,
            ],
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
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

/// What a debug-mode core told, with R/P a `ChildAndX` whose "x" is its
/// sibling X, declared `x`, beside `others`, and whose "together" is
/// `together`: P's answer to a request for it, then its child's to a
/// request for that, and what the two requests saw.
fn told_after_its_declarer(
    together: bool,
    x: Declaration,
    others: Vec<(InputKey, Input)>,
) -> (Answer<i64>, Answer<i64>, Seen) {
    let mut core = toy::with_every_kind()
        .kind::<ChildAndX>()
        .expect("a kind of the test's own")
        .debug_mode()
        .build();
    let p = Declaration::new(ChildAndX::ID)
        .bind("x", toy::sibling(&["X"]))
        .bind("together", Binding::Constant(toy::input_of(together)));
    let mut inputs = others;
    inputs.extend(toy::root_scope("R", toy::members([("P", p), ("X", x)])));
    let snapshot = core.snapshot(inputs);
    let p = toy::below("R", &["P"]);
    let c = p.child(child_step());
    let (first, mut events) = toy::evaluate_to_idle(&mut core, &snapshot, &[&p]);
    let (second, more) = toy::evaluate_to_idle(&mut core, &snapshot, &[&c]);
    events.extend(more);
    let told = (
        toy::answer_at(&events, &first, &p).downcast::<i64>(),
        toy::answer_at(&events, &second, &c).downcast::<i64>(),
        Seen::of(&core, &events, &[&first, &second]),
    );
    core.end(first);
    core.end(second);
    told
}

/// P's "cycle" is a fact about paths and gets no verdict, so only the
/// child is re-derived.
#[test]
fn the_debug_mode_rederives_a_body_declared_child_told_after_its_declarer_ends_on_a_ring() {
    for together in [false, true] {
        let ring = toy::cell_over([toy::sibling(&["P"])]);
        let (p, c, seen) = told_after_its_declarer(together, ring, Vec::new());
        assert_eq!(
            (p, c),
            (
                Answer::Final(Outcome::Failure(Failure::Cycle)),
                Answer::Final(Outcome::of(2_i64)),
            ),
            "together: {together}"
        );
        assert_eq!(seen.disagreed, Vec::<String>::new(), "together: {together}");
        assert_eq!(seen.answers_rederived, 1, "together: {together}");
    }
}

/// P's failure is its body's, stored, so it is re-derived too.
#[test]
fn the_debug_mode_rederives_a_body_declared_child_told_after_its_declarer_fails() {
    let dividing = toy::divided(toy::cell(&["one"]), toy::input("zero"));
    let inputs = vec![toy::named("one", 1_i64), toy::named("zero", 0_i64)];
    let (p, c, seen) = told_after_its_declarer(false, dividing, inputs);
    let division_by_zero = Failure::OfKind {
        kind: Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    };
    assert_eq!(
        (p, c),
        (
            Answer::Final(Outcome::Failure(division_by_zero)),
            Answer::Final(Outcome::of(2_i64)),
        )
    );
    assert_eq!(seen.disagreed, Vec::<String>::new());
    assert_eq!(seen.answers_rederived, 2);
}
