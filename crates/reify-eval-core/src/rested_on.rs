//! What a view-opener's trials rested on (contract 6, sixth bullet): the
//! last step of its chain. While its views are evaluated, each node of
//! their state that did not depend on the substitution, read by one that
//! did or by the opener itself, is a member with its content; so is each
//! snapshot input such a reader read. A declaration read counts: a path's
//! declaration is read from its parent's answer, and a passed-along
//! binding reads the declaration of each declarer it walks through, which
//! that declarer's parent's answer holds. Where the declarer is the opener
//! or above it, the step from its parent to it is the opener's own path
//! step, which no member pins, so its declaration is itself a member; so
//! is a root declarer's, which no parent's answer holds. The opener's own
//! reads through its views, and the refs of their substitutions, walk
//! only through declarers above it, whose declarations are members too,
//! read in the opener's own state.
//!
//! A node member is named from the opener: steps up to the nearest place
//! above both, then steps down, so a record applies at another place. A
//! declaration member is named by the steps up from the opener to its
//! node, and whether that node is a root: on a root a passed-along or
//! declarer binding names nothing, where below one it walks on to the
//! declarer. An input is named by its key, which the member its reader's
//! declaration came from pins, or that declaration where it is itself a
//! member. The record's frame pins what members do not: the opener's own
//! declaration, the limit settings, and how far from the opener the nodes
//! that depended lie.
//!
//! A record holds only what the opener's own views read. So a run in whose
//! trials a view-opener opened a view of its own, which reads what no
//! record of the outer run sees, is filed nowhere; the inner opener's own
//! record is filed as any record (contract 6, "When nothing is filed").

use std::collections::{BTreeMap, BTreeSet};

use crate::content::Content;
use crate::hash::{Encoder, Hash128};
use crate::input::{Input, InputKey};
use crate::key::Key;
use crate::limits::Limits;
use crate::outcome::Outcome;
use crate::path_table::{PathId, PathTable};
use crate::reference::Ref;
use crate::step::Step;
use crate::substitution::Substitution;

/// A place a reader read: a node of its state, the declaration of a node
/// of its state, or a snapshot input.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Read {
    Node(PathId),
    Declaration(PathId),
    Input(InputKey),
}

/// A member of a record, named apart from the place it was recorded at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Member {
    /// `up` steps above the opener, then `down`.
    Node {
        up: usize,
        down: Vec<Step>,
    },
    /// The declaration of the node `up` steps above the opener, which is
    /// a root exactly where `root` holds.
    Declaration {
        up: usize,
        root: bool,
    },
    Input(InputKey),
}

impl Member {
    /// The place this member names from the opener at `opener`, the
    /// inverse of `named`; none where there are fewer than `up` steps
    /// above it, or where a declaration member's node is a root and it was
    /// not, or the other way round.
    pub fn read_from(&self, opener: PathId, paths: &mut PathTable) -> Option<Read> {
        let above = |up: usize, paths: &PathTable| {
            (0..up).try_fold(opener, |at, _| Some(paths.parent(at)?.0))
        };
        match self {
            Member::Input(key) => Some(Read::Input(key.clone())),
            Member::Declaration { up, root } => above(*up, paths)
                .filter(|at| paths.parent(*at).is_none() == *root)
                .map(Read::Declaration),
            Member::Node { up, down } => {
                let at = above(*up, paths)?;
                let node = down.iter().fold(at, |at, step| paths.child(at, step));
                Some(Read::Node(node))
            }
        }
    }

    fn encode(&self, encoder: &mut Encoder) {
        match self {
            Member::Node { up, down } => {
                encoder
                    .tag("member.node")
                    .number(*up as u64)
                    .sequence(down.iter(), |encoder, step| step.encode(encoder));
            }
            Member::Declaration { up, root } => {
                encoder
                    .tag("member.declaration")
                    .number(*up as u64)
                    .tag(if *root { "root" } else { "below" });
            }
            Member::Input(key) => {
                encoder.tag("member.input");
                key.encode(encoder);
            }
        }
    }
}

/// What a record holds besides its members: the opener's own
/// declaration, the limit settings it was recorded under, and the least
/// and greatest depth, from the opener's, of a node that depended.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    declaration: Hash128,
    depth: Option<u64>,
    children_per_node: Option<u64>,
    reach: Option<(i64, i64)>,
}

impl Frame {
    /// Whether an opener declared as `declaration`, `depth` steps below its
    /// root, under `limits`, is in this frame: its declaration and the
    /// settings are the same, it is no root, and no node that depended
    /// would be a root or deeper than the depth setting allows.
    fn holds(&self, declaration: Hash128, limits: &Limits, depth: usize) -> bool {
        let depth = depth as i64;
        let within = |(least, most): (i64, i64)| {
            depth + least >= 1
                && self
                    .depth
                    .is_none_or(|limit| depth + most <= i64::try_from(limit).unwrap_or(i64::MAX))
        };
        declaration == self.declaration
            && limits.depth() == self.depth
            && limits.children_per_node() == self.children_per_node
            && depth >= 1
            && self.reach.is_none_or(within)
    }

