//! What a body or a lookup read: the one read request it has outstanding,
//! each item settled at once or awaiting a node, assembled in order into
//! its answers, each outcome with its content and the level of the
//! deepest substitution it depended on; the state whose index answers it;
//! the children the request declares, and those of them that are still to
//! be worked out.

use std::collections::BTreeSet;
use std::mem;
use std::sync::Arc;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::declared_children::{Conflict, DeclaredChildren};
use crate::dependence::Dependence;
use crate::index::{Index, Place, StateId};
use crate::mailbox::Viewed;
use crate::outcome::{Erased, Outcome};
use crate::path_table::PathId;
use crate::rested_on::Read;
use crate::step::Step;
use crate::substitution::Substitution;
use crate::wanted::Wanted;

enum Answer {
    Settled(Outcome<Erased>, Content, Dependence),
    /// The answer at a node of the reading's state.
    Awaits(PathId),
}

/// One item's answer, with the place it read, if that has a name, and the
/// declarer of each passed-along binding its ref walked through.
struct Slot {
    answer: Answer,
    read: Option<Read>,
    through: Vec<PathId>,
}

/// What one item of a read request read: the place, if it has a name, its
/// content, whether it depended on the substitution of the state that
/// answered it, and the declarers its ref walked through.
pub(crate) struct ItemRead<'a> {
    pub read: Option<&'a Read>,
    pub content: Content,
    pub depended: bool,
    pub through: &'a [PathId],
}

pub(crate) struct Reading {
    wanted: Arc<[Wanted]>,
    slots: Vec<Slot>,
    /// The state whose index answers it.
    state: StateId,
    /// The substitution of the view the reader opened, if it is a read
    /// through one, answered in a state other than the reader's own.
    through_view: Option<Substitution>,
    /// The children the request declares.
    declared: DeclaredChildren,
    /// Each child the request declares whose path is not answered yet,
    /// with its declaration, in the order asked.
    to_declare: Vec<(PathId, Arc<Declaration>)>,
}

/// A read request's items, and what each read, in order; and the children
/// it declared.
pub(crate) struct Answers {
    wanted: Arc<[Wanted]>,
    outcomes: Vec<Outcome<Erased>>,
    contents: Vec<Content>,
    dependence: Vec<Dependence>,
    /// The level of the state whose index answered them.
    level: Dependence,
    reads: Vec<(Option<Read>, Vec<PathId>)>,
    declared: DeclaredChildren,
    through_view: Option<Substitution>,
}

impl Answers {
    /// What each item read, in order.
    pub fn items(&self) -> impl Iterator<Item = ItemRead<'_>> {
        self.reads
            .iter()
            .zip(&self.contents)
            .zip(&self.dependence)
            .map(|(((read, through), content), dependence)| ItemRead {
                read: read.as_ref(),
                content: *content,
                depended: dependence.is_own(self.level),
                through,
            })
    }

    /// The places the items read, in order, each with the content read
    /// there: for each item, the declaration of each declarer its ref
    /// walked through, then the place it named, if that has a name. `own`
    /// is the index of the reader's own state, which these answer and
    /// which holds each declarer's declaration.
    pub fn places<'a>(&'a self, own: &'a Index) -> impl Iterator<Item = (Place, Content)> + 'a {
        let declaration = |declarer: PathId| {
            let declaration = own
                .declaration(declarer)
                .expect("a declarer read through has its declaration filed");
            Content::of_declaration(declaration)
        };
        self.items().flat_map(move |item| {
            let through = item.through.iter().map(move |declarer| {
                (
                    Place::Read(Read::Declaration(*declarer)),
                    declaration(*declarer),
                )
            });
            let named = item
                .read
                .map(|read| (Place::Read(read.clone()), item.content));
            through.chain(named)
        })
    }

    pub fn wanted(&self) -> &Arc<[Wanted]> {
        &self.wanted
    }

    /// Moves the children the request declared to `children`, those of the
    /// run that made it, which the request was served in agreement with.
    pub fn record_children(&mut self, children: &mut DeclaredChildren) {
        children.extend(mem::take(&mut self.declared));
    }

    pub fn contents(&self) -> &[Content] {
        &self.contents
    }

    /// The level of the deepest substitution any answer depended on.
    pub fn dependence(&self) -> Dependence {
        self.dependence
            .iter()
            .copied()
            .max()
            .unwrap_or(Dependence::NONE)
    }

    /// The substitution of the view the reader opened, if these answer a
    /// read through it.
    pub fn through_view(&self) -> Option<&Substitution> {
        self.through_view.as_ref()
    }

    pub fn into_outcomes(self) -> Vec<Outcome<Erased>> {
        self.outcomes
    }

    /// What each item read gave, as a read through a view reports it:
    /// whether it depended on that view's own substitution.
    pub fn into_viewed(self) -> Vec<Viewed<Erased>> {
        let level = self.level;
        let viewed = |(outcome, dependence): (_, Dependence)| Viewed {
            outcome,
            depended: dependence.is_own(level),
        };
        self.outcomes
            .into_iter()
            .zip(self.dependence)
            .map(viewed)
            .collect()
    }
}

