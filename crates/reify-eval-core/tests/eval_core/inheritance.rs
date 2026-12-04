//! What a new snapshot inherits (contract 4.4): the kept set of the
//! snapshot it was edited from, confirmed outward from what changed. Each
//! correctness test pins the answer a fresh evaluation gives, which
//! inheritance must keep; each growth test asserts on the counters alone
//! (contract 11, G1).

use std::collections::BTreeMap;

use reify_eval_core::{
    Answer, Binding, Budget, Builder, Core, Cx, Declaration, Erased, Event, Failure, Hash128,
    Input, InputKey, Kind, KindId, Limit, Outcome, Path, Produced, Ref, Request, Snapshot, Step,
    Substitution, Turn,
};

use crate::toy::{self, Calls, Cell, Contented, Members, Scope};

/// `snapshot` with each input of `changed` set.
fn edited(snapshot: &Snapshot, changed: impl IntoIterator<Item = (InputKey, Input)>) -> Snapshot {
    snapshot.edit(changed.into_iter().map(|(key, input)| (key, Some(input))))
}

/// A request for `at` alone on `snapshot`, run to idle and left live for
/// the caller to end, with the i64 answer it was told.
fn live_i64(core: &mut Core, snapshot: &Snapshot, at: &Path) -> (Request, Answer<i64>) {
    let request = core.evaluate(snapshot, toy::demand([at]), Budget::unlimited());
    assert_eq!(core.turn(), Turn::Idle);
    let answer = toy::the_answer(&core.take_events(), &request, at);
    (request, answer.downcast())
}

/// Answers the i64 it reads at "of", or whatever else it read: absent where
/// that is absent.
struct Echo;

impl Kind for Echo {
    type Out = i64;
    const ID: KindId = KindId("inheritance.echo");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(cx.read::<i64>(&Ref::binding("of")).await)
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// An echo of what `of` names.
fn echo(of: Binding) -> Declaration {
    Declaration::new(Echo::ID).bind("of", of)
}

/// R's members: p1 = 5, p2 = 7, and the scope D whose binding b names R's
/// member `b`.
fn root_members_with_b(b: &str) -> Members {
    let d = toy::scope("D.members").bind("b", toy::sibling(&[b]));
    toy::members([
        ("p1", toy::cell(&["five"])),
        ("p2", toy::cell(&["seven"])),
        ("D", d),
    ])
}

/// Root scope R with `root_members_with_b(b)`; D declares the cell C over
/// what D's binding b names, passed along.
fn passed_along(b: &str) -> Vec<(InputKey, Input)> {
    let c = toy::cell_over([Binding::Passed(Ref::binding("b"))]);
    let mut inputs = vec![
        toy::named("five", 5_i64),
        toy::named("seven", 7_i64),
        toy::named("D.members", toy::members([("C", c)])),
    ];
    inputs.extend(toy::root_scope("R", root_members_with_b(b)));
    inputs
}

/// Contract 4.4 with PRD 13.2 point 30: turning C's binding x into a path
/// reads D's declaration, so re-pointing D's binding re-checks C although
/// D's own content and C's own declaration are unchanged.
#[test]
fn repointing_a_passed_along_binding_reaches_the_child() {
    let mut core = toy::with_scope().build();
    let c = toy::below("R", &["D", "C"]);
    let s1 = core.snapshot(passed_along("p1"));
    let (first, answer) = live_i64(&mut core, &s1, &c);
    assert_eq!(answer, Answer::Final(Outcome::of(5)));

    let [members, _] = toy::root_scope("R", root_members_with_b("p2"));
    let s2 = edited(&s1, [members]);
    let (second, answer) = live_i64(&mut core, &s2, &c);
    assert_eq!(answer, Answer::Final(Outcome::of(7)), "C reads R/p2 now");

    core.end(first);
    core.end(second);
}

/// The guard thin, present when use_plate is, declares t = 4; tt echoes
/// thin/t.
fn thin_plate(use_plate: bool) -> Vec<(InputKey, Input)> {
    let mut inputs = vec![
        toy::named("use_plate", use_plate),
        toy::named("four", 4_i64),
        toy::named("thin.members", toy::members([("t", toy::cell(&["four"]))])),
    ];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([
            ("thin", toy::guard(toy::input("use_plate"), "thin.members")),
            ("tt", echo(toy::sibling(&["thin", "t"]))),
        ]),
    ));
    inputs
}

fn with_echo() -> Builder {
    toy::with_structure()
        .kind::<Echo>()
        .expect("the echo's kind id is its own")
}

/// Both parts of the catalogue entry. Part 1: tt, answered absent in S1,
/// is answered 4 once thin comes to exist, whether S1's request is still
/// live (tt kept) or was ended first (tt not kept). Part 2:
/// `absent_under_a_view_depends_on_the_substitution`.
#[test]
fn absent_answers_are_indexed_with_their_ancestor_reads() {
    let tt = toy::member("tt");
    for keep_first in [true, false] {
        let mut core = with_echo().build();
        let s1 = core.snapshot(thin_plate(false));
        let (first, answer) = live_i64(&mut core, &s1, &tt);
        assert_eq!(answer, Answer::Final(Outcome::Absent), "thin is absent");
        if !keep_first {
            core.end(first);
        }

        let s2 = edited(&s1, [toy::named("use_plate", true)]);
        let (second, answer) = live_i64(&mut core, &s2, &tt);
        assert_eq!(
            answer,
            Answer::Final(Outcome::of(4)),
            "thin/t exists now; S1's request kept: {keep_first}"
        );
        core.end(second);
    }
    absent_under_a_view_depends_on_the_substitution();
}

/// What `UnderThree` saw of probe through its view: whether it was absent,
/// and whether it depended on the substitution.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SawProbe {
    absent: bool,
    depended: bool,
}

/// Supposes the count n is 3, and reads probe through that view.
struct UnderThree;

