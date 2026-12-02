//! The generator's probe feature: a root of its own holding a probe, the
//! logging view-opener (`crate::probe`), and the nodes its reads reach,
//! all drawn from a stream of its own and named apart from every other
//! input, so that turning the feature on leaves every other feature's
//! draws as they were.
//!
//! The probe supposes the cell flat/n and reads, in each trial, a node
//! for each kind of flag (contract 6): a cell over an input, which did not
//! depend; a member nothing declares, absent; an element of a collection
//! counting n, at times past the count; a member of a scope that reads n
//! only through the argument the scope passes it; with calls on, the first
//! and last children of a call whose middle child reads n through a binding
//! the call passes, so its run depends after it declared the first and
//! before the last; and with dividing cells on, a cell over n divided by an
//! input held at zero, a failure. With nested on it also reads a probe met
//! inside its trials, in an element of a collection counting n, whose
//! reads depend on its own unknown, on n through the passed count, or on
//! both; and a probe in a scope reading nothing of n, which each trial
//! defers to the snapshot. Its unknowns are cells over inputs, so no
//! probe reads another's unknown, and no node holds more than five
//! children, so no children setting the generator draws cuts the root.
//!
//! An edit may redraw a problem, move an int input by one within the
//! range it is drawn from, or move the offset of one of the call's sites.

use std::collections::{BTreeMap, BTreeSet};
use std::iter;

use reify_eval_core::Step;

use super::design::{
    Bind, Decl, Inputs, Key, ModelPath, Part, Val, call, call_step, calls_value, cell, collection,
    constant, declaration, declarer, divided, index, input, int, members, named, passed, path,
    probe, problem, root, scope, site, step,
};
use super::rng::XorShift64Star;

/// What the probe stream's seed is the case seed mixed with: apart from
/// every other feature's stream.
const PROBE_STREAM: u64 = 0x9B0B_E5EE_D9B0_BE5D;

/// What every input the probe feature makes is named from.
const PREFIX: &str = "probe.";

/// The root the probe is declared under, apart from the generator's roots.
const PROBE_ROOT: &str = "probe";

/// The members input of the probe root.
const AT_ROOT: &str = "probe.at_root";

/// The largest int a candidate or an int input of the root holds; the
/// least is zero, so a collection counting n holds at most this many
/// elements.
const MOST: i64 = 3;

/// Whether `root` is the root the probe is declared under.
pub fn is_probe_root(root: &str) -> bool {
    root == PROBE_ROOT
}

/// Which parts of the probe root are drawn, each as the generator's
/// feature of the same name allows.
#[derive(Debug, Clone, Copy)]
pub struct Parts {
    /// The call whose children the probe reads.
    pub call: bool,
    /// The cell over n divided by zero.
    pub divide: bool,
    /// The probes met inside the probe's trials.
    pub nested: bool,
}

/// The candidates a problem of the root draws: few, since the reference
/// answers every demanded probe in every snapshot of every case the
/// shrinker tries.
#[derive(Debug, Clone, Copy)]
enum Candidates {
    /// The outer probe's: two, at least one positive, so that some trial
    /// declares an element of a collection counting n.
    Outer,
    /// An inner probe's: one.
    Inner,
}

/// The draws of the probe feature for one case. It draws nothing until
/// its root is drawn.
pub struct ProbeDraws {
    rng: XorShift64Star,
    parts: Parts,
    named: usize,
    /// The inputs it made, which the generator's other edits leave.
    inputs: BTreeSet<String>,
    /// Each problem input, with what its candidates draw and the number of
    /// constraints its probe binds.
    problems: Vec<(String, Candidates, u64)>,
    /// Each int input an edit may move.
    ints: Vec<String>,
    /// The input holding the call's sites.
    sites: Option<String>,
    /// The paths a demand may add, once the root is drawn.
    demandable: Vec<ModelPath>,
}