impl Reading {
    /// A read by a reader of `state`, answered in its index.
    pub fn new(wanted: Arc<[Wanted]>, state: StateId) -> Self {
        Self {
            wanted,
            slots: Vec::new(),
            state,
            through_view: None,
            declared: DeclaredChildren::default(),
            to_declare: Vec::new(),
        }
    }

    /// A read through `view`, which the reader opened supposing
    /// `substitution`, answered in its index.
    pub fn through(wanted: Arc<[Wanted]>, view: StateId, substitution: Substitution) -> Self {
        Self {
            through_view: Some(substitution),
            ..Self::new(wanted, view)
        }
    }

    pub fn state(&self) -> StateId {
        self.state
    }

    /// A read that checks one member of a record of what a view-opener's
    /// trials rested on, in the view `state` that checks it.
    pub fn check(state: StateId) -> Self {
        Self::new(Arc::new([]), state)
    }

    /// Settles the next item: it read `read`, reached through the declarers
    /// `through`, as `outcome` of `content`, which depended on
    /// substitutions as deep as `dependence`.
    pub fn settled(
        &mut self,
        outcome: Outcome<Erased>,
        content: Content,
        dependence: Dependence,
        read: Option<Read>,
        through: Vec<PathId>,
    ) {
        self.slots.push(Slot {
            answer: Answer::Settled(outcome, content, dependence),
            read,
            through,
        });
    }

    /// The next item awaits the node at `node`, reached through the
    /// declarers `through`.
    pub fn awaits(&mut self, node: PathId, through: Vec<PathId>) {
        self.slots.push(Slot {
            answer: Answer::Awaits(node),
            read: Some(Read::Node(node)),
            through,
        });
    }

    /// Notes that the request declares the child `declaration` at `step`,
    /// unless it declared a different one there.
    pub fn declare(&mut self, step: &Step, declaration: &Arc<Declaration>) -> Result<(), Conflict> {
        self.declared.declare(step, declaration)
    }

    /// Awaits the child at `node`, which is to be declared `declaration`.
    pub fn awaits_child(&mut self, node: PathId, declaration: Arc<Declaration>) {
        self.awaits(node, Vec::new());
        self.to_declare.push((node, declaration));
    }

    /// The children still to be declared, which are taken.
    pub fn take_to_declare(&mut self) -> Vec<(PathId, Arc<Declaration>)> {
        mem::take(&mut self.to_declare)
    }

    /// The nodes whose answers the reading still awaits, each once.
    pub fn awaited(&self) -> BTreeSet<PathId> {
        self.slots
            .iter()
            .filter_map(|slot| match slot.answer {
                Answer::Awaits(node) => Some(node),
                Answer::Settled(..) => None,
            })
            .collect()
    }

    /// The answers, one per item in order, once every node the reading
    /// awaits is answered in `index`, its state's.
    pub fn reply(self, index: &Index) -> Answers {
        let (mut outcomes, mut contents, mut dependence) = (Vec::new(), Vec::new(), Vec::new());
        let mut reads = Vec::new();
        for slot in self.slots {
            reads.push((slot.read, slot.through));
            let (outcome, content, level) = match slot.answer {
                Answer::Settled(outcome, content, level) => (outcome, content, level),
                Answer::Awaits(node) => {
                    let entry = index
                        .entry(node)
                        .expect("a reading is answered once every node it awaits is");
                    (entry.outcome.clone(), entry.content, entry.dependence)
                }
            };
            outcomes.push(outcome);
            contents.push(content);
            dependence.push(level);
        }
        Answers {
            wanted: self.wanted,
            outcomes,
            contents,
            dependence,
            level: index.level(),
            reads,
            declared: self.declared,
            through_view: self.through_view,
        }
    }
}