impl Kind for UnderThree {
    type Out = SawProbe;
    const ID: KindId = KindId("inheritance.under_three");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<SawProbe> {
        let view = cx.suppose(Substitution::of([(Ref::binding("n"), toy::supposed(3))]));
        let viewed = view.read::<i64>(&Ref::binding("probe")).await;
        Produced::Outcome(Outcome::of(SawProbe {
            absent: matches!(viewed.outcome, Outcome::Absent),
            depended: viewed.depended,
        }))
    }
}

/// Part 2 of the catalogue entry: n = 4; vents declares n elements, each
/// with a member area = 10; probe echoes vents/[3]/area. Under a view that
/// supposes n = 3, probe is absent, and that absence depended on the
/// substitution; outside it, probe is 10.
fn absent_under_a_view_depends_on_the_substitution() {
    let mut core = with_echo()
        .kind::<UnderThree>()
        .expect("distinct kinds")
        .build();
    let area = Binding::Declarer(vec![
        Step::named("vents"),
        Step::index(3),
        Step::named("area"),
    ]);
    let solver = Declaration::new(UnderThree::ID)
        .bind("n", toy::sibling(&["n"]))
        .bind("probe", toy::sibling(&["probe"]));
    let mut inputs = vec![
        toy::named("n0", 4_i64),
        toy::named("ten", 10_i64),
        toy::named("vent", toy::scope("vent.members")),
        toy::named(
            "vent.members",
            toy::members([("area", toy::cell(&["ten"]))]),
        ),
    ];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([
            ("n", toy::cell(&["n0"])),
            (
                "vents",
                toy::collection(toy::sibling(&["n"]), toy::input("vent")),
            ),
            ("probe", echo(area)),
            ("solver", solver),
        ]),
    ));
    let snapshot = core.snapshot(inputs);

    let saw = toy::answer_alone(&mut core, &snapshot, &toy::member("solver"));
    assert_eq!(
        toy::value_of::<SawProbe>(saw),
        SawProbe {
            absent: true,
            depended: true
        },
        "under n = 3, vents/[3] is not declared"
    );
    let probe = toy::answer_alone(&mut core, &snapshot, &toy::member("probe"));
    assert_eq!(probe.downcast::<i64>(), Answer::Final(Outcome::of(10)));
}

/// Answers the i64 at "src" times 1000: an expensive computation, with a
/// kind of its own so that its runs are counted apart (PRD 5.4).
struct Big;

impl Kind for Big {
    type Out = i64;
    const ID: KindId = KindId("inheritance.big");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match cx.read::<i64>(&Ref::binding("src")).await {
            Outcome::Value(src) => Outcome::of(*src * 1000),
            other => other,
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// `r = if detailed then big else estimate`, as members of root scope
/// "root": r picks arms/[detailed], where detailed is over the input d,
/// arms/[0] is big over the input bigsrc and arms/[1] is estimate over the
/// input est.
fn detailed_big_estimate() -> Members {
    toy::members([
        ("detailed", toy::cell(&["d"])),
        ("arms", toy::scope("arms.members")),
        (
            "r",
            toy::picker(toy::sibling(&["detailed"]), toy::sibling(&["arms"])),
        ),
    ])
}

/// The arms of `detailed_big_estimate`, and the inputs they read.
fn arms_inputs(d: i64, bigsrc: i64) -> Vec<(InputKey, Input)> {
    let arms = Members(
        [
            (
                Step::index(0),
                Declaration::new(Big::ID).bind("src", toy::input("bigsrc")),
            ),
            (Step::index(1), toy::cell(&["est"])),
        ]
        .into_iter()
        .collect(),
    );
    vec![
        toy::named("d", d),
        toy::named("bigsrc", bigsrc),
        toy::named("est", 3_i64),
        toy::named("arms.members", arms),
    ]
}

fn with_big() -> Builder {
    toy::with_scope()
        .kind::<Big>()
        .expect("big's kind id is its own")
}

/// PRD 13.1 point 1: an edit that flips detailed and changes what big read
/// re-checks r before big, and r leaves big's branch, so big's body never
/// runs for S2.
#[test]
fn reader_whose_earlier_read_changed_is_rechecked_before_the_branch_it_leaves() {
    let mut core = with_big().build();
    let mut inputs = arms_inputs(0, 2);
    inputs.extend(toy::root_scope("root", detailed_big_estimate()));
    let r = toy::member("r");
    let s1 = core.snapshot(inputs);
    let (first, answer) = live_i64(&mut core, &s1, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(2000)), "r is big");
    let big_runs = core.counters().body_runs(Big::ID);

    let s2 = edited(&s1, [toy::named("d", 1_i64), toy::named("bigsrc", 9_i64)]);
    let (second, answer) = live_i64(&mut core, &s2, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(3)), "r is estimate");
    assert_eq!(
        core.counters().body_runs(Big::ID),
        big_runs,
        "big's body does not run for S2"
    );
    core.end(first);
    core.end(second);
}

/// `detailed_big_estimate` with detailed over d and d2, and r picking
/// arms/[detailed2], detailed2 being over detailed.
fn detailed_twice_big_estimate() -> Members {
    toy::members([
        ("detailed", toy::cell(&["d", "d2"])),
        ("detailed2", toy::cell_over([toy::sibling(&["detailed"])])),
        ("arms", toy::scope("arms.members")),
        (
            "r",
            toy::picker(toy::sibling(&["detailed2"]), toy::sibling(&["arms"])),
        ),
    ])
}