impl ProbeDraws {
    /// The probe feature's draws for the case `seed` gives, of `parts`.
    pub fn new(seed: u64, parts: Parts) -> Self {
        Self {
            rng: XorShift64Star::new(seed ^ PROBE_STREAM),
            parts,
            named: 0,
            inputs: BTreeSet::new(),
            problems: Vec::new(),
            ints: Vec::new(),
            sites: None,
            demandable: Vec::new(),
        }
    }

    /// Whether `name` is an input these draws made.
    pub fn owns(&self, name: &str) -> bool {
        self.inputs.contains(name)
    }

    /// The probe root: pushes to `needed` its declaration, a scope, and
    /// every input its nodes read. It holds the probe over flat/n, free, a
    /// cell over an int input, flat and, with nested on, elems and d.
    pub fn root(&mut self, needed: &mut Vec<(Key, Val)>) {
        let (flat, n) = (step("flat"), step("n"));
        let in_flat = |steps: &[Step]| declarer(iter::once(flat.clone()).chain(steps.to_vec()));
        let mut held = BTreeMap::new();
        let free = self.int_input("free", needed);
        held.insert(step("free"), cell([input(&free)]));
        held.insert(flat.clone(), scope(&self.flat(needed)));
        let at = path(PROBE_ROOT, []);
        let probe_at = at.child(step("probe"));
        let mut demandable = vec![probe_at.clone(), probe_at.clone(), probe_at];
        let past_or_within = index(self.rng.below(4) as u64);
        let mut constraints = vec![
            declarer([step("free")]),
            in_flat(&[step("list"), past_or_within]),
            in_flat(&[step("none")]),
            in_flat(&[step("sub"), step("m")]),
        ];
        demandable.push(at.child(flat.clone()).child(step("sub")).child(step("m")));
        if self.parts.call {
            let children = [1, 3].map(|site| in_flat(&[step("call"), call_step(&[site], None)]));
            constraints.extend(children);
            let last = at.child(flat.clone()).child(step("call"));
            demandable.push(last.child(call_step(&[3], None)));
        }
        if self.parts.divide {
            constraints.push(in_flat(&[step("div")]));
        }
        if self.parts.nested {
            let (elems, d) = (step("elems"), step("d"));
            let element = self.following(needed);
            let count = in_flat(std::slice::from_ref(&n));
            held.insert(elems.clone(), collection(count, input(&element)));
            held.insert(d.clone(), scope(&self.deferred(needed)));
            let q = [elems.clone(), index(0), step("q")];
            let dq = [d.clone(), step("dq")];
            constraints.extend([declarer(q.clone()), declarer(dq.clone())]);
            demandable.extend([path(PROBE_ROOT, q), path(PROBE_ROOT, dq)]);
        }
        self.shuffle(&mut constraints);
        let problem = self.problem(Candidates::Outer, constraints.len(), needed);
        let unknowns = [in_flat(&[n])];
        held.insert(step("probe"), probe(input(&problem), unknowns, constraints));
        needed.extend([
            (root(PROBE_ROOT), declaration(scope(AT_ROOT))),
            (named(AT_ROOT), members(held)),
        ]);
        self.inputs.insert(String::from(AT_ROOT));
        self.demandable = demandable;
    }

    /// Once the root is drawn, at times a path to add to a demand: mostly
    /// the probe, else the last child of the call, the scope's member m,
    /// or, with nested on, the probe of the first element or the deferred
    /// probe, each answered outside any trial.
    pub fn demand(&mut self) -> Option<ModelPath> {
        if self.demandable.is_empty() || !self.rng.chance(3, 4) {
            return None;
        }
        Some(self.rng.choose(&self.demandable).clone())
    }

