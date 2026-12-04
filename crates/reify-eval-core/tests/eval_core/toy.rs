//! What the tests share: the toy kinds, the toy kernel with the gate that
//! holds its sections, and host-side helpers for building a core, making
//! snapshot inputs and reading the answers a request received.

use std::any::{Any, type_name};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

use reify_eval_core::{
    Answer, Binding, Budget, Builder, Core, Cx, Declaration, Demand, Description, DuplicateKind,
    Erased, Event, Failure, Hash128, Held, Input, InputKey, Kind, KindId, Limit, Link, Outcome,
    OutsideFailure, Path, Produced, Ref, Release, Request, RequestId, Root, Section, Snapshot,
    Space, Step, StepKey, Substitution, Turn, Value, Wanted,
};

/// The content a test gives the core for one of its values: a hash of
/// everything a reader can see of it (O7). The core tags it with the
/// value's type, so two types may hash the same bytes.
pub trait Contented {
    fn content(&self) -> Hash128;
}

impl Contented for i64 {
    fn content(&self) -> Hash128 {
        Hash128::of_bytes(&self.to_le_bytes())
    }
}

impl Contented for bool {
    fn content(&self) -> Hash128 {
        Hash128::of_bytes(&[u8::from(*self)])
    }
}

impl Contented for u64 {
    fn content(&self) -> Hash128 {
        Hash128::of_bytes(&self.to_le_bytes())
    }
}

impl Contented for String {
    fn content(&self) -> Hash128 {
        Hash128::of_bytes(self.as_bytes())
    }
}

impl Contented for Declaration {
    fn content(&self) -> Hash128 {
        Declaration::content(self)
    }
}

/// A test's own encoding of a step: its space, then a tag and the name,
/// the index or the chain's links.
pub fn step_bytes(step: &Step) -> Vec<u8> {
    let space = match step.space() {
        Space::Default => b"d".to_vec(),
        Space::Named(name) => [b"s", &name.len().to_le_bytes()[..], name.as_bytes()].concat(),
    };
    let key = match step.key() {
        StepKey::Name(name) => [b"n", &name.len().to_le_bytes()[..], name.as_bytes()].concat(),
        StepKey::Index(index) => [b"i", &index.to_le_bytes()[..]].concat(),
        StepKey::Chain(links) => {
            let mut bytes = [&b"c"[..], &links.len().to_le_bytes()].concat();
            for link in links.iter() {
                let (tag, number) = match link {
                    Link::Site(site) => (b's', site),
                    Link::Iteration(index) => (b't', index),
                };
                bytes.push(tag);
                bytes.extend_from_slice(&number.to_le_bytes());
            }
            bytes
        }
    };
    [space, key].concat()
}

impl Contented for Members {
    fn content(&self) -> Hash128 {
        let bytes: Vec<u8> = self
            .0
            .iter()
            .flat_map(|(step, declaration)| {
                [
                    step_bytes(step),
                    declaration.content().as_u128().to_le_bytes().to_vec(),
                ]
                .concat()
            })
            .collect();
        Hash128::of_bytes(&bytes)
    }
}

impl Contented for Elements {
    fn content(&self) -> Hash128 {
        let count = self.count.to_le_bytes();
        let element = self.element.content().as_u128().to_le_bytes();
        Hash128::of_bytes(&[&count[..], &element[..]].concat())
    }
}

/// `value` as a snapshot input, with its content.
pub fn input_of<T: Value + Contented>(value: T) -> Input {
    let content = value.content();
    Input::of(value, content)
}

/// Adds the i64s bound at "0", "1", … until a binding reads absent. Then,
/// if "pick" reads an i64 i, adds the i64 at "from"/[i], a ref computed
/// from an answer; absent there, or at a negative i, the cell is absent.
/// Then, if "divisor" reads an i64, divides the sum by it, truncating; zero
/// is the cell's own failure, `DIVISION_BY_ZERO`. A read that fails ends
/// the body: a wrong type is its answer, whether its own read found the
/// wrong type or what it read had (a body cannot tell the two apart), and
/// any other failure makes it blocked by the ref it read.
pub struct Cell;

/// What a cell's read of an i64 at `r` gives it: the value, or none where
/// it reads absent; a failure is the cell's answer.
async fn read_term(cx: &Cx, r: &Ref) -> Result<Option<i64>, Failure> {
    match cx.read::<i64>(r).await {
        Outcome::Value(value) => Ok(Some(*value)),
        Outcome::Absent => Ok(None),
        Outcome::Failure(wrong @ Failure::WrongType { .. }) => Err(wrong),
        Outcome::Failure(_) => Err(Failure::BlockedBy { at: r.clone() }),
    }
}

/// The i64s bound at "0", "1", … until a binding reads absent; a failure
/// is the reader's answer, as `read_term` gives it.
async fn terms(cx: &Cx) -> Result<Vec<i64>, Failure> {
    let mut terms = Vec::new();
    for index in 0_u32.. {
        match read_term(cx, &Ref::binding(index.to_string())).await? {
            Some(value) => terms.push(value),
            None => break,
        }
    }
    Ok(terms)
}

/// A cell's sum, with the picked element; none where the cell is absent.
async fn sum(cx: &Cx) -> Result<Option<i64>, Failure> {
    let sum: i64 = terms(cx).await?.into_iter().sum();
    let Some(pick) = read_term(cx, &Ref::binding("pick")).await? else {
        return Ok(Some(sum));
    };
    let Ok(pick) = u64::try_from(pick) else {
        return Ok(None);
    };
    let from = Ref::binding("from").step(Step::index(pick));
    Ok(read_term(cx, &from).await?.map(|value| sum + value))
}

