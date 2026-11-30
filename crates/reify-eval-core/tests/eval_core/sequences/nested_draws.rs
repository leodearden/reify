//! The generator's nested feature (leaf λ): a case's one nested group, its
//! problems and the demands and edits that reach it, all drawn from a
//! stream of their own and named apart from every other input, so that
//! turning the feature on leaves every other feature's draws as they were:
//! the solve group's and the sibling instances' included.
//!
//! A group is a scope, at a step of the solve group's space, holding an
//! outer solve of an int unknown n whose two constraints each read a solve
//! met inside its trials (contract 6, a view inside a view). One is the
//! solve of each element of a collection counting n: its declaration
//! depends on the outer trial, so its trials open inside the outer one,
//! and its constraint meets n again through its own view, by the count
//! its element passes down. The other is the solve of a scope that reads
//! nothing of n: it is the same computation under every outer trial, so
//! each trial defers it to the snapshot. With cycles on, at times the
//! group also holds a pair of solves, each constrained by a cell over the
//! other's unknown: each trial defers the other solve, whose trial defers
//! back, a ring through their running bodies (contract 7.7). Nothing else
//! in the group reads an outer solve's own path, so with cycles off none
//! of its answers is "cycle".
//!
//! An edit may change a problem, or an offset one of the cells adds: among
//! them the offset of the inner constraint, which only the inner solve's
//! trials read.

use std::collections::{BTreeMap, BTreeSet};

use reify_eval_core::Step;

use super::design::{
    Bind, Decl, Inputs, Key, ModelPath, Part, Val, cell, collection, declaration, declarer, index,
    input, int, members, named, passed, problem, scope, solve, solved_int, step,
};
use super::rng::XorShift64Star;
use super::solve_draws::group_step;

/// What the nested stream's seed is the case seed mixed with: apart from
/// the solve group's and the sibling instances' streams.
const NESTED_STREAM: u64 = 0x4E57_ED5E_ED4E_57ED;

/// What every input the nested feature makes is named from.
const PREFIX: &str = "nest.";

/// The candidates a problem of the group draws.
#[derive(Debug, Clone, Copy)]
enum Candidates {
    /// A count: mostly rising from one or two, at times falling.
    Count,
    /// An inner unknown: from zero up.
    Inner,
}

/// The draws of the nested feature for one case. It draws nothing until
/// its group is drawn.
pub struct NestedDraws {
    rng: XorShift64Star,
    /// Whether the group may hold a pair of mutually dependent solves.
    cycles: bool,
    named: usize,
    /// The inputs it made, which the generator's other edits leave.
    inputs: BTreeSet<String>,
    /// Each problem input, with what its candidates draw.
    problems: Vec<(String, Candidates)>,
    /// Each input holding an offset a cell of the group adds.
    offsets: Vec<String>,
    /// The paths a demand may add, once the group is drawn.
    demandable: Vec<ModelPath>,
}

impl NestedDraws {
    /// The nested feature's draws for the case `seed` gives, with a
    /// mutually dependent pair at times if `cycles`.
    pub fn new(seed: u64, cycles: bool) -> Self {
        Self {
            rng: XorShift64Star::new(seed ^ NESTED_STREAM),
            cycles,
            named: 0,
            inputs: BTreeSet::new(),
            problems: Vec::new(),
            offsets: Vec::new(),
            demandable: Vec::new(),
        }
    }

    /// Whether the case's group is drawn.
    pub fn drawn(&self) -> bool {
        !self.demandable.is_empty()
    }

    /// Whether `name` is an input these draws made.
    pub fn owns(&self, name: &str) -> bool {
        self.inputs.contains(name)
    }