    /// Once the root is drawn, at times a change to add to an edit of
    /// `current`: a new value for a problem, an int input one more or one
    /// less within its range, or the offset of one of the call's sites one
    /// more or one less.
    pub fn edit(&mut self, current: &Inputs) -> Option<(Key, Option<Val>)> {
        if self.problems.is_empty() || !self.rng.chance(1, 3) {
            return None;
        }
        match self.rng.below(3) {
            0 => {
                let (name, candidates, constraints) = self.rng.choose(&self.problems).clone();
                let value = self.problem_value(candidates, constraints);
                Some((named(&name), Some(value)))
            }
            1 => {
                let key = named(self.rng.choose(&self.ints));
                let Some(Val::Int(value)) = current.get(&key) else {
                    return None;
                };
                let moved = self.moved(*value);
                Some((key, Some(int(moved))))
            }
            _ => {
                let key = named(self.sites.as_ref()?);
                let Some(Val::Calls(sites)) = current.get(&key) else {
                    return None;
                };
                let mut sites = sites.clone();
                let at = self.rng.below(sites.len());
                sites[at].offset += if self.rng.chance(1, 2) { 1 } else { -1 };
                Some((key, Some(Val::Calls(sites))))
            }
        }
    }

    /// The members input of flat: n, a cell over an int input; list, a
    /// collection counting n of cells one less than their count; sub, a
    /// scope passing n down as arg to its member m, a cell over arg and an
    /// int input; with calls on, call, over an int input; and with dividing
    /// cells on, div, a cell over n divided by an input held at zero.
    fn flat(&mut self, needed: &mut Vec<(Key, Val)>) -> String {
        let n = step("n");
        let over_n = || declarer([n.clone()]);
        let n0 = self.int_input("n", needed);
        let less_one = cell([passed("count", []), constant(int(-1))]);
        let element = self.input("element", declaration(less_one), needed);
        let m0 = self.int_input("m", needed);
        let sub_members = members([(step("m"), cell([passed("arg", []), input(&m0)]))]);
        let mut sub = scope(&self.input("sub", sub_members, needed));
        sub.bindings.insert(String::from("arg"), over_n());
        let mut held = BTreeMap::from([
            (n.clone(), cell([input(&n0)])),
            (step("list"), collection(over_n(), input(&element))),
            (step("sub"), sub),
        ]);
        if self.parts.call {
            held.insert(step("call"), self.call(over_n(), needed));
        }
        if self.parts.divide {
            let zero = self.input("zero", int(0), needed);
            held.insert(step("div"), divided(cell([over_n()]), input(&zero)));
        }
        self.input("flat", Val::Members(held), needed)
    }

    /// A call over an int input binding x to what `x` names, whose sites
    /// declare [1], [2] and [3] in order, each its argument, the call's sum
    /// and the site's offset, and [2] adding x as well: the call's run
    /// reads [2] after declaring [1] and before declaring [3].
    fn call(&mut self, x: Bind, needed: &mut Vec<(Key, Val)>) -> Decl {
        let term = self.int_input("term", needed);
        let sites = [(1, None), (2, Some(passed("x", []))), (3, None)].map(|(chain, more)| {
            let callee = cell(iter::once(constant(int(0))).chain(more));
            site(&[chain], false, self.rng.below(5) as i64 - 2, callee)
        });
        let sites = self.input("sites", calls_value(sites), needed);
        self.sites = Some(sites.clone());
        let mut called = call([input(&term)], input(&sites));
        called.bindings.insert(String::from("x"), x);
        called
    }

    /// The declaration input of an element of elems: a scope passing the
    /// count down as arg, over q, a probe of one candidate over its own
    /// unknown k reading own, outer and both in a drawn order; k, a cell
    /// over an int input; own, a cell over k and an int input; outer, a
    /// cell over arg and an int input; and both, a cell over k and arg.
    fn following(&mut self, needed: &mut Vec<(Key, Val)>) -> String {
        let k = || declarer([step("k")]);
        let arg = || passed("arg", []);
        let k0 = self.int_input("k", needed);
        let own0 = self.int_input("own", needed);
        let outer0 = self.int_input("outer", needed);
        let mut reads = ["own", "outer", "both"]
            .map(|name| declarer([step(name)]))
            .to_vec();
        self.shuffle(&mut reads);
        let problem = self.problem(Candidates::Inner, reads.len(), needed);
        let held = members([
            (step("q"), probe(input(&problem), [k()], reads)),
            (step("k"), cell([input(&k0)])),
            (step("own"), cell([k(), input(&own0)])),
            (step("outer"), cell([arg(), input(&outer0)])),
            (step("both"), cell([k(), arg()])),
        ]);
        let mut element = scope(&self.input("held", held, needed));
        element
            .bindings
            .insert(String::from("arg"), passed("count", []));
        self.input("element", declaration(element), needed)
    }

