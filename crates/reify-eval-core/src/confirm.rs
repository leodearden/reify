//! Confirming what a new snapshot inherited (contract 4.4), outward from
//! the places that changed. The kept readers of a changed place are dirty.
//! Dirty entries are taken one at a time, in the order of their keys
//! (`index::Order`), in which every entry lies after what it read: each is
//! re-checked if a live request demands it, or if some kept reader of it
//! read nothing before it that is not as it was; otherwise it is deferred,
//! and its readers become dirty, each to re-check it on its own behalf if
//! it still reads it (PRD 13.1 point 1). An inherited entry not reached yet
//! counts as it was only below the frontier, the least key of the entry
//! decided on and of those being worked on: one above it may yet change.
//! A re-check reads the entry's recorded reads again, in order: all as they
//! were confirms it, and the first that differs answers it again. An entry
//! whose content or declaration came out otherwise makes the readers of
//! that dirty. Once no dirty entry is left, the deferred entries no reader
//! re-checked are passed over, and every inherited entry never made dirty
//! is confirmed with no work: nothing it read changed.
//!
//! A back read (`index`), a child's own declaration taken from its
//! declarer's record or a declaration read from an ancestor whose run
//! declared the way down, links nothing, so the walk covers it: an answer
//! whose record of declared children differs at a step makes the entry at
//! that step dirty, whatever became of its content; a changed declaration,
//! an entry deferred, and an entry that left the index not yet confirmed
//! make their back readers dirty; and an entry whose back-read node was not
//! inherited with it starts dirty (`kept`). A child is re-checked only through its
//! declarer: a reader deferred is no reason to re-check what it read.
//! Where the walk re-checks a child on its declarer's behalf, or the
//! declarer's re-check reaches its read of the child, the declarer read
//! nothing before the child that is not as it was, so the child is
//! declared again as recorded, as the run would declare it (O2).

use std::collections::BTreeSet;
use std::mem;
use std::sync::Arc;

use crate::content::Content;
use crate::index::{Entry, Index, Order, Place, read_keys};
use crate::input::InputKey;
use crate::kinds::Kinds;
use crate::path_table::{PathId, PathTable};
use crate::resolve::{DeclaredBelow, declared_below, declared_content, root_declaration};
use crate::rested_on::Read;
use crate::step::Step;

/// The confirmation of one new snapshot's inherited entries.
pub(crate) struct Walk {
    /// The inputs the edit changed.
    changed: Arc<BTreeSet<InputKey>>,
    /// The dirty inherited entries.
    dirty: BTreeSet<PathId>,
    /// The dirty entries by their keys when they became dirty; a key
    /// only rises, so one taken that has risen since is put back.
    queue: BTreeSet<(Order, PathId)>,
    /// The inherited entries deferred, which only a reader's re-check
    /// confirms or answers again.
    deferred: BTreeSet<PathId>,
    /// The nodes whose answer is not as it was inherited: answered with
    /// another content or declaration, or left out.
    altered: BTreeSet<PathId>,
    /// The dirty entry being re-checked or answered again; the next is
    /// taken only once it counts as answered.
    current: Option<PathId>,
    /// The inherited entries being re-checked or answered again, for the
    /// walk or for a reader.
    working: BTreeSet<PathId>,
}

/// What becomes of a dirty entry.
pub(crate) enum Decision {
    Recheck,
    /// Re-check it as the child the declarer at this path records: that
    /// declarer, a reader of it, read nothing before it that is not as it
    /// was, so its run would declare it again so (O2).
    RecheckDeclaredBy(PathId),
    Defer,
}

/// How an entry answered in a new snapshot differs from the one inherited
/// at its path: in its content, which its node's readers read; in its
/// declaration, which the readers below it that were passed its bindings
/// read (PRD 13.2 point 30); or in the children its run declared, at each
/// step where the two records differ (contract 7.1).
#[derive(Clone)]
pub(crate) struct Change {
    content: bool,
    declaration: bool,
    children: Vec<Step>,
}

impl Change {
    /// No change: an inherited entry confirmed, or an answer at a path
    /// nothing was inherited at.
    pub const NONE: Change = Change {
        content: false,
        declaration: false,
        children: Vec::new(),
    };