    /// The case's nested group, as a member of the level at `at`: its step
    /// and the scope declared there. Pushes the inputs it needs to
    /// `needed`.
    pub fn group(&mut self, at: &ModelPath, needed: &mut Vec<(Key, Val)>) -> (Step, Decl) {
        let (outer, n, elems, d) = (step("solve"), step("n"), step("elems"), step("d"));
        let (follow, defer) = (step("follow"), step("defer"));
        let mut group = BTreeMap::new();
        let element = self.following(needed);
        group.insert(elems.clone(), collection(read(&[&n]), input(&element)));
        let independent = self.inner(("k", "c"), -3, Vec::new(), needed);
        group.insert(d.clone(), scope(&independent));
        let m = [&elems, &index(0), &step("m")];
        let follow_offset = self.offset(-2, needed);
        group.insert(follow.clone(), cell([read(&m), input(&follow_offset)]));
        let defer_offset = self.offset(-6, needed);
        let over_k = [read(&[&n]), read(&[&d, &step("k")]), input(&defer_offset)];
        group.insert(defer.clone(), cell(over_k));
        let mut constraints = vec![read(&[&follow]), read(&[&defer])];
        if self.rng.chance(1, 2) {
            constraints.reverse();
        }
        let problem = self.problem(Candidates::Count, needed);
        let unknowns = [read(&[&n])];
        group.insert(outer.clone(), solve(input(&problem), unknowns, constraints));
        group.insert(n.clone(), solved_int(read(&[&outer]), 0));
        let at_group = group_step("nest");
        let here = at.child(at_group.clone());
        let mut demandable = vec![
            here.child(outer.clone()),
            here.child(outer),
            here.child(n),
            here.child(elems).child(index(0)).child(step("m")),
            here.child(d).child(step("k")),
        ];
        if self.cycles && self.rng.chance(1, 2) {
            let pair = step("pair");
            group.insert(pair.clone(), self.pair(needed));
            let in_pair = here.child(pair);
            let sides = ["a", "b", "au", "bu"].map(|name| in_pair.child(step(name)));
            demandable.extend(sides);
        }
        let group_input = self.input("members", members(group), needed);
        self.demandable = demandable;
        (at_group, scope(&group_input))
    }

    /// Once the group is drawn, at times a path to add to a demand: the
    /// outer solve, its unknown, the inner solves' unknowns, or a solve or
    /// unknown of the pair.
    pub fn demand(&mut self) -> Option<ModelPath> {
        if self.demandable.is_empty() || !self.rng.chance(3, 4) {
            return None;
        }
        Some(self.rng.choose(&self.demandable).clone())
    }

    /// Once the group is drawn, at times a change to add to an edit of
    /// `current`: a new value for a problem, or an offset one more or one
    /// less; none for an input `current`, made before an edit drew the
    /// group, does not hold.
    pub fn edit(&mut self, current: &Inputs) -> Option<(Key, Option<Val>)> {
        if self.problems.is_empty() || !self.rng.chance(1, 3) {
            return None;
        }
        if self.rng.chance(1, 2) {
            let (name, candidates) = self.rng.choose(&self.problems).clone();
            return Some((named(&name), Some(self.problem_value(candidates))));
        }
        let key = named(self.rng.choose(&self.offsets));
        let Some(Val::Int(offset)) = current.get(&key) else {
            return None;
        };
        let changed = offset + if self.rng.chance(1, 2) { 1 } else { -1 };
        Some((key, Some(int(changed))))
    }

    /// The declaration input of an element of the collection counting the
    /// outer unknown: a scope passing the count down, holding a solve of
    /// the int unknown m whose constraint q adds m, the count and an
    /// offset, so that it holds from some m on that a larger count lowers.
    fn following(&mut self, needed: &mut Vec<(Key, Val)>) -> String {
        let count = vec![passed("count", [])];
        let held = self.inner(("m", "q"), -4, count, needed);
        let mut element = scope(&held);
        element
            .bindings
            .insert(String::from("count"), passed("count", []));
        self.input("element", declaration(element), needed)
    }

