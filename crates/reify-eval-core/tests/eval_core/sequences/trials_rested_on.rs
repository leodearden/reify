//! What a solve's trials rested on, as the reference interpreter decides
//! it by its own rule (contract 6, sixth bullet), from what each trial
//! read and with no code shared with the core: the census compares a
//! solve's set in an edited snapshot with its set in the snapshot edited
//! from, to count the edits a stored solve is checked against.
//!
//! In a trial, a path depended on the substitution if the view supposes
//! it, if its parent did (its declaration came from that answer), if a
//! place its work reached did or is the solve's own path, or if a passed
//! binding it read walked through a declarer whose parent did. A member is
//! an independent path that a path which depended reached, or that the
//! solve read through the view; the independent parent of a path which
//! depended, or of a declarer such a path read through; or an input such a
//! path read: each with what it answered. A set is not filed where a path
//! which depended answered "cycle" or a limit failure, facts about paths
//! no later check re-derives, nor where a solve ran trials inside a trial,
//! whose reads the outer trial's set does not see (contract 6, a view
//! inside a view). A call a trial dropped, its run stopped once it
//! declared a child the trial read with no read of the call itself
//! (contract 10), counts as a path of the trial as though it had answered:
//! it depended by the same rule, and where it did, the inputs it read are
//! members.
//!
//! The census also compares a solve with the same member of a sibling
//! instance answered earlier: alike before their views, but declared
//! otherwise on the path a trial read a passed argument through.

use std::collections::{BTreeMap, BTreeSet};

use reify_eval_core::Failure;

use super::design::{Decl, Key, ModelPath, ModelRef};
use super::expected::{Expect, Expected};
use super::reach::Shape;
use super::reference::{Reference, Trial};

/// A place a solve's trials rested on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Member {
    Node(ModelPath),
    Input(Key),
}

/// What every trial of one solve rested on, and what the solve answered.
#[derive(Debug, Clone, PartialEq)]
pub struct RestedOn {
    answer: Expect,
    /// Each member, with what it answered in the first trial that read it.
    members: BTreeMap<Member, Expect>,
    /// Every path that depended on the substitution in some trial.
    depended: BTreeSet<ModelPath>,
    /// The input members a call that depended read in a trial that
    /// dropped it.
    read_by_dropped_calls: BTreeSet<Member>,
    /// The input members a path that depended and answered read.
    read_by_answered_paths: BTreeSet<Member>,
    /// Whether no path that depended answered a fact about paths.
    filed: bool,
}

impl RestedOn {
    /// What the trials the solve at `solve` ran in `reference` rested on;
    /// none where the solve's answer cannot be judged.
    pub fn of(reference: &mut Reference, solve: &ModelPath) -> Option<Self> {
        let mut rested_on = RestedOn {
            answer: reference.answer(solve).ok()?.outcome,
            members: BTreeMap::new(),
            depended: BTreeSet::new(),
            read_by_dropped_calls: BTreeSet::new(),
            read_by_answered_paths: BTreeSet::new(),
            filed: true,
        };
        for trial in reference.trials(solve) {
            rested_on.add(trial, solve);
        }
        Some(rested_on)
    }

    /// Whether `member` is an input that only calls the trials dropped
    /// read, so that a record of the trials holding no dropped call's
    /// reads would not hold it.
    fn read_only_by_dropped_calls(&self, member: &Member) -> bool {
        self.read_by_dropped_calls.contains(member) && !self.read_by_answered_paths.contains(member)
    }