    /// How `answered` differs from `inherited`, if anything was inherited.
    pub fn between(inherited: Option<&Entry>, answered: &Entry) -> Change {
        let Some(inherited) = inherited else {
            return Change::NONE;
        };
        let declaration = |entry: &Entry| entry.declaration.as_deref().map(Content::of_declaration);
        let children = &inherited.children_declared;
        Change {
            content: inherited.content != answered.content,
            declaration: declaration(inherited) != declaration(answered),
            children: children.differing_steps(&answered.children_declared),
        }
    }

    /// The steps at which the children the two answers' runs declared
    /// differ.
    pub fn children(&self) -> &[Step] {
        &self.children
    }
}

impl Walk {
    /// The walk over the index `index`, just inherited, from the places
    /// `changed_places`: the inputs in `changed_inputs`, which the edit
    /// changed, and the nodes and declarations of the entries left out;
    /// each of `orphans` starts dirty.
    pub fn start(
        changed_inputs: Arc<BTreeSet<InputKey>>,
        changed_places: &[Read],
        orphans: &BTreeSet<PathId>,
        index: &Index,
    ) -> Self {
        let mut walk = Walk {
            changed: changed_inputs,
            dirty: BTreeSet::new(),
            queue: BTreeSet::new(),
            deferred: BTreeSet::new(),
            altered: BTreeSet::new(),
            current: None,
            working: BTreeSet::new(),
        };
        for read in changed_places {
            if let Read::Node(path) = read {
                walk.altered.insert(*path);
            }
            walk.dirty_readers(read, index);
        }
        for orphan in orphans {
            walk.dirty(*orphan, index);
        }
        walk
    }

    /// Makes the inherited entry at `path` dirty, if it is not confirmed
    /// yet.
    fn dirty(&mut self, path: PathId, index: &Index) {
        if let Some(entry) = index.unconfirmed(path)
            && self.dirty.insert(path)
        {
            self.queue.insert((entry.order(), path));
        }
    }

    fn dirty_readers(&mut self, read: &Read, index: &Index) {
        for reader in index.kept_readers(read) {
            self.dirty(reader, index);
        }
    }

    /// Makes dirty each kept entry that back-reads `read`.
    fn dirty_back_readers(&mut self, read: &Read, index: &Index) {
        for reader in index.back_readers(read) {
            self.dirty(reader, index);
        }
    }

    /// Makes dirty each kept entry that back-reads the node at `path` or
    /// its declaration.
    fn dirty_back_readers_of(&mut self, path: PathId, index: &Index) {
        self.dirty_back_readers(&Read::Node(path), index);
        self.dirty_back_readers(&Read::Declaration(path), index);
    }

    /// The dirty entry being re-checked or answered again, if any.
    pub fn current(&self) -> Option<PathId> {
        self.current
    }

    /// Whether some inherited entry is being re-checked or answered again.
    pub fn is_working(&self) -> bool {
        !self.working.is_empty()
    }

    pub fn is_working_on(&self, path: PathId) -> bool {
        self.working.contains(&path)
    }