    /// The members input of d: dq, a probe of one candidate over its own
    /// unknown dk reading dc; dk, a cell over an int input; and dc, a cell
    /// over dk.
    fn deferred(&mut self, needed: &mut Vec<(Key, Val)>) -> String {
        let dk = || declarer([step("dk")]);
        let dk0 = self.int_input("dk", needed);
        let problem = self.problem(Candidates::Inner, 1, needed);
        let held = members([
            (
                step("dq"),
                probe(input(&problem), [dk()], [declarer([step("dc")])]),
            ),
            (step("dk"), cell([input(&dk0)])),
            (step("dc"), cell([dk()])),
        ]);
        self.input("deferred", held, needed)
    }

    /// A new problem input whose candidates draw as `candidates` do,
    /// against `constraints` constraints.
    fn problem(
        &mut self,
        candidates: Candidates,
        constraints: usize,
        needed: &mut Vec<(Key, Val)>,
    ) -> String {
        let constraints = u64::try_from(constraints).expect("a count of constraints fits u64");
        let value = self.problem_value(candidates, constraints);
        let name = self.input("problem", value, needed);
        self.problems.push((name.clone(), candidates, constraints));
        name
    }

    /// A problem of int candidates from zero to `MOST`, as many as
    /// `candidates` says, against `constraints` constraints.
    fn problem_value(&mut self, candidates: Candidates, constraints: u64) -> Val {
        let count = match candidates {
            Candidates::Outer => 2,
            Candidates::Inner => 1,
        };
        let mut ints: Vec<i64> = (0..count).map(|_| self.int_value()).collect();
        if matches!(candidates, Candidates::Outer) && ints.iter().all(|int| *int == 0) {
            let at = self.rng.below(count);
            ints[at] = 1 + self.rng.below(MOST as usize) as i64;
        }
        problem(
            ints.into_iter().map(|int| vec![Part::Int(int)]),
            constraints,
        )
    }

    /// One of the ints from zero to `MOST`.
    fn int_value(&mut self) -> i64 {
        self.rng.below(MOST as usize + 1) as i64
    }

    /// `value` one more or one less, staying from zero to `MOST`.
    fn moved(&mut self, value: i64) -> i64 {
        let up = match value {
            ..=0 => true,
            MOST.. => false,
            _ => self.rng.chance(1, 2),
        };
        value + if up { 1 } else { -1 }
    }

    /// Shuffles `items` with the probe stream.
    fn shuffle<T>(&mut self, items: &mut [T]) {
        for at in (1..items.len()).rev() {
            items.swap(at, self.rng.below(at + 1));
        }
    }

    /// A new int input of the root, from zero to `MOST`, that an edit may
    /// move.
    fn int_input(&mut self, prefix: &str, needed: &mut Vec<(Key, Val)>) -> String {
        let value = self.int_value();
        let name = self.input(prefix, int(value), needed);
        self.ints.push(name.clone());
        name
    }

    /// A new input of the probe feature's own naming, set to `value`.
    fn input(&mut self, prefix: &str, value: Val, needed: &mut Vec<(Key, Val)>) -> String {
        self.named += 1;
        let name = format!("{PREFIX}{prefix}{}", self.named);
        needed.push((named(&name), value));
        self.inputs.insert(name.clone());
        name
    }
}

mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::super::case::{Case, HostEvent};
    use super::super::design::{Bind, Decl, Key, ModelPath, Val, path, root, step};
    use super::super::generator::{Features, GATE_EVENTS, INHERITING_EVENTS, gate_cases, generate};
    use super::{PROBE_ROOT, is_probe_root};

    /// The outer probe, at the probe root.
    fn outer_probe() -> ModelPath {
        path(PROBE_ROOT, [step("probe")])
    }

    #[test]
    fn every_gate_case_declares_the_probe_root_and_unbudgeted_evaluations_demand_its_probe() {
        let (mut demanding, mut kept) = (0, 0);
        for (seed, case) in gate_cases() {
            assert!(
                case.inputs.contains_key(&root(PROBE_ROOT)),
                "seed {seed}: no probe root"
            );
            let demands = |event: &HostEvent| {
                matches!(event, HostEvent::Evaluate { paths, budget: None, .. }
                    if paths.contains(&outer_probe()))
            };
            demanding += usize::from(case.events.iter().any(demands));
            let first_of_triple = &case.events[case.events.len() - INHERITING_EVENTS];
            kept += usize::from(matches!(first_of_triple, HostEvent::Evaluate { paths, .. }
                if paths.iter().any(|path| is_probe_root(&path.root))));
        }
        assert!(
            demanding > 0,
            "no gate case demands the probe in an unbudgeted Evaluate"
        );
        assert!(
            kept > 0,
            "no gate case's inheriting triple keeps a probe path"
        );
    }

    /// Each input value `case` sets, initially or by an edit.
    fn set_values(case: &Case) -> Vec<(&Key, &Val)> {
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
    fn held(value: &Val) -> Vec<&Decl> {
        match value {
            Val::Decl(decl) => vec![decl],
            Val::Members(members) => members.values().collect(),
            Val::Calls(sites) => sites.iter().map(|site| &site.callee).collect(),
            Val::Int(_) | Val::Bool(_) | Val::Bound(_) | Val::Problem(_) => Vec::new(),
        }
    }

    /// The names of the inputs the probe root of `case` reaches, through
    /// bindings and the values of the inputs those name: the inputs the
    /// probe feature drew.
    fn probe_inputs(case: &Case) -> BTreeSet<String> {
        let mut by_name: BTreeMap<&str, Vec<&Val>> = BTreeMap::new();
        let mut unvisited = Vec::new();
        for (key, value) in set_values(case) {
            match key {
                Key::Named(name) => by_name.entry(name).or_default().push(value),
                Key::Root(name) if is_probe_root(name) => unvisited.extend(held(value)),
                Key::Root(_) | Key::Limit(_) => {}
            }
        }
        let mut reached = BTreeSet::new();
        while let Some(decl) = unvisited.pop() {
            for bind in decl.bindings.values() {
                match bind {
                    Bind::Input(name) if reached.insert(name.clone()) => {
                        let values = by_name.get(name.as_str()).into_iter().flatten();
                        unvisited.extend(values.flat_map(|value| held(value)));
                    }
                    Bind::Constant(value) => unvisited.extend(held(value)),
                    _ => {}
                }
            }
        }
        reached
    }

    /// `case` with what the probe feature drew taken out: the probe root,
    /// the inputs it reaches and every change to one, and each demanded
    /// path under the root.
    fn without_probe(case: &Case) -> Case {
        let drawn = probe_inputs(case);
        let kept = |key: &Key| match key {
            Key::Named(name) => !drawn.contains(name),
            Key::Root(name) => !is_probe_root(name),
            Key::Limit(_) => true,
        };
        let outside = |paths: &[ModelPath]| -> Vec<ModelPath> {
            let outside = |path: &&ModelPath| !is_probe_root(&path.root);
            paths.iter().filter(outside).cloned().collect()
        };
        let inputs = case
            .inputs
            .iter()
            .filter(|(key, _)| kept(key))
            .map(|(key, value)| (key.clone(), value.clone()))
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
                        .cloned()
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

    /// The probe feature draws from a stream of its own, under a root of
    /// its own, so a case drawn with it on, its draws taken out, is the
    /// case drawn with it off, the inheriting triple included: turning it
    /// on shifts no other feature's draws.
    #[test]
    fn with_probe_on_the_other_features_draw_as_they_do_with_it_off() {
        let probe_off = Features {
            probe: false,
            ..Features::every()
        };
        for (seed, case) in gate_cases() {
            assert_eq!(
                without_probe(&case),
                generate(seed, probe_off, GATE_EVENTS),
                "seed {seed}"
            );
        }
    }
}