/// PRD 13.1 point 1 over two edits: an entry answered again with unchanged
/// content must not move ahead of the readers it was read before. S2
/// answers detailed again, alike; S3 flips it and changes what big read, and
/// r, which reads detailed2 before big, still leaves big's branch before
/// big is re-checked, so big's body never runs for S3.
#[test]
fn reader_first_rule_holds_across_successive_inheriting_edits() {
    let mut core = with_big().build();
    let mut inputs = arms_inputs(0, 2);
    inputs.push(toy::named("d2", 0_i64));
    inputs.extend(toy::root_scope("root", detailed_twice_big_estimate()));
    let r = toy::member("r");
    let s1 = core.snapshot(inputs.clone());
    let (first, answer) = live_i64(&mut core, &s1, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(2000)), "r is big");

    let second_edit = [toy::named("d", 1_i64), toy::named("d2", -1_i64)];
    let s2 = edited(&s1, second_edit.clone());
    let (second, answer) = live_i64(&mut core, &s2, &r);
    assert_eq!(
        answer,
        Answer::Final(Outcome::of(2000)),
        "detailed is 0 again"
    );
    core.end(first);

    let third_edit = [toy::named("d", 2_i64), toy::named("bigsrc", 9_i64)];
    let s3 = edited(&s2, third_edit.clone());
    let big_runs = core.counters().body_runs(Big::ID);
    let (third, answer) = live_i64(&mut core, &s3, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(3)), "r is estimate");
    assert_eq!(
        core.counters().body_runs(Big::ID),
        big_runs,
        "big's body does not run for S3"
    );
    let s3_inputs = with_changed(&with_changed(&inputs, &second_edit), &third_edit);
    assert_eq!(
        fresh_i64(with_big(), s3_inputs, std::slice::from_ref(&r)),
        [3],
        "r is a fresh core's"
    );
    core.end(second);
    core.end(third);
}

/// Members `{prefix}1` … `{prefix}{length}`: the first a cell over the
/// input `input`, each other a cell over the member before it, so that the
/// last answers what `input` is, `length` cells deep.
fn chain_over(prefix: &str, length: usize, input: &str) -> BTreeMap<Step, Declaration> {
    (1..=length)
        .map(|at| {
            let cell = match at {
                1 => toy::cell(&[input]),
                _ => toy::cell_over([toy::sibling(&[format!("{prefix}{}", at - 1).as_str()])]),
            };
            (Step::named(format!("{prefix}{at}")), cell)
        })
        .collect()
}

/// How many cells deep big's src reads bigsrc: enough that big lies deeper
/// than detailed while X reads v directly.
const BIG_DEPTH: usize = 4;

/// How many cells deep opts/[1] reads v: enough that detailed, once X reads
/// opts/[1], lies deeper than big.
const OPTS_DEPTH: usize = BIG_DEPTH + 2;

/// The design of `reader_first_rule_holds_after_an_answer_comes_to_read_deeper`,
/// as members of root scope "root". X picks opts/[s], where opts/[0] is v
/// and opts/[1] is v through `OPTS_DEPTH` cells; detailed is over X; r picks
/// arms/[detailed], where arms/[0] is big over bigsrc through `BIG_DEPTH`
/// cells and arms/[1] is estimate.
fn deepening_inputs(s: i64, v: i64, bigsrc: i64) -> Vec<(InputKey, Input)> {
    let deepest_c = format!("c{OPTS_DEPTH}");
    let mut opts = chain_over("c", OPTS_DEPTH, "v");
    opts.insert(Step::index(0), toy::cell(&["v"]));
    opts.insert(
        Step::index(1),
        toy::cell_over([toy::sibling(&[&deepest_c])]),
    );
    let deepest_b = format!("b{BIG_DEPTH}");
    let mut arms = chain_over("b", BIG_DEPTH, "bigsrc");
    let big = Declaration::new(Big::ID).bind("src", toy::sibling(&[&deepest_b]));
    arms.insert(Step::index(0), big);
    arms.insert(Step::index(1), toy::cell(&["est"]));
    let mut inputs = vec![
        toy::named("s", s),
        toy::named("v", v),
        toy::named("bigsrc", bigsrc),
        toy::named("est", 3_i64),
        toy::named("opts.members", Members(opts)),
        toy::named("arms.members", Members(arms)),
    ];
    inputs.extend(toy::root_scope(
        "root",
        toy::members([
            ("s", toy::cell(&["s"])),
            ("opts", toy::scope("opts.members")),
            (
                "X",
                toy::picker(toy::sibling(&["s"]), toy::sibling(&["opts"])),
            ),
            ("detailed", toy::cell_over([toy::sibling(&["X"])])),
            ("arms", toy::scope("arms.members")),
            (
                "r",
                toy::picker(toy::sibling(&["detailed"]), toy::sibling(&["arms"])),
            ),
        ]),
    ));
    inputs
}

/// After an answer comes to read deeper, the readers it was read before stay
/// after it in the walk's order. S2 re-points X, keeping its content, at a
/// place far deeper than big reads its input, so detailed, which reads X,
/// comes to lie deeper than big, where before S2 it lay shallower. S3
/// changes what X and big read and flips detailed, and r, which reads
/// detailed before big, leaves big's branch before big is re-checked.
#[test]
fn reader_first_rule_holds_after_an_answer_comes_to_read_deeper() {
    let mut core = with_big().build();
    let r = toy::member("r");
    let s1 = core.snapshot(deepening_inputs(0, 0, 2));
    let (first, answer) = live_i64(&mut core, &s1, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(2000)), "r is big");

    let s2 = edited(&s1, [toy::named("s", 1_i64)]);
    let (second, answer) = live_i64(&mut core, &s2, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(2000)), "X is v still");
    core.end(first);

    let s3 = edited(&s2, [toy::named("v", 1_i64), toy::named("bigsrc", 9_i64)]);
    let big_runs = core.counters().body_runs(Big::ID);
    let (third, answer) = live_i64(&mut core, &s3, &r);
    assert_eq!(answer, Answer::Final(Outcome::of(3)), "r is estimate");
    assert_eq!(
        core.counters().body_runs(Big::ID),
        big_runs,
        "big's body does not run for S3"
    );
    assert_eq!(
        fresh_i64(
            with_big(),
            deepening_inputs(1, 1, 9),
            std::slice::from_ref(&r)
        ),
        [3],
        "r is a fresh core's"
    );
    core.end(second);
    core.end(third);
}

