//! The generator's solve feature (leaf ι): a case's one solve group, its
//! problems and the demands and edits that reach it, all drawn from a
//! stream of their own and named apart from the generator's other inputs,
//! so that turning the feature on leaves every other feature's draws as
//! they were.
//!
//! A group is a scope, at a step of a space of its own, holding a solve of
//! a problem input, its int and flag unknowns, which are solved parts of
//! it, and the nodes its trials read: a guard on the flag unknown, a
//! collection counting the int unknown, a cell over the int unknown and,
//! with calls on, a call over it, whose child the last constraint reads at
//! times in place of the call, so that the core drops the call as it
//! declares the child under each trial (contract 10). Those nodes read
//! only the group's unknowns, inputs and constants, so no trial reaches
//! another solve: one view deep. The solve reads them only through its
//! view, where its unknowns are supposed, so the group forms no ring of
//! waits. With cycles on, at times a constraint reads the solve itself.
//!
//! An edit may change, besides a problem, one of two inputs the group holds
//! for what a stored solve's trials rested on (contract 6), so that each
//! is reached by construction: the offset the cell over the int unknown
//! adds, an input a trial reads beside the unknown, and the condition of
//! the guard "watched" on a flag input, whose member `z` reads the int
//! unknown: while it reads false, the constraint reading `z` reads absent,
//! independent of the unknown, so toggling it on makes `z`, a member of
//! what the trials rested on, come to depend on the unknown. With calls
//! on, an edit may also set the offset of the call's site one more or one
//! less: an input the call reads under each trial, whether the trial reads
//! the call or only its child. Whether the last constraint reads the
//! child, and that edit, are drawn from a stream of their own, so the
//! group's other draws stay as they were.
//!
//! Beside the group, with solve on, every case declares a pair of sibling
//! instances under a root of their own: two scopes over one members source
//! holding a solve whose one constraint reads a passed argument, each
//! scope binding it to another constant, so that their solves answer
//! otherwise. Every unbudgeted evaluation demands the solve of one
//! instance, alternating between the two, so each is demanded in a request
//! of its own, one after the other on one core: a stored solve of one
//! instance is looked up at the other, which is wrong to find unless the
//! instance's declaration on its path is a member of what its trials
//! rested on (contract 6). The pair draws from a stream of its own, so the
//! group's draws stay as they were.

use std::collections::{BTreeMap, BTreeSet};

use reify_eval_core::{Space, Step, StepKey};

use super::design::{
    Bind, Decl, Inputs, Key, ModelPath, Part, Val, call, call_step, calls_value, cell, collection,
    constant, declaration, declarer, flag, guard, index, input, int, members, named, passed, path,
    problem, root, scope, site, solve, solved_flag, solved_int, step,
};
use super::rng::XorShift64Star;

/// What the solve stream's seed is the case seed mixed with.
const SOLVE_STREAM: u64 = 0x5017_E5EE_D5EE_D501;

/// What the sibling instances' stream's seed is the case seed mixed with.
const INSTANCES_STREAM: u64 = 0x1257_A2CE_5EED_1257;

/// What the seed of the stream of the group call's child reads and site
/// edits is the case seed mixed with.
const CALL_CHILD_STREAM: u64 = 0x9710_1DCE_4E7B_FB79;

/// The root the sibling instances are declared under, apart from the
/// generator's roots.
const INSTANCES_ROOT: &str = "instances";

/// The members input of the instances' root: the two instances.
const INSTANCES_AT_ROOT: &str = "instances.root";

/// The one members source both instances are scopes over.
const INSTANCES_MEMBERS: &str = "instances.members";

/// The problem of the instances' solve.
const INSTANCES_PROBLEM: &str = "instances.problem";

/// Whether `root` is the root the sibling instances are declared under.
pub fn is_instances_root(root: &str) -> bool {
    root == INSTANCES_ROOT
}

/// The space of the step a solve group is at, apart from the ordinals of a
/// level's other members.
const SOLVE_SPACE: Space = Space::Named("toy.solve");

/// Whether `at` is the step a solve group is drawn at.
pub fn is_group_step(at: &Step) -> bool {
    at.space() == SOLVE_SPACE
}

/// The step a group of solves named `name` is drawn at.
pub fn group_step(name: &str) -> Step {
    Step::new(SOLVE_SPACE, StepKey::Name(name.into()))
}