    /// Adds what `trial`, of the solve at `solve`, rested on.
    fn add(&mut self, trial: &Trial, solve: &ModelPath) {
        let answers: BTreeMap<&ModelPath, &Expected> = trial.answers().collect();
        let dropped = dropped_calls(trial, &answers);
        let paths: BTreeSet<&ModelPath> = answers.keys().copied().chain(dropped.clone()).collect();
        let depended = depended(trial, solve, &paths);
        let reference = trial.reference();
        if reference.solves_tried().next().is_some() {
            self.filed = false;
        }
        let mut nodes: Vec<&ModelPath> = trial.demand().iter().collect();
        let mut parents = Vec::new();
        for path in &depended {
            if answers
                .get(path)
                .is_some_and(|answer| is_about_paths(&answer.outcome))
            {
                self.filed = false;
            }
            nodes.extend(
                reference
                    .reached_by(path)
                    .iter()
                    .map(|reached| reached.path()),
            );
            parents.extend(path.parent().map(|(parent, _)| parent));
            let through = reference.read_through_by(path);
            parents.extend(through.filter_map(|declarer| Some(declarer.parent()?.0)));
            for key in reference.inputs_read_by(path) {
                let member = Member::Input(key.clone());
                let readers = if dropped.contains(path) {
                    &mut self.read_by_dropped_calls
                } else {
                    &mut self.read_by_answered_paths
                };
                readers.insert(member.clone());
                self.members
                    .entry(member)
                    .or_insert_with(|| reference.input(key));
            }
        }
        for path in nodes.into_iter().chain(&parents) {
            if depended.contains(path) {
                continue;
            }
            if let Some(answer) = answers.get(path) {
                let member = Member::Node(path.clone());
                self.members
                    .entry(member)
                    .or_insert_with(|| answer.outcome.clone());
            }
        }
        self.depended.extend(depended);
    }
}

/// The calls of `trial` whose run declared a child but that it did not
/// answer, `answers` holding each path it answered: each stopped once it
/// declared a child the trial read, and nothing read the call itself.
fn dropped_calls<'a>(
    trial: &'a Trial,
    answers: &BTreeMap<&ModelPath, &Expected>,
) -> BTreeSet<&'a ModelPath> {
    trial
        .reference()
        .calls_that_declared()
        .filter(|call| !answers.contains_key(call))
        .collect()
}

/// The paths of `trial`, of the solve at `solve`, that depended on its
/// substitution, among `paths`: each path it answered and each call it
/// dropped.
fn depended(trial: &Trial, solve: &ModelPath, paths: &BTreeSet<&ModelPath>) -> BTreeSet<ModelPath> {
    let reference = trial.reference();
    let mut depended: BTreeSet<ModelPath> = trial.supposed().cloned().collect();
    loop {
        let on = |path: &ModelPath| path == solve || depended.contains(path);
        let depends = |path: &ModelPath| {
            let parent_depended = path.parent().is_some_and(|(parent, _)| on(&parent));
            let reached = reference
                .reached_by(path)
                .iter()
                .any(|reached| on(reached.path()));
            let through = reference
                .read_through_by(path)
                .any(|declarer| declarer.parent().is_some_and(|(parent, _)| on(&parent)));
            parent_depended || reached || through
        };
        let more: Vec<ModelPath> = paths
            .iter()
            .copied()
            .filter(|path| !depended.contains(*path) && depends(path))
            .cloned()
            .collect();
        if more.is_empty() {
            return depended;
        }
        depended.extend(more);
    }
}

/// Whether `outcome` is a fact about paths: "cycle" or a limit failure.
fn is_about_paths(outcome: &Expect) -> bool {
    matches!(
        outcome,
        Expect::Failure(Failure::Cycle | Failure::TooDeep { .. } | Failure::TooManyChildren { .. })
    )
}

