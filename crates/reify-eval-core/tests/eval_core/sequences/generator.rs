//! Seeded random cases: a toy design of cells and, as features allow,
//! scopes, guards, collections, dividing cells, shapes and measures on the
//! toy kernel, calls whose runs declare children, and limit settings, and
//! a sequence of host events on it,
//! whose edits may set or remove a limit setting and whose evaluations may
//! be given a paths budget. With dividing
//! cells on, every members input the generator makes ends in a pair: a
//! cell dividing by an input held at zero, and a sibling cell blocked by
//! it. With limits on, a members input at times holds, before that pair,
//! the deep pair: a collection, and a sibling cell reading its first
//! element, a read a depth setting can cut.
//! With cycles off every design is acyclic by construction (the ordinal
//! rule: member m_k reaches through its declarer only the declarer itself
//! or members m_j with j < k). With cycles on, a member cell's term may
//! name a sibling at its own ordinal or a later one, so a design may hold
//! rings of waits, which answer "cycle". A call's child reads constants,
//! inputs and its call's first term, and, with cycles on, its call; a
//! callee is a cell or a call of cells, so no call recurses.
//! With solve on, the first level drawn ends, after the blocked pair, in
//! the case's one solve group, one view deep (`solve_draws`); an
//! evaluation's demand may gain the solve or a solved part, and an edit
//! may change a problem or an input the group holds for what a stored
//! solve's trials rested on. The solve reads the group's other nodes only
//! through its view, where its unknowns are supposed, so the group forms
//! no ring of waits: the one exception to the ordinal rule. Every case
//! with solve on also declares, under a root of their own, two sibling
//! instances over one members source whose solves answer otherwise, and
//! every unbudgeted evaluation demands the solve of one instance,
//! alternating between the two. With nested on as well, the same level
//! holds a group whose solve's trials meet solves of their own, one that
//! follows them and one they defer, and with cycles on at times a pair of
//! solves reading each other's unknowns (`nested_draws`). With toggled
//! child on, every case declares under a root of its own a call whose run
//! declares a child adding nothing to its sum while a flag of its own
//! reads true; every unbudgeted evaluation demands the call and that
//! child's path, and an edit at times flips the flag (`child_draws`). A
//! feature that is off draws nothing from the rng, so a later leaf's
//! feature leaves this feature set's stream unchanged; the solve, nested
//! and toggled child features draw only from streams of their own and name
//! their inputs apart, so with one on the other features draw as they do
//! with it off. With inherit on, the drawn events are followed by the edit
//! a trailing Drive is owed and then the inheriting triple: an Evaluate
//! left live on the latest snapshot, an Edit from it changing inputs its
//! demanded answers read, and an Evaluate or a Drive on the edit demanding
//! what the first did, so the new snapshot inherits what the first request
//! keeps (contract 4.4); its edit flips the toggled child's flag. The
//! triple is drawn after every other event, so the drawn events are those
//! of the same features with inherit off. With probe on, every case also
//! declares, under a root of its own, a probe whose reads reach each kind
//! of dependence flag (`probe_draws`); demands and edits, the inheriting
//! triple's included, may reach it. It draws from a stream of its own and
//! names its inputs apart, so with it on the other features draw as they
//! do with it off.

use std::collections::BTreeMap;
use std::iter;
use std::ops::RangeInclusive;

use reify_eval_core::{Limit, Step};

use super::case::{Case, HostEvent, Then, edited};
use super::child_draws::ChildDraws;
use super::design::{
    Bind, Decl, Inputs, Key, ModelPath, Site, ToyKind, Val, bound, call, call_step, calls_value,
    cell, collection, constant, declaration, declarer, divided, flag, guard, index, input, int,
    measure, members, named, passed, path, picker, root, scope, shape, site, step, when,
};
use super::inherited_shapes::{inputs_read, readers};
use super::nested_draws::NestedDraws;
use super::probe_draws::{Parts, ProbeDraws};
use super::reference::Reference;
use super::rng::XorShift64Star;
use super::solve_draws::{SolveDraws, is_group_step, is_instances_root};

/// The seeds the gate runs, each for `GATE_EVENTS` drawn host events.
pub const GATE_SEEDS: RangeInclusive<u64> = 1..=64;
pub const GATE_EVENTS: usize = 16;

/// How many host events the inheriting triple adds after the drawn ones,
/// besides the edit a trailing Drive is owed.
pub const INHERITING_EVENTS: usize = 3;

/// The case G0 runs for `seed`: every feature, and `GATE_EVENTS` drawn
/// host events.
pub fn gate_case(seed: u64) -> Case {
    generate(seed, Features::every(), GATE_EVENTS)
}

/// The gate's case for each of `GATE_SEEDS`, with its seed.
pub fn gate_cases() -> impl Iterator<Item = (u64, Case)> {
    GATE_SEEDS.map(|seed| (seed, gate_case(seed)))
}

/// Which toy kinds a design may use besides cells, and whether its cells
/// may divide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub scope: bool,
    pub guard: bool,
    pub collection: bool,
    /// Member cells binding a divisor.
    pub divide: bool,
    /// Shapes and measures, on the toy kernel.
    pub kernel: bool,
    /// Member cells naming a sibling at their own ordinal or a later one.
    pub cycles: bool,
    /// Limit settings, in the initial design and set or removed by edits.
    pub limits: bool,
    /// Evaluations given a paths budget.
    pub budgets: bool,
    /// Calls, whose runs declare children.
    pub call: bool,
    /// Solve groups, one view deep.
    pub solve: bool,
    /// Solve groups nested in another solve's trials, and with cycles on,
    /// pairs of solves that read each other's unknowns through their
    /// views.
    pub nested: bool,
    /// A call whose run declares a child adding nothing to its sum while
    /// a flag reads true, so it answers alike either way.
    pub toggled_child: bool,
    /// The inheriting triple after the drawn events.
    pub inherit: bool,
    /// The probe root, whose probe's reads reach each kind of flag.
    pub probe: bool,
}

impl Features {
    /// Every kind of structure, and nothing else.
    pub fn structure() -> Self {
        Self {
            scope: true,
            guard: true,
            collection: true,
            divide: false,
            kernel: false,
            cycles: false,
            limits: false,
            budgets: false,
            call: false,
            solve: false,
            nested: false,
            toggled_child: false,
            inherit: false,
            probe: false,
        }
    }

    /// Every feature: the set the gate runs.
    pub fn every() -> Self {
        Self {
            divide: true,
            kernel: true,
            cycles: true,
            limits: true,
            budgets: true,
            call: true,
            solve: true,
            nested: true,
            toggled_child: true,
            inherit: true,
            probe: true,
            ..Self::structure()
        }
    }
}

/// The case `seed` gives: a design using `features` and `events` drawn
/// host events on it, then, with inherit on, the inheriting triple.
pub fn generate(seed: u64, features: Features, events: usize) -> Case {
    let mut generator = Generator {
        rng: XorShift64Star::new(seed),
        features,
        ints: Vec::new(),
        flags: Vec::new(),
        counts: Vec::new(),
        levels: Vec::new(),
        roots: Vec::new(),
        calls: Vec::new(),
        call_steps: BTreeMap::new(),
        paths: Vec::new(),
        named: 0,
        solve: SolveDraws::new(seed, features.cycles, features.call),
        nested: NestedDraws::new(seed, features.cycles),
        child: ChildDraws::new(seed),
        probe: ProbeDraws::new(
            seed,
            Parts {
                call: features.call,
                divide: features.divide,
                nested: features.nested,
            },
        ),
    };
    let inputs = generator.design();
    let events = generator.events(&inputs, events);
    Case { inputs, events }
}

/// The prefix of the name of each blocked pair's input held at zero.
const BLOCKED_PAIR_ZERO: &str = "z";

/// The deepest a node that declares members may sit: a root is at depth
/// 0, so the design nests at most three levels of nodes.
const DEEPEST_DECLARER: usize = 1;

/// The chains a call's sites are drawn from: two outer sites, and one inner
/// site reached from each, so one inner site is reached from two outer
/// calls.
const CHAINS: [&[u64]; 4] = [&[1], &[2], &[1, 7], &[2, 7]];

/// A `Calls` input and the calls that read it.
#[derive(Clone)]
struct CallsInput {
    name: String,
    /// The paths of calls that read it whose children go into `paths`.
    calls: Vec<ModelPath>,
    /// How many terms each of those calls has.
    terms: usize,
    /// Whether its sites declare only cells: it is a callee's, so no call
    /// nests deeper.
    inner: bool,
}