/// The draws of the solve feature for one case. It draws nothing until its
/// group is drawn.
pub struct SolveDraws {
    rng: XorShift64Star,
    /// Whether a constraint may read the solve itself.
    cycles: bool,
    /// Whether the group holds a call.
    call: bool,
    named: usize,
    /// The inputs it made, which the generator's other edits leave.
    inputs: BTreeSet<String>,
    /// Each problem input, with the number of constraints its solve binds.
    problems: Vec<(String, u64)>,
    /// The input holding the offset the cell over the int unknown adds.
    offset: Option<String>,
    /// The input holding the condition of the guard `z` reads through.
    condition: Option<String>,
    /// The input holding the sites of the group's call.
    sites: Option<String>,
    /// Draws whether the last constraint reads the call's child, and the
    /// edits of the call's sites.
    call_child: XorShift64Star,
    /// The path of the group's scope, once drawn.
    scope: Option<ModelPath>,
    instances: SiblingInstances,
}

/// The sibling instances, drawn from a stream of their own.
struct SiblingInstances {
    rng: XorShift64Star,
    /// Each instance's solve, once drawn.
    solves: Vec<ModelPath>,
    /// Which of them is demanded next.
    next: usize,
}

impl SolveDraws {
    /// The solve feature's draws for the case `seed` gives, with rings
    /// through the solve if `cycles` and a call in the group if `call`.
    pub fn new(seed: u64, cycles: bool, call: bool) -> Self {
        Self {
            rng: XorShift64Star::new(seed ^ SOLVE_STREAM),
            cycles,
            call,
            named: 0,
            inputs: BTreeSet::new(),
            problems: Vec::new(),
            offset: None,
            condition: None,
            sites: None,
            call_child: XorShift64Star::new(seed ^ CALL_CHILD_STREAM),
            scope: None,
            instances: SiblingInstances {
                rng: XorShift64Star::new(seed ^ INSTANCES_STREAM),
                solves: Vec::new(),
                next: 0,
            },
        }
    }

    /// The sibling instances: pushes to `needed` their root, its two
    /// scopes over one members source, each binding "argument" to another
    /// constant, and that source, holding a solve of the int unknown n
    /// whose one constraint is the cell k: n, the passed argument and -10.
    /// Its candidates are 10 less each argument, the larger argument's
    /// first, so the instances' solves answer 10 less their own arguments,
    /// which differ, in at most two trials.
    pub fn sibling_instances(&mut self, needed: &mut Vec<(Key, Val)>) {
        let route = &mut self.instances;
        let first = route.rng.below(4) as i64;
        let second = first + 1 + route.rng.below(3) as i64;
        let names = [step("a1"), step("a2")];
        let instances = names.iter().zip([first, second]).map(|(name, argument)| {
            let mut instance = scope(INSTANCES_MEMBERS);
            let bound = constant(int(argument));
            instance.bindings.insert(String::from("argument"), bound);
            (name.clone(), instance)
        });
        let (solved, n, k) = (step("solve"), step("n"), step("k"));
        let read = |step: &Step| declarer([step.clone()]);
        let held = members([
            (
                solved.clone(),
                solve(input(INSTANCES_PROBLEM), [read(&n)], [read(&k)]),
            ),
            (n.clone(), solved_int(read(&solved), 0)),
            (
                k,
                cell([read(&n), passed("argument", []), constant(int(-10))]),
            ),
        ]);
        let candidates = [second, first].map(|argument| vec![Part::Int(10 - argument)]);
        needed.extend([
            (root(INSTANCES_ROOT), declaration(scope(INSTANCES_AT_ROOT))),
            (named(INSTANCES_AT_ROOT), members(instances)),
            (named(INSTANCES_MEMBERS), held),
            (named(INSTANCES_PROBLEM), problem(candidates, 1)),
        ]);
        let owned = [INSTANCES_AT_ROOT, INSTANCES_MEMBERS, INSTANCES_PROBLEM];
        self.inputs.extend(owned.map(String::from));
        let at = path(INSTANCES_ROOT, []);
        let solves = names.map(|name| at.child(name).child(solved.clone()));
        route.solves = solves.to_vec();
        route.next = route.rng.below(2);
    }

    /// Once the instances are drawn, the solve of one of them, alternating
    /// between the two from the one the stream drew first.
    pub fn instance_demand(&mut self) -> Option<ModelPath> {
        let route = &mut self.instances;
        let solve = route.solves.get(route.next)?.clone();
        route.next = 1 - route.next;
        Some(solve)
    }

    /// Whether the case's group is drawn.
    pub fn drawn(&self) -> bool {
        self.scope.is_some()
    }

    /// Whether `name` is an input these draws made.
    pub fn owns(&self, name: &str) -> bool {
        self.inputs.contains(name)
    }