    /// The members input of a scope holding the solve "inner" of the int
    /// unknown `unknown`, constrained by the cell `constraint` over the
    /// unknown, the terms `more` and an offset input of one of the four
    /// ints from `least` up.
    fn inner(
        &mut self,
        (unknown, constraint): (&str, &str),
        least: i64,
        more: Vec<Bind>,
        needed: &mut Vec<(Key, Val)>,
    ) -> String {
        let (inner, at_unknown, at_constraint) = (step("inner"), step(unknown), step(constraint));
        let offset = self.offset(least, needed);
        let mut terms = vec![read(&[&at_unknown])];
        terms.extend(more);
        terms.push(input(&offset));
        let problem = self.problem(Candidates::Inner, needed);
        let held = members([
            (
                inner.clone(),
                solve(
                    input(&problem),
                    [read(&[&at_unknown])],
                    [read(&[&at_constraint])],
                ),
            ),
            (at_unknown, solved_int(read(&[&inner]), 0)),
            (at_constraint, cell(terms)),
        ]);
        self.input("held", held, needed)
    }

    /// The pair: the solves a and b of the int unknowns au and bu, each
    /// constrained by a cell over the other's unknown.
    fn pair(&mut self, needed: &mut Vec<(Key, Val)>) -> Decl {
        let mut held = BTreeMap::new();
        for (own, other) in [("a", "bu"), ("b", "au")] {
            let (solved, unknown, constraint) = (
                step(own),
                step(&format!("{own}u")),
                step(&format!("k{own}")),
            );
            let offset = self.offset(-2, needed);
            let problem = self.problem(Candidates::Count, needed);
            let over_other = cell([read(&[&step(other)]), input(&offset)]);
            let unknowns = [read(&[&unknown])];
            let pair_solve = solve(input(&problem), unknowns, [read(&[&constraint])]);
            held.insert(solved.clone(), pair_solve);
            held.insert(unknown, solved_int(read(&[&solved]), 0));
            held.insert(constraint, over_other);
        }
        scope(&self.input("pair", Val::Members(held), needed))
    }

    /// A new problem input whose candidates draw as `candidates` do.
    fn problem(&mut self, candidates: Candidates, needed: &mut Vec<(Key, Val)>) -> String {
        let value = self.problem_value(candidates);
        let name = self.input("problem", value, needed);
        self.problems.push((name.clone(), candidates));
        name
    }

    /// A problem of one constraint: for a count, two or three candidates
    /// mostly rising from one or two, at times falling; for an inner
    /// unknown, zero up to one to three, so some problems hold none. Few
    /// candidates, so the trials nested in the outer ones stay few.
    fn problem_value(&mut self, candidates: Candidates) -> Val {
        let ints: Vec<i64> = match candidates {
            Candidates::Count => {
                let falling = self.rng.chance(1, 4);
                let start = 1 + self.rng.below(2) as i64;
                let count = 2 + self.rng.below(2) as i64;
                let step = if falling { -1 } else { 1 };
                (0..count).map(|at| start + at * step).collect()
            }
            Candidates::Inner => (0..=1 + self.rng.below(3) as i64).collect(),
        };
        problem(ints.into_iter().map(|int| vec![Part::Int(int)]), 1)
    }

    /// A new offset input holding one of the four ints from `least` up.
    fn offset(&mut self, least: i64, needed: &mut Vec<(Key, Val)>) -> String {
        let value = least + self.rng.below(4) as i64;
        let name = self.input("offset", int(value), needed);
        self.offsets.push(name.clone());
        name
    }

    /// A new input of the nested feature's own naming, set to `value`.
    fn input(&mut self, prefix: &str, value: Val, needed: &mut Vec<(Key, Val)>) -> String {
        self.named += 1;
        let name = format!("{PREFIX}{prefix}{}", self.named);
        needed.push((named(&name), value));
        self.inputs.insert(name.clone());
        name
    }
}

/// A read of the place `steps` down from the reader's declarer.
fn read(steps: &[&Step]) -> Bind {
    declarer(steps.iter().map(|step| (*step).clone()))
}