/// A members input and the node that binds it.
struct Level {
    input: String,
    at: ModelPath,
    depth: usize,
    kind: ToyKind,
    /// One past the highest ordinal the members input has ever held.
    ordinals: usize,
}

impl Level {
    /// The ordinal and kind of each member of `held`, the level's members.
    ///
    /// # Panics
    ///
    /// If `held` holds a member at a step no ordinal of the level gives,
    /// outside its solve group.
    fn siblings(&self, held: &BTreeMap<Step, Decl>) -> Vec<Sibling> {
        let present: Vec<Sibling> = (0..self.ordinals)
            .filter_map(|ordinal| {
                let decl = held.get(&member_step(ordinal))?;
                Some((ordinal, decl.kind))
            })
            .collect();
        let drawn = held.keys().filter(|at| !is_group_step(at));
        assert_eq!(
            present.len(),
            drawn.count(),
            "{} holds a member at a step no ordinal below {} gives",
            self.input,
            self.ordinals
        );
        present
    }
}

/// A sibling member: its ordinal and its kind.
type Sibling = (usize, ToyKind);

/// Inputs a new declaration needs, set alongside it.
type Needed = Vec<(Key, Val)>;

/// What an edit changes.
#[derive(Clone, Copy)]
enum Change {
    Int,
    Flag,
    Count,
    Member,
    Remove,
    Root,
    Limit,
    Calls,
}

struct Generator {
    rng: XorShift64Star,
    features: Features,
    ints: Vec<String>,
    flags: Vec<String>,
    counts: Vec<String>,
    levels: Vec<Level>,
    roots: Vec<String>,
    calls: Vec<CallsInput>,
    /// The steps of the children each member call's sites declare, last
    /// drawn.
    call_steps: BTreeMap<ModelPath, Vec<Step>>,
    /// Every path the design has declared, and a few it never declares.
    paths: Vec<ModelPath>,
    named: usize,
    /// The solve feature's draws, from a stream of their own.
    solve: SolveDraws,
    /// The nested feature's draws, from a stream of their own.
    nested: NestedDraws,
    /// The toggled child feature's draws, from a stream of their own.
    child: ChildDraws,
    /// The probe feature's draws, from a stream of their own.
    probe: ProbeDraws,
}

impl Generator {
    fn fresh(&mut self, prefix: &str) -> String {
        self.named += 1;
        format!("{prefix}{}", self.named)
    }

    fn int_value(&mut self) -> i64 {
        self.rng.below(13) as i64 - 3
    }

    fn some_int(&mut self) -> String {
        self.rng.choose(&self.ints).clone()
    }

    fn design(&mut self) -> Inputs {
        let mut needed = Needed::new();
        for _ in 0..3 + self.rng.below(3) {
            let name = self.fresh("i");
            needed.push((named(&name), int(self.int_value())));
            self.ints.push(name);
        }
        if self.features.guard || self.features.call {
            for _ in 0..1 + self.rng.below(2) {
                let name = self.fresh("f");
                needed.push((named(&name), flag(self.rng.chance(1, 2))));
                self.flags.push(name);
            }
        }
        for at in 0..1 + self.rng.below(3) {
            let name = format!("r{at}");
            let decl = self.root_decl(&name, &mut needed);
            needed.push((root(&name), declaration(decl)));
            self.roots.push(name);
        }
        if self.features.solve {
            self.solve.sibling_instances(&mut needed);
        }
        if self.features.toggled_child {
            self.child.declare(&mut needed);
        }
        if self.features.probe {
            self.probe.root(&mut needed);
        }
        self.paths.push(path("nowhere", []));
        if self.features.limits {
            for limit in [Limit::Depth, Limit::ChildrenPerNode] {
                if self.rng.chance(1, 2) {
                    needed.push((Key::Limit(limit), bound(self.limit_value(limit))));
                }
            }
        }
        needed.into_iter().collect()
    }

    /// A setting of `limit` that cuts into the design's nesting without
    /// failing most of it. Members sit at depth 1, their members and
    /// elements at 2, and those members' elements at 3. A level holds up
    /// to four drawn members, the deep pair and the blocked pair; a count
    /// reads up to 4.
    fn limit_value(&mut self, limit: Limit) -> u64 {
        let least = match limit {
            Limit::Depth => 1,
            Limit::ChildrenPerNode => 5,
        };
        least + self.rng.below(3) as u64
    }

    /// A root's declaration: mostly a scope.
    fn root_decl(&mut self, name: &str, needed: &mut Needed) -> Decl {
        let at = path(name, []);
        self.paths.push(at.clone());
        let mut kinds = vec![ToyKind::Cell];
        if self.features.scope {
            kinds.extend([ToyKind::Scope; 3]);
        }
        if self.features.guard {
            kinds.push(ToyKind::Guard);
        }
        if self.features.collection {
            kinds.push(ToyKind::Collection);
        }
        match *self.rng.choose(&kinds) {
            ToyKind::Cell => self.terms(&at, &[], None),
            ToyKind::Scope => self.scope_at(&at, 0, needed),
            ToyKind::Guard => self.guard_at(&at, 0, None, needed),
            ToyKind::Collection => self.collection_at(&at, &[], needed),
            ToyKind::Shape | ToyKind::Measure => unreachable!("a root is never on the kernel"),
            ToyKind::Call => unreachable!("no call is drawn here"),
            ToyKind::Solve | ToyKind::Solved(_) => unreachable!("no solve is drawn here"),
            ToyKind::Probe => unreachable!("no probe is drawn here"),
        }
    }

    /// The declaration of member m`ordinal` of `level`, reading through
    /// its declarer only the declarer itself or the `earlier` siblings.
    fn member(
        &mut self,
        level: &Level,
        ordinal: usize,
        earlier: &[Sibling],
        needed: &mut Needed,
    ) -> Decl {
        let at = level.at.child(member_step(ordinal));
        self.paths.push(at.clone());
        let depth = level.depth + 1;
        let mut kinds = vec![ToyKind::Cell; 3];
        if self.features.scope && depth <= DEEPEST_DECLARER {
            kinds.push(ToyKind::Scope);
        }
        if self.features.guard && depth <= DEEPEST_DECLARER {
            kinds.push(ToyKind::Guard);
        }
        if self.features.collection {
            kinds.push(ToyKind::Collection);
        }
        if self.features.call {
            kinds.push(ToyKind::Call);
        }
        match *self.rng.choose(&kinds) {
            ToyKind::Cell if self.features.kernel && self.rng.chance(1, 3) => {
                self.on_kernel(earlier)
            }
            ToyKind::Cell => self.member_cell(&at, level, earlier, needed),
            ToyKind::Scope => self.scope_at(&at, depth, needed),
            ToyKind::Guard => self.guard_at(&at, depth, Some(level.kind), needed),
            ToyKind::Collection => self.collection_at(&at, earlier, needed),
            ToyKind::Call => self.member_call(&at, level, earlier, needed),
            ToyKind::Shape | ToyKind::Measure => unreachable!("the kernel takes a cell's place"),
            ToyKind::Solve | ToyKind::Solved(_) => unreachable!("no solve is drawn here"),
            ToyKind::Probe => unreachable!("no probe is drawn here"),
        }
    }

    /// A call of terms drawn as a member cell's are, at times only while a
    /// flag reads true, over a new `Calls` input.
    fn member_call(
        &mut self,
        at: &ModelPath,
        level: &Level,
        earlier: &[Sibling],
        needed: &mut Needed,
    ) -> Decl {
        let siblings = self.nameable(level, earlier);
        let terms = self.term_binds(at, &siblings, Some(level.kind));
        let calls = CallsInput {
            name: self.fresh("k"),
            calls: vec![at.clone()],
            terms: terms.len(),
            inner: false,
        };
        let sites = self.sites(&calls, needed);
        let steps = sites
            .iter()
            .flat_map(|site| child_steps(&site.sites, site.each, calls.terms))
            .collect();
        self.call_steps.insert(at.clone(), steps);
        let called = call(terms, input(&calls.name));
        needed.push((named(&calls.name), calls_value(sites)));
        self.calls.push(calls);
        if self.rng.chance(2, 3) {
            return when(called, input(&self.rng.choose(&self.flags).clone()));
        }
        called
    }

    /// One or two sites for the calls `calls` names.
    fn sites(&mut self, calls: &CallsInput, needed: &mut Needed) -> Vec<Site> {
        let count = 1 + self.rng.below(2);
        (0..count).map(|_| self.site(calls, needed)).collect()
    }