    /// The case's solve group, as a member of the level at `at`: its step
    /// and the scope declared there. Pushes the inputs it needs to
    /// `needed`.
    pub fn group(&mut self, at: &ModelPath, needed: &mut Vec<(Key, Val)>) -> (Step, Decl) {
        let (solved, n, f) = (step("solve"), step("n"), step("f"));
        let read = |step: &Step| declarer([step.clone()]);
        let mut group = BTreeMap::new();
        let (mut constraints, last) = self.trial_nodes(&n, &f, &mut group, needed);
        if self.rng.chance(1, 2) {
            constraints.reverse();
        }
        if self.cycles && self.rng.chance(1, 4) {
            let place = self.rng.below(constraints.len() + 1);
            constraints.insert(place, read(&solved));
        }
        constraints.push(last);
        let bound = u64::try_from(constraints.len()).expect("a count of constraints fits u64");
        let value = self.problem_value(bound);
        let name = self.input("p", value, needed);
        self.problems.push((name.clone(), bound));
        let unknowns = [read(&n), read(&f)];
        group.insert(solved.clone(), solve(input(&name), unknowns, constraints));
        group.insert(n, solved_int(read(&solved), 0));
        group.insert(f, solved_flag(read(&solved), 1));
        let group_input = self.input("pq", members(group), needed);
        let at_group = group_step("group");
        self.scope = Some(at.child(at_group.clone()));
        (at_group, scope(&group_input))
    }

    /// Once the group is drawn, at times a path to add to a demand: the
    /// solve, or a solved part.
    pub fn demand(&mut self) -> Option<ModelPath> {
        let group = self.scope.as_ref()?;
        if !self.rng.chance(3, 4) {
            return None;
        }
        let member = *self.rng.choose(&["solve", "solve", "n", "f"]);
        Some(group.child(step(member)))
    }

    /// Once the group is drawn, at times changes to add to an edit of
    /// `current`: from the solve stream, a new value for its problem, its
    /// offset one more or one less, or its condition toggled; and from the
    /// call's own stream, its call's site offset one more or one less. None
    /// for an input `current`, made before an edit drew the group, does not
    /// hold.
    pub fn edit(&mut self, current: &Inputs) -> Vec<(Key, Option<Val>)> {
        let drawn = self.solve_edit(current);
        drawn.into_iter().chain(self.sites_edit(current)).collect()
    }

    /// At times a new value for the group's problem, its offset one more or
    /// one less, or its condition toggled.
    fn solve_edit(&mut self, current: &Inputs) -> Option<(Key, Option<Val>)> {
        if self.problems.is_empty() || !self.rng.chance(1, 3) {
            return None;
        }
        match self.rng.below(3) {
            0 => {
                let (name, constraints) = self.rng.choose(&self.problems).clone();
                Some((named(&name), Some(self.problem_value(constraints))))
            }
            1 => {
                let key = named(self.offset.as_ref()?);
                let Some(Val::Int(offset)) = current.get(&key) else {
                    return None;
                };
                let changed = offset + if self.rng.chance(1, 2) { 1 } else { -1 };
                Some((key, Some(int(changed))))
            }
            _ => {
                let key = named(self.condition.as_ref()?);
                let Some(Val::Bool(condition)) = current.get(&key) else {
                    return None;
                };
                Some((key, Some(flag(!condition))))
            }
        }
    }

    /// With calls on, at times the group's call site's offset one more or
    /// one less.
    fn sites_edit(&mut self, current: &Inputs) -> Option<(Key, Option<Val>)> {
        let key = named(self.sites.as_ref()?);
        if !self.call_child.chance(1, 2) {
            return None;
        }
        let Some(Val::Calls(sites)) = current.get(&key) else {
            return None;
        };
        let by = if self.call_child.chance(1, 2) { 1 } else { -1 };
        let moved = sites.iter().cloned().map(|mut site| {
            site.offset += by;
            site
        });
        Some((key, Some(calls_value(moved))))
    }