    /// The inherited entries being re-checked or answered again.
    pub fn working(&self) -> impl Iterator<Item = PathId> + '_ {
        self.working.iter().copied()
    }

    /// Makes dirty the back readers of each of `left`, inherited entries
    /// that left the index not yet confirmed: what they back-read is gone,
    /// or is answered afresh.
    pub fn left_index(&mut self, left: &[PathId], index: &Index) {
        for path in left {
            self.dirty_back_readers_of(*path, index);
        }
    }

    /// The next dirty entry to decide on, the one of least key of those
    /// still inherited and not yet confirmed, not deferred and not being
    /// worked on; none when no dirty entry is left.
    pub fn next(&mut self, index: &Index) -> Option<PathId> {
        while let Some((order, path)) = self.queue.pop_first() {
            let Some(entry) = index.unconfirmed(path) else {
                self.dirty.remove(&path);
                continue;
            };
            if entry.order() != order {
                self.queue.insert((entry.order(), path));
                continue;
            }
            self.dirty.remove(&path);
            if !self.working.contains(&path) && !self.deferred.contains(&path) {
                return Some(path);
            }
        }
        None
    }

    /// Starts re-checking, or answering again, the inherited entry at
    /// `path`: as the walk's current entry, or for a reader.
    pub fn begin(&mut self, path: PathId, current: bool) {
        self.working.insert(path);
        if current {
            self.current = Some(path);
        }
    }

    /// Decides on the dirty entry at `path` (PRD 13.1 point 1): it is
    /// re-checked if a live request on the snapshot demands it
    /// (`demanded`), or if some kept reader of it read nothing before it
    /// that is not as it was below the frontier; otherwise it is deferred.
    /// A reader deferred needs nothing, and is passed by. The frontier is
    /// the least key of the entry at `path` and of those being worked on.
    /// With the decision, how many readers were looked at.
    pub fn decide(
        &self,
        path: PathId,
        demanded: bool,
        index: &Index,
        paths: &PathTable,
    ) -> (Decision, u64) {
        if demanded {
            return (Decision::Recheck, 0);
        }
        let decided = index
            .unconfirmed(path)
            .expect("an entry decided on is inherited and not yet confirmed");
        let frontier = self
            .working
            .iter()
            .filter_map(|working| index.unconfirmed(*working))
            .fold(decided.order(), |least, entry| least.min(entry.order()));
        let mut looked = 0;
        let readers = index
            .kept_readers(&Read::Node(path))
            .chain(index.kept_readers(&Read::Declaration(path)));
        for reader in readers {
            looked += 1;
            if self.deferred.contains(&reader) {
                continue;
            }
            let Some(entry) = index.unconfirmed(reader) else {
                continue;
            };
            if self.as_it_was_before(reader, entry, path, frontier, index, paths) {
                let declared_by = paths.parent(path).is_some_and(|(parent, step)| {
                    parent == reader && entry.children_declared.contains(step)
                });
                let decision = match declared_by {
                    true => Decision::RecheckDeclaredBy(reader),
                    false => Decision::Recheck,
                };
                return (decision, looked);
            }
        }
        (Decision::Defer, looked)
    }

    /// Whether everything `entry`, inherited at `reader`, read before it
    /// first read the node at `path` or its declaration is, as far as the
    /// walk knows, as it was, an entry not reached yet only below
    /// `frontier`.
    fn as_it_was_before(
        &self,
        reader: PathId,
        entry: &Entry,
        path: PathId,
        frontier: Order,
        index: &Index,
        paths: &PathTable,
    ) -> bool {
        for read in read_keys(reader, entry, paths) {
            match read {
                Read::Node(read) | Read::Declaration(read) if read == path => return true,
                Read::Input(key) if self.changed.contains(&key) => return false,
                Read::Input(_) => {}
                Read::Node(read) | Read::Declaration(read)
                    if !self.as_it_was(read, frontier, index) =>
                {
                    return false;
                }
                Read::Node(_) | Read::Declaration(_) => {}
            }
        }
        false
    }

    /// Whether the node at `path` is, as far as the walk knows, as it was
    /// inherited: answered alike, or inherited, neither dirty, deferred nor
    /// being worked on, and with its key below `frontier`. Every entry an
    /// edit is yet to change lies above some entry dirty or worked on, so
    /// an entry below the frontier that none of those is will stay as it
    /// was.
    fn as_it_was(&self, path: PathId, frontier: Order, index: &Index) -> bool {
        let unsettled = self.altered.contains(&path)
            || self.deferred.contains(&path)
            || self.working.contains(&path);
        if unsettled {
            return false;
        }
        match index.unconfirmed(path) {
            Some(entry) => !self.dirty.contains(&path) && entry.order() < frontier,
            None => index.entry(path).is_some(),
        }
    }

    /// Defers the entry at `path`: no reader is known to need it as it is,
    /// so each kept reader becomes dirty and re-checks it, if it still
    /// reads it, on its own behalf, and each back reader becomes dirty,
    /// since the record it reads may yet change. Also what becomes of an
    /// entry whose re-check or new answer was dropped.
    pub fn defer(&mut self, path: PathId, index: &Index) {
        self.deferred.insert(path);
        self.working.remove(&path);
        if self.current == Some(path) {
            self.current = None;
        }
        self.dirty_readers(&Read::Node(path), index);
        self.dirty_readers(&Read::Declaration(path), index);
        self.dirty_back_readers_of(path, index);
    }

    /// Notes that the entry at `path` counts as answered, as `change` says
    /// it differs from the one inherited there: the kept readers of what
    /// changed become dirty, the back readers of a changed declaration too,
    /// and the inherited entry at each of `children`, the paths at the
    /// steps where the two records of declared children differ.
    pub fn settled(&mut self, path: PathId, change: &Change, children: &[PathId], index: &Index) {
        self.working.remove(&path);
        self.deferred.remove(&path);
        if self.current == Some(path) {
            self.current = None;
        }
        if change.content {
            self.altered.insert(path);
            self.dirty_readers(&Read::Node(path), index);
        }
        if change.declaration {
            self.altered.insert(path);
            self.dirty_readers(&Read::Declaration(path), index);
            self.dirty_back_readers(&Read::Declaration(path), index);
        }
        for child in children {
            self.dirty(*child, index);
        }
    }

    /// The deferred entries no reader re-checked, to be passed over at the
    /// walk's end and removed.
    pub fn passed_over(&self, index: &Index) -> Vec<PathId> {
        let unconfirmed = |path: &&PathId| index.unconfirmed(**path).is_some();
        self.deferred.iter().filter(unconfirmed).copied().collect()
    }
}

