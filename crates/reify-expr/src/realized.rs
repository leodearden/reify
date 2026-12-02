//! The realized-world capability an evaluation context may carry.
//!
//! The evaluator is kernel-free: it cannot compute a value that depends on
//! realized geometry. When it meets one, it names the question with a
//! [`RealizedQueryKind`] and asks the [`RealizedQueries`] attached to its
//! context, which answers with a [`RealizedAnswer`].

use reify_ir::realized_query::RealizedQueryKind;
use reify_ir::{UndefCause, Value};

/// Answers the questions an evaluation asks about realized geometry.
///
/// `args` are the already-evaluated operands of the question, in order: for
/// [`RealizedQueryKind::FeatureDatum`], the one receiver value; for
/// [`RealizedQueryKind::SelectorGeometry`], the one selector value.
pub trait RealizedQueries {
    fn resolve(&self, kind: &RealizedQueryKind, args: &[Value]) -> RealizedAnswer;
}

/// What the realized world answers.
#[derive(Debug, Clone, PartialEq)]
pub enum RealizedAnswer {
    /// The value the question has.
    Value(Value),
    /// The geometry the question reads has not been realized yet.
    AwaitingRealization,
    /// The question has no value; `UndefCause` says why.
    Failed(UndefCause),
}