    fn encode(&self, encoder: &mut Encoder) {
        let setting = |encoder: &mut Encoder, setting: Option<u64>| {
            match setting {
                Some(bound) => encoder.tag("some").number(bound),
                None => encoder.tag("none"),
            };
        };
        encoder.hash(self.declaration);
        setting(encoder, self.depth);
        setting(encoder, self.children_per_node);
        match self.reach {
            Some((least, most)) => encoder
                .tag("reach")
                .number(least as u64)
                .number(most as u64),
            None => encoder.tag("no_reach"),
        };
    }
}

/// The record of what one run of a view-opener's trials rested on.
#[derive(Debug)]
pub(crate) struct RestedOn {
    frame: Frame,
    /// Each member with its content, in the order first read.
    members: Vec<(Member, Content)>,
    /// What the trials supposed: each ref with the first outcome supposed
    /// there.
    substitution: Substitution,
    hash: Hash128,
}

impl RestedOn {
    /// Whether the record can apply to an opener declared as
    /// `declaration`, `depth` steps below its root, under `limits`.
    pub fn frames(&self, declaration: Hash128, limits: &Limits, depth: usize) -> bool {
        self.frame.holds(declaration, limits, depth)
    }

    pub fn members(&self) -> &[(Member, Content)] {
        &self.members
    }

    /// What a check of the record supposes.
    pub fn substitution(&self) -> &Substitution {
        &self.substitution
    }

    /// The key of the result filed under the record, which is the last
    /// step after `at`.
    pub fn key_after(&self, at: Key) -> Key {
        at.after_rested_on(self.hash)
    }
}

/// What a reader in a view has read that no member holds yet, kept until
/// its answer tells whether it depended on the substitution.
#[derive(Default)]
struct Pending {
    reads: Vec<(u64, Read, Content)>,
    /// Whether it read through a declarer whose declaration no member can
    /// pin.
    unpinned: bool,
}

/// The record a running view-opener assembles, `N` naming a node of one
/// of its views.
pub(crate) struct Recording<N> {
    /// How many reads have been noted, which orders them.
    reads: u64,
    pending: BTreeMap<N, Pending>,
    /// Each member by its place, with the order it was first read in and
    /// its content.
    members: BTreeMap<Read, (u64, Content)>,
    supposed: Vec<(Ref, Outcome<Input>)>,
    /// The least and greatest depth of a node that depended.
    depths: Option<(usize, usize)>,
    /// Nodes declared by a run not known to depend, whose declarations no
    /// member pins.
    declared_by_independent_runs: BTreeSet<N>,
    /// Whether what the trials rested on cannot be recorded, so the run
    /// is filed nowhere.
    unfileable: bool,
}

impl<N> Default for Recording<N> {
    fn default() -> Self {
        Self {
            reads: 0,
            pending: BTreeMap::new(),
            members: BTreeMap::new(),
            supposed: Vec::new(),
            depths: None,
            declared_by_independent_runs: BTreeSet::new(),
            unfileable: false,
        }
    }
}

impl<N: Ord + Copy> Recording<N> {
    /// Notes that `reader` read `read`, which did not depend on the
    /// substitution, as `content`.
    pub fn note(&mut self, reader: N, read: Read, content: Content) {
        let order = self.next();
        let pending = self.pending.entry(reader).or_default();
        pending.reads.push((order, read, content));
    }

    /// Notes that `reader` read through a declarer whose declaration no
    /// member can pin.
    pub fn note_unpinned(&mut self, reader: N) {
        self.pending.entry(reader).or_default().unpinned = true;
    }

    /// Notes that the opener itself read `read`, which did not depend on the
    /// substitution: through a view, or as the declaration of a declarer
    /// its own passed binding walked through. A member holds what its first
    /// read found, so `content` is worked out only where `read` is not a
    /// member yet.
    pub fn rested_on(&mut self, read: Read, content: impl FnOnce() -> Content) {
        let order = self.next();
        self.members
            .entry(read)
            .or_insert_with(|| (order, content()));
    }

    /// Notes that `node` was declared by a run not known to depend.
    pub fn declared_by_independent_run(&mut self, node: N) {
        self.declared_by_independent_runs.insert(node);
    }

    /// Whether `node` was declared by a run not known to depend.
    pub fn is_declared_by_independent_run(&self, node: N) -> bool {
        self.declared_by_independent_runs.contains(&node)
    }

