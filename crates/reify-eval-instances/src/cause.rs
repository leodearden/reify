//! Why a result is undefined (PRD 5.4): its root cause, and the class of
//! that cause. A cause's refs are the core refs the node read, relative to
//! its own bindings, so a cause holds no path and is equal at every place.
//!
//! The constructors are the one home of the class rule (design D13 item
//! 12): a root's parameter with no value and a literal `undef` are
//! partial; an operation that had no value, and a parameter with no value
//! below a root, are other; a read of undefined things is partial when
//! every one of them is, so one "other" makes it other.

use reify_eval_core::Ref;

/// The class of an undefined result's cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Every root cause is a root's parameter with no value or a literal
    /// `undef`: the design is partial.
    Partial,
    Other,
}

/// The root cause a node knows from its own declaration, or the refs it
/// read that were undefined or not there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Cause {
    NoValueGiven,
    LiteralUndef,
    OperationHadNoValue,
    Read(Vec<Ref>),
}

/// An undefined result's cause and class.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Undefined {
    cause: Cause,
    class: Class,
}

impl Undefined {
    /// No value was given: partial at a root, other below one.
    pub(crate) fn no_value_given(at_root: bool) -> Self {
        Self {
            cause: Cause::NoValueGiven,
            class: if at_root {
                Class::Partial
            } else {
                Class::Other
            },
        }
    }

    /// The source is the literal `undef`.
    pub(crate) fn literal() -> Self {
        Self {
            cause: Cause::LiteralUndef,
            class: Class::Partial,
        }
    }

    /// An operation had no value.
    pub(crate) fn operation() -> Self {
        Self {
            cause: Cause::OperationHadNoValue,
            class: Class::Other,
        }
    }

    /// The refs of `reads` were undefined, each of its class; none where
    /// nothing read was.
    pub(crate) fn read(reads: Vec<(Ref, Class)>) -> Option<Self> {
        if reads.is_empty() {
            return None;
        }
        let class = if reads.iter().all(|(_, class)| *class == Class::Partial) {
            Class::Partial
        } else {
            Class::Other
        };
        Some(Self {
            cause: Cause::Read(reads.into_iter().map(|(at, _)| at).collect()),
            class,
        })
    }

    pub(crate) fn cause(&self) -> &Cause {
        &self.cause
    }

    pub(crate) fn class(&self) -> Class {
        self.class
    }
}

#[cfg(test)]
mod tests {
    use reify_eval_core::Ref;

    use super::{Cause, Class, Undefined};

    #[test]
    fn a_read_is_partial_only_when_every_undefined_read_is() {
        let partial = (Ref::binding("a"), Class::Partial);
        let other = (Ref::binding("b"), Class::Other);
        assert_eq!(
            Undefined::read(vec![partial.clone()]).map(|u| u.class()),
            Some(Class::Partial)
        );
        let mixed = Undefined::read(vec![partial, other]).expect("two reads were undefined");
        assert_eq!(mixed.class(), Class::Other);
        assert_eq!(
            *mixed.cause(),
            Cause::Read(vec![Ref::binding("a"), Ref::binding("b")])
        );
        assert_eq!(Undefined::read(Vec::new()), None);
    }

    #[test]
    fn no_value_given_is_partial_at_a_root_alone() {
        assert_eq!(Undefined::no_value_given(true).class(), Class::Partial);
        assert_eq!(Undefined::no_value_given(false).class(), Class::Other);
        assert_eq!(Undefined::literal().class(), Class::Partial);
        assert_eq!(Undefined::operation().class(), Class::Other);
    }
}