/// Root scope "root" whose member m0 is a call with one child, at call step
/// [1, 7], that is itself a call with one child cell. Each call reads the
/// child it declared, and each child's own declaration is a read of the
/// call that declared it, so the two inner nodes read one another.
fn a_call_declaring_a_call() -> Vec<(InputKey, Input)> {
    let inner = Calls(vec![toy::site(&[1, 7], false, -1, toy::cell(&["i3"]))]);
    let child = toy::call([toy::input("i3")], toy::input("inner.calls"));
    let outer = Calls(vec![toy::site(&[1, 7], false, -2, child)]);
    let mut inputs = vec![
        toy::named("i3", 9_i64),
        toy::named("inner.calls", inner),
        toy::named("outer.calls", outer),
    ];
    let m0 = toy::call([], toy::input("outer.calls"));
    inputs.extend(toy::root_scope("root", toy::members([("m0", m0)])));
    inputs
}

/// G0 at seed 101 of REIFY_EVAL_CORE_SEQUENCES=2000, shrunk and restated
/// with the toy kinds: with m0's child demanded, and so kept, filing m0
/// raises its kept readers, and the child and its own child read one
/// another. Neither is inherited by a new snapshot, so neither has a place
/// in the order a confirmation takes entries in, and the raise passes them
/// by. The core comes to idle with both answers told.
#[test]
fn filing_a_call_whose_child_declares_a_child_comes_to_an_end() {
    let mut core = toy::with_calls().build();
    let m0 = toy::member("m0");
    let child = m0.child(toy::call_step(&[1, 7], None));
    let snapshot = core.snapshot(a_call_declaring_a_call());
    let (request, events) = toy::evaluate_to_idle(&mut core, &snapshot, &[&m0, &child]);
    for at in [&m0, &child] {
        toy::value_of::<i64>(toy::answer_at(&events, &request, at));
    }
    core.end(request);
}

/// How many index entries a fresh evaluation of a root scope with `parts`
/// cell members, all demanded, touches, and how many paths it answered.
fn fresh_touches(parts: usize) -> (u64, u64) {
    let mut core = toy::with_scope().build();
    let names: Vec<String> = (0..parts).map(|i| format!("part{i}")).collect();
    let cells = names
        .iter()
        .map(|name| (name.as_str(), toy::cell(&["one"])));
    let mut inputs = vec![toy::named("one", 1_i64)];
    inputs.extend(toy::root_scope("R", toy::members(cells)));
    let snapshot = core.snapshot(inputs);
    let demanded: Vec<_> = names.iter().map(|name| toy::below("R", &[name])).collect();

    let request = core.evaluate(&snapshot, toy::demand(&demanded), Budget::unlimited());
    assert_eq!(core.turn(), Turn::Idle);
    let told = toy::answers(&core.take_events(), request.id()).len();
    assert_eq!(told, parts, "every demanded part is told");
    core.end(request);
    let answered = u64::try_from(parts + 1).expect("parts is small");
    (core.counters().index_entries_touched(), answered)
}

/// Contract 2.4 and design decision 4: with nothing inherited, each path
/// answered is filed in the index once, and nothing else touches it.
#[test]
fn a_fresh_evaluation_touches_one_index_entry_per_path_answered() {
    for parts in [100, 1000, 10_000] {
        let (touched, answered) = fresh_touches(parts);
        assert_eq!(touched, answered, "R and its {parts} parts");
    }
}

/// The counters G1 asserts on (contract 11), at one moment or between
/// two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Work {
    cell_runs: u64,
    scope_runs: u64,
    lookups: u64,
    touched: u64,
    resolved: u64,
}

impl Work {
    fn of(core: &Core) -> Self {
        let counters = core.counters();
        Self {
            cell_runs: counters.body_runs(Cell::ID),
            scope_runs: counters.body_runs(Scope::ID),
            lookups: counters.store_lookups(),
            touched: counters.index_entries_touched(),
            resolved: counters.paths_resolved(),
        }
    }

    /// The work done since `before`.
    fn since(self, before: Work) -> Work {
        Work {
            cell_runs: self.cell_runs - before.cell_runs,
            scope_runs: self.scope_runs - before.scope_runs,
            lookups: self.lookups - before.lookups,
            touched: self.touched - before.touched,
            resolved: self.resolved - before.resolved,
        }
    }
}

/// The sizes of model G1 is asserted at.
const SIZES: [usize; 3] = [100, 1000, 10_000];

/// The paths of R's members `names`.
fn members_of_r(names: &[String]) -> Vec<Path> {
    names.iter().map(|name| toy::below("R", &[name])).collect()
}

/// `paths`, borrowed.
fn refs(paths: &[Path]) -> Vec<&Path> {
    paths.iter().collect()
}

/// R's members: each of `named` at its own step.
fn r_members(named: &[(String, Declaration)]) -> Members {
    toy::members(named.iter().map(|(name, at)| (name.as_str(), at.clone())))
}

/// The i64 told to `request` at each of `paths`, in order, each told
/// once. Found through one map of what was told, so that reading N answers
/// costs no more than N lookups.
fn told_i64(events: &[Event], request: &Request, paths: &[Path]) -> Vec<i64> {
    let mut told: BTreeMap<Path, Vec<Answer<Erased>>> = BTreeMap::new();
    for (path, answer) in toy::answers(events, request.id()) {
        told.entry(path).or_default().push(answer);
    }
    paths
        .iter()
        .map(|path| match told.remove(path).as_deref() {
            Some([answer]) => toy::value_of::<i64>(answer.clone()),
            other => panic!("one answer at {path:?}, not {other:?}"),
        })
        .collect()
}

/// A model edited once with a live request on it: S1 is the snapshot of
/// `inputs` with `first` demanded and left live; S2 is S1 with `changed`,
/// on which `second` is demanded while S1's request is live. Gives the work
/// done for S2, the i64 told at each path of `second` in order, and S2.
fn edit_once(
    core: &mut Core,
    inputs: Vec<(InputKey, Input)>,
    first: &[Path],
    changed: Vec<(InputKey, Input)>,
    second: &[Path],
) -> (Work, Vec<i64>, Snapshot) {
    let s1 = core.snapshot(inputs);
    let (kept, _) = toy::evaluate_to_idle(core, &s1, &refs(first));
    let before = Work::of(core);
    let s2 = edited(&s1, changed);
    let (request, events) = toy::evaluate_to_idle(core, &s2, &refs(second));
    let work = Work::of(core).since(before);
    let told = told_i64(&events, &request, second);
    core.end(kept);
    core.end(request);
    (work, told, s2)
}