impl Kind for Cell {
    type Out = i64;
    const ID: KindId = KindId("toy.cell");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let sum = match sum(cx).await {
            Ok(Some(sum)) => sum,
            Ok(None) => return Produced::Outcome(Outcome::Absent),
            Err(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        Produced::Outcome(match read_term(cx, &Ref::binding("divisor")).await {
            Ok(None) => Outcome::of(sum),
            Ok(Some(0)) => Outcome::Failure(Failure::OfKind {
                kind: Self::ID,
                code: DIVISION_BY_ZERO,
            }),
            Ok(Some(divisor)) => Outcome::of(sum / divisor),
            Err(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Adds the i64s at "0" and "1", read in one read.
pub struct Pair;

impl Kind for Pair {
    type Out = i64;
    const ID: KindId = KindId("toy.pair");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let refs = [Ref::binding("0"), Ref::binding("1")].map(Wanted::from);
        let mut sum = 0;
        for read in cx.read_all::<i64>(&refs).await {
            match read {
                Outcome::Value(value) => sum += *value,
                other => return Produced::Outcome(other),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A cell that adds what `terms` name, bound at "0", "1", … in order.
pub fn cell_over(terms: impl IntoIterator<Item = Binding>) -> Declaration {
    terms
        .into_iter()
        .enumerate()
        .fold(Declaration::new(Cell::ID), |declaration, (index, term)| {
            declaration.bind(index.to_string(), term)
        })
}

/// The space the steps of a call's children are in.
pub const CALL_SPACE: Space = Space::Named("toy.call");

/// The code of a call's failure when a child it declared failed: it is
/// blocked by its child, whose step its description holds.
pub const CHILD_FAILED: &str = "blocked by its child";

/// One site of a call: where it declares children, and what each is.
#[derive(Debug, Clone, PartialEq)]
pub struct CallSite {
    /// The call sites from the call's own expression to this one.
    pub sites: Vec<u64>,
    /// Whether the site declares a child per term, at the term's index,
    /// or one child.
    pub each: bool,
    /// What the site's one child is given beside the call's sum.
    pub offset: i64,
    /// The callee's binding the argument is bound at.
    pub argument: String,
    pub callee: Declaration,
}

/// A call's sites, in the order it declares their children.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Calls(pub Vec<CallSite>);

impl Contented for Calls {
    fn content(&self) -> Hash128 {
        let mut bytes = self.0.len().to_le_bytes().to_vec();
        for site in &self.0 {
            bytes.extend_from_slice(&site.sites.len().to_le_bytes());
            for number in &site.sites {
                bytes.extend_from_slice(&number.to_le_bytes());
            }
            bytes.push(u8::from(site.each));
            bytes.extend_from_slice(&site.offset.to_le_bytes());
            bytes.extend_from_slice(&site.argument.len().to_le_bytes());
            bytes.extend_from_slice(site.argument.as_bytes());
            bytes.extend_from_slice(&site.callee.content().as_u128().to_le_bytes());
        }
        Hash128::of_bytes(&bytes)
    }
}

impl CallSite {
    /// The step and the argument of each child the site declares, for a
    /// call whose terms are `terms` and whose sum is `sum`.
    fn children(&self, terms: &[i64], sum: i64) -> Vec<(Step, i64)> {
        let sites = self.sites.iter().copied().map(Link::Site);
        if !self.each {
            return vec![(Step::chain(CALL_SPACE, sites), sum + self.offset)];
        }
        (0_u64..)
            .zip(terms)
            .map(|(index, term)| {
                let links = sites.clone().chain([Link::Iteration(index)]);
                (Step::chain(CALL_SPACE, links), *term)
            })
            .collect()
    }

    /// The declaration of a child given `argument`: the callee, with the
    /// argument bound as a constant.
    fn child(&self, argument: i64) -> Declaration {
        let constant = Binding::Constant(input_of(argument));
        self.callee.clone().bind(self.argument.as_str(), constant)
    }
}

/// Reads its terms "0", "1", … as i64 until one reads absent, with the
/// cell's rule for a read that fails. Then "when", if bound: false declares
/// nothing and answers the sum; absent counts as true; any other outcome
/// is its answer. Then "calls": absent declares nothing and answers the
/// sum; any other outcome but `Calls` is its answer. Then, for each site
/// in order, it declares the site's children with `cx.child`, one request
/// at a time: with `each` false one child at the chain of the site's
/// numbers as `Link::Site`, given the sum plus `offset`; with `each` true
/// one child per term i at that chain then `Link::Iteration(i)`, given
/// term i. A child is the callee with `argument` bound to what it is given,
/// as a constant. It answers the sum plus each child's i64: a child that
/// answers absent adds nothing, a child's wrong type is its answer, and any
/// other failure of a child makes it blocked by that child
/// (`blocked_by_child`).
pub struct Call;

impl Kind for Call {
    type Out = i64;
    const ID: KindId = KindId("toy.call");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        Produced::Outcome(match called(cx).await {
            Ok(total) => Outcome::of(total),
            Err(failure) => Outcome::Failure(failure),
        })
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A call's sum with what its children add, or its failure.
async fn called(cx: &Cx) -> Result<i64, Failure> {
    let terms = terms(cx).await?;
    let sum: i64 = terms.iter().sum();
    match cx.read::<bool>(&Ref::binding("when")).await {
        Outcome::Value(holds) if !*holds => return Ok(sum),
        Outcome::Value(_) | Outcome::Absent => {}
        Outcome::Failure(failure) => return Err(failure),
    }
    let calls = match cx.read::<Calls>(&Ref::binding("calls")).await {
        Outcome::Value(calls) => calls,
        Outcome::Absent => return Ok(sum),
        Outcome::Failure(failure) => return Err(failure),
    };
    let mut total = sum;
    for site in &calls.0 {
        for (step, argument) in site.children(&terms, sum) {
            match cx.child::<i64>(step.clone(), site.child(argument)).await {
                Outcome::Value(value) => total += *value,
                Outcome::Absent => {}
                Outcome::Failure(wrong @ Failure::WrongType { .. }) => return Err(wrong),
                Outcome::Failure(_) => return Err(blocked_by_child(step)),
            }
        }
    }
    Ok(total)
}

/// A call's failure when its child at `step` failed.
pub fn blocked_by_child(step: Step) -> Failure {
    let content = Hash128::of_bytes(&step_bytes(&step));
    Failure::Described {
        kind: Call::ID,
        code: CHILD_FAILED,
        description: Description::of(step, content),
    }
}

/// A call adding what `terms` name, bound at "0", "1", … in order, whose
/// sites are what `calls` names.
pub fn call(terms: impl IntoIterator<Item = Binding>, calls: Binding) -> Declaration {
    let call = Declaration::new(Call::ID).bind("calls", calls);
    terms
        .into_iter()
        .enumerate()
        .fold(call, |call, (index, term)| {
            call.bind(index.to_string(), term)
        })
}

/// A call site at the chain `sites` declaring `callee`, its argument bound
/// at "0".
pub fn site(sites: &[u64], each: bool, offset: i64, callee: Declaration) -> CallSite {
    CallSite {
        sites: sites.to_vec(),
        each,
        offset,
        argument: String::from("0"),
        callee,
    }
}

/// The step of a call's child: the chain of `sites`, then the iteration
/// index `each` if the site loops.
pub fn call_step(sites: &[u64], each: Option<u64>) -> Step {
    let sites = sites.iter().copied().map(Link::Site);
    Step::chain(CALL_SPACE, sites.chain(each.map(Link::Iteration)))
}

/// A cell over the host-named inputs `names`, bound at "0", "1", … in order.
pub fn cell(names: &[&str]) -> Declaration {
    cell_over(names.iter().map(|name| input(name)))
}

/// The code of the toy cell's failure when its divisor is zero.
pub const DIVISION_BY_ZERO: &str = "division by zero";

/// `cell`, its sum divided by what `divisor` names.
pub fn divided(cell: Declaration, divisor: Binding) -> Declaration {
    cell.bind("divisor", divisor)
}

/// A binding to the host-named input `name`.
pub fn input(name: &str) -> Binding {
    Binding::Input(InputKey::named(name))
}

/// A cell whose only term is the element at "from"/[the i64 at "pick"].
pub fn picker(pick: Binding, from: Binding) -> Declaration {
    Declaration::new(Cell::ID)
        .bind("pick", pick)
        .bind("from", from)
}

/// A binding to the place `steps` down from the bound node's declarer:
/// `sibling(&["b"])` names the declarer's member `b`.
pub fn sibling(steps: &[&str]) -> Binding {
    Binding::Declarer(steps.iter().map(|step| Step::named(*step)).collect())
}

pub fn with_cell() -> Builder {
    Builder::new()
        .kind::<Cell>()
        .expect("a fresh builder has no kinds")
}

/// What a scope declares: a declaration at each step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Members(pub BTreeMap<Step, Declaration>);

/// Members, each at a named step.
pub fn members<'a>(named: impl IntoIterator<Item = (&'a str, Declaration)>) -> Members {
    Members(
        named
            .into_iter()
            .map(|(step, declaration)| (Step::named(step), declaration))
            .collect(),
    )
}

/// The members at binding "members".
async fn read_members(cx: &Cx) -> Outcome<Members> {
    cx.read::<Members>(&Ref::binding("members")).await
}

/// Declares the members it reads at binding "members", and nothing else
/// (PRD 5.4); its value is those members.
pub struct Scope;

impl Kind for Scope {
    type Out = Members;
    const ID: KindId = KindId("toy.scope");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Members> {
        Produced::Outcome(read_members(cx).await)
    }

    fn content(out: &Members) -> Option<Hash128> {
        Some(out.content())
    }

    fn declares(out: &Members, step: &Step) -> Option<Declaration> {
        out.0.get(step).cloned()
    }

    fn steps(out: &Members) -> impl Iterator<Item = Step> {
        out.0.keys().cloned()
    }
}

/// A scope whose members are the host-named input `members`, and nothing
/// else.
pub fn scope(members: &str) -> Declaration {
    Declaration::new(Scope::ID).bind("members", input(members))
}

/// Reads the bool at "condition" first: false makes it absent, true makes
/// it declare as a scope does; any other outcome is its answer.
pub struct Guard;

impl Kind for Guard {
    type Out = Members;
    const ID: KindId = KindId("toy.guard");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Members> {
        match cx.read::<bool>(&Ref::binding("condition")).await {
            Outcome::Value(holds) if *holds => Produced::Outcome(read_members(cx).await),
            Outcome::Value(_) => Produced::Outcome(Outcome::Absent),
            Outcome::Absent => Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => Produced::Outcome(Outcome::Failure(failure)),
        }
    }

    fn content(out: &Members) -> Option<Hash128> {
        Some(out.content())
    }

    fn declares(out: &Members, step: &Step) -> Option<Declaration> {
        out.0.get(step).cloned()
    }

    fn steps(out: &Members) -> impl Iterator<Item = Step> {
        out.0.keys().cloned()
    }
}

/// A guard on `condition` over the host-named input `members`.
pub fn guard(condition: Binding, members: &str) -> Declaration {
    Declaration::new(Guard::ID)
        .bind("condition", condition)
        .bind("members", input(members))
}

/// How many elements a collection has, and what each is.
#[derive(Debug, PartialEq)]
pub struct Elements {
    pub count: u64,
    pub element: Declaration,
}

/// Reads the i64 count at "count" and the declaration at "element", and
/// declares that element at each index below the count.
pub struct Collection;

impl Kind for Collection {
    type Out = Elements;
    const ID: KindId = KindId("toy.collection");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Elements> {
        let count = match cx.read::<i64>(&Ref::binding("count")).await {
            Outcome::Value(count) => u64::try_from(*count).unwrap_or(0),
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        match cx.read::<Declaration>(&Ref::binding("element")).await {
            Outcome::Value(element) => Produced::Outcome(Outcome::of(Elements {
                count,
                element: (*element).clone(),
            })),
            Outcome::Absent => Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => Produced::Outcome(Outcome::Failure(failure)),
        }
    }

    fn content(out: &Elements) -> Option<Hash128> {
        Some(out.content())
    }

    fn declares(out: &Elements, step: &Step) -> Option<Declaration> {
        match (step.space(), step.key()) {
            (Space::Default, StepKey::Index(index)) if *index < out.count => {
                Some(out.element.clone())
            }
            _ => None,
        }
    }

    fn steps(out: &Elements) -> impl Iterator<Item = Step> {
        (0..out.count).map(Step::index)
    }
}

/// A collection of `count` elements, each declared as `element` reads.
pub fn collection(count: Binding, element: Binding) -> Declaration {
    Declaration::new(Collection::ID)
        .bind("count", count)
        .bind("element", element)
}

/// The inputs of root scope `name` with `members`: the members under the
/// host-named input "`name`.members", and the root's declaration.
pub fn root_scope(name: &str, members: Members) -> [(InputKey, Input); 2] {
    let input = format!("{name}.members");
    [
        (InputKey::named(input.as_str()), input_of(members)),
        root(name, scope(&input)),
    ]
}

pub fn with_scope() -> Builder {
    with_cell()
        .kind::<Scope>()
        .expect("toy kind ids are distinct")
}

/// A builder with cells, scopes and calls.
pub fn with_calls() -> Builder {
    with_scope()
        .kind::<Call>()
        .expect("toy kind ids are distinct")
}

/// A builder with every toy kind of structure: cells, scopes, guards and
/// collections.
pub fn with_structure() -> Builder {
    with_scope()
        .kind::<Guard>()
        .and_then(|builder| builder.kind::<Collection>())
        .expect("toy kind ids are distinct")
}

/// One part of a candidate a toy solve tries: an int or a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Int(i64),
    Flag(bool),
}

impl Part {
    /// The part as an outcome a view supposes, with its content: that of
    /// the value a solved node reads it as.
    pub fn input(self) -> Input {
        match self {
            Part::Int(value) => input_of(value),
            Part::Flag(value) => input_of(value),
        }
    }

    /// The name of the Rust type a solved node reads it as.
    pub fn value_type_name(self) -> &'static str {
        match self {
            Part::Int(_) => type_name::<i64>(),
            Part::Flag(_) => type_name::<bool>(),
        }
    }

    fn bytes(self) -> Vec<u8> {
        match self {
            Part::Int(value) => [&b"i"[..], &value.to_le_bytes()].concat(),
            Part::Flag(value) => vec![b'f', u8::from(value)],
        }
    }
}

/// A test's own encoding of a list of parts: its length, then each part.
fn parts_bytes(parts: &[Part]) -> Vec<u8> {
    let mut bytes = parts.len().to_le_bytes().to_vec();
    for part in parts {
        bytes.extend(part.bytes());
    }
    bytes
}

/// What a toy solve solves: the candidates it tries, in order, each a part
/// per unknown, and how many constraints it reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub candidates: Vec<Vec<Part>>,
    pub constraints: u64,
}

impl Contented for Problem {
    fn content(&self) -> Hash128 {
        let mut bytes = self.constraints.to_le_bytes().to_vec();
        bytes.extend_from_slice(&self.candidates.len().to_le_bytes());
        for candidate in &self.candidates {
            bytes.extend(parts_bytes(candidate));
        }
        Hash128::of_bytes(&bytes)
    }
}

/// A problem whose candidates are `candidates`, with `constraints`
/// constraints.
pub fn problem(candidates: impl IntoIterator<Item = Vec<Part>>, constraints: u64) -> Problem {
    Problem {
        candidates: candidates.into_iter().collect(),
        constraints,
    }
}

/// The candidate a toy solve found: a part per unknown.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution(pub Vec<Part>);

impl Contented for Solution {
    fn content(&self) -> Hash128 {
        Hash128::of_bytes(&parts_bytes(&self.0))
    }
}

/// The code of the toy solve's failure when no candidate holds.
pub const NO_CANDIDATE_HOLDS: &str = "no candidate holds";

/// Reads the problem at "problem": absent or a failure is its answer. Then
/// tries each candidate in order: it opens a view that supposes the
/// unknowns "u0", "u1", … to be the candidate's parts, one each, and reads
/// the constraints "c0", "c1", … through it as i64, one at a time, up to
/// the problem's number, stopping at the first that does not hold. A
/// constraint holds if it reads absent or a value of zero or more. It
/// answers the first candidate whose constraints all hold, or else its own
/// failure `NO_CANDIDATE_HOLDS`.
pub struct Solve;

impl Kind for Solve {
    type Out = Solution;
    const ID: KindId = KindId("toy.solve");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Solution> {
        let problem = match cx.read::<Problem>(&Ref::binding("problem")).await {
            Outcome::Value(problem) => problem,
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        for candidate in &problem.candidates {
            if holds(cx, candidate, problem.constraints).await {
                return Produced::Outcome(Outcome::of(Solution(candidate.clone())));
            }
        }
        Produced::Outcome(Outcome::Failure(Failure::OfKind {
            kind: Self::ID,
            code: NO_CANDIDATE_HOLDS,
        }))
    }

    fn content(out: &Solution) -> Option<Hash128> {
        Some(out.content())
    }
}

/// What a toy solve's view supposes for `candidate`: the unknowns "u0",
/// "u1", … to be its parts, one each.
pub fn supposing(candidate: &[Part]) -> Substitution {
    Substitution::of(candidate.iter().enumerate().map(|(index, part)| {
        let unknown = Ref::binding(format!("u{index}"));
        (unknown, Outcome::of(part.input()))
    }))
}

/// Whether each of a solve's `constraints` holds under a view supposing
/// its unknowns to be `candidate`'s parts: the trial a toy solve runs.
pub async fn holds(cx: &Cx, candidate: &[Part], constraints: u64) -> bool {
    let view = cx.suppose(supposing(candidate));
    for index in 0..constraints {
        let constraint = Ref::binding(format!("c{index}"));
        let held = match view.read::<i64>(&constraint).await.outcome {
            Outcome::Value(value) => *value >= 0,
            Outcome::Absent => true,
            Outcome::Failure(_) => false,
        };
        if !held {
            return false;
        }
    }
    true
}

/// A toy solve of the problem `problem` names, whose unknowns "u0", "u1",
/// … are what `unknowns` name and whose constraints "c0", "c1", … are what
/// `constraints` name, in order.
pub fn solve(
    problem: Binding,
    unknowns: impl IntoIterator<Item = Binding>,
    constraints: impl IntoIterator<Item = Binding>,
) -> Declaration {
    solve_shaped(Solve::ID, problem, unknowns, constraints)
}

/// A declaration of `kind` bound as a toy solve is: "problem", the unknowns
/// "u0", "u1", … and the constraints "c0", "c1", … in order.
pub fn solve_shaped(
    kind: KindId,
    problem: Binding,
    unknowns: impl IntoIterator<Item = Binding>,
    constraints: impl IntoIterator<Item = Binding>,
) -> Declaration {
    let solve = Declaration::new(kind).bind("problem", problem);
    let solve = (0..)
        .zip(unknowns)
        .fold(solve, |solve, (index, unknown): (u32, _)| {
            solve.bind(format!("u{index}"), unknown)
        });
    (0..)
        .zip(constraints)
        .fold(solve, |solve, (index, constraint): (u32, _)| {
            solve.bind(format!("c{index}"), constraint)
        })
}

/// A type a part of a solution can be read as, with the id of the solved
/// kind that reads it so.
pub trait SolvedPart: Value + Contented + Sized {
    const SOLVED: KindId;

    /// The part as this type, if it is of it.
    fn of(part: Part) -> Option<Self>;
}

impl SolvedPart for i64 {
    const SOLVED: KindId = KindId("toy.solved.int");

    fn of(part: Part) -> Option<i64> {
        match part {
            Part::Int(value) => Some(value),
            Part::Flag(_) => None,
        }
    }
}

impl SolvedPart for bool {
    const SOLVED: KindId = KindId("toy.solved.flag");

    fn of(part: Part) -> Option<bool> {
        match part {
            Part::Flag(value) => Some(value),
            Part::Int(_) => None,
        }
    }
}

/// Reads the solution at "solve": absent is its answer, and a failure
/// makes it blocked by the solve. Then reads the i64 at "part" and answers
/// that part of the solution as `T`: past the end, it is absent, and a
/// part of the other type is a wrong type naming both.
pub struct Solved<T>(PhantomData<fn() -> T>);

impl<T: SolvedPart> Kind for Solved<T> {
    type Out = T;
    const ID: KindId = T::SOLVED;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<T> {
        let solve = Ref::binding("solve");
        let solution = match cx.read::<Solution>(&solve).await {
            Outcome::Value(solution) => solution,
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(_) => {
                return Produced::Outcome(Outcome::Failure(Failure::BlockedBy { at: solve }));
            }
        };
        let index = match cx.read::<i64>(&Ref::binding("part")).await {
            Outcome::Value(index) => *index,
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        let part = usize::try_from(index)
            .ok()
            .and_then(|at| solution.0.get(at));
        Produced::Outcome(match part {
            None => Outcome::Absent,
            Some(part) => T::of(*part).map_or_else(
                || {
                    Outcome::Failure(Failure::WrongType {
                        expected: type_name::<T>(),
                        found: part.value_type_name(),
                    })
                },
                Outcome::of,
            ),
        })
    }

    fn content(out: &T) -> Option<Hash128> {
        Some(out.content())
    }
}

fn solved<T: SolvedPart>(solve: Binding, part: i64) -> Declaration {
    Declaration::new(Solved::<T>::ID)
        .bind("solve", solve)
        .bind("part", Binding::Constant(input_of(part)))
}

/// Part `part` of the solution `solve` names, read as an int.
pub fn solved_int(solve: Binding, part: i64) -> Declaration {
    solved::<i64>(solve, part)
}

/// Part `part` of the solution `solve` names, read as a flag.
pub fn solved_flag(solve: Binding, part: i64) -> Declaration {
    solved::<bool>(solve, part)
}

/// A builder with every toy kind of structure, the toy solve and both
/// solved kinds.
pub fn with_solve() -> Builder {
    with_structure()
        .kind::<Solve>()
        .and_then(|builder| builder.kind::<Solved<i64>>())
        .and_then(|builder| builder.kind::<Solved<bool>>())
        .expect("toy kind ids are distinct")
}

/// A box the toy kernel made, by the number it handed out.
#[derive(Debug, PartialEq)]
pub struct BoxHandle(pub u32);

impl Release<ToyKernel> for BoxHandle {
    fn release(self, kernel: &mut ToyKernel) {
        kernel.boxes.remove(&self.0);
        kernel.marked.remove(&self.0);
        kernel.watch.live_boxes.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug)]
pub struct BoxShape {
    pub handle: Held<ToyKernel, BoxHandle>,
    pub volume: i64,
    pub built_on: ThreadId,
}

/// A box is its description: the handle and the thread are where it
/// lives (contract 5.4).
impl PartialEq for BoxShape {
    fn eq(&self, other: &Self) -> bool {
        self.volume == other.volume
    }
}

/// Makes a box on the toy kernel from the side length bound at "side".
pub struct Shape;

impl Kind for Shape {
    type Out = BoxShape;
    const ID: KindId = KindId("toy.shape");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<BoxShape> {
        let side = match cx.read::<i64>(&Ref::binding("side")).await {
            Outcome::Value(side) => *side,
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
        };
        let (handle, built_on) = cx
            .exclusive(move |kernel: &mut ToyKernel, section| kernel.make_box(side, section))
            .await;
        Produced::Outcome(Outcome::of(BoxShape {
            handle,
            volume: side * side * side,
            built_on,
        }))
    }
}

/// A shape whose side is the host-named input `side`.
pub fn shape(side: &str) -> Declaration {
    Declaration::new(Shape::ID).bind("side", Binding::Input(InputKey::named(side)))
}

/// Reads the box at "shape" and measures it in a section on the toy
/// kernel: its volume as the kernel keeps it.
pub struct Measure;

impl Kind for Measure {
    type Out = i64;
    const ID: KindId = KindId("toy.measure");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let shape = match cx.read::<BoxShape>(&Ref::binding("shape")).await {
            Outcome::Value(shape) => shape,
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
        };
        let volume = cx
            .exclusive(move |kernel: &mut ToyKernel, _| kernel.measure(shape.handle.0))
            .await;
        Produced::Outcome(Outcome::of(volume))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

/// A measure of the box `shape` names.
pub fn measure(shape: Binding) -> Declaration {
    Declaration::new(Measure::ID).bind("shape", shape)
}

pub fn with_toys() -> Builder {
    with_cell()
        .kind::<Shape>()
        .and_then(|builder| builder.kind::<Measure>())
        .expect("toy kind ids are distinct")
}

/// How a kind is registered on a builder.
pub type Register = fn(Builder) -> Result<Builder, DuplicateKind>;

/// Every PRD toy kind built so far (PRD 5.4), with its registration: the
/// one list `with_every_kind` registers and the two-places table must
/// cover. A kind added here needs a two-places entry.
pub const TOY_KINDS: [(KindId, Register); 10] = [
    (Cell::ID, Builder::kind::<Cell>),
    (Scope::ID, Builder::kind::<Scope>),
    (Guard::ID, Builder::kind::<Guard>),
    (Collection::ID, Builder::kind::<Collection>),
    (Shape::ID, Builder::kind::<Shape>),
    (Measure::ID, Builder::kind::<Measure>),
    (Call::ID, Builder::kind::<Call>),
    (Solve::ID, Builder::kind::<Solve>),
    (Solved::<i64>::ID, Builder::kind::<Solved<i64>>),
    (Solved::<bool>::ID, Builder::kind::<Solved<bool>>),
];

pub fn with_every_kind() -> Builder {
    TOY_KINDS
        .iter()
        .try_fold(Builder::new(), |builder, (_, register)| register(builder))
        .expect("toy kind ids are distinct")
}

/// What a test can see of the toy kernel from outside its thread.
#[derive(Clone, Default)]
pub struct Watch {
    live_boxes: Arc<AtomicUsize>,
    sides_in_order: Arc<Mutex<Vec<i64>>>,
    saw_cancelled: Arc<AtomicBool>,
}

impl Watch {
    pub fn live_boxes(&self) -> usize {
        self.live_boxes.load(Ordering::SeqCst)
    }

    /// The side of each box made, in the order the kernel made them.
    pub fn sides_in_order(&self) -> Vec<i64> {
        self.sides_in_order
            .lock()
            .expect("no holder panics")
            .clone()
    }

    /// Whether a section read `cancelled` as true.
    pub fn saw_cancelled(&self) -> bool {
        self.saw_cancelled.load(Ordering::SeqCst)
    }
}

/// Where a section is held until the test lets it through. A closed
/// channel counts as open, so a test that fails and drops its keeper never
/// leaves a section blocked, and dropping the core never hangs.
struct Point {
    reached: Sender<()>,
    open: Receiver<()>,
}

impl Point {
    fn pass(&self) {
        let _ = self.reached.send(());
        let _ = self.open.recv();
    }
}

struct PointKeeper {
    reached: Receiver<()>,
    open: Sender<()>,
}

impl PointKeeper {
    fn reached(&self) {
        self.reached
            .recv()
            .expect("the kernel lives while a section is expected");
    }

    fn open(&self) {
        self.open
            .send(())
            .expect("the kernel lives while a section waits");
    }
}

fn point() -> (Point, PointKeeper) {
    let (reached_in, reached) = channel();
    let (open, open_out) = channel();
    (
        Point {
            reached: reached_in,
            open: open_out,
        },
        PointKeeper { reached, open },
    )
}

/// Holds each section on entry, and, if built so, again after it has sent
/// its progress note and before it reads `cancelled`.
pub struct Gate {
    entry: Point,
    after_progress: Option<Point>,
}

pub struct GateKeeper {
    entry: PointKeeper,
    after_progress: Option<PointKeeper>,
}

impl GateKeeper {
    /// Blocks until a section has reached the gate.
    pub fn entered(&self) {
        self.entry.reached();
    }

    /// Lets one section that reached the gate through.
    pub fn open(&self) {
        self.entry.open();
    }

    pub fn let_one_through(&self) {
        self.entered();
        self.open();
    }

    /// Blocks until a section has sent its progress note and is held after it.
    pub fn progressed(&self) {
        self.second_point().reached();
    }

    pub fn open_after_progress(&self) {
        self.second_point().open();
    }

    fn second_point(&self) -> &PointKeeper {
        self.after_progress
            .as_ref()
            .expect("the gate was built to hold sections after progress")
    }
}

pub struct ToyKernel {
    /// The volume of each live box, by handle.
    boxes: BTreeMap<u32, i64>,
    marked: BTreeSet<u32>,
    made: u32,
    watch: Watch,
    gate: Option<Gate>,
}

impl ToyKernel {
    pub fn make_box(
        &mut self,
        side: i64,
        section: &Section<ToyKernel>,
    ) -> (Held<ToyKernel, BoxHandle>, ThreadId) {
        if let Some(gate) = &self.gate {
            gate.entry.pass();
        }
        section.progress(side);
        if let Some(point) = self
            .gate
            .as_ref()
            .and_then(|gate| gate.after_progress.as_ref())
        {
            point.pass();
        }
        if section.cancelled() {
            self.watch.saw_cancelled.store(true, Ordering::SeqCst);
        }
        self.made += 1;
        self.boxes.insert(self.made, side * side * side);
        self.watch.live_boxes.fetch_add(1, Ordering::SeqCst);
        self.watch
            .sides_in_order
            .lock()
            .expect("no holder panics")
            .push(side);
        (section.hold(BoxHandle(self.made)), thread::current().id())
    }

    /// The volume of the live box `handle`.
    pub fn measure(&self, handle: u32) -> i64 {
        *self.boxes.get(&handle).expect("a held box is live")
    }

    pub fn mark(&mut self, handle: u32) {
        self.marked.insert(handle);
    }

    pub fn is_marked(&self, handle: u32) -> bool {
        self.marked.contains(&handle)
    }
}

fn with_kernel(builder: Builder, watch: &Watch, gate: Option<Gate>) -> Core {
    let mut core = builder.build();
    let watch = watch.clone();
    core.add_resource(move || ToyKernel {
        boxes: BTreeMap::new(),
        marked: BTreeSet::new(),
        made: 0,
        watch,
        gate,
    });
    core
}

/// A core whose toy kernel makes boxes without waiting.
pub fn ungated(builder: Builder, watch: &Watch) -> Core {
    with_kernel(builder, watch, None)
}

/// A core whose toy kernel holds each section on entry. The keeper comes
/// second so that, bound as `let (core, keeper)`, it is dropped first.
pub fn gated(builder: Builder, watch: &Watch) -> (Core, GateKeeper) {
    let (entry, entry_keeper) = point();
    let gate = Gate {
        entry,
        after_progress: None,
    };
    (
        with_kernel(builder, watch, Some(gate)),
        GateKeeper {
            entry: entry_keeper,
            after_progress: None,
        },
    )
}

/// As `gated`, and each section is held again after its progress note.
pub fn gated_after_progress(builder: Builder, watch: &Watch) -> (Core, GateKeeper) {
    let ((entry, entry_keeper), (after, after_keeper)) = (point(), point());
    let gate = Gate {
        entry,
        after_progress: Some(after),
    };
    let keeper = GateKeeper {
        entry: entry_keeper,
        after_progress: Some(after_keeper),
    };
    (with_kernel(builder, watch, Some(gate)), keeper)
}

pub fn core() -> Core {
    Builder::new().build()
}

/// The input that declares root `name`.
pub fn root<T: Value + Contented>(name: &str, declaration: T) -> (InputKey, Input) {
    (InputKey::root(name), input_of(declaration))
}

/// The host-named input `name`.
pub fn named<T: Value + Contented>(name: &str, value: T) -> (InputKey, Input) {
    (InputKey::named(name), input_of(value))
}

/// The snapshot's setting of `limit` (contract 7.6).
pub fn limit(limit: Limit, value: u64) -> (InputKey, Input) {
    (InputKey::Limit(limit), input_of(value))
}

/// The path of root `name`.
pub fn at(name: &str) -> Path {
    Path::root(Root::named(name))
}

/// The path `steps` down from root `name`, each step named.
pub fn below(name: &str, steps: &[&str]) -> Path {
    steps
        .iter()
        .fold(at(name), |path, step| path.child(Step::named(*step)))
}

/// A demand for `paths`.
pub fn demand<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Demand {
    Demand::of(paths.into_iter().cloned())
}

/// A demand for the roots named `names`.
pub fn roots(names: &[&str]) -> Demand {
    Demand::of(names.iter().map(|name| at(name)))
}

/// A fresh request for `paths` on `snapshot`, and the events of the turn
/// it is given, which must leave nothing running.
pub fn evaluate_to_idle(
    core: &mut Core,
    snapshot: &Snapshot,
    paths: &[&Path],
) -> (Request, Vec<Event>) {
    evaluate_within(core, snapshot, paths, Budget::unlimited())
}

/// A fresh request for `paths` on `snapshot` under `budget`, run to idle,
/// and the events of that turn.
pub fn evaluate_within(
    core: &mut Core,
    snapshot: &Snapshot,
    paths: &[&Path],
    budget: Budget,
) -> (Request, Vec<Event>) {
    let request = core.evaluate(snapshot, demand(paths.iter().copied()), budget);
    assert_eq!(core.turn(), Turn::Idle);
    (request, core.take_events())
}

/// `snapshot` with each input of `changed` set.
pub fn edited(
    snapshot: &Snapshot,
    changed: impl IntoIterator<Item = (InputKey, Input)>,
) -> Snapshot {
    snapshot.edit(changed.into_iter().map(|(key, input)| (key, Some(input))))
}

/// `inputs` with each of `changed` set, as an edit sets it.
pub fn with_changed(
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

/// A request for `at` alone on `snapshot`, run to idle and left live for
/// the caller to end, with the i64 answer it was told.
pub fn live_i64(core: &mut Core, snapshot: &Snapshot, at: &Path) -> (Request, Answer<i64>) {
    let request = core.evaluate(snapshot, demand([at]), Budget::unlimited());
    assert_eq!(core.turn(), Turn::Idle);
    let answer = the_answer(&core.take_events(), &request, at);
    (request, answer.downcast())
}

/// The i64 told to `request` at each of `paths`, in order, each told
/// once. Found through one map of what was told, so that reading N answers
/// costs no more than N lookups.
pub fn told_i64(events: &[Event], request: &Request, paths: &[Path]) -> Vec<i64> {
    let mut told: BTreeMap<Path, Vec<Answer<Erased>>> = BTreeMap::new();
    for (path, answer) in answers(events, request.id()) {
        told.entry(path).or_default().push(answer);
    }
    paths
        .iter()
        .map(|path| match told.remove(path).as_deref() {
            Some([answer]) => value_of::<i64>(answer.clone()),
            other => panic!("one answer at {path:?}, not {other:?}"),
        })
        .collect()
}

/// The i64 answers a fresh core built by `builder` gives at `paths` on a
/// snapshot of `inputs`.
pub fn fresh_i64(builder: Builder, inputs: Vec<(InputKey, Input)>, paths: &[Path]) -> Vec<i64> {
    let mut fresh = builder.build();
    let snapshot = fresh.snapshot(inputs);
    let demanded: Vec<&Path> = paths.iter().collect();
    let (request, events) = evaluate_to_idle(&mut fresh, &snapshot, &demanded);
    told_i64(&events, &request, paths)
}

/// The counters G1 asserts on (contract 11), at one moment or between
/// two: the body runs of each kind counted, store lookups, index entries
/// touched and paths resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    runs: BTreeMap<KindId, u64>,
    pub lookups: u64,
    pub touched: u64,
    pub resolved: u64,
}

impl Work {
    /// What `core` has done so far, counting the body runs of `kinds`.
    pub fn of(core: &Core, kinds: &[KindId]) -> Self {
        let counters = core.counters();
        Self {
            runs: kinds
                .iter()
                .map(|kind| (*kind, counters.body_runs(*kind)))
                .collect(),
            lookups: counters.store_lookups(),
            touched: counters.index_entries_touched(),
            resolved: counters.paths_resolved(),
        }
    }

    /// The work done since `before`, which counted the same kinds.
    pub fn since(&self, before: &Work) -> Work {
        let runs = self
            .runs
            .iter()
            .map(|(kind, runs)| (*kind, runs - before.runs_of(*kind)))
            .collect();
        Work {
            runs,
            lookups: self.lookups - before.lookups,
            touched: self.touched - before.touched,
            resolved: self.resolved - before.resolved,
        }
    }

    /// The body runs of `kind`, one of the kinds counted.
    pub fn runs_of(&self, kind: KindId) -> u64 {
        let runs = self.runs.get(&kind).copied();
        runs.unwrap_or_else(|| panic!("{kind:?} is not among the kinds counted"))
    }

    /// The body runs of every kind counted.
    pub fn runs(&self) -> u64 {
        self.runs.values().sum()
    }
}

/// The work of the first request on S2 demanding `demand`, on a core
/// built by `builder` that first answered `demand` on S1, counting the
/// body runs of `kinds`; and the answer that request was told at each path
/// of `demand`, in order. S1 is the snapshot of `inputs` with the input
/// "unrelated", which they must leave unread, set to 1; S2 is S1 with it
/// set to 2. With `keep`, S1's request is still live when S2's is made, so
/// S2 inherits what is kept; otherwise it was ended first, and S2 inherits
/// nothing. Both ways the store holds what S1's request filed.
pub fn after_an_unrelated_edit(
    builder: Builder,
    mut inputs: Vec<(InputKey, Input)>,
    kinds: &[KindId],
    demand: &[Path],
    keep: bool,
) -> (Work, Vec<Answer<Erased>>) {
    let mut core = builder.build();
    let demanded: Vec<&Path> = demand.iter().collect();
    inputs.push(named("unrelated", 1_i64));
    let s1 = core.snapshot(inputs);
    let (first, _) = evaluate_to_idle(&mut core, &s1, &demanded);
    let first = if keep {
        Some(first)
    } else {
        core.end(first);
        None
    };
    let before = Work::of(&core, kinds);
    let s2 = edited(&s1, [named("unrelated", 2_i64)]);
    let (second, events) = evaluate_to_idle(&mut core, &s2, &demanded);
    let work = Work::of(&core, kinds).since(&before);
    let told = demand
        .iter()
        .map(|path| answer_at(&events, &second, path))
        .collect();
    core.end(second);
    if let Some(first) = first {
        core.end(first);
    }
    (work, told)
}

/// The answer at `at` to a fresh request for it alone on `snapshot`.
pub fn answer_alone(core: &mut Core, snapshot: &Snapshot, at: &Path) -> Answer<Erased> {
    let (request, events) = evaluate_to_idle(core, snapshot, &[at]);
    the_answer(&events, &request, at)
}

/// The answers to a fresh request for `paths` on `snapshot`, one for each
/// path in order.
pub fn answers_to(core: &mut Core, snapshot: &Snapshot, paths: &[&Path]) -> Vec<Answer<Erased>> {
    let (request, events) = evaluate_to_idle(core, snapshot, paths);
    paths
        .iter()
        .map(|path| answer_at(&events, &request, path))
        .collect()
}

/// Every answer among `events` that went to `request`, in the order given.
pub fn answers(events: &[Event], request: RequestId) -> Vec<(Path, Answer<Erased>)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Answered {
                request: to,
                path,
                answer,
                ..
            } if *to == request => Some((path.clone(), answer.clone())),
            _ => None,
        })
        .collect()
}

/// Every progress note among `events` that went to `request`, in order.
pub fn notes(events: &[Event], request: RequestId) -> Vec<(Path, Arc<dyn Any + Send + Sync>)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Progress {
                request: to,
                path,
                note,
                ..
            } if *to == request => Some((path.clone(), Arc::clone(note))),
            _ => None,
        })
        .collect()
}

/// The one answer `request` received, which must be for `at`.
pub fn the_answer(events: &[Event], request: &Request, at: &Path) -> Answer<Erased> {
    let mut answers = answers(events, request.id());
    assert_eq!(answers.len(), 1, "one answer to the request: {answers:?}");
    let (path, answer) = answers.remove(0);
    assert_eq!(path, *at);
    answer
}

/// The one answer `request` received for `at`, among others.
pub fn answer_at(events: &[Event], request: &Request, at: &Path) -> Answer<Erased> {
    let mut answers: Vec<_> = answers(events, request.id())
        .into_iter()
        .filter(|(path, _)| path == at)
        .collect();
    assert_eq!(answers.len(), 1, "one answer for {at:?}: {answers:?}");
    answers.remove(0).1
}

/// The value of the one answer `request` received, for `at`.
pub fn the_value<T: Value + Debug>(events: &[Event], request: &Request, at: &Path) -> Arc<T> {
    match the_answer(events, request, at).downcast::<T>() {
        Answer::Final(Outcome::Value(value)) => value,
        other => panic!("expected a value of {}, got {other:?}", type_name::<T>()),
    }
}

/// The value of `answer`, which must be a final value of `T`.
pub fn value_of<T: Value + Clone + Debug>(answer: Answer<Erased>) -> T {
    match answer.downcast::<T>() {
        Answer::Final(Outcome::Value(value)) => (*value).clone(),
        other => panic!("expected a final value, got {other:?}"),
    }
}

/// The path of member `name` of root scope "root".
pub fn member(name: &str) -> Path {
    below("root", &[name])
}

/// A binding to the i64 `value`, held in the declaration itself.
pub fn constant(value: i64) -> Binding {
    Binding::Constant(input_of(value))
}

/// The i64 `value`, as an outcome a view supposes.
pub fn supposed(value: i64) -> Outcome<Input> {
    Outcome::of(input_of(value))
}

/// The failure a final answer holds.
pub fn failed(answer: Answer<Erased>) -> Failure {
    match answer {
        Answer::Final(Outcome::Failure(failure)) => failure,
        other => panic!("expected a final failure, got {other:?}"),
    }
}

/// The failure outside the inputs a pending answer carries.
pub fn pending(answer: Answer<Erased>) -> OutsideFailure {
    match answer {
        Answer::Pending(failure) => failure,
        other => panic!("expected a pending answer, got {other:?}"),
    }
}