    /// A site at one of `CHAINS`, at times looping, whose callee is a cell
    /// or, outside an inner `Calls`, at times a call of cells. The paths of
    /// the children it declares in each of the calls go into `paths`.
    fn site(&mut self, calls: &CallsInput, needed: &mut Needed) -> Site {
        let chain = *self.rng.choose(&CHAINS);
        let each = self.rng.chance(1, 2);
        let offset = self.offset();
        let children = self.site_children(calls, chain, each);
        let callee = if !calls.inner && self.rng.chance(1, 4) {
            self.inner_call(&children, needed)
        } else {
            cell(self.callee_terms())
        };
        site(chain, each, offset, callee)
    }

    /// A site's small offset.
    fn offset(&mut self) -> i64 {
        self.rng.below(5) as i64 - 2
    }

    /// The paths of the children a site at `chain` declares in each of the
    /// calls `calls` names, put into `paths` with, at times, a path below
    /// each.
    fn site_children(&mut self, calls: &CallsInput, chain: &[u64], each: bool) -> Vec<ModelPath> {
        let steps = child_steps(chain, each, calls.terms);
        let children: Vec<ModelPath> = calls
            .calls
            .iter()
            .flat_map(|call| steps.iter().map(|step| call.child(step.clone())))
            .collect();
        for child in &children {
            self.paths.push(child.clone());
            if self.rng.chance(1, 4) {
                self.paths.push(child.child(step("x")));
            }
        }
        children
    }

    /// A callee call, declared at each of `at`, of a cell's terms, over a
    /// new inner `Calls` input whose children's paths go into `paths` below
    /// one of `at`.
    fn inner_call(&mut self, at: &[ModelPath], needed: &mut Needed) -> Decl {
        let terms = self.callee_terms();
        let calls = CallsInput {
            name: self.fresh("k"),
            calls: vec![self.rng.choose(at).clone()],
            terms: terms.len(),
            inner: true,
        };
        let sites = self.sites(&calls, needed);
        needed.push((named(&calls.name), calls_value(sites)));
        let callee = call(terms, input(&calls.name));
        self.calls.push(calls);
        callee
    }

    /// A callee's terms: its argument at "0", bound by its call, then up to
    /// two of inputs, its call's first term and, with cycles on, its call.
    fn callee_terms(&mut self) -> Vec<Bind> {
        let sources = if self.features.cycles { 4 } else { 3 };
        let count = self.rng.below(3);
        let others: Vec<_> = (0..count)
            .map(|_| match self.rng.below(sources) {
                0 | 1 => input(&self.some_int()),
                2 => passed("0", []),
                _ => declarer([]),
            })
            .collect();
        iter::once(constant(int(0))).chain(others).collect()
    }

    /// A measure of an earlier shape, or a shape over an int input.
    fn on_kernel(&mut self, earlier: &[Sibling]) -> Decl {
        let shapes = of_kind(earlier, ToyKind::Shape);
        if !shapes.is_empty() && self.rng.chance(1, 2) {
            return measure(declarer([member_step(*self.rng.choose(&shapes))]));
        }
        shape(input(&self.some_int()))
    }

    /// A picker of an earlier collection, or a cell of terms, as a member
    /// of `level`.
    fn member_cell(
        &mut self,
        at: &ModelPath,
        level: &Level,
        earlier: &[Sibling],
        needed: &mut Needed,
    ) -> Decl {
        let collections = of_kind(earlier, ToyKind::Collection);
        if self.features.collection && !collections.is_empty() && self.rng.chance(1, 2) {
            let cells = of_kind(earlier, ToyKind::Cell);
            let pick = if !cells.is_empty() && self.rng.chance(1, 3) {
                declarer([member_step(*self.rng.choose(&cells))])
            } else {
                input(&self.some_int())
            };
            let from = declarer([member_step(*self.rng.choose(&collections))]);
            return picker(pick, from);
        }
        let siblings = self.nameable(level, earlier);
        let mut terms = self.term_binds(at, &siblings, Some(level.kind));
        terms.extend(self.call_child_read(level, earlier));
        self.maybe_divided(cell(terms), earlier, needed)
    }

    /// At times, a read of a child an earlier sibling call declares.
    fn call_child_read(&mut self, level: &Level, earlier: &[Sibling]) -> Option<Bind> {
        let calls = of_kind(earlier, ToyKind::Call);
        if calls.is_empty() || !self.rng.chance(1, 2) {
            return None;
        }
        let called = member_step(*self.rng.choose(&calls));
        let steps = self
            .call_steps
            .get(&level.at.child(called.clone()))?
            .clone();
        let child = self.rng.choose(&steps).clone();
        Some(declarer([called, child]))
    }

    /// The ordinals of the siblings a term of a member of `level` may
    /// name: the `earlier` ones; with cycles on, at times every ordinal of
    /// the level, the member's own and later ones included.
    fn nameable(&mut self, level: &Level, earlier: &[Sibling]) -> Vec<usize> {
        if self.features.cycles && self.rng.chance(1, 2) {
            return (0..level.ordinals).collect();
        }
        earlier.iter().map(|(ordinal, _)| *ordinal).collect()
    }

    /// `cell`, or `cell` divided by an earlier sibling cell or by a new int
    /// input, either often zero.
    fn maybe_divided(&mut self, cell: Decl, earlier: &[Sibling], needed: &mut Needed) -> Decl {
        if !(self.features.divide && self.rng.chance(1, 2)) {
            return cell;
        }
        let cells = of_kind(earlier, ToyKind::Cell);
        if !cells.is_empty() && self.rng.chance(1, 2) {
            return divided(cell, declarer([member_step(*self.rng.choose(&cells))]));
        }
        let name = self.fresh("d");
        needed.push((named(&name), int(self.rng.below(3) as i64)));
        self.ints.push(name.clone());
        divided(cell, input(&name))
    }

    /// A cell of up to three terms: mostly inputs, else the siblings at
    /// the ordinals `siblings`, places below them, or the declarer itself.
    fn terms(
        &mut self,
        at: &ModelPath,
        siblings: &[usize],
        declarer_kind: Option<ToyKind>,
    ) -> Decl {
        cell(self.term_binds(at, siblings, declarer_kind))
    }

    /// Up to three terms for a node at `at`, as `terms` draws them.
    fn term_binds(
        &mut self,
        at: &ModelPath,
        siblings: &[usize],
        declarer_kind: Option<ToyKind>,
    ) -> Vec<Bind> {
        if self.rng.chance(1, 4) {
            self.paths.push(at.child(step("x")));
        }
        let count = self.rng.below(4);
        (0..count)
            .map(|_| match self.rng.below(10) {
                5..=7 if !siblings.is_empty() => {
                    declarer([member_step(*self.rng.choose(siblings))])
                }
                8 if !siblings.is_empty() => {
                    declarer([member_step(*self.rng.choose(siblings)), step("x")])
                }
                9 if declarer_kind.is_some() => declarer([]),
                9 => passed("members", []),
                _ => input(&self.some_int()),
            })
            .collect()
    }

    fn scope_at(&mut self, at: &ModelPath, depth: usize, needed: &mut Needed) -> Decl {
        let level = self.level(at, depth, ToyKind::Scope, needed);
        let decl = scope(&level.input);
        self.levels.push(level);
        decl
    }

    /// A guard on a flag, or, below another guard, on its condition.
    fn guard_at(
        &mut self,
        at: &ModelPath,
        depth: usize,
        declarer_kind: Option<ToyKind>,
        needed: &mut Needed,
    ) -> Decl {
        let condition = if declarer_kind == Some(ToyKind::Guard) && self.rng.chance(1, 2) {
            passed("condition", [])
        } else {
            input(&self.rng.choose(&self.flags).clone())
        };
        let level = self.level(at, depth, ToyKind::Guard, needed);
        let decl = guard(condition, &level.input);
        self.levels.push(level);
        decl
    }