/// Each of `works` but the first, compared with the first by `part`: the
/// part must not grow with N.
fn assert_same_at_every_size(works: &[Work], part: fn(&Work) -> u64, what: &str) {
    let at_each: Vec<_> = works.iter().map(part).collect();
    assert!(
        at_each.iter().all(|at| *at == at_each[0]),
        "{what} grows with N: {at_each:?} at N = {SIZES:?}"
    );
}

/// Input g = 30; h = g / 100; R's members h and `parts` cells p_i =
/// h + a_i, each a_i an input of its own, and `more` beside them. Every
/// p_i is kept, then g goes to 31: h is 0 before and after.
fn h_and_its_readers(parts: usize, more: Members) -> (Vec<(InputKey, Input)>, Vec<Path>) {
    let names: Vec<String> = (0..parts).map(|i| format!("p{i}")).collect();
    let mut members = vec![(
        String::from("h"),
        toy::divided(toy::cell(&["g"]), toy::input("hundred")),
    )];
    members.extend(names.iter().enumerate().map(|(i, name)| {
        let own = toy::input(&format!("a{i}"));
        (name.clone(), toy::cell_over([toy::sibling(&["h"]), own]))
    }));
    let mut members = r_members(&members);
    members.0.extend(more.0);
    let mut inputs = vec![toy::named("g", 30_i64), toy::named("hundred", 100_i64)];
    inputs.extend((0..parts).map(|i| toy::named(&format!("a{i}"), i64_of(i))));
    inputs.extend(toy::root_scope("R", members));
    (inputs, members_of_r(&names))
}

fn i64_of(i: usize) -> i64 {
    i64::try_from(i).expect("sizes are small")
}

/// R's members c_i, each a cell over its own argument input a_i = i.
fn own_arguments(parts: usize) -> (Vec<(InputKey, Input)>, Vec<String>) {
    let names: Vec<String> = (0..parts).map(|i| format!("c{i}")).collect();
    let members: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.clone(), toy::cell(&[&format!("a{i}")])))
        .collect();
    let mut inputs: Vec<_> = (0..parts)
        .map(|i| toy::named(&format!("a{i}"), i64_of(i)))
        .collect();
    inputs.extend(toy::root_scope("R", r_members(&members)));
    (inputs, names)
}

/// The work for S2 when one part's own argument, a_0, is edited with
/// every part kept. Its new value is one no part's argument has, so that
/// no other part's result is found in the store for it at any N.
fn one_argument_edited(parts: usize) -> Work {
    let mut core = toy::with_scope().build();
    let (inputs, names) = own_arguments(parts);
    let paths = members_of_r(&names);
    let changed = vec![toy::named("a0", -1000_i64)];
    let (work, told, _) = edit_once(&mut core, inputs, &paths, changed, &paths);
    assert_eq!(told[0], -1000);
    assert_eq!(told[parts - 1], i64_of(parts - 1));
    work
}

/// The catalogue entry, with toy kinds: the catalogue's h = min(g, 10)
/// cannot be written with the toy cell, so h = g / 100, whose edit
/// 30 -> 31 leaves h = 0 just as min(g, 10) leaves 10. G1's second case
/// (S2), then its first (S3).
#[test]
fn work_after_an_edit_stops_where_content_is_unchanged() {
    let works: Vec<Work> = SIZES
        .iter()
        .map(|parts| {
            let mut core = toy::with_scope().build();
            let (inputs, paths) = h_and_its_readers(*parts, Members::default());
            let changed = vec![toy::named("g", 31_i64)];
            let (work, told, _) = edit_once(&mut core, inputs, &paths, changed, &paths);
            let expected: Vec<_> = (0..*parts).map(i64_of).collect();
            assert_eq!(told, expected, "h is still 0");
            work
        })
        .collect();
    for work in &works {
        assert_eq!(work.cell_runs, 1, "h alone runs: {works:?}");
    }
    assert_same_at_every_size(&works, |work| work.lookups, "store lookups after g");
    assert_same_at_every_size(&works, |work| work.touched, "entries touched after g");

    let works: Vec<Work> = SIZES.map(one_argument_edited).into();
    for work in &works {
        assert_eq!(work.scope_runs, 0, "the root scope does not run: {works:?}");
    }
    assert_same_at_every_size(&works, |work| work.cell_runs, "cell runs after a_0");
    assert_same_at_every_size(&works, |work| work.lookups, "store lookups after a_0");
    assert_same_at_every_size(&works, |work| work.touched, "entries touched after a_0");
}

/// The work for S2 when R, with `parts` cells over their own arguments,
/// all kept, gains a member over an input of its own, and every member is
/// demanded.
fn gaining_a_member(parts: usize) -> Work {
    let mut core = toy::with_scope().build();
    let (inputs, mut names) = own_arguments(parts);
    let first = members_of_r(&names);
    let mut members: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.clone(), toy::cell(&[&format!("a{i}")])))
        .collect();
    members.push((String::from("added"), toy::cell(&["extra"])));
    names.push(String::from("added"));
    let [r_members_input, _] = toy::root_scope("R", r_members(&members));
    let changed = vec![toy::named("extra", -1_i64), r_members_input];
    let second = members_of_r(&names);
    let (work, told, _) = edit_once(&mut core, inputs, &first, changed, &second);
    assert_eq!(told[parts], -1, "the member gained");
    work
}

/// The work for S2 when a collection of `count` elements, each kept, gains
/// one: its count is the cell n over the input "count", and each element is
/// a cell over the input "one".
fn collection_growing(count: usize) -> Work {
    let mut core = toy::with_structure().build();
    let items = toy::collection(toy::sibling(&["n"]), toy::input("element"));
    let mut inputs = vec![
        toy::named("count", i64_of(count)),
        toy::named("one", 1_i64),
        toy::named("element", toy::cell(&["one"])),
    ];
    inputs.extend(toy::root_scope(
        "R",
        toy::members([("n", toy::cell(&["count"])), ("items", items)]),
    ));
    let element = |i: usize| toy::below("R", &["items"]).child(Step::index(i as u64));
    let first: Vec<_> = (0..count).map(element).collect();
    let second: Vec<_> = (0..=count).map(element).collect();
    let changed = vec![toy::named("count", i64_of(count + 1))];
    let (work, told, _) = edit_once(&mut core, inputs, &first, changed, &second);
    assert_eq!(told, vec![1; count + 1]);
    work
}

