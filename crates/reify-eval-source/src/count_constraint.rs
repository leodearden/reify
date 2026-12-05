//! Which constraint gives a list collection's count (decision D13 item 2):
//! `xs.count == n` or `self.xs.count == n`, the count on either side, where
//! `xs` is a list collection of the definition. Such a constraint gives no
//! verdict: `n` is the value of the collection's count cell.

use reify_ast::{Expr, ExprKind};

/// The collection `expr` gives the count of, and the expression that is its
/// count, when `expr` is a count constraint of one of `lists`. The left side
/// is tried first, as the existing compile does.
pub(crate) fn counted<'e>(expr: &'e Expr, lists: &[&str]) -> Option<(&'e str, &'e Expr)> {
    let ExprKind::BinOp { op, left, right } = &expr.kind else {
        return None;
    };
    if op != "==" {
        return None;
    }
    count_of(left, lists)
        .map(|collection| (collection, &**right))
        .or_else(|| count_of(right, lists).map(|collection| (collection, &**left)))
}

/// The list collection `expr` reads the count of: `xs.count` or
/// `self.xs.count`.
fn count_of<'e>(expr: &'e Expr, lists: &[&str]) -> Option<&'e str> {
    let ExprKind::MemberAccess { object, member } = &expr.kind else {
        return None;
    };
    if member != "count" {
        return None;
    }
    let collection = match &object.kind {
        ExprKind::Ident(name) => name,
        ExprKind::MemberAccess { object, member } if matches!(&object.kind, ExprKind::Ident(root) if root == "self") => {
            member
        }
        _ => return None,
    };
    lists
        .contains(&collection.as_str())
        .then_some(collection.as_str())
}