    /// A new members input for the node at `at`: one to four drawn members,
    /// then, with limits on and at times, the deep pair, then, with divide
    /// on, the blocked pair.
    fn level(&mut self, at: &ModelPath, depth: usize, kind: ToyKind, needed: &mut Needed) -> Level {
        let count = 1 + self.rng.below(4);
        let mut level = Level {
            input: self.fresh("s"),
            at: at.clone(),
            depth,
            kind,
            ordinals: count,
        };
        let mut held = BTreeMap::new();
        let mut earlier = Vec::new();
        for ordinal in 0..count {
            let decl = self.member(&level, ordinal, &earlier, needed);
            earlier.push((ordinal, decl.kind));
            held.insert(member_step(ordinal), decl);
        }
        if self.features.limits && self.rng.chance(1, 2) {
            self.deep_pair(&mut level, &mut held, needed);
        }
        if self.features.divide {
            self.blocked_pair(&mut level, &mut held, needed);
        }
        if self.features.solve && !self.solve.drawn() {
            let (at, group) = self.solve.group(&level.at, needed);
            held.insert(at, group);
        }
        if self.features.solve && self.features.nested && !self.nested.drawn() {
            let (at, group) = self.nested.group(&level.at, needed);
            held.insert(at, group);
        }
        needed.push((named(&level.input), members(held)));
        level
    }

    /// Appends to `held`, the members of `level`, a collection of one to
    /// four elements and a sibling cell whose only term reads its first
    /// element, one level deeper than the cell: a read a depth setting can
    /// cut while leaving the cell itself within it.
    fn deep_pair(
        &mut self,
        level: &mut Level,
        held: &mut BTreeMap<Step, Decl>,
        needed: &mut Needed,
    ) {
        let counted = member_step(level.ordinals);
        let reader = member_step(level.ordinals + 1);
        level.ordinals += 2;
        let count = self.fresh("n");
        needed.push((named(&count), int(1 + self.rng.below(4) as i64)));
        self.counts.push(count.clone());
        let element = self.fresh("e");
        needed.push((named(&element), declaration(self.element())));
        held.insert(counted.clone(), collection(input(&count), input(&element)));
        held.insert(
            reader.clone(),
            cell([declarer([counted.clone(), index(0)])]),
        );
        let elements = level.at.child(counted);
        self.paths
            .extend([elements.child(index(0)), elements, level.at.child(reader)]);
    }

    /// Appends to `held`, the members of `level`, a cell dividing by a new
    /// input held at zero and a sibling cell whose only term reads it.
    fn blocked_pair(
        &mut self,
        level: &mut Level,
        held: &mut BTreeMap<Step, Decl>,
        needed: &mut Needed,
    ) {
        let failing = level.ordinals;
        let blocked = failing + 1;
        level.ordinals += 2;
        let zero = self.fresh(BLOCKED_PAIR_ZERO);
        needed.push((named(&zero), int(0)));
        held.insert(member_step(failing), divided(cell([]), input(&zero)));
        held.insert(
            member_step(blocked),
            cell([declarer([member_step(failing)])]),
        );
        for ordinal in [failing, blocked] {
            self.paths.push(level.at.child(member_step(ordinal)));
        }
    }

    /// A collection counting a new input, or an earlier sibling cell, of
    /// new element declarations.
    fn collection_at(&mut self, at: &ModelPath, earlier: &[Sibling], needed: &mut Needed) -> Decl {
        let cells = of_kind(earlier, ToyKind::Cell);
        let count = if !cells.is_empty() && self.rng.chance(1, 3) {
            declarer([member_step(*self.rng.choose(&cells))])
        } else {
            let name = self.fresh("n");
            needed.push((named(&name), int(self.rng.below(5) as i64)));
            self.counts.push(name.clone());
            input(&name)
        };
        let element = self.fresh("e");
        needed.push((named(&element), declaration(self.element())));
        self.paths.push(at.child(index(0)));
        self.paths.push(at.child(index(self.rng.below(6) as u64)));
        collection(count, input(&element))
    }

    /// An element: a cell over inputs, its collection's count, or the
    /// collection itself.
    fn element(&mut self) -> Decl {
        let count = 1 + self.rng.below(3);
        let terms: Vec<_> = (0..count)
            .map(|_| match self.rng.below(6) {
                3 | 4 => passed("count", []),
                5 => declarer([]),
                _ => input(&self.some_int()),
            })
            .collect();
        cell(terms)
    }

    fn events(&mut self, initial: &Inputs, count: usize) -> Vec<HostEvent> {
        let mut snapshots = vec![initial.clone()];
        let mut events = Vec::new();
        let mut edit_driven = None;
        while events.len() < count {
            let event = match edit_driven.take() {
                Some(from) => self.edit(from, &snapshots[from]),
                None => match self.rng.below(5) {
                    0 | 1 => {
                        let from = self.snapshot(snapshots.len());
                        self.edit(from, &snapshots[from])
                    }
                    2 | 3 => {
                        let on = self.snapshot(snapshots.len());
                        let mut paths = self.demand();
                        let budget = self.budget();
                        if budget.is_none() {
                            paths.extend(self.solve.instance_demand());
                            paths.extend(self.child.demand());
                        }
                        HostEvent::Evaluate {
                            on,
                            paths,
                            budget,
                            then: *self.rng.choose(&[Then::Leave, Then::End]),
                        }
                    }
                    _ => {
                        let on = self.snapshot(snapshots.len());
                        if events.len() + 1 < count {
                            edit_driven = Some(on);
                        }
                        HostEvent::Drive {
                            on,
                            paths: self.demand(),
                            turns: self.rng.below(3) as u8,
                            then: *self.rng.choose(&[Then::Leave, Then::End]),
                        }
                    }
                },
            };
            push(&mut snapshots, &mut events, event);
        }
        if self.features.inherit {
            if let Some(&HostEvent::Drive { on, .. }) = events.last() {
                let owed = self.edit(on, &snapshots[on]);
                push(&mut snapshots, &mut events, owed);
            }
            for event in self.inheriting(&snapshots) {
                push(&mut snapshots, &mut events, event);
            }
        }
        events
    }

    /// The inheriting triple, after the events that made `snapshots`: an
    /// Evaluate left live on the latest, an Edit from it, and an Evaluate
    /// or a Drive on the edit demanding what the first did, and at times
    /// more. The first demands drawn paths and, mostly, a reader: a path
    /// whose work reads a place. The edit then changes inputs that first
    /// place reads, and at times removes an input the reader reads itself,
    /// which reads absent and stops a cell at that term, so the reader may
    /// leave a place it read; or else it changes inputs the drawn paths
    /// read. It also makes the solve, nested, toggled child and probe
    /// features' changes, and keeps what their demands draw. Each Evaluate
    /// also demands the solve of a sibling instance, as every unbudgeted
    /// one does. The solve feature's draws come from its own streams, and its
    /// nodes, which no other node reads, do not bias the edit, so with it
    /// on the generator's own stream draws as it does with it off.
    fn inheriting(&mut self, snapshots: &[Inputs]) -> [HostEvent; INHERITING_EVENTS] {
        let on = snapshots.len() - 1;
        let mut reference = unlimited(&snapshots[on]);
        let mut drawn = self.drawn_paths();
        let mut edited_through = drawn.clone();
        let mut removed = None;
        let readers = readers(&mut reference, &self.paths);
        if !readers.is_empty() && self.rng.chance(2, 3) {
            let (reader, first) = self.rng.choose(&readers).clone();
            removed = self.removal_read_by(&reference, &reader);
            drawn.push(reader);
            edited_through = vec![first];
        }
        let mut kept = drawn;
        kept.extend(self.solve.demand());
        kept.extend(self.nested.demand());
        kept.extend(self.probe.demand());
        kept.extend(self.solve.instance_demand());
        kept.extend(self.child.demand());
        let mut changes = self.read_changes(&snapshots[on], &mut reference, &edited_through);
        changes.extend(removed);
        changes.extend(self.solve.edit(&snapshots[on]));
        changes.extend(self.nested.edit(&snapshots[on]));
        changes.extend(self.child.flip(&snapshots[on]));
        changes.extend(self.probe.edit(&snapshots[on]));
        let mut paths = kept.clone();
        if self.rng.chance(1, 2) {
            paths.extend(self.demand());
        }
        let then = *self.rng.choose(&[Then::Leave, Then::End]);
        let later = match self.rng.chance(1, 3) {
            true => HostEvent::Drive {
                on: on + 1,
                paths,
                turns: self.rng.below(3) as u8,
                then,
            },
            false => HostEvent::Evaluate {
                on: on + 1,
                paths: paths
                    .into_iter()
                    .chain(self.solve.instance_demand())
                    .collect(),
                budget: None,
                then,
            },
        };
        let earlier = HostEvent::Evaluate {
            on,
            paths: kept,
            budget: None,
            then: Then::Leave,
        };
        [earlier, HostEvent::Edit { from: on, changes }, later]
    }