/// The shapes an edit reached for one solve whose reads before its view
/// are the same on both sides of it: `earlier` is what its trials rested
/// on in the snapshot edited from, `later` in the edited snapshot, and
/// `now` what a member answers in the edited snapshot. None where the
/// earlier set was not filed, as nothing then checks it.
pub fn edit_shapes(
    earlier: &RestedOn,
    later: &RestedOn,
    mut now: impl FnMut(&Member) -> Option<Expect>,
) -> Vec<Shape> {
    if !earlier.filed {
        return Vec::new();
    }
    let came_to_depend =
        |member: &Member| matches!(member, Member::Node(path) if later.depended.contains(path));
    let mut shapes = Vec::new();
    if earlier.members == later.members {
        shapes.push(Shape::RestedOnUnchanged);
    }
    if earlier.members.keys().any(came_to_depend) {
        shapes.push(Shape::RestedOnMemberCameToDepend);
    }
    let mut changed =
        |member: &Member, was: &Expect| now(member).is_some_and(|answer| answer != *was);
    let member_changed = earlier
        .members
        .iter()
        .any(|(member, was)| !came_to_depend(member) && changed(member, was));
    if member_changed {
        shapes.push(Shape::RestedOnMemberChanged);
    }
    let (read_only_by_dropped_calls, others): (Vec<_>, Vec<_>) = earlier
        .members
        .iter()
        .partition(|(member, _)| earlier.read_only_by_dropped_calls(member));
    let found_wrongly_without_dropped_calls_reads = earlier.answer != later.answer
        && read_only_by_dropped_calls
            .iter()
            .any(|(member, was)| changed(member, was))
        && !others
            .iter()
            .any(|(member, was)| came_to_depend(member) || changed(member, was));
    if found_wrongly_without_dropped_calls_reads {
        shapes.push(Shape::RestedOnDroppedCallChangedAnswer);
    }
    shapes
}

/// What a store lookup of a solve compares before its view: the solve's
/// declaration and what it reads at "problem".
#[derive(Debug, Clone, PartialEq)]
pub struct BeforeView {
    declaration: Option<Option<Decl>>,
    problem: Option<Expect>,
}

/// The reads before the view of the solve at `solve` in `reference`; none
/// where the solve's answer cannot be judged.
pub fn before_view(reference: &mut Reference, solve: &ModelPath) -> Option<BeforeView> {
    reference.answer(solve).ok()?;
    let problem = ModelRef {
        binding: String::from("problem"),
        steps: Vec::new(),
    };
    Some(BeforeView {
        declaration: reference.declaration_at(solve).ok(),
        problem: reference.read_at(solve, &problem).ok(),
    })
}

/// Whether `a` and `b` are the same member of two sibling instances: they
/// share their last step, and their parents differ but share a parent.
pub fn at_sibling_instances(a: &ModelPath, b: &ModelPath) -> bool {
    let (Some((a_instance, a_step)), Some((b_instance, b_step))) = (a.parent(), b.parent()) else {
        return false;
    };
    let above = |instance: &ModelPath| instance.parent().map(|(above, _)| above);
    a_step == b_step
        && a_instance != b_instance
        && above(&a_instance).is_some_and(|above_a| above(&b_instance) == Some(above_a))
}

/// A solve as the sibling comparison sees it, in one reference.
#[derive(Debug, Clone)]
pub struct SolveAt {
    before_view: BeforeView,
    /// The declaration of the instance the solve is a member of.
    instance: Option<Decl>,
    answer: Expect,
    /// Whether a trial read a passed binding through that instance.
    reads_through_instance: bool,
}

impl SolveAt {
    /// The solve at `solve` in `reference`; none for a root, or where an
    /// answer cannot be judged.
    pub fn of(reference: &mut Reference, solve: &ModelPath) -> Option<Self> {
        let (instance_path, _) = solve.parent()?;
        let answer = reference.answer(solve).ok()?.outcome;
        let before_view = before_view(reference, solve)?;
        let instance = reference.declaration_at(&instance_path).ok()?;
        let reads_through_instance = reference.trials(solve).iter().any(|trial| {
            let through = trial.reference();
            trial.answers().any(|(path, _)| {
                through
                    .read_through_by(path)
                    .any(|declarer| *declarer == instance_path)
            })
        });
        Some(SolveAt {
            before_view,
            instance,
            answer,
            reads_through_instance,
        })
    }
}

