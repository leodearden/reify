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
//! no later check re-derives.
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

/// What every trial of one solve rested on.
#[derive(Debug, Clone, PartialEq)]
pub struct RestedOn {
    /// Each member, with what it answered in the first trial that read it.
    members: BTreeMap<Member, Expect>,
    /// Every path that depended on the substitution in some trial.
    depended: BTreeSet<ModelPath>,
    /// Whether no path that depended answered a fact about paths.
    filed: bool,
}

impl RestedOn {
    /// What the trials the solve at `solve` ran in `reference` rested on.
    pub fn of(reference: &Reference, solve: &ModelPath) -> Self {
        let mut rested_on = RestedOn {
            members: BTreeMap::new(),
            depended: BTreeSet::new(),
            filed: true,
        };
        for trial in reference.trials(solve) {
            rested_on.add(trial, solve);
        }
        rested_on
    }

    /// Adds what `trial`, of the solve at `solve`, rested on.
    fn add(&mut self, trial: &Trial, solve: &ModelPath) {
        let answers: BTreeMap<&ModelPath, &Expected> = trial.answers().collect();
        let depended = depended(trial, solve, &answers);
        let reference = trial.reference();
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

/// The paths of `trial`, of the solve at `solve`, that depended on its
/// substitution, `answers` holding each path it answered.
fn depended(
    trial: &Trial,
    solve: &ModelPath,
    answers: &BTreeMap<&ModelPath, &Expected>,
) -> BTreeSet<ModelPath> {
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
        let more: Vec<ModelPath> = answers
            .keys()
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
    let changed = earlier.members.iter().any(|(member, was)| {
        !came_to_depend(member) && now(member).is_some_and(|answer| answer != *was)
    });
    if changed {
        shapes.push(Shape::RestedOnMemberChanged);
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