/// The catalogue entry: a scope gaining a member, and a collection going
/// from N to N + 1, compare one declaration per child, so index entries
/// touched are N plus a constant, the same at every N; no body runs under
/// an unchanged child, and store lookups do not grow with N (G1). One
/// part's argument edited touches nothing that grows with N.
#[test]
fn scope_gaining_a_member_compares_one_declaration_per_child_and_touches_nothing_below() {
    for (model, of_size) in [
        (
            "a scope gaining a member",
            gaining_a_member as fn(usize) -> Work,
        ),
        ("a collection going from N to N + 1", collection_growing),
    ] {
        let works: Vec<Work> = SIZES.map(of_size).into();
        for work in &works {
            assert!(
                work.cell_runs <= 1,
                "{model}: no cell runs but one: {works:?}"
            );
        }
        let beyond_one_per_child: Vec<_> = works
            .iter()
            .zip(SIZES)
            .map(|(work, parts)| work.touched.checked_sub(parts as u64))
            .collect();
        assert!(
            beyond_one_per_child
                .iter()
                .all(|beyond| beyond.is_some() && *beyond == beyond_one_per_child[0]),
            "{model}: entries touched beyond one per child, {beyond_one_per_child:?}, is the \
             same constant at N = {SIZES:?}: {works:?}"
        );
        assert_same_at_every_size(&works, |work| work.lookups, model);
    }
    let works: Vec<Work> = SIZES.map(one_argument_edited).into();
    assert!(
        works.iter().all(|work| *work == works[0]),
        "one part's argument: {works:?}"
    );
}

/// The i64 answers a fresh core built by `builder` gives at `paths` on a
/// snapshot with `snapshot`'s inputs, `inputs` being those inputs.
fn fresh_i64(builder: Builder, inputs: Vec<(InputKey, Input)>, paths: &[Path]) -> Vec<i64> {
    let mut fresh = builder.build();
    let snapshot = fresh.snapshot(inputs);
    let (request, events) = toy::evaluate_to_idle(&mut fresh, &snapshot, &refs(paths));
    told_i64(&events, &request, paths)
}

/// `inputs` with each of `changed` set, as an edit sets it.
fn with_changed(
    inputs: &[(InputKey, Input)],
    changed: &[(InputKey, Input)],
) -> Vec<(InputKey, Input)> {
    let mut merged: Vec<_> = inputs
        .iter()
        .filter(|(key, _)| changed.iter().all(|(set, _)| set != key))
        .cloned()
        .collect();
    merged.extend(changed.iter().cloned());
    merged
}

/// PRD 13.1 point 2: G1's second case and point 1's model in one design,
/// under one edit that changes g, d and bigsrc. The work does not grow
/// with N, big's body does not run, and every answer is a fresh core's.
#[test]
fn inheritance_meets_g1_and_the_reader_first_rule_together() {
    let works: Vec<Work> = SIZES
        .iter()
        .map(|parts| {
            let mut core = with_big().build();
            let (mut inputs, mut paths) = h_and_its_readers(*parts, detailed_big_estimate());
            inputs.extend(arms_inputs(0, 2));
            paths.push(toy::below("R", &["r"]));
            let changed = vec![
                toy::named("g", 31_i64),
                toy::named("d", 1_i64),
                toy::named("bigsrc", 9_i64),
            ];
            let s1_inputs = inputs.clone();
            let s1 = core.snapshot(inputs);
            let (kept, events) = toy::evaluate_to_idle(&mut core, &s1, &refs(&paths));
            assert_eq!(told_i64(&events, &kept, &paths)[*parts], 2000, "r is big");
            let (before, big_before) = (Work::of(&core), core.counters().body_runs(Big::ID));
            let s2 = edited(&s1, changed.clone());
            let (request, events) = toy::evaluate_to_idle(&mut core, &s2, &refs(&paths));
            let work = Work::of(&core).since(before);
            assert_eq!(
                core.counters().body_runs(Big::ID),
                big_before,
                "big's body does not run for S2"
            );
            let told = told_i64(&events, &request, &paths);
            let fresh = fresh_i64(with_big(), with_changed(&s1_inputs, &changed), &paths);
            assert_eq!(told, fresh, "every answer is a fresh core's");
            core.end(kept);
            core.end(request);
            work
        })
        .collect();
    assert_same_at_every_size(&works, |work| work.cell_runs, "cell runs");
    assert_same_at_every_size(&works, |work| work.lookups, "store lookups");
    assert_same_at_every_size(&works, |work| work.touched, "entries touched");
}

/// With every part kept, an edit to an input no kept answer read costs no
/// work at all, and every demanded answer is told.
#[test]
fn an_edit_to_an_input_no_kept_answer_read_costs_no_work() {
    for parts in SIZES {
        let mut core = toy::with_scope().build();
        let (mut inputs, names) = own_arguments(parts);
        inputs.push(toy::named("unrelated", 1_i64));
        let paths = members_of_r(&names);
        let changed = vec![toy::named("unrelated", 2_i64)];
        let (work, told, _) = edit_once(&mut core, inputs, &paths, changed, &paths);
        assert_eq!(told.len(), parts, "every demanded answer is told");
        assert_eq!(
            (
                work.cell_runs + work.scope_runs,
                work.lookups,
                work.resolved
            ),
            (0, 0, 0),
            "body runs, store lookups and paths resolved at N = {parts}: {work:?}"
        );
    }
}

/// How many paths a fresh core built by `builder` resolves answering
/// `paths` on a snapshot of `inputs`.
fn fresh_resolved(builder: Builder, inputs: Vec<(InputKey, Input)>, paths: &[Path]) -> u64 {
    let mut fresh = builder.build();
    let snapshot = fresh.snapshot(inputs);
    toy::answers_to(&mut fresh, &snapshot, &refs(paths));
    fresh.counters().paths_resolved()
}