/// Whether a record of the `earlier` solve, at a sibling instance, would
/// be found at the `later` one wrongly unless the instance's declaration
/// were a member of what its trials rested on: alike before their views,
/// the instances declared otherwise, the answers differing, and a trial of
/// the later one reading a passed binding through its instance.
pub fn declared_otherwise(earlier: &SolveAt, later: &SolveAt) -> bool {
    earlier.before_view == later.before_view
        && earlier.instance != later.instance
        && earlier.answer != later.answer
        && later.reads_through_instance
}

mod tests {
    use super::super::design::*;
    use super::super::reach::Shape;
    use super::super::reference::Reference;
    use super::{Member, RestedOn, SolveAt, at_sibling_instances, declared_otherwise, edit_shapes};

    #[test]
    fn at_sibling_instances_holds_for_one_member_of_two_children_of_one_parent() {
        let at = |root: &str, steps: &[&str]| path(root, steps.iter().map(|name| step(name)));
        let table = [
            (
                "siblings",
                at("r", &["a1", "s"]),
                at("r", &["a2", "s"]),
                true,
            ),
            (
                "one instance",
                at("r", &["a1", "s"]),
                at("r", &["a1", "s"]),
                false,
            ),
            (
                "another member",
                at("r", &["a1", "s"]),
                at("r", &["a2", "n"]),
                false,
            ),
            (
                "cousins",
                at("r", &["x", "a1", "s"]),
                at("r", &["y", "a2", "s"]),
                false,
            ),
            (
                "under two roots",
                at("r", &["a1", "s"]),
                at("q", &["a2", "s"]),
                false,
            ),
            ("members of roots", at("r", &["s"]), at("q", &["s"]), false),
            ("roots", at("r", &[]), at("q", &[]), false),
        ];
        for (name, a, b, expected) in table {
            assert_eq!(
                at_sibling_instances(&a, &b),
                expected,
                "{name}: {a:?}, {b:?}"
            );
        }
    }

    /// A members source holding the solve s, over the problem input
    /// `problem`, of the int unknown n, whose one constraint is `k`.
    fn source(problem: &str, k: Decl) -> Val {
        let read = |name: &str| declarer([step(name)]);
        members([
            (step("s"), solve(input(problem), [read("n")], [read("k")])),
            (step("n"), solved_int(read("s"), 0)),
            (step("k"), k),
        ])
    }

    /// The cell n, the passed argument and -10: it holds from n = 10 less
    /// the argument up.
    fn reading_the_argument() -> Decl {
        cell([
            declarer([step("n")]),
            passed("argument", []),
            constant(int(-10)),
        ])
    }

    /// The cell n and `offset`, reading no passed binding.
    fn adding(offset: i64) -> Decl {
        cell([declarer([step("n")]), constant(int(offset))])
    }

    /// A scope over `source` binding each of `bound` to its constant.
    fn instance(source: &str, bound: &[(&str, i64)]) -> Decl {
        let mut instance = scope(source);
        for (name, value) in bound {
            let value = constant(int(*value));
            instance.bindings.insert(String::from(*name), value);
        }
        instance
    }