    /// At times, the removal of an input outside the solve feature's that
    /// the node at `reader` reads itself in `reference`.
    fn removal_read_by(
        &mut self,
        reference: &Reference,
        reader: &ModelPath,
    ) -> Option<(Key, Option<Val>)> {
        let own: Vec<&Key> = reference
            .inputs_read_by(reader)
            .filter(|key| matches!(key, Key::Named(name) if !self.feature_owns(name)))
            .collect();
        if own.is_empty() || !self.rng.chance(1, 2) {
            return None;
        }
        Some(((*self.rng.choose(&own)).clone(), None))
    }

    /// Whether the solve, the nested, the toggled child or the probe
    /// feature made the input `name`.
    fn feature_owns(&self, name: &str) -> bool {
        self.solve.owns(name)
            || self.nested.owns(name)
            || ChildDraws::owns(name)
            || self.probe.owns(name)
    }

    /// One or two changes to int or flag inputs of `current` that the
    /// answers at `through` read in `reference`, outside the solve
    /// feature's: an int moved by one, which often leaves a quotient as it
    /// was, set to zero, which fails a divisor and empties a count, or
    /// drawn afresh; a flag flipped. Where they read none, one change of
    /// any edit.
    fn read_changes(
        &mut self,
        current: &Inputs,
        reference: &mut Reference,
        through: &[ModelPath],
    ) -> Vec<(Key, Option<Val>)> {
        let read: Vec<(Key, Val)> = inputs_read(reference, through)
            .into_iter()
            .filter(|key| matches!(key, Key::Named(name) if !self.feature_owns(name)))
            .filter_map(|key| match current.get(&key) {
                Some(value @ (Val::Int(_) | Val::Bool(_))) => Some((key, value.clone())),
                _ => None,
            })
            .collect();
        if read.is_empty() {
            return self.change(current);
        }
        let mut changes: Vec<(Key, Option<Val>)> = Vec::new();
        for _ in 0..1 + self.rng.below(2) {
            let (key, value) = self.rng.choose(&read).clone();
            let changed = match value {
                Val::Int(_) if self.counts.iter().any(|count| key == named(count)) => {
                    int(self.rng.below(5) as i64)
                }
                Val::Int(value) => match self.rng.below(4) {
                    0 => int(value + 1),
                    1 => int(value - 1),
                    2 => int(0),
                    _ => int(self.int_value()),
                },
                Val::Bool(value) => flag(!value),
                _ => unreachable!("only int and flag inputs are drawn"),
            };
            changes.retain(|(earlier, _)| *earlier != key);
            changes.push((key, Some(changed)));
        }
        changes
    }

    /// A snapshot index below `made`, mostly the latest.
    fn snapshot(&mut self, made: usize) -> usize {
        if self.rng.chance(2, 3) {
            made - 1
        } else {
            self.rng.below(made)
        }
    }

    /// With budgets on, at times a paths budget, spread around what a
    /// demand needs resolved: each path, its ancestors, and what their
    /// nodes read.
    fn budget(&mut self) -> Option<u64> {
        if !(self.features.budgets && self.rng.chance(1, 2)) {
            return None;
        }
        Some(self.rng.below(12) as u64)
    }

    /// Up to four paths the design declares, and, with solve, nested or
    /// probe on, at times a path of what those features drew.
    fn demand(&mut self) -> Vec<ModelPath> {
        let mut paths = self.drawn_paths();
        paths.extend(self.solve.demand());
        paths.extend(self.nested.demand());
        paths.extend(self.probe.demand());
        paths
    }

    /// Up to four paths the design declares, drawn from the generator's own
    /// stream.
    fn drawn_paths(&mut self) -> Vec<ModelPath> {
        (0..1 + self.rng.below(4))
            .map(|_| self.rng.choose(&self.paths).clone())
            .collect()
    }

    /// One or two changes, and, with solve, nested or probe on, at times
    /// changes to what those features drew.
    fn edit(&mut self, from: usize, current: &Inputs) -> HostEvent {
        let mut changes = Vec::new();
        for _ in 0..1 + self.rng.below(2) {
            changes.extend(self.change(current));
        }
        changes.extend(self.solve.edit(current));
        changes.extend(self.nested.edit(current));
        changes.extend(self.child.edit(current));
        changes.extend(self.probe.edit(current));
        HostEvent::Edit { from, changes }
    }

    /// One change to `current`, with any inputs a new declaration needs.
    fn change(&mut self, current: &Inputs) -> Vec<(Key, Option<Val>)> {
        let mut sorts = vec![Change::Int, Change::Int, Change::Remove, Change::Root];
        if !self.flags.is_empty() {
            sorts.push(Change::Flag);
        }
        if !self.counts.is_empty() {
            sorts.push(Change::Count);
        }
        if !self.levels.is_empty() {
            sorts.extend([Change::Member; 3]);
        }
        if self.features.limits {
            sorts.push(Change::Limit);
        }
        if !self.calls.is_empty() {
            sorts.extend([Change::Calls; 2]);
        }
        let mut needed = Needed::new();
        let mut changes = match *self.rng.choose(&sorts) {
            Change::Int => {
                let name = self.some_int();
                vec![(named(&name), Some(int(self.int_value())))]
            }
            Change::Flag => {
                let name = self.rng.choose(&self.flags).clone();
                vec![(named(&name), Some(flag(self.rng.chance(1, 2))))]
            }
            Change::Count => {
                let name = self.rng.choose(&self.counts).clone();
                vec![(named(&name), Some(int(self.rng.below(5) as i64)))]
            }
            Change::Member => self.member_change(current, &mut needed),
            Change::Remove => {
                let present: Vec<_> = current
                    .keys()
                    .filter(|key| matches!(key, Key::Named(name) if !self.feature_owns(name)))
                    .collect();
                match present.is_empty() {
                    true => Vec::new(),
                    false => vec![((*self.rng.choose(&present)).clone(), None)],
                }
            }
            Change::Root => {
                let name = self.rng.choose(&self.roots).clone();
                let decl = self.root_decl(&name, &mut needed);
                vec![(root(&name), Some(declaration(decl)))]
            }
            Change::Limit => vec![self.limit_change(current)],
            Change::Calls => vec![self.calls_change(current, &mut needed)],
        };
        changes.extend(needed.into_iter().map(|(key, value)| (key, Some(value))));
        changes
    }

    /// A limit setting set to a new value, or, at times where it is set,
    /// removed.
    fn limit_change(&mut self, current: &Inputs) -> (Key, Option<Val>) {
        let limit = *self.rng.choose(&[Limit::Depth, Limit::ChildrenPerNode]);
        let key = Key::Limit(limit);
        if current.contains_key(&key) && self.rng.chance(1, 2) {
            return (key, None);
        }
        (key, Some(bound(self.limit_value(limit))))
    }

    /// Some `Calls` input with one site replaced, its `each` toggled or its
    /// offset changed; new sites where the input is removed or holds none.
    fn calls_change(&mut self, current: &Inputs, needed: &mut Needed) -> (Key, Option<Val>) {
        let calls = self.rng.choose(&self.calls).clone();
        let key = named(&calls.name);
        let mut sites = match current.get(&key) {
            Some(Val::Calls(sites)) if !sites.is_empty() => sites.clone(),
            _ => return (key, Some(calls_value(self.sites(&calls, needed)))),
        };
        let at = self.rng.below(sites.len());
        match self.rng.below(3) {
            0 => sites[at] = self.site(&calls, needed),
            1 => {
                let changed = &mut sites[at];
                changed.each = !changed.each;
                self.site_children(&calls, &changed.sites.clone(), changed.each);
            }
            _ => sites[at].offset = self.offset(),
        }
        (key, Some(calls_value(sites)))
    }

    /// A member of some level added at the next ordinal, replaced, or
    /// removed.
    fn member_change(&mut self, current: &Inputs, needed: &mut Needed) -> Vec<(Key, Option<Val>)> {
        let at = self.rng.below(self.levels.len());
        let mut level = self.levels.swap_remove(at);
        let key = named(&level.input);
        let mut held = match current.get(&key) {
            Some(Val::Members(held)) => held.clone(),
            _ => BTreeMap::new(),
        };
        let present = level.siblings(&held);
        match (self.rng.below(3), present.last()) {
            (1, Some(_)) => {
                let ordinal = self.rng.choose(&present).0;
                let decl = self.member(&level, ordinal, &before(&present, ordinal), needed);
                held.insert(member_step(ordinal), decl);
            }
            (2, Some(_)) => {
                held.remove(&member_step(self.rng.choose(&present).0));
            }
            (_, last) => {
                let ordinal = last.map_or(0, |(ordinal, _)| ordinal + 1);
                level.ordinals = level.ordinals.max(ordinal + 1);
                let decl = self.member(&level, ordinal, &present, needed);
                held.insert(member_step(ordinal), decl);
            }
        }
        self.levels.push(level);
        let last = self.levels.len() - 1;
        self.levels.swap(at, last);
        vec![(key, Some(Val::Members(held)))]
    }
}