/// R's members: box, a shape of side "side"; c, a cell over the input a;
/// and e, a cell over the input b.
fn box_and_cells() -> Vec<(InputKey, Input)> {
    let mut inputs = vec![
        toy::named("side", 2_i64),
        toy::named("a", 1_i64),
        toy::named("b", 1_i64),
    ];
    inputs.extend(toy::root_scope(
        "R",
        toy::members([
            ("box", toy::shape("side")),
            ("c", toy::cell(&["a"])),
            ("e", toy::cell(&["b"])),
        ]),
    ));
    inputs
}

fn with_box() -> Builder {
    toy::with_toys().kind::<Scope>().expect("distinct kinds")
}

/// PRD 12.2, μ₁: while a request on the snapshot an edit was made from
/// still wants a node, the new snapshot inherits nothing (leaf ξ₁ builds
/// that case): S2 resolves every path a fresh evaluation does.
#[test]
fn nothing_is_inherited_while_a_request_on_the_source_is_unfinished() {
    let watch = toy::Watch::default();
    let (mut core, keeper) = toy::gated(with_box(), &watch);
    let paths = [
        toy::below("R", &["box"]),
        toy::below("R", &["c"]),
        toy::below("R", &["e"]),
    ];
    let s1 = core.snapshot(box_and_cells());
    let first = core.evaluate(&s1, toy::demand(&paths), Budget::unlimited());
    assert_eq!(core.turn(), Turn::SectionsRunning(1));
    keeper.entered();

    let before = core.counters().paths_resolved();
    let changed = vec![toy::named("a", 2_i64)];
    let s2 = edited(&s1, changed.clone());
    let cells = [paths[1].clone(), paths[2].clone()];
    let second = core.evaluate(&s2, toy::demand(&cells), Budget::unlimited());
    assert_eq!(core.turn(), Turn::SectionsRunning(1), "S1's box is held");
    let told = told_i64(&core.take_events(), &second, &cells);
    let resolved = core.counters().paths_resolved() - before;
    core.end(first);
    core.end(second);
    keeper.open();
    core.drain();

    let s2_inputs = with_changed(&box_and_cells(), &changed);
    assert_eq!(told, fresh_i64(with_box(), s2_inputs.clone(), &cells));
    assert_eq!(resolved, fresh_resolved(with_box(), s2_inputs, &cells));
}

/// PRD 12.2, μ₁: a snapshot whose limit settings differ from those of the
/// snapshot it was edited from inherits nothing (leaf ξ₃ builds that
/// case).
#[test]
fn nothing_is_inherited_across_a_limit_setting_change() {
    let mut core = toy::with_scope().build();
    let (mut inputs, names) = own_arguments(3);
    inputs.push(toy::limit(Limit::Depth, 10));
    let paths = members_of_r(&names);
    let changed = vec![toy::limit(Limit::Depth, 20), toy::named("a0", 7_i64)];
    let s2_inputs = with_changed(&inputs, &changed);
    let (work, told, _) = edit_once(&mut core, inputs, &paths, changed, &paths);

    assert_eq!(
        told,
        fresh_i64(toy::with_scope(), s2_inputs.clone(), &paths)
    );
    assert_eq!(
        work.resolved,
        fresh_resolved(toy::with_scope(), s2_inputs, &paths)
    );
}

/// R's members: call, whose run declares a cell child; maker, whose run
/// declares a scope child with a member leaf; a solve over u whose
/// constraint is k = u + shift; and the ring ringa, ringb with a reader
/// of it. Gives the inputs and the paths demanded.
fn not_inherited_here() -> (Vec<(InputKey, Input)>, Vec<Path>) {
    let child = toy::call_step(&[1], None);
    let made = toy::call_step(&[2], None);
    let calls = toy::Calls(vec![toy::site(&[1], false, 0, Declaration::new(Cell::ID))]);
    let makes = toy::Calls(vec![toy::site(&[2], false, 0, toy::scope("sub.members"))]);
    let over_ring = |other: &str| toy::cell_over([toy::sibling(&[other]), toy::input("one")]);
    let problem = toy::problem((1..=5).map(|value| vec![toy::Part::Int(value)]), 1);
    let mut inputs = vec![
        toy::named("a", 1_i64),
        toy::named("u0", 0_i64),
        toy::named("shift", -3_i64),
        toy::named("one", 1_i64),
        toy::named("calls", calls),
        toy::named("makes", makes),
        toy::named("problem", problem),
        toy::named("sub.members", toy::members([("leaf", toy::cell(&["a"]))])),
    ];
    inputs.extend(toy::root_scope(
        "R",
        toy::members([
            ("call", toy::call([toy::input("a")], toy::input("calls"))),
            ("maker", toy::call([toy::input("a")], toy::input("makes"))),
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
            ("ringa", over_ring("ringb")),
            ("ringb", over_ring("ringa")),
            ("reader", toy::cell_over([toy::sibling(&["ringa"])])),
        ]),
    ));
    let r = |name: &str| toy::below("R", &[name]);
    let paths = vec![
        r("call"),
        r("call").child(child),
        r("maker").child(made).child(Step::named("leaf")),
        r("solve"),
        r("ringa"),
        r("reader"),
    ];
    (inputs, paths)
}

/// The answers told to `request` at `paths`, typed: the solve's as a
/// solution, every other as an i64.
fn told_typed(
    events: &[Event],
    request: &Request,
    paths: &[Path],
) -> Vec<(Answer<i64>, Answer<toy::Solution>)> {
    paths
        .iter()
        .map(|path| {
            let answer = toy::answer_at(events, request, path);
            (answer.clone().downcast(), answer.downcast())
        })
        .collect()
}

