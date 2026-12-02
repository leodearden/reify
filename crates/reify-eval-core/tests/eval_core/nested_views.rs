//! A view inside a view (contract 6, last bullet; 7.7): a view-opener
//! evaluated under another's trial either follows that trial, opening its
//! view inside the outer one, or answers as it does in the state the
//! outer view was opened in; two that each read the other's unknown
//! through their own views are a ring and answer "cycle".

use std::ops::RangeInclusive;

use reify_eval_core::{
    Answer, Binding, Builder, Core, Cx, Declaration, Erased, Failure, Hash128, Input, InputKey,
    Kind, KindId, Outcome, OutsideFailure, Path, Produced, Ref, Snapshot, Step, Substitution,
    Viewed,
};

use crate::probe::{Log, Sight, probe};
use crate::toy::{self, Contented, Members, Part, Problem, Solution, Solve};

/// Reads the i64 at "given" before anything else: a failure there makes
/// it blocked by "given", and absent or a value is ignored. Then solves as
/// the toy solve does: reads the problem at "problem" and tries each
/// candidate with `toy::holds`.
struct GivenFirst;

impl Kind for GivenFirst {
    type Out = Solution;
    const ID: KindId = KindId("nested_views.given_first");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Solution> {
        let given = Ref::binding("given");
        if let Outcome::Failure(_) = cx.read::<i64>(&given).await {
            return Produced::Outcome(Outcome::Failure(Failure::BlockedBy { at: given }));
        }
        let problem = match cx.read::<Problem>(&Ref::binding("problem")).await {
            Outcome::Value(problem) => problem,
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        for candidate in &problem.candidates {
            if toy::holds(cx, candidate, problem.constraints).await {
                return Produced::Outcome(Outcome::of(Solution(candidate.clone())));
            }
        }
        Produced::Outcome(Outcome::Failure(Failure::OfKind {
            kind: Self::ID,
            code: toy::NO_CANDIDATE_HOLDS,
        }))
    }

    fn content(out: &Solution) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Σ fᵢ·xᵢ + c: reads the i64 factor at "f0", "f1", … until one reads
/// absent, each followed by its i64 term at "x0", "x1", …, then the i64 at
/// "c", zero where absent. An absent term makes it absent, and a term that
/// fails makes it blocked by that term.
struct Linear;

impl Kind for Linear {
    type Out = i64;
    const ID: KindId = KindId("nested_views.linear");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let mut sum = 0_i64;
        for index in 0_u32.. {
            let factor = match cx.read::<i64>(&Ref::binding(format!("f{index}"))).await {
                Outcome::Value(factor) => *factor,
                Outcome::Absent => break,
                Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
            };
            let term = Ref::binding(format!("x{index}"));
            match cx.read::<i64>(&term).await {
                Outcome::Value(value) => sum += factor * *value,
                Outcome::Absent => return Produced::Outcome(Outcome::Absent),
                Outcome::Failure(_) => {
                    return Produced::Outcome(Outcome::Failure(Failure::BlockedBy { at: term }));
                }
            }
        }
        let constant = match cx.read::<i64>(&Ref::binding("c")).await {
            Outcome::Value(constant) => *constant,
            _ => 0,
        };
        Produced::Outcome(Outcome::of(sum + constant))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// What one read through a view gave, rendered comparably.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Int(i64),
    Absent,
    Failed(Failure),
}

/// What a read through a view gave, and whether it depended on that
/// view's substitution.
#[derive(Debug, Clone, PartialEq)]
struct Saw {
    seen: Seen,
    depended: bool,
}

impl Saw {
    fn of(viewed: Viewed<i64>) -> Self {
        let seen = match viewed.outcome {
            Outcome::Value(value) => Seen::Int(*value),
            Outcome::Absent => Seen::Absent,
            Outcome::Failure(failure) => Seen::Failed(failure),
        };
        Saw {
            seen,
            depended: viewed.depended,
        }
    }
}

fn saw(value: i64, depended: bool) -> Saw {
    Saw {
        seen: Seen::Int(value),
        depended,
    }
}

/// What a toy solve's view supposes for `candidate`: "u0", "u1", … its
/// parts, one each.
fn supposing(candidate: &[Part]) -> Substitution {
    Substitution::of(candidate.iter().enumerate().map(|(index, part)| {
        let unknown = Ref::binding(format!("u{index}"));
        (unknown, Outcome::of(part.input()))
    }))
}

/// A solve that keeps a log of its trials instead of choosing: reads the
/// problem at "problem", then for each candidate opens a view as the toy
/// solve does and reads each of its constraints "c0", "c1", … through it
/// as i64, whatever each gives. Its value is what each read gave, per
/// candidate in order.
struct Logged;

impl Kind for Logged {
    type Out = Vec<Vec<Saw>>;
    const ID: KindId = KindId("nested_views.logged");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Vec<Vec<Saw>>> {
        let problem = match cx.read::<Problem>(&Ref::binding("problem")).await {
            Outcome::Value(problem) => problem,
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        let mut log = Vec::new();
        for candidate in &problem.candidates {
            let view = cx.suppose(supposing(candidate));
            let mut trial = Vec::new();
            for index in 0..problem.constraints {
                let constraint = Ref::binding(format!("c{index}"));
                trial.push(Saw::of(view.read::<i64>(&constraint).await));
            }
            log.push(trial);
        }
        Produced::Outcome(Outcome::of(log))
    }
}

/// Whether the i64 at "x" is greater than the i64 at "than".
struct Exceeds;

impl Kind for Exceeds {
    type Out = bool;
    const ID: KindId = KindId("nested_views.exceeds");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<bool> {
        let mut operands = Vec::new();
        for name in ["x", "than"] {
            match cx.read::<i64>(&Ref::binding(name)).await {
                Outcome::Value(value) => operands.push(*value),
                Outcome::Absent => return Produced::Outcome(Outcome::Absent),
                Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
            }
        }
        Produced::Outcome(Outcome::of(operands[0] > operands[1]))
    }

    fn content(out: &bool) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A planning node: reads the members of the scope at "of" and answers
/// how many there are, reading nothing else.
struct Planned;

impl Kind for Planned {
    type Out = i64;
    const ID: KindId = KindId("nested_views.planned");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match cx.read::<Members>(&Ref::binding("of")).await {
            Outcome::Value(members) => {
                Outcome::of(i64::try_from(members.0.len()).expect("a scope's members are few"))
            }
            Outcome::Absent => Outcome::Absent,
            Outcome::Failure(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

fn builder() -> Builder {
    toy::with_solve()
        .kind::<GivenFirst>()
        .and_then(|builder| builder.kind::<Linear>())
        .and_then(|builder| builder.kind::<Logged>())
        .and_then(|builder| builder.kind::<Exceeds>())
        .and_then(|builder| builder.kind::<Planned>())
        .and_then(|builder| builder.kind::<toy::Call>())
        .expect("the kinds of this module have ids of their own")
}

fn core() -> Core {
    builder().build()
}

/// A binding to the place `steps` down from the bound node's declarer.
fn sib(steps: &[&str]) -> Binding {
    toy::sibling(steps)
}

/// A binding to the place `steps` down from the bound node's declarer,
/// any of them an index.
fn down(steps: &[Step]) -> Binding {
    Binding::Declarer(steps.to_vec())
}

/// A binding to what the declarer's own binding `name` names.
fn passed(name: &str) -> Binding {
    Binding::Passed(Ref::binding(name))
}

fn n(name: &str) -> Step {
    Step::named(name)
}

fn i(index: u64) -> Step {
    Step::index(index)
}

/// A linear cell: Σ factor·term + `constant`.
fn linear(terms: &[(i64, Binding)], constant: i64) -> Declaration {
    let cell = terms.iter().enumerate().fold(
        Declaration::new(Linear::ID),
        |cell, (index, (factor, term))| {
            cell.bind(format!("f{index}"), toy::constant(*factor))
                .bind(format!("x{index}"), term.clone())
        },
    );
    cell.bind("c", toy::constant(constant))
}

/// Binds "problem", "u0", "u1", … and "c0", "c1", … of a solve-shaped
/// declaration of `kind`.
fn solve_of(
    kind: KindId,
    problem: Binding,
    unknowns: impl IntoIterator<Item = Binding>,
    constraints: impl IntoIterator<Item = Binding>,
) -> Declaration {
    let declaration = Declaration::new(kind).bind("problem", problem);
    let declaration = unknowns
        .into_iter()
        .enumerate()
        .fold(declaration, |declaration, (index, unknown)| {
            declaration.bind(format!("u{index}"), unknown)
        });
    constraints
        .into_iter()
        .enumerate()
        .fold(declaration, |declaration, (index, constraint)| {
            declaration.bind(format!("c{index}"), constraint)
        })
}

fn given_first(
    given: Binding,
    problem: Binding,
    unknowns: impl IntoIterator<Item = Binding>,
    constraints: impl IntoIterator<Item = Binding>,
) -> Declaration {
    solve_of(GivenFirst::ID, problem, unknowns, constraints).bind("given", given)
}

fn logged(
    problem: Binding,
    unknowns: impl IntoIterator<Item = Binding>,
    reads: impl IntoIterator<Item = Binding>,
) -> Declaration {
    solve_of(Logged::ID, problem, unknowns, reads)
}

/// A problem over one int unknown whose candidates are `values` in order.
fn ints(values: impl IntoIterator<Item = i64>, constraints: u64) -> Problem {
    toy::problem(
        values.into_iter().map(|value| vec![Part::Int(value)]),
        constraints,
    )
}

/// The inputs of root scope "root" whose one member `scope` is a scope
/// with `members`, and `others`: a scope one step below a real root, so
/// that its members' bindings name places.
fn under_root(
    scope: &str,
    members: Members,
    others: impl IntoIterator<Item = (InputKey, Input)>,
) -> Vec<(InputKey, Input)> {
    let input = format!("{scope}.members");
    let [root_members, root] = toy::root_scope("root", toy::members([(scope, toy::scope(&input))]));
    let mut inputs = vec![root_members, root, toy::named(&input, members)];
    inputs.extend(others);
    inputs
}

/// The path `steps` down from root "root".
fn path(steps: &[Step]) -> Path {
    steps
        .iter()
        .fold(toy::at("root"), |path, step| path.child(step.clone()))
}

/// The path of a member `steps` down from root "root", each step named.
fn named(steps: &[&str]) -> Path {
    toy::below("root", steps)
}

/// An answer, rendered comparably.
#[derive(Debug, Clone, PartialEq)]
enum Got {
    Int(i64),
    Solved(Vec<Part>),
    Log(Vec<Vec<Saw>>),
    Other(&'static str),
    Absent,
    Failed(Failure),
    Pending(OutsideFailure),
}

fn got(answer: Answer<Erased>) -> Got {
    let value = match answer {
        Answer::Pending(failure) => return Got::Pending(failure),
        Answer::Final(Outcome::Absent) => return Got::Absent,
        Answer::Final(Outcome::Failure(failure)) => return Got::Failed(failure),
        Answer::Final(value) => value,
    };
    if let Outcome::Value(int) = value.clone().downcast::<i64>() {
        return Got::Int(*int);
    }
    if let Outcome::Value(solution) = value.clone().downcast::<Solution>() {
        return Got::Solved(solution.0.clone());
    }
    match value.downcast::<Vec<Vec<Saw>>>() {
        Outcome::Value(log) => Got::Log((*log).clone()),
        Outcome::Failure(Failure::WrongType { found, .. }) => Got::Other(found),
        other => unreachable!("a value downcasts to a value or a wrong type, not {other:?}"),
    }
}

/// What a fresh request for `paths` on `snapshot` answers, one per path
/// in order. The run comes to rest.
fn ask(core: &mut Core, snapshot: &Snapshot, paths: &[&Path]) -> Vec<Got> {
    toy::answers_to(core, snapshot, paths)
        .into_iter()
        .map(got)
        .collect()
}

/// What a request for `paths` answers on a fresh core, on a snapshot of
/// `inputs`.
fn fresh(inputs: &[(InputKey, Input)], paths: &[&Path]) -> Vec<Got> {
    let mut core = core();
    let snapshot = core.snapshot(inputs.iter().cloned());
    ask(&mut core, &snapshot, paths)
}

/// How many results of `kind` `core`'s store holds.
fn stored(core: &Core, kind: KindId) -> usize {
    let mut count = 0;
    core.selected_store(|result| {
        count += usize::from(result.kind() == kind);
        false
    });
    count
}

fn solved(parts: &[i64]) -> Got {
    Got::Solved(parts.iter().map(|part| Part::Int(*part)).collect())
}

fn cycle() -> Got {
    Got::Failed(Failure::Cycle)
}

/// Scope G (counter-example catalogue, x scaled by 2): a's toy solve owns
/// len, trying 10 to 100 under len >= 20 and len <= 100; the guard p,
/// present while x2 > 13, declares len == x2 as two constraints; x2's
/// solve reads a planning node that reads only G's own answer, then
/// tries 16, 15, 14, 13, 12 under p's constraints and 12 <= x2 <= 16.
fn guarded_len() -> Vec<(InputKey, Input)> {
    let a = toy::members([
        (
            "s",
            toy::solve(
                toy::input("a.problem"),
                [sib(&["len"])],
                [sib(&["c0"]), sib(&["c1"])],
            ),
        ),
        ("len", toy::solved_int(sib(&["s"]), 0)),
        ("c0", linear(&[(1, sib(&["len"]))], -20)),
        ("c1", linear(&[(-1, sib(&["len"]))], 100)),
    ]);
    let p = toy::members([
        ("e0", linear(&[(1, passed("len")), (-1, passed("x2"))], 0)),
        ("e1", linear(&[(1, passed("x2")), (-1, passed("len"))], 0)),
    ]);
    let x_constraints = [
        sib(&["p", "e0"]),
        sib(&["p", "e1"]),
        sib(&["lo"]),
        sib(&["hi"]),
    ];
    let g = toy::members([
        ("a", toy::scope("a.members")),
        (
            "cond",
            Declaration::new(Exceeds::ID)
                .bind("x", sib(&["x2"]))
                .bind("than", toy::constant(13)),
        ),
        (
            "p",
            toy::guard(sib(&["cond"]), "p.members")
                .bind("len", sib(&["a", "len"]))
                .bind("x2", sib(&["x2"])),
        ),
        ("x2", toy::solved_int(sib(&["xs"]), 0)),
        (
            "xs",
            given_first(
                sib(&["plan"]),
                toy::input("x.problem"),
                [sib(&["x2"])],
                x_constraints,
            ),
        ),
        ("lo", linear(&[(1, sib(&["x2"]))], -12)),
        ("hi", linear(&[(-1, sib(&["x2"]))], 16)),
        ("plan", Declaration::new(Planned::ID).bind("of", sib(&[]))),
    ]);
    under_root(
        "g",
        g,
        [
            toy::named("a.members", a),
            toy::named("p.members", p),
            toy::named("a.problem", ints(10..=100, 2)),
            toy::named("x.problem", ints([16, 15, 14, 13, 12], 4)),
        ],
    )
}

#[test]
fn guard_that_reads_an_unknown_is_evaluated_per_trial_not_a_cycle() {
    let inputs = guarded_len();
    let (x2, len, p) = (
        named(&["g", "x2"]),
        named(&["g", "a", "len"]),
        named(&["g", "p"]),
    );
    let expected = vec![Got::Int(13), Got::Int(20), Got::Absent];

    assert_eq!(
        fresh(&inputs, &[&x2, &len, &p]),
        expected,
        "x = 6.5: at 8, 7.5 and 7 p is present and a/len == 2x fails; at 6.5 p is absent"
    );

    let mut second = core();
    let snapshot = second.snapshot(inputs);
    let first_len = ask(&mut second, &snapshot, &[&len]);
    let then = ask(&mut second, &snapshot, &[&x2, &len, &p]);
    assert_eq!(first_len, vec![Got::Int(20)]);
    assert_eq!(then, expected, "the same answers whichever is asked first");
}

/// How each solve of the mutual pair reads the other's unknown.
#[derive(Debug, Clone, Copy)]
enum Reads {
    /// Before its view, as its given.
    First,
    /// Only through its view, by its constraint.
    ThroughView,
}

/// Scopes a and b under root, each with a solve owning u over 0 to 10
/// whose one constraint is u + other - 10 >= 0. a's binding `other` names
/// b/u; b's names `b_other`.
fn mutual(reads: Reads, b_other: Binding) -> Vec<(InputKey, Input)> {
    let (unknowns, constraints) = ([sib(&["u"])], [sib(&["c"])]);
    let solve = match reads {
        Reads::First => given_first(
            passed("other"),
            toy::input("problem"),
            unknowns,
            constraints,
        ),
        Reads::ThroughView => toy::solve(toy::input("problem"), unknowns, constraints),
    };
    let side = toy::members([
        ("s", solve),
        ("u", toy::solved_int(sib(&["s"]), 0)),
        ("c", linear(&[(1, sib(&["u"])), (1, passed("other"))], -10)),
    ]);
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            (
                "a",
                toy::scope("side.members").bind("other", sib(&["b", "u"])),
            ),
            ("b", toy::scope("side.members").bind("other", b_other)),
        ]),
    );
    vec![
        members,
        root,
        toy::named("side.members", side),
        toy::named("problem", ints(0..=10, 1)),
    ]
}

#[test]
fn mutually_dependent_solves_fail_as_one_cycle_whatever_the_demand_order() {
    let (a_u, b_u) = (named(&["a", "u"]), named(&["b", "u"]));
    let (a_s, b_s) = (named(&["a", "s"]), named(&["b", "s"]));
    let blocked_by_its_solve = Got::Failed(Failure::BlockedBy {
        at: Ref::binding("solve"),
    });
    for (reads, kind, unknown) in [
        (Reads::First, GivenFirst::ID, cycle()),
        (Reads::ThroughView, Solve::ID, blocked_by_its_solve),
    ] {
        let inputs = mutual(reads, sib(&["a", "u"]));
        let all = [&a_u, &b_u, &a_s, &b_s];

        let mut first = core();
        let snapshot = first.snapshot(inputs.iter().cloned());
        ask(&mut first, &snapshot, &[&a_u]);
        ask(&mut first, &snapshot, &[&b_u]);
        let a_then_b = ask(&mut first, &snapshot, &all);

        let mut second = core();
        let snapshot = second.snapshot(inputs.iter().cloned());
        ask(&mut second, &snapshot, &[&b_u]);
        ask(&mut second, &snapshot, &[&a_u]);
        let b_then_a = ask(&mut second, &snapshot, &all);

        let mut third = core();
        let snapshot = third.snapshot(inputs);
        ask(&mut third, &snapshot, &[&a_u, &b_u]);
        let together = ask(&mut third, &snapshot, &all);

        assert_eq!(a_then_b, b_then_a, "{reads:?}: the same whatever the order");
        assert_eq!(a_then_b, together, "{reads:?}: the same asked together");
        assert_eq!(&a_then_b[2..], [cycle(), cycle()], "{reads:?}: both solves");
        assert_eq!(
            &a_then_b[..2],
            [unknown.clone(), unknown],
            "{reads:?}: an unknown on the ring answers cycle, one off it is blocked by its solve"
        );
        for core in [&first, &second, &third] {
            assert_eq!(
                stored(core, kind),
                0,
                "{reads:?}: nothing stored for a solve"
            );
        }

        let edited = mutual(reads, toy::constant(5));
        let snapshot = first.snapshot(edited.iter().cloned());
        let after = ask(&mut first, &snapshot, &[&a_u, &b_u]);
        assert_eq!(
            after,
            vec![Got::Int(5), Got::Int(5)],
            "{reads:?}: after the edit"
        );
        assert_eq!(
            after,
            fresh(&edited, &[&a_u, &b_u]),
            "{reads:?}: as a fresh core answers the edited snapshot"
        );
    }
}

/// Scopes a and b under root, each with an argument cell `other` bound to
/// the sibling's u, and a solve that reads its argument first, owning u
/// over 0 to 10 under u + other - 10 >= 0.
fn coupled_through_arguments() -> Vec<(InputKey, Input)> {
    let side = toy::members([
        (
            "s",
            given_first(
                sib(&["other"]),
                toy::input("problem"),
                [sib(&["u"])],
                [sib(&["c"])],
            ),
        ),
        ("u", toy::solved_int(sib(&["s"]), 0)),
        ("other", toy::cell_over([passed("other")])),
        ("c", linear(&[(1, sib(&["u"])), (1, sib(&["other"]))], -10)),
    ]);
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            (
                "a",
                toy::scope("side.members").bind("other", sib(&["b", "u"])),
            ),
            (
                "b",
                toy::scope("side.members").bind("other", sib(&["a", "u"])),
            ),
        ]),
    );
    vec![
        members,
        root,
        toy::named("side.members", side),
        toy::named("problem", ints(0..=10, 1)),
    ]
}

#[test]
fn solves_coupled_through_arguments_are_a_plain_ring() {
    let inputs = coupled_through_arguments();
    let paths: Vec<Path> = ["a", "b"]
        .into_iter()
        .flat_map(|side| ["s", "u", "other"].map(|member| named(&[side, member])))
        .collect();
    let every: Vec<&Path> = paths.iter().collect();
    let (a_u, b_u) = (named(&["a", "u"]), named(&["b", "u"]));

    let mut first = core();
    let snapshot = first.snapshot(inputs.iter().cloned());
    ask(&mut first, &snapshot, &[&a_u]);
    ask(&mut first, &snapshot, &[&b_u]);
    let a_first = ask(&mut first, &snapshot, &every);

    let mut second = core();
    let snapshot = second.snapshot(inputs);
    ask(&mut second, &snapshot, &[&b_u]);
    ask(&mut second, &snapshot, &[&a_u]);
    let b_first = ask(&mut second, &snapshot, &every);

    assert_eq!(a_first, vec![cycle(); 6], "every node of the ring");
    assert_eq!(a_first, b_first);
    for core in [&first, &second] {
        assert_eq!(stored(core, GivenFirst::ID), 0);
    }
}

/// Scope o under root: the outer unknown n, a cell over the input "n0"; a
/// collection `vents` of n elements, each a scope over `vent` passed the
/// count, whose pitch is 100 / count and whose solve reads its pitch
/// first, then owns angle over 0 to 100 under `constraint`; and a solve
/// over n that logs vents/[0]/angle under each of its candidates.
fn vents(vent: Members, outer: &[i64]) -> Vec<(InputKey, Input)> {
    let element = toy::scope("vent.members").bind("count", passed("count"));
    let o = toy::members([
        ("n", toy::cell(&["n0"])),
        ("vents", toy::collection(sib(&["n"]), toy::input("vent"))),
        (
            "log",
            logged(
                toy::input("n.problem"),
                [sib(&["n"])],
                [down(&[n("vents"), i(0), n("angle")])],
            ),
        ),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("vent", element),
            toy::named("vent.members", vent),
            toy::named("n0", 2_i64),
            toy::named("n.problem", ints(outer.iter().copied(), 1)),
            toy::named("angle.problem", ints(0..=100, 1)),
        ],
    )
}

/// A vent's members: its pitch, its angle and the solve that owns it,
/// whose one constraint is `constraint`, with `more`.
fn vent<'a>(
    constraint: Declaration,
    more: impl IntoIterator<Item = (&'a str, Declaration)>,
) -> Members {
    let pitch = toy::divided(toy::cell_over([toy::constant(100)]), passed("count"));
    let solve = given_first(
        sib(&["pitch"]),
        toy::input("angle.problem"),
        [sib(&["angle"])],
        [sib(&["c"])],
    );
    let mut members = toy::members([
        ("pitch", pitch),
        ("angle", toy::solved_int(sib(&["s"]), 0)),
        ("s", solve),
        ("c", constraint),
    ]);
    members.0.extend(toy::members(more).0);
    members
}

/// Scope o under root: the outer unknown w, a cell over "w0"; a scope
/// slot passed width = w, whose solve reads its width first, then owns
/// depth over 0 to 10 under depth - width >= 0; and a solve over w that
/// logs slot/depth under each of its candidates.
fn slot(outer: &[i64]) -> Vec<(InputKey, Input)> {
    let slot = toy::members([
        ("depth", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            given_first(
                passed("width"),
                toy::input("depth.problem"),
                [sib(&["depth"])],
                [sib(&["c"])],
            ),
        ),
        (
            "c",
            linear(&[(1, sib(&["depth"])), (-1, passed("width"))], 0),
        ),
    ]);
    let o = toy::members([
        ("w", toy::cell(&["w0"])),
        (
            "slot",
            toy::scope("slot.members").bind("width", sib(&["w"])),
        ),
        (
            "log",
            logged(
                toy::input("w.problem"),
                [sib(&["w"])],
                [sib(&["slot", "depth"])],
            ),
        ),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("slot.members", slot),
            toy::named("w0", 1_i64),
            toy::named("w.problem", ints(outer.iter().copied(), 1)),
            toy::named("depth.problem", ints(0..=10, 1)),
        ],
    )
}

#[test]
fn inner_solve_with_outer_dependent_inputs_follows_each_outer_trial_without_cycle() {
    let log = named(&["o", "log"]);
    let angle_over_pitch = linear(&[(1, sib(&["angle"])), (-1, sib(&["pitch"]))], 0);
    let inputs = vents(vent(angle_over_pitch, []), &[3, 4]);
    assert_eq!(
        fresh(&inputs, &[&log]),
        vec![Got::Log(vec![vec![saw(33, true)], vec![saw(25, true)]])],
        "under n := 3 the angle is at pitch 33, under n := 4 at 25"
    );

    let angle_over_q = linear(&[(1, sib(&["angle"])), (-1, sib(&["q"]))], 0);
    let q = linear(&[(2, sib(&["pitch"]))], 0);
    let inputs = vents(vent(angle_over_q, [("q", q)]), &[3, 4]);
    assert_eq!(
        fresh(&inputs, &[&log]),
        vec![Got::Log(vec![vec![saw(66, true)], vec![saw(50, true)]])],
        "a cell over the pitch, read through the inner view, follows too"
    );

    assert_eq!(
        fresh(&slot(&[3, 5]), &[&log]),
        vec![Got::Log(vec![vec![saw(3, true)], vec![saw(5, true)]])],
        "Example 11: Slot(width = w) solves its depth under each w"
    );
}

#[test]
fn element_solve_independent_of_the_count_answers_under_every_count_trial() {
    let angle_at = |index| down(&[n("vents"), i(index), n("angle")]);
    let vent = toy::members([
        ("angle", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            toy::solve(
                toy::input("angle.problem"),
                [sib(&["angle"])],
                [sib(&["c0"]), sib(&["c1"])],
            ),
        ),
        ("c0", linear(&[(1, sib(&["angle"]))], -30)),
        ("c1", linear(&[(-1, sib(&["angle"]))], 30)),
    ]);
    let o = toy::members([
        ("n", toy::cell(&["n0"])),
        ("vents", toy::collection(sib(&["n"]), toy::input("vent"))),
        ("total", toy::cell_over((0..4).map(angle_at))),
        (
            "log",
            logged(
                toy::input("n.problem"),
                [sib(&["n"])],
                [sib(&["total"])].into_iter().chain((0..4).map(angle_at)),
            ),
        ),
    ]);
    let inputs = under_root(
        "o",
        o,
        [
            toy::named("vent", toy::scope("vent.members")),
            toy::named("vent.members", vent),
            toy::named("n0", 2_i64),
            toy::named("n.problem", ints([3, 4], 5)),
            toy::named("angle.problem", ints(0..=100, 2)),
        ],
    );
    let absent = Saw {
        seen: Seen::Absent,
        depended: true,
    };
    let under_three = vec![
        saw(90, true),
        saw(30, true),
        saw(30, true),
        saw(30, true),
        absent,
    ];
    let under_four = vec![
        saw(120, true),
        saw(30, true),
        saw(30, true),
        saw(30, true),
        saw(30, true),
    ];

    assert_eq!(
        fresh(&inputs, &[&named(&["o", "log"])]),
        vec![Got::Log(vec![under_three, under_four])],
        "each present vent answers 30 under each count, and the total sums n of them"
    );
}

/// Scope o under root: the outer solve over w and v, whose constraints
/// hold where slot/d is 7; and the scope slot passed width = w and vv = v,
/// whose solve reads its width first and owns d over 0 to 20 under
/// d >= width and d >= a cell over vv, which it reads only through its
/// view.
fn width_and_another_part() -> Vec<(InputKey, Input)> {
    let slot = toy::members([
        ("d", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            given_first(
                passed("width"),
                toy::input("d.problem"),
                [sib(&["d"])],
                [sib(&["c0"]), sib(&["c1"])],
            ),
        ),
        ("c0", linear(&[(1, sib(&["d"])), (-1, passed("width"))], 0)),
        ("c1", linear(&[(1, sib(&["d"])), (-1, sib(&["cv"]))], 0)),
        ("cv", toy::cell_over([passed("vv")])),
    ]);
    let o = toy::members([
        ("w", toy::solved_int(sib(&["outer"]), 0)),
        ("v", toy::solved_int(sib(&["outer"]), 1)),
        (
            "outer",
            toy::solve(
                toy::input("outer.problem"),
                [sib(&["w"]), sib(&["v"])],
                [sib(&["e0"]), sib(&["e1"])],
            ),
        ),
        ("e0", linear(&[(1, sib(&["slot", "d"]))], -7)),
        ("e1", linear(&[(-1, sib(&["slot", "d"]))], 7)),
        (
            "slot",
            toy::scope("slot.members")
                .bind("width", sib(&["w"]))
                .bind("vv", sib(&["v"])),
        ),
    ]);
    let pairs = [(5, 9), (8, 2), (3, 7), (7, 1)];
    let candidates = pairs.map(|(w, v)| vec![Part::Int(w), Part::Int(v)]);
    under_root(
        "o",
        o,
        [
            toy::named("slot.members", slot),
            toy::named("outer.problem", toy::problem(candidates, 2)),
            toy::named("d.problem", ints(0..=20, 2)),
        ],
    )
}

#[test]
fn inner_solve_follows_outer_trial_when_its_view_reads_another_part_of_the_outer_substitution() {
    let inputs = width_and_another_part();
    let (w, v, d, outer) = (
        named(&["o", "w"]),
        named(&["o", "v"]),
        named(&["o", "slot", "d"]),
        named(&["o", "outer"]),
    );
    let every = [&w, &v, &d, &outer];
    let expected = vec![Got::Int(3), Got::Int(7), Got::Int(7), solved(&[3, 7])];

    let mut outer_first = core();
    let snapshot = outer_first.snapshot(inputs.iter().cloned());
    ask(&mut outer_first, &snapshot, &[&w, &v]);
    ask(&mut outer_first, &snapshot, &[&d]);
    assert_eq!(
        ask(&mut outer_first, &snapshot, &every),
        expected,
        "d is max(w, v): 9 under (5, 9), 8 under (8, 2), 7 under (3, 7)"
    );

    let mut inner_first = core();
    let snapshot = inner_first.snapshot(inputs);
    ask(&mut inner_first, &snapshot, &[&d]);
    ask(&mut inner_first, &snapshot, &[&w, &v]);
    assert_eq!(ask(&mut inner_first, &snapshot, &every), expected);
}

/// Scope o under root: the outer solve over len, trying 40 to 60, whose
/// constraint is a cell over inner/k; and the scope inner passed len,
/// whose solve reads len first and owns k over 0 to 5 under k == 2 and
/// len + k == 50.
fn infeasible_but_one() -> Vec<(InputKey, Input)> {
    let inner = toy::members([
        ("k", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            given_first(
                passed("len"),
                toy::input("k.problem"),
                [sib(&["k"])],
                ["c0", "c1", "c2", "c3"].map(|c| sib(&[c])),
            ),
        ),
        ("c0", linear(&[(1, sib(&["k"]))], -2)),
        ("c1", linear(&[(-1, sib(&["k"]))], 2)),
        ("c2", linear(&[(1, passed("len")), (1, sib(&["k"]))], -50)),
        ("c3", linear(&[(-1, passed("len")), (-1, sib(&["k"]))], 50)),
    ]);
    let o = toy::members([
        ("len", toy::solved_int(sib(&["outer"]), 0)),
        (
            "outer",
            toy::solve(toy::input("len.problem"), [sib(&["len"])], [sib(&["ck"])]),
        ),
        ("ck", toy::cell_over([sib(&["inner", "k"])])),
        (
            "inner",
            toy::scope("inner.members").bind("len", sib(&["len"])),
        ),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("inner.members", inner),
            toy::named("len.problem", ints(40..=60, 1)),
            toy::named("k.problem", ints(0..=5, 4)),
        ],
    )
}

#[test]
fn inner_solve_infeasible_under_all_but_one_outer_trial_is_found_by_the_outer_solve() {
    let inputs = infeasible_but_one();
    let (len, k) = (named(&["o", "len"]), named(&["o", "inner", "k"]));

    let mut len_first = core();
    let snapshot = len_first.snapshot(inputs.iter().cloned());
    let len_then = ask(&mut len_first, &snapshot, &[&len]);
    let then_k = ask(&mut len_first, &snapshot, &[&k]);
    assert_eq!((len_then, then_k), (vec![Got::Int(48)], vec![Got::Int(2)]));

    let mut k_first = core();
    let snapshot = k_first.snapshot(inputs);
    let k_then = ask(&mut k_first, &snapshot, &[&k]);
    let then_len = ask(&mut k_first, &snapshot, &[&len]);
    assert_eq!((k_then, then_len), (vec![Got::Int(2)], vec![Got::Int(48)]));
}

/// Scope o under root: the outer unknown n, a cell over "n0" = 2; and a
/// solve over n that logs `read` under the candidate 5; with `more`
/// members and `inputs`.
fn logged_over_n<'a>(
    read: Binding,
    more: impl IntoIterator<Item = (&'a str, Declaration)>,
    inputs: impl IntoIterator<Item = (InputKey, Input)>,
) -> Vec<(InputKey, Input)> {
    let mut o = toy::members([
        ("n", toy::cell(&["n0"])),
        (
            "log",
            logged(toy::input("n.problem"), [sib(&["n"])], [read]),
        ),
    ]);
    o.0.extend(toy::members(more).0);
    let mut all = vec![
        toy::named("n0", 2_i64),
        toy::named("n.problem", ints([5], 1)),
        toy::named("k.problem", ints(0..=9, 1)),
    ];
    all.extend(inputs);
    under_root("o", o, all)
}

/// A scope's members: a toy solve owning k over 0 to 9 under k >= the
/// i64 its declarer's binding `bound` names.
fn k_at_least(bound: &str) -> Members {
    toy::members([
        ("k", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            toy::solve(toy::input("k.problem"), [sib(&["k"])], [sib(&["c"])]),
        ),
        ("c", linear(&[(1, sib(&["k"])), (-1, passed(bound))], 0)),
    ])
}

// Records the limit of contract 6, "A view inside a view": under n := 5
// the state gives k = 5. #10893 will change this test to give the state
// under the trial or a named failure.
#[test]
fn a_view_opener_that_took_in_nothing_of_the_outer_trial_answers_as_in_the_surrounding_state() {
    let inputs = logged_over_n(
        sib(&["d", "k"]),
        [("d", toy::scope("d.members").bind("n", sib(&["n"])))],
        [toy::named("d.members", k_at_least("n"))],
    );
    let (log, k) = (named(&["o", "log"]), named(&["o", "d", "k"]));

    assert_eq!(
        fresh(&inputs, &[&log, &k]),
        vec![Got::Log(vec![vec![saw(2, false)]]), Got::Int(2)],
        "d's solve read only its problem before its view: under n := 5 it answers the \
         snapshot's k, which did not depend on the outer trial"
    );
}

#[test]
fn a_view_opener_declared_under_an_outer_trial_opens_its_view_inside_the_outer_one() {
    let element = toy::scope("elem.members").bind("count", passed("count"));
    let inputs = logged_over_n(
        down(&[n("elems"), i(0), n("k")]),
        [("elems", toy::collection(sib(&["n"]), toy::input("elem")))],
        [
            toy::named("elem", element),
            toy::named("elem.members", k_at_least("count")),
        ],
    );
    let (log, k) = (
        named(&["o", "log"]),
        path(&[n("o"), n("elems"), i(0), n("k")]),
    );

    assert_eq!(
        fresh(&inputs, &[&log, &k]),
        vec![Got::Log(vec![vec![saw(5, true)]]), Got::Int(2)],
        "the element's solve follows the trial n := 5: its constraint sees the outer \
         candidate through its own view"
    );
}

#[test]
fn a_read_of_the_outer_solve_s_path_under_a_view_nested_in_its_own_is_a_cycle() {
    let element = toy::scope("elem.members").bind("m", passed("m"));
    let o = toy::members([
        ("n", toy::solved_int(sib(&["outer"]), 0)),
        ("m", toy::solved_int(sib(&["outer"]), 0)),
        (
            "outer",
            toy::solve(
                toy::input("n.problem"),
                [sib(&["n"])],
                [down(&[n("elems"), i(0), n("k")])],
            ),
        ),
        (
            "elems",
            toy::collection(sib(&["n"]), toy::input("elem")).bind("m", sib(&["m"])),
        ),
    ]);
    let inputs = under_root(
        "o",
        o,
        [
            toy::named("elem", element),
            toy::named("elem.members", k_at_least("m")),
            toy::named("n.problem", ints([1, 2], 1)),
            toy::named("k.problem", ints(0..=9, 1)),
        ],
    );

    let outer = named(&["o", "outer"]);
    assert_eq!(
        fresh(&inputs, &[&outer]),
        vec![cycle()],
        "the element's constraint reads m, which reads the outer solve: under the inner view \
         that path awaits the running outer solve"
    );
}

/// Scope o under root: the outer toy solve a over n, trying 1 to 6, whose
/// one constraint holds where b/m >= 5; and the scope b passed n, whose
/// solve reads n first, so that it follows each of a's trials, and owns m
/// over 0 to 10 under m == q, a cell over n and the input "k", which
/// nothing else reads.
fn outer_over_what_inner_trials_read(k: i64) -> Vec<(InputKey, Input)> {
    let b = toy::members([
        ("m", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            given_first(
                passed("n"),
                toy::input("m.problem"),
                [sib(&["m"])],
                [sib(&["c0"]), sib(&["c1"])],
            ),
        ),
        ("q", toy::cell_over([passed("n"), toy::input("k")])),
        ("c0", linear(&[(1, sib(&["m"])), (-1, sib(&["q"]))], 0)),
        ("c1", linear(&[(1, sib(&["q"])), (-1, sib(&["m"]))], 0)),
    ]);
    let o = toy::members([
        ("n", toy::solved_int(sib(&["a"]), 0)),
        (
            "a",
            toy::solve(toy::input("a.problem"), [sib(&["n"])], [sib(&["c"])]),
        ),
        ("c", linear(&[(1, sib(&["b", "m"]))], -5)),
        ("b", toy::scope("b.members").bind("n", sib(&["n"]))),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("b.members", b),
            toy::named("a.problem", ints(1..=6, 1)),
            toy::named("m.problem", ints(0..=10, 2)),
            toy::named("k", k),
        ],
    )
}

#[test]
fn an_outer_solve_runs_again_after_an_edit_only_its_inner_solve_s_trials_read() {
    let n = named(&["o", "n"]);
    let mut core = core();
    let snapshot = core.snapshot(outer_over_what_inner_trials_read(2));
    assert_eq!(
        ask(&mut core, &snapshot, &[&n]),
        vec![Got::Int(3)],
        "the first n with n + 2 >= 5"
    );
    let runs = core.counters().body_runs(Solve::ID);

    let edited = outer_over_what_inner_trials_read(3);
    let snapshot = core.snapshot(edited.iter().cloned());
    assert_eq!(
        ask(&mut core, &snapshot, &[&n]),
        vec![Got::Int(2)],
        "k reaches the outer solve only through what its inner solve's trials read"
    );
    assert_eq!(ask(&mut core, &snapshot, &[&n]), fresh(&edited, &[&n]));
    assert!(
        core.counters().body_runs(Solve::ID) > runs,
        "the outer solve ran again after the edit"
    );
}

/// The input "calls": one site at [1], not looping, declaring a toy cell
/// given the call's sum plus `offset`.
fn calls(offset: i64) -> (InputKey, Input) {
    let site = toy::site(&[1], false, offset, Declaration::new(toy::Cell::ID));
    toy::named("calls", toy::Calls(vec![site]))
}

/// The child b's call declares at its one site.
fn call_child() -> Binding {
    down(&[n("call"), toy::call_step(&[1], None)])
}

/// Scope o under root: the outer toy solve a over n, whose one candidate
/// is 2 and whose one constraint, a linear cell with factor 0 over b/m,
/// reads the inner unknown through a's view and holds whatever m is; and
/// the scope b passed n, whose solve reads n first, so that it follows a's
/// trial, and owns m over `candidates` under c0 = `constraint`. b's call
/// adds what `term` names, and its sites are the input "calls" at
/// `offset`.
fn call_under_nested_trials(
    term: Binding,
    constraint: Declaration,
    candidates: RangeInclusive<i64>,
    offset: i64,
) -> Vec<(InputKey, Input)> {
    let b = toy::members([
        ("m", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            given_first(
                passed("n"),
                toy::input("m.problem"),
                [sib(&["m"])],
                [sib(&["c0"])],
            ),
        ),
        ("call", toy::call([term], toy::input("calls"))),
        ("c0", constraint),
    ]);
    let o = toy::members([
        ("n", toy::solved_int(sib(&["a"]), 0)),
        (
            "a",
            toy::solve(toy::input("a.problem"), [sib(&["n"])], [sib(&["c"])]),
        ),
        ("c", linear(&[(0, sib(&["b", "m"]))], 0)),
        ("b", toy::scope("b.members").bind("n", sib(&["n"]))),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("b.members", b),
            toy::named("a.problem", ints([2], 1)),
            toy::named("m.problem", ints(candidates, 1)),
            calls(offset),
        ],
    )
}

/// Asks for b/m and n on `core` at `offset`, checks the precondition that
/// the trial which held dropped b's call, and returns what b/m and n gave
/// once "calls" is edited to `edited`, with what a fresh core gives there.
fn after_an_edit_to_the_call_s_sites(
    inputs: impl Fn(i64) -> Vec<(InputKey, Input)>,
    offset: i64,
    before: [Got; 3],
    edited: i64,
) -> (Vec<Got>, Vec<Got>) {
    let (m, n, call) = (
        named(&["o", "b", "m"]),
        named(&["o", "n"]),
        named(&["o", "b", "call"]),
    );
    let [m_before, n_before, call_before] = before;
    let mut core = core();
    let snapshot = core.snapshot(inputs(offset));
    assert_eq!(
        ask(&mut core, &snapshot, &[&m, &n]),
        vec![m_before, n_before]
    );
    let call_runs = core.counters().body_runs(toy::Call::ID);
    assert_eq!(ask(&mut core, &snapshot, &[&call]), vec![call_before]);
    assert_eq!(
        core.counters().body_runs(toy::Call::ID),
        call_runs + 1,
        "the trial that held dropped the call as it declared the child c0 read, so no run \
         of it there was filed: the precondition of this case"
    );

    let changed = inputs(edited);
    let snapshot = core.snapshot(changed.iter().cloned());
    let after = ask(&mut core, &snapshot, &[&m, &n]);
    (after, fresh(&changed, &[&m, &n]))
}

#[test]
fn a_stored_inner_solve_is_not_found_after_an_edit_to_what_a_call_dropped_under_its_nested_trials_read()
 {
    let over_m = |offset| {
        let c0 = toy::cell_over([toy::constant(-3), call_child()]);
        call_under_nested_trials(sib(&["m"]), c0, 1..=4, offset)
    };
    let (after, fresh) =
        after_an_edit_to_the_call_s_sites(over_m, 0, [Got::Int(3), Got::Int(2), Got::Int(6)], 5);
    assert_eq!(
        after,
        vec![Got::Int(1), Got::Int(2)],
        "c0 = m + 5 - 3 first holds at m = 1: the call read m, the inner view's own \
         unknown, and the sites, which changed"
    );
    assert_eq!(after, fresh, "as a fresh core answers the edited snapshot");
}

#[test]
fn a_call_dropped_under_a_nested_view_that_depended_only_on_the_outer_trial_is_pinned_by_its_child_s_content()
 {
    let over_n = |offset| {
        let c0 = linear(&[(1, sib(&["m"])), (-1, call_child())], 0);
        call_under_nested_trials(passed("n"), c0, 0..=9, offset)
    };
    let (after, fresh) =
        after_an_edit_to_the_call_s_sites(over_n, 0, [Got::Int(2), Got::Int(2), Got::Int(4)], 1);
    assert_eq!(
        after,
        vec![Got::Int(3), Got::Int(2)],
        "m - (n + 1) first holds at m = 3: the call read only n, the outer trial's, but \
         the child c0 read changed"
    );
    assert_eq!(after, fresh, "as a fresh core answers the edited snapshot");
}

/// Scope o under root: the outer toy solve a over n, trying 1 to 6, whose
/// constraints c0 and c1 hold where b1/m >= 5 and b2/m >= 5. Scopes b1
/// and b2 share one source of members and are each passed n, their own m
/// as the argument x and their own d as the argument limit. Their solve s
/// reads n first, so that it follows each of a's trials, and owns its
/// unknown x under its one constraint limit, both read through passed-along
/// bindings. dI = bI/m - n + `limits`[I], so bI/m = n - `limits`[I]. With
/// `unrelated`, the input "unrelated" is set, which nothing reads.
fn argument_solves_under_outer_trials(limits: [i64; 2], unrelated: bool) -> Vec<(InputKey, Input)> {
    let b = toy::members([
        ("m", toy::solved_int(sib(&["s"]), 0)),
        (
            "s",
            given_first(
                passed("n"),
                toy::input("m.problem"),
                [passed("x")],
                [passed("limit")],
            ),
        ),
    ]);
    let instance = |name: &str, limit: &str| {
        toy::scope("b.members")
            .bind("n", sib(&["n"]))
            .bind("x", sib(&[name, "m"]))
            .bind("limit", sib(&[limit]))
    };
    let o = toy::members([
        ("n", toy::solved_int(sib(&["a"]), 0)),
        (
            "a",
            toy::solve(
                toy::input("a.problem"),
                [sib(&["n"])],
                [sib(&["c0"]), sib(&["c1"])],
            ),
        ),
        ("c0", linear(&[(1, sib(&["b1", "m"]))], -5)),
        ("c1", linear(&[(1, sib(&["b2", "m"]))], -5)),
        (
            "d1",
            linear(&[(1, sib(&["b1", "m"])), (-1, sib(&["n"]))], limits[0]),
        ),
        (
            "d2",
            linear(&[(1, sib(&["b2", "m"])), (-1, sib(&["n"]))], limits[1]),
        ),
        ("b1", instance("b1", "d1")),
        ("b2", instance("b2", "d2")),
    ]);
    let mut others = vec![
        toy::named("b.members", b),
        toy::named("a.problem", ints(1..=6, 2)),
        toy::named("m.problem", ints(0..=10, 1)),
    ];
    if unrelated {
        others.push(toy::named("unrelated", 1_i64));
    }
    under_root("o", o, others)
}

#[test]
fn sibling_solves_whose_unknown_and_constraint_are_arguments_answer_under_an_outer_solve_s_trials_as_a_fresh_core_does()
 {
    let n = named(&["o", "n"]);
    let m = [named(&["o", "b1", "m"]), named(&["o", "b2", "m"])];
    let expected = |limits: [i64; 2], path: &Path| match m.iter().position(|at| at == path) {
        Some(slot) => Got::Int(5 - limits[slot]),
        None => Got::Int(5),
    };
    let [m1, m2] = &m;
    for (order_name, order) in [
        ("n, b1/m, b2/m", [&n, m1, m2]),
        ("b2/m, b1/m, n", [m2, m1, &n]),
        ("b1/m, b2/m, n", [m1, m2, &n]),
        ("b2/m, n, b1/m", [m2, &n, m1]),
    ] {
        let mut core = core();
        for (snapshot_name, limits, unrelated) in [
            ("the base", [0, -2], false),
            ("the base with an unrelated input", [0, -2], true),
            ("the limits swapped", [-2, 0], false),
        ] {
            let inputs = argument_solves_under_outer_trials(limits, unrelated);
            let snapshot = core.snapshot(inputs.iter().cloned());
            for path in order {
                let case = format!("in the order {order_name}, on {snapshot_name}, at {path:?}");
                let answer = ask(&mut core, &snapshot, &[path]);
                assert_eq!(answer, fresh(&inputs, &[path]), "{case}");
                assert_eq!(answer, vec![expected(limits, path)], "{case}");
            }
        }
    }
}

/// A read's sight, flagged `depended`.
fn sighted(sight: Sight, depended: bool) -> Saw {
    Saw { sight, depended }
}

/// A read that found another probe's log of `trials`, flagged
/// `depended`.
fn saw_log(trials: Vec<Vec<Saw>>, depended: bool) -> Saw {
    sighted(Sight::Log(Log(trials)), depended)
}

/// Scope o under root: the unknown n, a cell over "n0" = 2; a cell over n,
/// a cell over the input "i0", and a cell over n divided by zero; and the
/// probe log over n, trying 3 and 4, which reads those three and the
/// member none, which nothing declares.
fn probe_over_n() -> Vec<(InputKey, Input)> {
    let o = toy::members([
        ("n", toy::cell(&["n0"])),
        ("over_n", toy::cell_over([sib(&["n"])])),
        ("over_input", toy::cell(&["i0"])),
        (
            "by_zero",
            toy::divided(toy::cell_over([sib(&["n"])]), toy::constant(0)),
        ),
        (
            "log",
            probe(
                toy::input("n.problem"),
                [sib(&["n"])],
                ["over_n", "over_input", "none", "by_zero"].map(|read| sib(&[read])),
            ),
        ),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("n0", 2_i64),
            toy::named("i0", 7_i64),
            toy::named("n.problem", ints([3, 4], 4)),
        ],
    )
}

#[test]
fn a_read_through_a_view_tells_whether_it_depended_on_the_view_s_substitution() {
    let by_zero = Sight::Failed(Failure::OfKind {
        kind: toy::Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    });
    let under = |n: i64| {
        vec![
            saw(n, true),
            saw(7, false),
            sighted(Sight::Absent, false),
            sighted(by_zero.clone(), true),
        ]
    };
    assert_eq!(
        fresh(&probe_over_n(), &[&named(&["o", "log"])]),
        vec![Got::Log(Log(vec![under(3), under(4)]))],
        "a cell over n and its failure depended on the trial; a cell over an input and a \
         place nothing declares did not"
    );
}

/// Scope o under root: the outer unknown n, a cell over "n0" = 1; a
/// collection elems of n elements, each a scope passed arg = the count,
/// whose probe q over its own unknown k reads a cell over k (own), a cell
/// over arg (outer) and a cell over both; a scope d over inputs only,
/// whose probe dq over its own unknown dk reads a cell over dk; and the
/// probe log over n, trying 1 and 2, which reads elems/[0]/q and d/dq.
fn probes_inside_a_probe() -> Vec<(InputKey, Input)> {
    let element = toy::scope("elem.members").bind("arg", passed("count"));
    let elem = toy::members([
        (
            "q",
            probe(
                toy::input("q.problem"),
                [sib(&["k"])],
                ["own", "outer", "both"].map(|read| sib(&[read])),
            ),
        ),
        ("k", toy::cell(&["k0"])),
        ("own", toy::cell_over([sib(&["k"])])),
        ("outer", toy::cell_over([passed("arg")])),
        ("both", toy::cell_over([sib(&["k"]), passed("arg")])),
    ]);
    let d = toy::members([
        (
            "dq",
            probe(toy::input("dq.problem"), [sib(&["dk"])], [sib(&["dc"])]),
        ),
        ("dk", toy::cell(&["dk0"])),
        ("dc", toy::cell_over([sib(&["dk"])])),
    ]);
    let o = toy::members([
        ("n", toy::cell(&["n0"])),
        ("elems", toy::collection(sib(&["n"]), toy::input("elem"))),
        ("d", toy::scope("d.members")),
        (
            "log",
            probe(
                toy::input("n.problem"),
                [sib(&["n"])],
                [down(&[n("elems"), i(0), n("q")]), sib(&["d", "dq"])],
            ),
        ),
    ]);
    under_root(
        "o",
        o,
        [
            toy::named("elem", element),
            toy::named("elem.members", elem),
            toy::named("d.members", d),
            toy::named("n0", 1_i64),
            toy::named("k0", 0_i64),
            toy::named("dk0", 0_i64),
            toy::named("n.problem", ints([1, 2], 2)),
            toy::named("q.problem", ints([10, 20], 3)),
            toy::named("dq.problem", ints([5], 1)),
        ],
    )
}

#[test]
fn a_read_through_a_view_inside_a_view_tells_whether_it_depended_on_that_view_s_own_substitution()
 {
    let inputs = probes_inside_a_probe();
    let (log, q) = (
        named(&["o", "log"]),
        path(&[n("o"), n("elems"), i(0), n("q")]),
    );
    let q_under = |count: i64| {
        [10, 20]
            .map(|k| vec![saw(k, true), saw(count, false), saw(k + count, true)])
            .to_vec()
    };
    let dq = vec![vec![saw(5, true)]];
    let under = |count: i64| vec![saw_log(q_under(count), true), saw_log(dq.clone(), false)];
    let expected = vec![
        Got::Log(Log(vec![under(1), under(2)])),
        Got::Log(Log(q_under(1))),
    ];

    assert_eq!(
        fresh(&inputs, &[&log, &q]),
        expected,
        "q follows each outer trial and flags what depended on its own k: outer read only \
         the outer n. dq took in nothing of the outer trial and answers its snapshot log, \
         which did not depend on it"
    );

    let mut q_first = core();
    let snapshot = q_first.snapshot(inputs);
    ask(&mut q_first, &snapshot, &[&q]);
    assert_eq!(
        ask(&mut q_first, &snapshot, &[&log, &q]),
        expected,
        "the same answers whichever is asked first"
    );
}