    /// Puts into `group` the nodes a solve group's trials read, over its int
    /// unknown at `n` and its flag unknown at `f`. Returns the reads of
    /// them the constraints before the last make (the member of a guard on
    /// f, an element of a collection counting n, the cell `z` and, with
    /// calls on, a cell over n that most candidates hold), and the last
    /// constraint's: a node over n that the smallest candidates fail (a
    /// call or, at times, its child, which is n plus the site's offset; or,
    /// with calls off, the cell), so that a trial that fails there has read
    /// the others, and so has the next.
    fn trial_nodes(
        &mut self,
        n: &Step,
        f: &Step,
        group: &mut BTreeMap<Step, Decl>,
        needed: &mut Vec<(Key, Val)>,
    ) -> (Vec<Bind>, Bind) {
        let (guarded, list) = (step("guard"), step("list"));
        let member = cell([constant(int(self.small_from(-1)))]);
        let guard_members = self.input("pg", members([(step("m0"), member)]), needed);
        group.insert(
            guarded.clone(),
            guard(declarer([f.clone()]), &guard_members),
        );
        let below_count = -1 - self.rng.below(2) as i64;
        let element = cell([passed("count", []), constant(int(below_count))]);
        let element = self.input("pe", declaration(element), needed);
        group.insert(
            list.clone(),
            collection(declarer([n.clone()]), input(&element)),
        );
        let at_index = self.rng.below(4) as u64;
        let mut reads = vec![
            declarer([guarded, step("m0")]),
            declarer([list, index(at_index)]),
            self.watching(n, group, needed),
        ];
        let (over_n, cell_over_n) = (step("cell"), declarer([step("cell")]));
        if !self.call {
            let over = self.cell_over(n, -4, needed);
            group.insert(over_n, over);
            return (reads, cell_over_n);
        }
        let over = self.cell_over(n, -1, needed);
        group.insert(over_n, over);
        reads.push(cell_over_n);
        let offset = self.small_from(-4);
        let sites = calls_value([site(&[1], false, offset, cell([]))]);
        let sites = self.input("pk", sites, needed);
        group.insert(step("call"), call([declarer([n.clone()])], input(&sites)));
        self.sites = Some(sites);
        let last = if self.call_child.chance(1, 2) {
            declarer([step("call"), call_step(&[1], None)])
        } else {
            declarer([step("call")])
        };
        (reads, last)
    }

    /// The cell over the int unknown at `n`, adding to it an offset input
    /// of one of the four ints from `least` up.
    fn cell_over(&mut self, n: &Step, least: i64, needed: &mut Vec<(Key, Val)>) -> Decl {
        let offset = self.small_from(least);
        let name = self.input("pc", int(offset), needed);
        self.offset = Some(name.clone());
        cell([declarer([n.clone()]), input(&name)])
    }

    /// Puts into `group` the guard "watched" on a condition input that
    /// reads false, whose member z adds to the int unknown at `n`, which the
    /// guard passes it, one of the four ints from zero up: while the
    /// condition reads false, z is absent and reads no unknown. Returns the
    /// read of z.
    fn watching(
        &mut self,
        n: &Step,
        group: &mut BTreeMap<Step, Decl>,
        needed: &mut Vec<(Key, Val)>,
    ) -> Bind {
        let watched = step("watched");
        let condition = self.input("pw", flag(false), needed);
        let z = cell([passed("n", []), constant(int(self.small_from(0)))]);
        let held = self.input("pv", members([(step("z"), z)]), needed);
        let mut guarded = guard(input(&condition), &held);
        guarded
            .bindings
            .insert(String::from("n"), declarer([n.clone()]));
        group.insert(watched.clone(), guarded);
        self.condition = Some(condition);
        declarer([watched, step("z")])
    }

    /// A problem of two to four candidates for a group's int and flag
    /// unknowns, against `constraints` constraints: each candidate's flag is
    /// the other of the one before, and its int differs from it, so that
    /// trials differ in a guard and in a count. The ints start at zero or
    /// one and mostly rise, and at times fall, so that some problems hold
    /// no candidate.
    fn problem_value(&mut self, constraints: u64) -> Val {
        let falling = self.rng.chance(1, 4);
        let mut int = self.rng.below(2) as i64;
        let mut flag = self.rng.chance(1, 2);
        let count = 2 + self.rng.below(3);
        let mut candidates = Vec::new();
        for _ in 0..count {
            candidates.push(vec![Part::Int(int), Part::Flag(flag)]);
            let step = 1 + self.rng.below(2) as i64;
            int += if falling { -step } else { step };
            flag = !flag;
        }
        problem(candidates, constraints)
    }

    /// One of the four ints from `least` up.
    fn small_from(&mut self, least: i64) -> i64 {
        least + self.rng.below(4) as i64
    }

    /// A new input of the solve feature's own naming, set to `value`.
    fn input(&mut self, prefix: &str, value: Val, needed: &mut Vec<(Key, Val)>) -> String {
        self.named += 1;
        let name = format!("{prefix}{}", self.named);
        needed.push((named(&name), value));
        self.inputs.insert(name.clone());
        name
    }
}
