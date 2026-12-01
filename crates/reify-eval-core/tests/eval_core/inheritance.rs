//! What a new snapshot inherits (contract 4.4): the kept set of the
//! snapshot it was edited from, confirmed outward from what changed. Each
//! correctness test pins the answer a fresh evaluation gives, which
//! inheritance must keep; each growth test asserts on the counters alone
//! (contract 11, G1).

use reify_eval_core::{
    Answer, Binding, Budget, Builder, Core, Cx, Declaration, Hash128, Input, InputKey, Kind,
    KindId, Outcome, Path, Produced, Ref, Request, Snapshot, Step, Substitution, Turn,
};

use crate::toy::{self, Contented, Members};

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