/// A reference for `inputs` with their limit settings removed: what each
/// node reads there does not move with a solve group, one member more,
/// that a children-per-node setting would otherwise cut.
fn unlimited(inputs: &Inputs) -> Reference {
    let mut unlimited = inputs.clone();
    unlimited.retain(|key, _| !matches!(key, Key::Limit(_)));
    Reference::new(unlimited)
}

/// Pushes `event`, and the snapshot it makes if it is an Edit.
fn push(snapshots: &mut Vec<Inputs>, events: &mut Vec<HostEvent>, event: HostEvent) {
    if let HostEvent::Edit { from, changes } = &event {
        snapshots.push(edited(&snapshots[*from], changes));
    }
    events.push(event);
}

fn member_step(ordinal: usize) -> Step {
    step(&format!("m{ordinal}"))
}

/// The steps of the children a site at `chain` declares in a call of
/// `terms` terms: one, or, for a site that loops, one per term and one past
/// the last.
fn child_steps(chain: &[u64], each: bool, terms: usize) -> Vec<Step> {
    if !each {
        return vec![call_step(chain, None)];
    }
    let past = u64::try_from(terms).expect("a count of terms fits in a u64");
    (0..=past)
        .map(|index| call_step(chain, Some(index)))
        .collect()
}

/// The members of `present` below `ordinal`.
fn before(present: &[Sibling], ordinal: usize) -> Vec<Sibling> {
    present
        .iter()
        .filter(|(at, _)| *at < ordinal)
        .copied()
        .collect()
}

/// The ordinals of the members of `kind` among `siblings`.
fn of_kind(siblings: &[Sibling], kind: ToyKind) -> Vec<usize> {
    siblings
        .iter()
        .filter(|(_, of)| *of == kind)
        .map(|(ordinal, _)| *ordinal)
        .collect()
}

mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use reify_eval_core::Failure;

    use super::super::case::{Case, HostEvent, Then};
    use super::super::child_draws::ChildDraws;
    use super::super::design::{Bind, Decl, Key, ModelPath, PartType, ToyKind, Val};
    use super::super::expected::{Expect, Invalid};
    use super::super::reference::{Reference, first_invalid};
    use super::super::trials_rested_on::at_sibling_instances;
    use super::{
        BLOCKED_PAIR_ZERO, Features, GATE_EVENTS, GATE_SEEDS, INHERITING_EVENTS, gate_case,
        gate_cases, generate, is_group_step, is_instances_root,
    };

    /// Every input value a case sets, initially or by an edit.
    fn values(case: &Case) -> Vec<(&Key, &Val)> {
        let edited = case.events.iter().flat_map(|event| match event {
            HostEvent::Edit { changes, .. } => changes
                .iter()
                .filter_map(|(key, value)| value.as_ref().map(|value| (key, value)))
                .collect(),
            _ => Vec::new(),
        });
        case.inputs.iter().chain(edited).collect()
    }

    /// The declarations `value` holds directly.
    fn within(value: &Val) -> Vec<&Decl> {
        match value {
            Val::Decl(decl) => vec![decl],
            Val::Members(members) => members.values().collect(),
            Val::Calls(sites) => sites.iter().map(|site| &site.callee).collect(),
            Val::Int(_) | Val::Bool(_) | Val::Bound(_) | Val::Problem(_) => Vec::new(),
        }
    }

    /// Every declaration a case holds, members' members included.
    fn decls(case: &Case) -> Vec<&Decl> {
        values(case)
            .into_iter()
            .flat_map(|(_, value)| within(value))
            .collect()
    }

    #[test]
    fn a_seed_gives_one_case_and_another_seed_another() {
        let features = Features::structure();
        assert_eq!(
            generate(7, features, GATE_EVENTS),
            generate(7, features, GATE_EVENTS)
        );
        assert_ne!(
            generate(7, features, GATE_EVENTS),
            generate(8, features, GATE_EVENTS)
        );
    }

    #[test]
    fn gate_cases_name_made_snapshots_edit_after_each_drive_and_are_valid() {
        for (seed, case) in gate_cases() {
            let tail = GATE_EVENTS + INHERITING_EVENTS;
            assert!(
                (tail..=tail + 1).contains(&case.events.len()),
                "seed {seed}: {} events",
                case.events.len()
            );
            assert!(case.names_made_snapshots(), "seed {seed}: {case:?}");
            let mut made = 1;
            for (at, event) in case.events.iter().enumerate() {
                if let HostEvent::Drive { on, .. } = event
                    && at + 1 < case.events.len()
                {
                    let next = &case.events[at + 1];
                    let edits_driven = matches!(next, HostEvent::Edit { from, .. } if from == on);
                    assert!(
                        edits_driven,
                        "seed {seed}: event {at} is a Drive on {on}, then {next:?}"
                    );
                }
                if let HostEvent::Edit { .. } = event {
                    made += 1;
                }
            }
            assert!(made > 1, "seed {seed} edits nothing");
            assert_eq!(first_invalid(&case), None, "seed {seed}");
        }
    }

    #[test]
    fn the_gate_runs_every_feature() {
        let every = Features {
            scope: true,
            guard: true,
            collection: true,
            divide: true,
            kernel: true,
            cycles: true,
            limits: true,
            budgets: true,
            call: true,
            solve: true,
            nested: true,
            toggled_child: true,
            inherit: true,
            probe: true,
        };
        assert_eq!(Features::every(), every);
        assert!(!Features::structure().cycles);
        assert!(!Features::structure().limits);
        assert!(!Features::structure().budgets);
        assert!(!Features::structure().call);
        assert!(!Features::structure().solve);
        assert!(!Features::structure().toggled_child);
        assert!(!Features::structure().inherit);
        assert!(!Features::structure().probe);
        for seed in GATE_SEEDS {
            let case = generate(seed, every, GATE_EVENTS);
            assert_eq!(gate_case(seed), case, "seed {seed}");
        }
    }

    /// Whether `features` lets a design hold a declaration of `kind`: the
    /// toggled child declares a call.
    fn allows(features: Features, kind: ToyKind) -> bool {
        match kind {
            ToyKind::Cell => true,
            ToyKind::Scope => features.scope,
            ToyKind::Guard => features.guard,
            ToyKind::Collection => features.collection,
            ToyKind::Shape | ToyKind::Measure => features.kernel,
            ToyKind::Call => features.call || features.toggled_child,
            ToyKind::Solve | ToyKind::Solved(_) => features.solve,
            ToyKind::Probe => features.probe,
        }
    }

    #[test]
    fn a_feature_that_is_off_puts_no_declaration_of_its_kind_in_a_case() {
        let cells_only = Features {
            scope: false,
            guard: false,
            collection: false,
            divide: false,
            kernel: false,
            cycles: false,
            limits: false,
            budgets: false,
            call: false,
            solve: false,
            nested: false,
            toggled_child: false,
            inherit: false,
            probe: false,
        };
        let every = Features::every();
        let some_off = [
            cells_only,
            Features::structure(),
            Features {
                divide: false,
                toggled_child: false,
                ..every
            },
            Features {
                kernel: false,
                ..every
            },
            Features {
                call: false,
                toggled_child: false,
                ..every
            },
            Features {
                solve: false,
                ..every
            },
            Features {
                toggled_child: false,
                ..every
            },
            Features {
                probe: false,
                ..every
            },
        ];
        for features in some_off {
            for seed in GATE_SEEDS {
                let case = generate(seed, features, GATE_EVENTS);
                assert!(!case.events.is_empty(), "seed {seed}");
                let problems = values(&case)
                    .into_iter()
                    .any(|(_, value)| matches!(value, Val::Problem(_)));
                assert!(
                    features.solve || features.probe || !problems,
                    "seed {seed}, {features:?}: a problem"
                );
                let child_root = case
                    .inputs
                    .keys()
                    .any(|key| matches!(key, Key::Root(name) if ChildDraws::is_root(name)));
                assert!(
                    features.toggled_child || !child_root,
                    "seed {seed}, {features:?}: the toggled child's root"
                );
                for decl in decls(&case) {
                    assert!(
                        allows(features, decl.kind),
                        "seed {seed}, {features:?}: {decl:?}"
                    );
                    let divides = decl.bindings.contains_key("divisor");
                    assert!(
                        features.divide || features.toggled_child || !divides,
                        "seed {seed}, {features:?}: {decl:?}"
                    );
                }
            }
        }
    }

    /// With inherit off a case is the gate's without what follows its
    /// drawn events: the feature draws nothing until they are drawn.
    /// With it on, those that follow are the inheriting triple, after the
    /// edit a trailing Drive is owed.
    #[test]
    fn with_inherit_off_a_case_is_the_gate_case_without_its_inheriting_triple() {
        let inherit_off = Features {
            inherit: false,
            ..Features::every()
        };
        for (seed, case) in gate_cases() {
            let drawn = generate(seed, inherit_off, GATE_EVENTS);
            assert_eq!(drawn.inputs, case.inputs, "seed {seed}");
            assert_eq!(drawn.events, case.events[..GATE_EVENTS], "seed {seed}");
            let triple = &case.events[case.events.len() - INHERITING_EVENTS..];
            let (kept_on, edit) = match triple {
                [
                    HostEvent::Evaluate {
                        on,
                        budget: None,
                        then: Then::Leave,
                        ..
                    },
                    HostEvent::Edit { from, .. },
                    HostEvent::Evaluate { on: later, .. } | HostEvent::Drive { on: later, .. },
                ] if from == on => (*on, *later),
                _ => panic!("seed {seed}: {triple:?} is not the inheriting triple"),
            };
            assert_eq!(edit, kept_on + 1, "seed {seed}: {triple:?}");
        }
    }

    /// The solve group each members value of `case` holds.
    fn groups(case: &Case) -> Vec<&Decl> {
        values(case)
            .into_iter()
            .flat_map(|(_, value)| match value {
                Val::Members(members) => members
                    .iter()
                    .filter(|(at, _)| is_group_step(at))
                    .map(|(_, group)| group)
                    .collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    /// The names of the inputs the solve groups of `case` and the root of
    /// its sibling instances reach, through their bindings and the values
    /// of the inputs those name: the inputs the solve feature drew.
    fn solve_inputs(case: &Case) -> BTreeSet<String> {
        let mut named: BTreeMap<&str, Vec<&Val>> = BTreeMap::new();
        for (key, value) in values(case) {
            if let Key::Named(name) = key {
                named.entry(name).or_default().push(value);
            }
        }
        let mut unvisited = groups(case);
        for (key, value) in values(case) {
            if matches!(key, Key::Root(name) if is_instances_root(name)) {
                unvisited.extend(within(value));
            }
        }
        let mut reached = BTreeSet::new();
        while let Some(decl) = unvisited.pop() {
            for bind in decl.bindings.values() {
                match bind {
                    Bind::Input(name) if reached.insert(name.clone()) => {
                        let held = named.get(name.as_str()).into_iter().flatten();
                        unvisited.extend(held.flat_map(|value| within(value)));
                    }
                    Bind::Constant(value) => unvisited.extend(within(value)),
                    _ => {}
                }
            }
        }
        reached
    }

    /// `case` with what the solve feature drew taken out: each solve group,
    /// a member at its own step of a members value; the root of the
    /// sibling instances; the inputs the groups and that root reach, and
    /// every change to one; and each demanded path at or below a group or
    /// that root.
    fn without_solve(case: &Case) -> Case {
        let drawn = solve_inputs(case);
        let kept = |key: &Key| match key {
            Key::Named(name) => !drawn.contains(name),
            Key::Root(name) => !is_instances_root(name),
            Key::Limit(_) => true,
        };
        let strip = |value: &Val| match value {
            Val::Members(members) => {
                let outside = members.iter().filter(|(at, _)| !is_group_step(at));
                let outside = outside.map(|(at, decl)| (at.clone(), decl.clone()));
                Val::Members(outside.collect())
            }
            other => other.clone(),
        };
        let outside = |paths: &[ModelPath]| -> Vec<ModelPath> {
            let outside = |path: &&ModelPath| {
                !is_instances_root(&path.root) && !path.steps.iter().any(is_group_step)
            };
            paths.iter().filter(outside).cloned().collect()
        };
        let inputs = case
            .inputs
            .iter()
            .filter(|(key, _)| kept(key))
            .map(|(key, value)| (key.clone(), strip(value)))
            .collect();
        let events = case
            .events
            .iter()
            .map(|event| match event {
                HostEvent::Edit { from, changes } => HostEvent::Edit {
                    from: *from,
                    changes: changes
                        .iter()
                        .filter(|(key, _)| kept(key))
                        .map(|(key, value)| (key.clone(), value.as_ref().map(strip)))
                        .collect(),
                },
                HostEvent::Evaluate {
                    on,
                    paths,
                    budget,
                    then,
                } => HostEvent::Evaluate {
                    on: *on,
                    paths: outside(paths),
                    budget: *budget,
                    then: *then,
                },
                HostEvent::Drive {
                    on,
                    paths,
                    turns,
                    then,
                } => HostEvent::Drive {
                    on: *on,
                    paths: outside(paths),
                    turns: *turns,
                    then: *then,
                },
            })
            .collect();
        Case { inputs, events }
    }

    /// The solve feature draws from a stream of its own and names its
    /// inputs apart, so a case drawn with it on, its draws taken out, is
    /// the case drawn with it off: turning it on shifts no other feature's
    /// draws, which would lose a shape the gate reached.
    #[test]
    fn with_solve_on_the_other_features_draw_as_they_do_with_it_off() {
        let solve_off = Features {
            solve: false,
            ..Features::every()
        };
        let mut with_a_group = 0;
        for seed in GATE_SEEDS {
            let case = generate(seed, Features::every(), GATE_EVENTS);
            with_a_group += usize::from(!groups(&case).is_empty());
            assert_eq!(
                without_solve(&case),
                generate(seed, solve_off, GATE_EVENTS),
                "seed {seed}"
            );
        }
        assert!(with_a_group > 0, "no gate case draws a solve group");
    }

    /// Whether the instances declared `a` and `b` bind the same members.
    fn same_members(a: &Option<Decl>, b: &Option<Decl>) -> bool {
        let members = |instance: &Option<Decl>| {
            let decl = instance.as_ref()?;
            decl.bindings.get("members").cloned()
        };
        members(a).is_some() && members(a) == members(b)
    }

    /// The route the sibling-instance census needs, core-free: a solve
    /// demanded by an unbudgeted Evaluate at a sibling instance of one an
    /// earlier unbudgeted Evaluate demanded, the instances binding the same
    /// members but declared otherwise. The route is there by construction,
    /// so every gate case reaches it but one with fewer than two
    /// unbudgeted Evaluates, or one whose depth setting of 1 cuts an
    /// instance's solve, two steps below its root, where it answers "too
    /// deep" and runs no trial.
    #[test]
    fn the_gate_cases_demand_the_solves_of_sibling_instances_declared_otherwise_in_evaluations_of_their_own()
     {
        let mut counted = 0;
        let (mut too_few, mut cut, mut missed) = (Vec::new(), Vec::new(), Vec::new());
        for (seed, case) in gate_cases() {
            let snapshots = case.snapshots();
            let mut earlier: Vec<(ModelPath, Option<Decl>)> = Vec::new();
            let (mut reached, mut unbudgeted, mut too_deep) = (false, 0, false);
            for event in &case.events {
                let HostEvent::Evaluate {
                    on,
                    paths,
                    budget: None,
                    ..
                } = event
                else {
                    continue;
                };
                unbudgeted += 1;
                let mut reference = Reference::new(snapshots[*on].clone());
                let mut solves = Vec::new();
                for path in paths {
                    let answer = reference.answer(path).expect("the case is valid");
                    too_deep |= is_instances_root(&path.root)
                        && matches!(answer.outcome, Expect::Failure(Failure::TooDeep { .. }));
                    let Some((instance, _)) = path.parent() else {
                        continue;
                    };
                    if answer.node == Some(ToyKind::Solve) {
                        let declared = reference.declaration_at(&instance);
                        solves.push((path.clone(), declared.expect("the case is valid")));
                    }
                }
                reached |= solves.iter().any(|(later, later_instance)| {
                    earlier.iter().any(|(earlier, earlier_instance)| {
                        at_sibling_instances(earlier, later)
                            && earlier_instance != later_instance
                            && same_members(earlier_instance, later_instance)
                    })
                });
                earlier.extend(solves);
            }
            match (reached, unbudgeted, too_deep) {
                (true, _, _) => counted += 1,
                (false, 0 | 1, _) => too_few.push(seed),
                (false, _, true) => cut.push(seed),
                (false, _, false) => missed.push(seed),
            }
        }
        assert!(
            counted > 0 && missed.is_empty(),
            "the gate cases at seeds {missed:?} hold two unbudgeted Evaluates, but none demands, \
             after another's, the solve of a sibling instance over one members source declared \
             otherwise, and no depth setting cuts them: the sibling-instance route is lost \
             ({counted} cases counted; excused: fewer than two unbudgeted Evaluates at {too_few:?}, \
             an instance's solve too deep at {cut:?})"
        );
    }

    #[test]
    fn with_nested_off_every_view_opener_the_gate_seeds_draw_is_one_view_deep() {
        let nested_off = Features {
            nested: false,
            ..Features::every()
        };
        let mut trials = 0;
        for seed in GATE_SEEDS {
            let case = generate(seed, nested_off, GATE_EVENTS);
            assert_eq!(first_invalid(&case), None, "seed {seed}");
            let demanded: BTreeSet<_> = case.demanded().collect();
            for (snapshot, inputs) in case.snapshots().into_iter().enumerate() {
                let mut reference = Reference::new(inputs);
                for path in &demanded {
                    reference.answer(path).expect("the case is valid");
                }
                for trial in reference.every_trial() {
                    trials += 1;
                    let opener = trial.answers().find(|(_, answer)| {
                        matches!(answer.node, Some(ToyKind::Solve | ToyKind::Probe))
                    });
                    assert!(
                        opener.is_none(),
                        "seed {seed}, snapshot {snapshot}: a trial answered {opener:?}"
                    );
                }
            }
        }
        assert!(trials > 0, "no gate case runs a trial");
    }

    #[test]
    fn with_cycles_off_no_case_answers_cycle() {
        let cycles_off = [
            Features::structure(),
            Features {
                cycles: false,
                ..Features::every()
            },
        ];
        for features in cycles_off {
            for seed in GATE_SEEDS {
                let case = generate(seed, features, GATE_EVENTS);
                let demanded: BTreeSet<_> = case.demanded().collect();
                for inputs in case.snapshots() {
                    let mut reference = Reference::new(inputs);
                    for path in &demanded {
                        let outcome = reference.answer(path).map(|answer| answer.outcome);
                        assert_ne!(
                            outcome,
                            Ok(Expect::Failure(Failure::Cycle)),
                            "seed {seed}, {features:?}: {path:?}"
                        );
                    }
                }
            }
        }
    }

    /// Every key an edit of `case` sets or removes.
    fn edited_keys(case: &Case) -> impl Iterator<Item = &Key> {
        case.events.iter().flat_map(|event| match event {
            HostEvent::Edit { changes, .. } => changes.iter().map(|(key, _)| key).collect(),
            _ => Vec::new(),
        })
    }

    fn is_limit(key: &&Key) -> bool {
        matches!(key, Key::Limit(_))
    }

    fn is_limit_failure(outcome: &Result<Expect, Invalid>) -> bool {
        matches!(
            outcome,
            Ok(Expect::Failure(
                Failure::TooDeep { .. } | Failure::TooManyChildren { .. }
            ))
        )
    }

    #[test]
    fn with_limits_off_no_case_holds_a_limit_key_or_answers_a_limit_failure() {
        let limits_off = [
            Features::structure(),
            Features {
                limits: false,
                ..Features::every()
            },
        ];
        for features in limits_off {
            for seed in GATE_SEEDS {
                let case = generate(seed, features, GATE_EVENTS);
                let mut keys = case.inputs.keys().chain(edited_keys(&case));
                let limit = keys.find(is_limit);
                assert_eq!(limit, None, "seed {seed}, {features:?}");
                let demanded: BTreeSet<_> = case.demanded().collect();
                for inputs in case.snapshots() {
                    let mut reference = Reference::new(inputs);
                    for path in &demanded {
                        let outcome = reference.answer(path).map(|answer| answer.outcome);
                        assert!(
                            !is_limit_failure(&outcome),
                            "seed {seed}, {features:?}: {path:?} answers {outcome:?}"
                        );
                    }
                }
            }
        }
    }

    /// The budget of each Evaluate of `case`.
    fn budgets(case: &Case) -> impl Iterator<Item = Option<u64>> {
        case.events.iter().filter_map(|event| match event {
            HostEvent::Evaluate { budget, .. } => Some(*budget),
            HostEvent::Edit { .. } | HostEvent::Drive { .. } => None,
        })
    }

    #[test]
    fn with_budgets_off_no_evaluate_has_a_budget() {
        let budgets_off = [
            Features::structure(),
            Features {
                budgets: false,
                ..Features::every()
            },
        ];
        for features in budgets_off {
            for seed in GATE_SEEDS {
                let case = generate(seed, features, GATE_EVENTS);
                let budgeted = budgets(&case).find(Option::is_some);
                assert_eq!(budgeted, None, "seed {seed}, {features:?}");
            }
        }
    }

    #[test]
    fn the_gate_cases_set_limits_initially_and_by_edits() {
        let (mut initial, mut edited) = (0, 0);
        for (_, case) in gate_cases() {
            initial += case.inputs.keys().filter(is_limit).count();
            edited += edited_keys(&case).filter(is_limit).count();
        }
        assert!(initial > 0, "no gate case starts with a limit setting");
        assert!(edited > 0, "no gate case edits a limit setting");
    }

    #[test]
    fn the_gate_cases_reach_every_kind_binding_and_event_shape() {
        let mut kinds = BTreeSet::new();
        let (mut pickers, mut passed) = (0, 0);
        let (mut drawn_divisors, mut blocked_pairs) = (0, 0);
        let (mut edits_off_latest, mut evaluations_off_latest) = (0, 0);
        let (mut zero_left, mut zero_ended) = (0, 0);
        let mut budgeted = 0;
        for (_, case) in gate_cases() {
            budgeted += budgets(&case).filter(Option::is_some).count();
            for decl in decls(&case) {
                kinds.insert(decl.kind);
                pickers +=
                    usize::from(decl.kind == ToyKind::Cell && decl.bindings.contains_key("pick"));
                match (decl.kind, decl.bindings.get("divisor")) {
                    (ToyKind::Cell, Some(Bind::Input(name)))
                        if name.starts_with(BLOCKED_PAIR_ZERO) =>
                    {
                        blocked_pairs += 1
                    }
                    (ToyKind::Cell, Some(_)) => drawn_divisors += 1,
                    _ => {}
                }
                passed += decl
                    .bindings
                    .values()
                    .filter(|bind| matches!(bind, Bind::Passed(_)))
                    .count();
            }
            let mut latest = 0;
            for event in &case.events {
                match event {
                    HostEvent::Edit { from, .. } => {
                        edits_off_latest += usize::from(*from != latest);
                        latest += 1;
                    }
                    HostEvent::Evaluate { on, .. } => {
                        evaluations_off_latest += usize::from(*on != latest)
                    }
                    HostEvent::Drive {
                        turns: 0,
                        then: Then::Leave,
                        ..
                    } => zero_left += 1,
                    HostEvent::Drive {
                        turns: 0,
                        then: Then::End,
                        ..
                    } => zero_ended += 1,
                    HostEvent::Drive { .. } => {}
                }
            }
        }
        let all = [
            ToyKind::Cell,
            ToyKind::Scope,
            ToyKind::Guard,
            ToyKind::Collection,
            ToyKind::Shape,
            ToyKind::Measure,
            ToyKind::Call,
            ToyKind::Solve,
            ToyKind::Solved(PartType::Int),
            ToyKind::Solved(PartType::Flag),
            ToyKind::Probe,
        ];
        assert_eq!(kinds, BTreeSet::from(all));
        let counts = [
            ("pickers", pickers),
            ("drawn divisors", drawn_divisors),
            ("blocked pairs", blocked_pairs),
            ("passed bindings", passed),
            ("edits off the latest snapshot", edits_off_latest),
            (
                "evaluations off the latest snapshot",
                evaluations_off_latest,
            ),
            ("drives of no turns left live", zero_left),
            ("drives of no turns ended", zero_ended),
            ("evaluations with a budget", budgeted),
        ];
        for (shape, count) in counts {
            assert!(count > 0, "the gate cases hold no {shape}");
        }
    }
}