    /// Notes the answer of `node`, `depth` steps below its root: where it
    /// `depended`, what it read becomes members, and it may not be a
    /// failure that is a fact about paths (`about_paths`), a limit or a
    /// cycle; otherwise what it read is forgotten.
    pub fn answered(&mut self, node: N, depended: bool, depth: usize, about_paths: bool) {
        let pending = self.pending.remove(&node).unwrap_or_default();
        if !depended {
            return;
        }
        if about_paths || pending.unpinned || self.declared_by_independent_runs.contains(&node) {
            self.unfileable = true;
        }
        for (order, read, content) in pending.reads {
            self.members.entry(read).or_insert((order, content));
        }
        self.depths = Some(match self.depths {
            Some((least, most)) => (least.min(depth), most.max(depth)),
            None => (depth, depth),
        });
    }

    /// Notes that `node`, `depth` steps below its root, was dropped before
    /// it answered (contract 10): where it had `depended`, what it read
    /// becomes members, and the checks for a read no member can pin or a
    /// node declared by an independent run apply, as for an answer;
    /// otherwise what it read is forgotten.
    pub fn dropped(&mut self, node: N, depended: bool, depth: usize) {
        self.answered(node, depended, depth, false);
    }

    /// Notes that a view of the run supposes `substitution`.
    pub fn supposes(&mut self, substitution: &Substitution) {
        for (r, outcome) in substitution.items() {
            if !self.supposed.iter().any(|(held, _)| held == r) {
                self.supposed.push((r.clone(), outcome.clone()));
            }
        }
    }

    /// Notes that what the trials rested on cannot be recorded.
    pub fn refuse(&mut self) {
        self.unfileable = true;
    }

    /// The record of what the run of the opener at `opener`, declared as
    /// `declaration`, rested on under `limits`; none where it cannot be
    /// recorded, or where a member is not under the opener's root.
    pub fn finish(
        self,
        opener: PathId,
        declaration: Hash128,
        limits: &Limits,
        paths: &PathTable,
    ) -> Option<RestedOn> {
        if self.unfileable {
            return None;
        }
        let mut ordered: Vec<_> = self.members.into_iter().collect();
        ordered.sort_by_key(|(_, (order, _))| *order);
        let members = ordered
            .into_iter()
            .map(|(read, (_, content))| Some((named(read, opener, paths)?, content)))
            .collect::<Option<Vec<_>>>()?;
        let from = paths.depth(opener) as i64;
        let frame = Frame {
            declaration,
            depth: limits.depth(),
            children_per_node: limits.children_per_node(),
            reach: self
                .depths
                .map(|(least, most)| (least as i64 - from, most as i64 - from)),
        };
        if !frame.holds(declaration, limits, paths.depth(opener)) {
            return None;
        }
        let substitution = Substitution::of(self.supposed);
        let hash = hash(&frame, &members, &substitution);
        Some(RestedOn {
            frame,
            members,
            substitution,
            hash,
        })
    }

    fn next(&mut self) -> u64 {
        self.reads += 1;
        self.reads
    }
}

/// `read` named from the opener at `opener`; none for a node under
/// another root, or for the declaration of a node that is neither the
/// opener nor above it.
fn named(read: Read, opener: PathId, paths: &PathTable) -> Option<Member> {
    let node = match read {
        Read::Input(key) => return Some(Member::Input(key)),
        Read::Declaration(node) => {
            let up = paths.steps_up(opener, node)?;
            let root = paths.parent(node).is_none();
            return Some(Member::Declaration { up, root });
        }
        Read::Node(node) => node,
    };
    let (mut above, mut below) = (opener, node);
    let mut up = 0;
    let mut down = Vec::new();
    while paths.depth(below) > paths.depth(above) {
        let (parent, step) = paths.parent(below)?;
        down.push(step.clone());
        below = parent;
    }
    while paths.depth(above) > paths.depth(below) {
        above = paths.parent(above)?.0;
        up += 1;
    }
    while above != below {
        let ((upper, _), (parent, step)) = (paths.parent(above)?, paths.parent(below)?);
        down.push(step.clone());
        (above, below) = (upper, parent);
        up += 1;
    }
    down.reverse();
    Some(Member::Node { up, down })
}

fn hash(frame: &Frame, members: &[(Member, Content)], substitution: &Substitution) -> Hash128 {
    let mut encoder = Encoder::new("rested_on");
    frame.encode(&mut encoder);
    encoder.sequence(members.iter(), |encoder, (member, content)| {
        member.encode(encoder);
        encoder.hash(content.hash());
    });
    encoder.sequence(substitution.items(), |encoder, (r, supposed)| {
        r.encode(encoder);
        encoder.hash(Content::of_supposed(supposed).hash());
    });
    encoder.finish()
}