/// A re-check of an inherited entry: its recorded reads read again, in
/// order, in the new snapshot's index. A node it reads that does not count
/// as answered there is awaited, so it is in the wait relation as a lookup
/// is, a node in progress that is not a body.
pub(crate) struct Confirmer {
    entry: Entry,
    /// How many of its reads were found as they were.
    next: usize,
    /// Whether it is queued to be stepped; as a lookup's.
    queued: bool,
}

/// What a re-check found.
pub(crate) enum Check {
    /// Every read is as it was: the entry is confirmed.
    Same,
    /// A read differs: the node is answered again.
    Differs,
    /// The read it is at awaits the answer at this path.
    Awaits(PathId),
    /// The read it is at is of the child at this path, which the entry
    /// records its run declaring and this state has not declared yet: the
    /// reads before it are as they were, so it is declared again as
    /// recorded (O2), and the re-check stepped again.
    Declares(PathId),
}

impl Confirmer {
    pub fn new(entry: Entry) -> Self {
        Self {
            entry,
            next: 0,
            queued: false,
        }
    }

    /// The inherited entry, confirmed.
    pub fn into_entry(self) -> Entry {
        self.entry
    }

    /// Marks it queued: `false` if it already was.
    pub fn queue(&mut self) -> bool {
        !mem::replace(&mut self.queued, true)
    }

    /// Whether it was queued, which from then on it is not.
    pub fn take_queued(&mut self) -> bool {
        mem::take(&mut self.queued)
    }

    /// Reads again, from where it stands, what the entry inherited at
    /// `path` read, in `index`: its own declaration, as `declared_below`
    /// gives it or from its snapshot input; each node; each declarer's
    /// declaration; each input. It stops at the first read that differs,
    /// or that awaits a node not answered in `index`.
    pub fn check(
        &mut self,
        path: PathId,
        index: &Index,
        paths: &PathTable,
        kinds: &Kinds,
    ) -> Check {
        while let Some((place, recorded)) = self.entry.reads.get(self.next) {
            let content = match place {
                Place::OwnDeclaration => match paths.parent(path) {
                    Some((parent, step)) => {
                        match declared_below(path, parent, step, index, kinds) {
                            Some(DeclaredBelow::ByRun(declared)) => declared.read,
                            Some(DeclaredBelow::ByParent(declared)) => declared.read,
                            None => return Check::Awaits(parent),
                        }
                    }
                    None => {
                        let root = paths
                            .as_root(path)
                            .expect("a path with no parent is a root");
                        declared_content(&root_declaration(root, index))
                    }
                },
                Place::Read(Read::Node(node)) if self.declares_again(path, *node, index, paths) => {
                    return Check::Declares(*node);
                }
                Place::Read(Read::Node(node)) => match index.entry(*node) {
                    Some(entry) => entry.content,
                    None => return Check::Awaits(*node),
                },
                Place::Read(Read::Declaration(declarer)) => match index.declaration(*declarer) {
                    Some(declaration) => Content::of_declaration(declaration),
                    None => return Check::Awaits(*declarer),
                },
                Place::Read(Read::Input(key)) => index
                    .input(key)
                    .map_or_else(Content::absent, Content::of_input),
            };
            if content != *recorded {
                return Check::Differs;
            }
            self.next += 1;
        }
        Check::Same
    }

    /// Whether `node` is a child the entry inherited at `path` records its
    /// run declaring, and that no run or lookup has declared in `index`.
    fn declares_again(&self, path: PathId, node: PathId, index: &Index, paths: &PathTable) -> bool {
        let recorded = paths.parent(node).is_some_and(|(parent, step)| {
            parent == path && self.entry.children_declared.contains(step)
        });
        recorded && index.declared_by_run(node).is_none()
    }
}
