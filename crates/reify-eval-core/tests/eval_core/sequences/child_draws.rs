//! The generator's child feature (leaf μ₂): a call, under a root of its
//! own, whose run declares a child while a flag input of its own reads
//! true, the child adding nothing to the call's sum, so that the call
//! answers alike whether or not it declares it (contract 7.1). It is drawn
//! from a stream of its own and names its inputs apart, so that turning the
//! feature on leaves every other feature's draws as they were.
//!
//! The call k sums the input "children.a" and, at its one site, declares a
//! cell over that sum divided by the input "children.big", a thousand, so
//! the child answers 0. At times the root also holds a cell reading k's
//! child by its path. Every unbudgeted evaluation demands k, its child's
//! path and that reader; a drawn edit at times flips the flag, so the store
//! may already hold k's answer for the other flag value when the inheriting
//! triple's edit flips it again (the store path of catalogue test
//! `child_of_a_parent_answered_from_the_store_is_absent_when_not_declared`).

use std::collections::BTreeSet;

use reify_eval_core::Step;

use super::design::{
    Inputs, Key, ModelPath, Val, call, call_step, calls_value, cell, declaration, declarer,
    divided, flag, input, int, members, named, path, root, scope, site, step, when,
};
use super::rng::XorShift64Star;

/// The seed of the stream the child feature draws from, mixed with the
/// case's.
const CHILD_STREAM: u64 = 0xC41D_D2A3_5EED_C41D;

/// The root the call is declared under.
const CHILD_ROOT: &str = "children";

/// The inputs the feature makes: the root's members, the call's sites, its
/// flag, its argument and the divisor of its child.
const MEMBERS: &str = "children.members";
const CALLS: &str = "children.calls";
const FLAG: &str = "children.flag";
const ARGUMENT: &str = "children.a";
const DIVISOR: &str = "children.big";

/// The draws of the child feature for one case.
pub struct ChildDraws {
    rng: XorShift64Star,
    /// The paths each unbudgeted evaluation demands, once declared.
    demand: Vec<ModelPath>,
}

impl ChildDraws {
    /// The child feature's draws for the case `seed` gives.
    pub fn new(seed: u64) -> Self {
        Self {
            rng: XorShift64Star::new(seed ^ CHILD_STREAM),
            demand: Vec::new(),
        }
    }

    /// Pushes to `needed` the feature's root and the inputs it reads: the
    /// call k, at times a cell over k's child, and k's flag, drawn.
    pub fn declare(&mut self, needed: &mut Vec<(Key, Val)>) {
        let child_step = call_step(&[1], None);
        let k = when(call([input(ARGUMENT)], input(CALLS)), input(FLAG));
        let mut held = vec![(step("k"), k)];
        let at = path(CHILD_ROOT, []);
        let k_path = at.child(step("k"));
        self.demand = vec![k_path.clone(), k_path.child(child_step.clone())];
        if self.rng.chance(1, 2) {
            let reader = cell([declarer([step("k"), child_step])]);
            held.push((step("reader"), reader));
            self.demand.push(at.child(step("reader")));
        }
        let child = divided(cell([]), input(DIVISOR));
        needed.extend([
            (root(CHILD_ROOT), declaration(scope(MEMBERS))),
            (named(MEMBERS), members(held)),
            (named(CALLS), calls_value([site(&[1], false, 0, child)])),
            (named(FLAG), flag(self.rng.chance(1, 2))),
            (named(ARGUMENT), int(self.rng.below(7) as i64 - 3)),
            (named(DIVISOR), int(1000)),
        ]);
    }

    /// The paths to demand: k, its child's path and, if declared, the
    /// reader; none before the feature is declared.
    pub fn demand(&self) -> Vec<ModelPath> {
        self.demand.clone()
    }

    /// The edit that flips k's flag in `current`.
    pub fn flip(&self, current: &Inputs) -> Vec<(Key, Option<Val>)> {
        let key = named(FLAG);
        match current.get(&key) {
            Some(Val::Bool(holds)) => vec![(key, Some(flag(!holds)))],
            _ => Vec::new(),
        }
    }

    /// At times, the flip of k's flag in `current`, for a drawn edit.
    pub fn edit(&mut self, current: &Inputs) -> Vec<(Key, Option<Val>)> {
        match self.rng.chance(1, 3) {
            true => self.flip(current),
            false => Vec::new(),
        }
    }

    /// Whether `name` is an input the feature made.
    pub fn owns(name: &str) -> bool {
        [MEMBERS, CALLS, FLAG, ARGUMENT, DIVISOR].contains(&name)
    }

    /// Whether `root` is the feature's root.
    pub fn is_root(root: &str) -> bool {
        root == CHILD_ROOT
    }

    /// The steps of the feature's own declarations, for a census of what
    /// the generator itself drew.
    pub fn steps() -> BTreeSet<Step> {
        [step("k"), step("reader")].into_iter().collect()
    }
}