/// PRD 12.2, μ₁: with every node this leaf does not inherit kept (a node
/// whose run declared children, everything under such a child, a node that
/// opened a view and a node on a ring), an edit to what each read gives a
/// fresh core's answers. Each would be answered again here even if it were
/// inherited, since what it read changed; the two tests after this one
/// show that each is not inherited.
#[test]
fn nodes_this_leaf_does_not_inherit_are_answered_afresh() {
    let mut core = toy::with_every_kind().build();
    let (inputs, paths) = not_inherited_here();
    let changed = vec![
        toy::named("a", 5_i64),
        toy::named("shift", -2_i64),
        toy::named("one", 2_i64),
    ];
    let s2_inputs = with_changed(&inputs, &changed);
    let s1 = core.snapshot(inputs);
    let (kept, _) = toy::evaluate_to_idle(&mut core, &s1, &refs(&paths));
    let s2 = edited(&s1, changed);
    let (request, events) = toy::evaluate_to_idle(&mut core, &s2, &refs(&paths));
    let told = told_typed(&events, &request, &paths);
    core.end(kept);
    core.end(request);

    let mut fresh = toy::with_every_kind().build();
    let snapshot = fresh.snapshot(s2_inputs);
    let (fresh_request, fresh_events) = toy::evaluate_to_idle(&mut fresh, &snapshot, &refs(&paths));
    assert_eq!(told, told_typed(&fresh_events, &fresh_request, &paths));
    assert_eq!(
        told[0].0,
        Answer::Final(Outcome::of(10)),
        "call is a + its child a"
    );
}

/// How many paths the first request on S2 resolves demanding `demand`, on
/// a core that first answered `demand` on S1. S1 has the inputs of
/// `not_inherited_here` and an input "unrelated" that nothing reads; S2 is
/// S1 with only "unrelated" changed. With `keep`, S1's request is still
/// live when S2's is made, so S2 inherits what is kept; otherwise it was
/// ended first, and S2 inherits nothing. Both ways the store holds what
/// S1's request filed.
fn resolved_after_an_unrelated_edit(demand: &[Path], keep: bool) -> u64 {
    let mut core = toy::with_every_kind().build();
    let (mut inputs, _) = not_inherited_here();
    inputs.push(toy::named("unrelated", 1_i64));
    let s1 = core.snapshot(inputs);
    let (first, _) = toy::evaluate_to_idle(&mut core, &s1, &refs(demand));
    let first = if keep {
        Some(first)
    } else {
        core.end(first);
        None
    };
    let s2 = edited(&s1, [toy::named("unrelated", 2_i64)]);
    let before = core.counters().paths_resolved();
    let (second, _) = toy::evaluate_to_idle(&mut core, &s2, &refs(demand));
    let resolved = core.counters().paths_resolved() - before;
    core.end(second);
    if let Some(first) = first {
        core.end(first);
    }
    resolved
}

/// PRD 12.2, μ₁: each node this leaf does not inherit is resolved again in
/// S2 although nothing it read changed. Demanded alone, kept, and edited
/// only where none of them reads, each costs S2 the resolutions it costs a
/// snapshot that inherited nothing: neither it nor what only it kept, its
/// scope R among them, comes across. An inherited node would cost none, as
/// `an_edit_to_an_input_no_kept_answer_read_costs_no_work` shows for nodes
/// that may be inherited.
#[test]
fn nodes_this_leaf_does_not_inherit_are_resolved_again_when_nothing_they_read_changed() {
    let r = |name: &str| toy::below("R", &[name]);
    let made = toy::call_step(&[2], None);
    let cases = [
        ("a run that declared a child, and its child", r("call")),
        (
            "everything under a child a run declared",
            r("maker").child(made).child(Step::named("leaf")),
        ),
        ("a view-opener", r("solve")),
        ("a node on a ring", r("ringa")),
    ];
    for (what, demanded) in cases {
        let demand = [demanded];
        let inheriting = resolved_after_an_unrelated_edit(&demand, true);
        let inheriting_nothing = resolved_after_an_unrelated_edit(&demand, false);
        assert!(inheriting_nothing > 0, "{what}: S2 resolves it");
        assert_eq!(inheriting, inheriting_nothing, "{what} is not inherited");
    }
}

/// R's members: the ring ringa, ringb, each a cell over the other and the
/// input one; or, `broken`, ringb a cell over one alone.
fn ring_members(broken: bool) -> Members {
    let over_ring = |other: &str| toy::cell_over([toy::sibling(&[other]), toy::input("one")]);
    let ringb = match broken {
        true => toy::cell(&["one"]),
        false => over_ring("ringa"),
    };
    toy::members([("ringa", over_ring("ringb")), ("ringb", ringb)])
}

fn ring(broken: bool) -> Vec<(InputKey, Input)> {
    let mut inputs = vec![toy::named("one", 1_i64)];
    inputs.extend(toy::root_scope("R", ring_members(broken)));
    inputs
}

/// PRD 12.2, μ₁, and contract 7.7: "cycle" is a fact about paths found on
/// the waits, and reads nothing a confirmation could check it against, so
/// a node on a ring is not inherited. With ringa kept, an edit that
/// declares ringb over the input alone breaks the ring, and ringa is
/// answered afresh: ringb + one, a fresh core's answer, not S1's "cycle".
#[test]
fn a_kept_ring_broken_by_an_edit_is_answered_afresh() {
    let mut core = toy::with_scope().build();
    let ringa = toy::below("R", &["ringa"]);
    let s1 = core.snapshot(ring(false));
    let (first, events) = toy::evaluate_to_idle(&mut core, &s1, &[&ringa]);
    let answer = toy::the_answer(&events, &first, &ringa);
    assert_eq!(
        toy::failed(answer),
        Failure::Cycle,
        "S1's ringa is on the ring"
    );

    let [members, _] = toy::root_scope("R", ring_members(true));
    let s2 = edited(&s1, [members]);
    let (second, answer) = live_i64(&mut core, &s2, &ringa);
    core.end(first);
    core.end(second);

    assert_eq!(answer, Answer::Final(Outcome::of(2)), "ringb is one, 1");
    let fresh = fresh_i64(toy::with_scope(), ring(true), std::slice::from_ref(&ringa));
    assert_eq!(fresh, [2], "a fresh core's answer");
}