    /// Whether the solve at r/a2/s is declared otherwise than the one at
    /// r/a1/s, the root r holding `a1` and `a2` and `sources` naming the
    /// members sources; "problem" and "problem2" are each the candidates 0
    /// to 10 against one constraint.
    fn a2_declared_otherwise_than_a1(a1: Decl, a2: Decl, sources: Vec<(&str, Val)>) -> bool {
        let candidates = || problem((0..=10).map(|n| vec![Part::Int(n)]), 1);
        let mut held = inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), members([(step("a1"), a1), (step("a2"), a2)])),
            (named("problem"), candidates()),
            (named("problem2"), candidates()),
        ]);
        held.extend(
            sources
                .into_iter()
                .map(|(name, value)| (named(name), value)),
        );
        let mut reference = Reference::new(held);
        let mut solve_at = |instance: &str| {
            let solve = path("r", [step(instance), step("s")]);
            SolveAt::of(&mut reference, &solve).expect("the design is valid")
        };
        let earlier = solve_at("a1");
        let later = solve_at("a2");
        declared_otherwise(&earlier, &later)
    }

    #[test]
    fn siblings_over_one_source_binding_the_argument_otherwise_are_declared_otherwise() {
        let declared_otherwise = a2_declared_otherwise_than_a1(
            instance("shared", &[("argument", 5)]),
            instance("shared", &[("argument", 2)]),
            vec![("shared", source("problem", reading_the_argument()))],
        );
        assert!(declared_otherwise, "n = 5 at a1, n = 8 at a2");
    }

    /// a2 binds besides the argument a name no trial reads: declared
    /// otherwise, but answering alike, so no reuse could show.
    #[test]
    fn siblings_answering_alike_are_not_declared_otherwise() {
        let declared_otherwise = a2_declared_otherwise_than_a1(
            instance("shared", &[("argument", 5)]),
            instance("shared", &[("argument", 5), ("unread", 1)]),
            vec![("shared", source("problem", reading_the_argument()))],
        );
        assert!(!declared_otherwise, "n = 5 at both");
    }

    /// Each instance over a source of its own, whose constraint adds a
    /// constant of its own: the answers differ, but no trial reads a
    /// passed binding through an instance.
    #[test]
    fn siblings_whose_trials_read_no_passed_binding_are_not_declared_otherwise() {
        let declared_otherwise = a2_declared_otherwise_than_a1(
            instance("m1", &[]),
            instance("m2", &[]),
            vec![
                ("m1", source("problem", adding(-5))),
                ("m2", source("problem", adding(-8))),
            ],
        );
        assert!(!declared_otherwise, "n = 5 at a1, n = 8 at a2");
    }

    /// Each instance over a source of its own, whose solve names another
    /// problem input: a lookup tells them apart before their views.
    #[test]
    fn siblings_whose_solves_differ_before_their_views_are_not_declared_otherwise() {
        let declared_otherwise = a2_declared_otherwise_than_a1(
            instance("m1", &[("argument", 5)]),
            instance("m2", &[("argument", 2)]),
            vec![
                ("m1", source("problem", reading_the_argument())),
                ("m2", source("problem2", reading_the_argument())),
            ],
        );
        assert!(!declared_otherwise, "n = 5 at a1, n = 8 at a2");
    }

    /// The root r over "r.m": the solve s over n, n its int, a call over n
    /// whose sites are the input "sites", and the constraint k, which reads
    /// the input "bias" and the call's child at the site [1] but never the
    /// call, so the core drops the call as it declares the child under each
    /// trial. The child is n + offset, so k = n + offset + bias, tried at
    /// n = 1 to 4: the first n where k is not negative is the answer.
    fn solve_over_a_call_s_child(offset: i64, bias: i64) -> Inputs {
        solve_over_a_call(offset, bias, &["k"])
    }

    /// As `solve_over_a_call_s_child`, with the solve's constraints the
    /// members named by `constraints`: besides k, the member j is the cell
    /// over the call itself, which holds wherever the trial reads it.
    fn solve_over_a_call(offset: i64, bias: i64, constraints: &[&str]) -> Inputs {
        let read = |name: &str| declarer([step(name)]);
        let child = declarer([step("call"), call_step(&[1], None)]);
        let count = u64::try_from(constraints.len()).expect("a count fits u64");
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (
                named("r.m"),
                members([
                    (
                        step("s"),
                        solve(
                            input("problem"),
                            [read("n")],
                            constraints.iter().map(|name| read(name)),
                        ),
                    ),
                    (step("n"), solved_int(read("s"), 0)),
                    (step("call"), call([read("n")], input("sites"))),
                    (step("k"), cell([input("bias"), child])),
                    (step("j"), cell([read("call")])),
                ]),
            ),
            (
                named("problem"),
                problem((1..=4).map(|n| vec![Part::Int(n)]), count),
            ),
            (
                named("sites"),
                calls_value([site(&[1], false, offset, cell([]))]),
            ),
            (named("bias"), int(bias)),
        ])
    }

    /// The shapes the edit from `earlier` to `later` reached for the solve
    /// at r/s.
    fn edit_shapes_of_the_solve(earlier: Inputs, later: Inputs) -> Vec<Shape> {
        let solve = path("r", [step("s")]);
        let (mut from, mut to) = (Reference::new(earlier), Reference::new(later));
        let rested_on = |reference: &mut Reference| {
            RestedOn::of(reference, &solve).expect("the design is valid")
        };
        let (earlier, later) = (rested_on(&mut from), rested_on(&mut to));
        edit_shapes(&earlier, &later, |member| match member {
            Member::Node(path) => to.answer(path).ok().map(|answer| answer.outcome),
            Member::Input(key) => Some(to.input(key)),
        })
    }

    #[test]
    fn an_edit_to_the_sites_of_a_call_dropped_under_the_trials_reaches_its_shape() {
        let shapes = edit_shapes_of_the_solve(
            solve_over_a_call_s_child(0, -3),
            solve_over_a_call_s_child(5, -3),
        );
        assert!(
            shapes.contains(&Shape::RestedOnDroppedCallChangedAnswer),
            "n = 3 before the edit and n = 1 after: {shapes:?}"
        );
    }

    #[test]
    fn an_edit_to_the_sites_of_a_dropped_call_that_leaves_the_answer_does_not_reach_its_shape() {
        let shapes = edit_shapes_of_the_solve(
            solve_over_a_call_s_child(-5, -3),
            solve_over_a_call_s_child(-6, -3),
        );
        assert!(
            shapes.contains(&Shape::RestedOnMemberChanged),
            "the sites, a member, changed: {shapes:?}"
        );
        assert!(
            !shapes.contains(&Shape::RestedOnDroppedCallChangedAnswer),
            "no candidate holds before the edit or after it: {shapes:?}"
        );
    }

    #[test]
    fn an_edit_also_to_an_input_a_path_that_answered_read_does_not_reach_the_dropped_call_shape() {
        let shapes = edit_shapes_of_the_solve(
            solve_over_a_call_s_child(0, -3),
            solve_over_a_call_s_child(5, -4),
        );
        assert!(
            shapes.contains(&Shape::RestedOnMemberChanged),
            "the bias, read by k, changed: {shapes:?}"
        );
        assert!(
            !shapes.contains(&Shape::RestedOnDroppedCallChangedAnswer),
            "n = 3 before the edit and n = 1 after, but a record holding \
             only the bias would miss: {shapes:?}"
        );
    }

    /// The trials at n = 1 and 2 fail at k, so they drop the call; the one
    /// at n = 3 goes on to j, which reads the call, so there the call
    /// answers, having read the sites.
    #[test]
    fn an_edit_to_the_sites_of_a_call_that_also_answered_does_not_reach_the_dropped_call_shape() {
        let shapes = edit_shapes_of_the_solve(
            solve_over_a_call(0, -3, &["k", "j"]),
            solve_over_a_call(5, -3, &["k", "j"]),
        );
        assert!(
            shapes.contains(&Shape::RestedOnMemberChanged),
            "the sites, a member, changed: {shapes:?}"
        );
        assert!(
            !shapes.contains(&Shape::RestedOnDroppedCallChangedAnswer),
            "n = 3 before the edit and n = 1 after, but a record holding \
             only what answered holds the sites: {shapes:?}"
        );
    }

    #[test]
    fn an_edit_to_an_input_nothing_reads_does_not_reach_the_dropped_call_shape() {
        let earlier = solve_over_a_call_s_child(0, -3);
        let mut later = earlier.clone();
        later.insert(named("unrelated"), int(1));
        let shapes = edit_shapes_of_the_solve(earlier, later);
        assert!(
            shapes.contains(&Shape::RestedOnUnchanged),
            "the set is filed and compared: {shapes:?}"
        );
        assert!(
            !shapes.contains(&Shape::RestedOnDroppedCallChangedAnswer),
            "{shapes:?}"
        );
    }
}
