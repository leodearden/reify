//! The single geometry-position **acceptance authority** (task #5425, PRD
//! `docs/prds/v0_6/uniform-member-access.md` task β, §5 C2).
//!
//! A geometry position — a boolean operand, or a geometry slot of any other
//! geometry op — accepts an operand iff its static type is `Geometry`, then
//! classifies HOW it lowers. [`classify_geometry_operand`] answers both from
//! the operand alone. The two consumers (`geometry_boolean.rs` and the slot
//! loop of `geometry.rs::compile_geometry_call_inner`) keep their own lowering
//! policy and report typed rejections through [`not_geometry_diagnostic`] /
//! [`unsupported_diagnostic`], so the wording lives here once.
//!
//! Classification is purely static and emits nothing (like `member_path`'s
//! C1-i): consumers own reporting, so no diagnostic is emitted twice.

use std::collections::HashMap;

use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan, Type};
use reify_ir::CompiledFunction;

use crate::expr::compile_expr;
use crate::member_path::{self, MemberPathError, Receiver, Resolved, TerminalKind};
use crate::scope::CompilationScope;
use crate::types::{GeomRef, InstanceMemberRef};
use crate::units::is_geometry_function;

/// How an operand in a geometry position is accepted, and how it lowers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GeometryOperand {
    /// A call to a builtin geometry constructor or combinator.
    Constructed,
    /// A geometry-typed `if` / `match`.
    ControlFlow,
    /// A bare identifier naming a geometry let/param or a sibling realization.
    GeometryLet { name: String },
    /// A sub's realized geometry member (`self.<sub>.<m>` ≡ `<sub>.<m>`).
    SubMember(GeomRef),
    /// A geometry member of a `let`-constructed structure instance.
    InstanceMember(InstanceMemberRef),
    /// `Geometry`-typed, but no geometry-position lowering exists yet.
    Unsupported(UnsupportedOperand),
    /// Statically not `Geometry`.
    NotGeometry(Type),
    /// Not statically decidable here: the consumer keeps its pre-#5425 path.
    Deferred(DeferredOperand),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UnsupportedOperand {
    /// A geometry member reached through more than one sub hop (`m.c.body`).
    NestedSubMember {
        sub_path: Vec<String>,
        member: String,
    },
    /// A call to a user function whose declared result is `Geometry`.
    GeometryFunctionCall { name: String },
    /// A `Geometry`-typed value with no realization behind it.
    GeometryValue,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DeferredOperand {
    /// A realized geometry member of a COLLECTION sub — the specific
    /// per-instance deferral diagnostic (task 3512) is its reporter.
    CollectionSubMember { sub: String, member: String },
    /// The member path names an unknown or `priv` member. Every geometry
    /// operand is also compiled at value level (the enclosing member's value
    /// cell, and the slot loop's argument pass), which reports this with its
    /// C1-iii attribution — so a consumer that reported it too would
    /// duplicate it.
    MemberPathRejected(MemberPathError),
    /// The operand's static type is poisoned (`Type::Error`): whatever
    /// poisoned it (an unresolved name, a failed sub-expression) reported the
    /// defect, so a consumer adds nothing on top (anti-cascade).
    Poisoned,
    /// No static verdict (unknown callee, forward-declared or trait receiver,
    /// `IndexAccess` root, an untypable `self.`-rooted path, …).
    Legacy,
}

impl GeometryOperand {
    /// Whether the operand is statically `Geometry` (accepted, lowerable or
    /// not).
    fn is_geometry_typed(&self) -> bool {
        match self {
            GeometryOperand::Constructed
            | GeometryOperand::ControlFlow
            | GeometryOperand::GeometryLet { .. }
            | GeometryOperand::SubMember(_)
            | GeometryOperand::InstanceMember(_)
            | GeometryOperand::Unsupported(_) => true,
            GeometryOperand::NotGeometry(_) | GeometryOperand::Deferred(_) => false,
        }
    }

    /// Whether nothing is statically known about the operand, so no reporter
    /// owns it: only [`DeferredOperand::Legacy`].
    ///
    /// The reporting rule for a consumer whose lowering came back `None` with
    /// nothing reported: it may report the operand in the untyped form
    /// ([`untyped_not_geometry_diagnostic`]) only when this holds. Every other
    /// class that reaches lowering has its own reporter (a nested consumer,
    /// the declaring let, the value-level compile for
    /// [`DeferredOperand::MemberPathRejected`], or the poisoner for
    /// [`DeferredOperand::Poisoned`]), which may stay silent on purpose; an
    /// untyped rejection on top would call a Geometry operand non-Geometry, or
    /// repeat a defect already reported.
    pub(crate) fn has_no_static_verdict(&self) -> bool {
        matches!(self, GeometryOperand::Deferred(DeferredOperand::Legacy))
    }
}

/// Classify `arg` as an operand of a geometry position.
///
/// Pure: no diagnostic sink. `geometry_lets` is the consumer's
/// geometry-let/param initializer table.
pub(crate) fn classify_geometry_operand(
    arg: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    geometry_lets: &HashMap<&str, &reify_ast::Expr>,
) -> GeometryOperand {
    let operand = Classifier {
        scope,
        enum_defs,
        functions,
        geometry_lets,
    }
    .classify(arg);
    #[cfg(test)]
    tests::observe(arg.span, &operand);
    operand
}

struct Classifier<'c, 's> {
    scope: &'c CompilationScope<'s>,
    enum_defs: &'c [reify_ir::EnumDef],
    functions: &'c [CompiledFunction],
    geometry_lets: &'c HashMap<&'c str, &'c reify_ast::Expr>,
}

impl Classifier<'_, '_> {
    fn classify(&self, arg: &reify_ast::Expr) -> GeometryOperand {
        match &arg.kind {
            reify_ast::ExprKind::FunctionCall { name, .. } => self.classify_call(name, arg),
            reify_ast::ExprKind::Ident(name) => {
                if self.geometry_lets.contains_key(name.as_str())
                    || self
                        .scope
                        .geometry_realization_names
                        .contains(name.as_str())
                {
                    GeometryOperand::GeometryLet { name: name.clone() }
                } else {
                    // TODO(#5997): a name bound to an unresolved call reads the
                    // call's first-argument type guess here, not Type::Error.
                    by_static_type(self.static_type(arg))
                }
            }
            reify_ast::ExprKind::MemberAccess { .. } => self.classify_member_access(arg),
            reify_ast::ExprKind::Conditional {
                then_branch,
                else_branch,
                ..
            } => self.classify_control_flow(arg, [then_branch.as_ref(), else_branch.as_ref()]),
            reify_ast::ExprKind::Match { arms, .. } => {
                self.classify_control_flow(arg, arms.iter().map(|a| &a.body))
            }
            // The expression compiler types a geometry call as a dimensionless
            // placeholder, so a list of geometry must be typed here.
            reify_ast::ExprKind::ListLiteral(elements)
                if elements
                    .iter()
                    .any(|e| self.classify(e).is_geometry_typed()) =>
            {
                GeometryOperand::NotGeometry(Type::List(Box::new(Type::Geometry)))
            }
            _ => by_static_type(self.static_type(arg)),
        }
    }

    fn classify_call(&self, name: &str, call: &reify_ast::Expr) -> GeometryOperand {
        let user_fn = self.functions.iter().any(|f| f.name == name);
        if is_geometry_function(name) && !user_fn {
            return GeometryOperand::Constructed;
        }
        if user_fn {
            return match self.static_type(call) {
                Type::Geometry => GeometryOperand::Unsupported(
                    // TODO(#5428): lower calls to Geometry-returning user functions.
                    UnsupportedOperand::GeometryFunctionCall {
                        name: name.to_string(),
                    },
                ),
                ty => by_static_type(ty),
            };
        }
        if crate::is_known_builtin(name) {
            // A Geometry-typed non-constructor builtin keeps the wildcard
            // `unsupported geometry function` path as its reporter.
            return match self.static_type(call) {
                Type::Geometry => GeometryOperand::Deferred(DeferredOperand::Legacy),
                ty => by_static_type(ty),
            };
        }
        // An unknown callee: the wildcard is its reporter.
        GeometryOperand::Deferred(DeferredOperand::Legacy)
    }

    fn classify_control_flow<'e>(
        &self,
        arg: &reify_ast::Expr,
        bodies: impl IntoIterator<Item = &'e reify_ast::Expr>,
    ) -> GeometryOperand {
        if bodies
            .into_iter()
            .any(|body| self.classify(body).is_geometry_typed())
        {
            GeometryOperand::ControlFlow
        } else {
            by_static_type(self.static_type(arg))
        }
    }

    fn classify_member_access(&self, arg: &reify_ast::Expr) -> GeometryOperand {
        match member_path::resolve_member_path(arg, self.scope) {
            Ok(resolved) => self.classify_resolved(resolved),
            Err(
                rejected @ (MemberPathError::PrivateMember { .. }
                | MemberPathError::UnknownMember { .. }),
            ) => GeometryOperand::Deferred(DeferredOperand::MemberPathRejected(rejected)),
            Err(MemberPathError::Indeterminate(_) | MemberPathError::NotAMemberPath) => {
                self.classify_unresolved_member_access(arg)
            }
        }
    }

    fn classify_resolved(&self, resolved: Resolved) -> GeometryOperand {
        match (resolved.terminal, resolved.receiver) {
            (TerminalKind::Realization { structure, name }, Receiver::Value(instance_path)) => {
                GeometryOperand::InstanceMember(InstanceMemberRef {
                    instance_path,
                    structure,
                    member: name,
                })
            }
            (TerminalKind::Realization { name, .. }, Receiver::ScopedSub(sub_path)) => {
                self.scoped_sub_member(sub_path, name)
            }
            // `resolve_member_path` types a terminal `Realization` iff it is
            // Geometry, so everything else is a non-Geometry verdict.
            (
                TerminalKind::ValueCell(_)
                | TerminalKind::InstanceField { .. }
                | TerminalKind::Synthesized(_),
                _,
            ) => by_static_type(resolved.ty),
        }
    }

    /// A geometry member read through `self` / sub hops only.
    fn scoped_sub_member(&self, sub_path: Vec<String>, member: String) -> GeometryOperand {
        let scope = self.scope;
        match sub_path.as_slice() {
            [] if scope.geometry_realization_names.contains(&member) => {
                GeometryOperand::SubMember(GeomRef::Sub(member))
            }
            [] => GeometryOperand::Unsupported(UnsupportedOperand::GeometryValue),
            [sub] => {
                let realized = scope
                    .sub_realization_names
                    .get(sub)
                    .is_some_and(|names| names.contains(&member));
                match (realized, scope.collection_sub_names.contains(sub)) {
                    (true, true) => {
                        GeometryOperand::Deferred(DeferredOperand::CollectionSubMember {
                            sub: sub.clone(),
                            member,
                        })
                    }
                    (true, false) => {
                        GeometryOperand::SubMember(GeomRef::Sub(format!("{sub}.{member}")))
                    }
                    (false, _) => GeometryOperand::Unsupported(UnsupportedOperand::GeometryValue),
                }
            }
            // TODO(#5427): nested sub-scope elaboration gives these a lowering.
            _ => GeometryOperand::Unsupported(UnsupportedOperand::NestedSubMember {
                sub_path,
                member,
            }),
        }
    }

    /// A member path the resolver could not type. The entity being compiled
    /// is not in its own template registry, so every `self.`-rooted path lands
    /// here; only the legacy `self.<sub>.<member>` shape is classified, and
    /// everything else is deferred rather than typed from the expression
    /// compiler's permissive dimensionless read-back.
    fn classify_unresolved_member_access(&self, arg: &reify_ast::Expr) -> GeometryOperand {
        // TODO(#5430): make self-rooted paths resolvable and retire these legacy predicates.
        let Some((sub, member)) = match_self_sub_member(arg) else {
            return GeometryOperand::Deferred(DeferredOperand::Legacy);
        };
        if let Some(sub_ref) = try_resolve_cross_sub_geom_ref(arg, self.scope) {
            return GeometryOperand::SubMember(sub_ref);
        }
        let realized = self
            .scope
            .sub_realization_names
            .get(sub)
            .is_some_and(|names| names.contains(member));
        if realized && self.scope.collection_sub_names.contains(sub) {
            return GeometryOperand::Deferred(DeferredOperand::CollectionSubMember {
                sub: sub.to_string(),
                member: member.to_string(),
            });
        }
        by_static_type(self.static_type(arg))
    }

    /// The operand's static type from the expression compiler. The scope is
    /// immutable and the diagnostics are discarded, so this is side-effect
    /// free; whoever compiles the operand for real reports them.
    fn static_type(&self, arg: &reify_ast::Expr) -> Type {
        compile_expr(
            arg,
            self.scope,
            self.enum_defs,
            self.functions,
            &mut Vec::new(),
        )
        .result_type
    }
}

/// Classify by a static type that has no geometry-position lowering of its
/// own.
fn by_static_type(ty: Type) -> GeometryOperand {
    match ty {
        Type::Geometry => GeometryOperand::Unsupported(UnsupportedOperand::GeometryValue),
        Type::Error => GeometryOperand::Deferred(DeferredOperand::Poisoned),
        // A trait object or a type parameter says nothing about whether the
        // runtime value is geometry: never claim a type.
        Type::TraitObject(_) | Type::TypeParam(_) => {
            GeometryOperand::Deferred(DeferredOperand::Legacy)
        }
        ty => GeometryOperand::NotGeometry(ty),
    }
}

// ─────────── legacy `self.<sub>.<member>` predicates ───────────

/// Match the two-level `self.<sub>.<member>` MemberAccess AST shape.
///
/// Returns `Some((sub_name, member))` when `expr` is exactly
/// `MemberAccess { object: MemberAccess { object: Ident("self"), member: sub }, member }`;
/// `None` for any other shape (bare ident, one-level member access, indexed
/// access, etc.). Callers apply their own filters on top: the
/// `collection_sub_names` check in [`try_resolve_cross_sub_geom_ref`], and
/// the classifier's collection-sub deferral.
fn match_self_sub_member(expr: &reify_ast::Expr) -> Option<(&str, &str)> {
    if let reify_ast::ExprKind::MemberAccess { object, member } = &expr.kind
        && let reify_ast::ExprKind::MemberAccess {
            object: inner_obj,
            member: sub_name,
        } = &object.kind
        && let reify_ast::ExprKind::Ident(self_name) = &inner_obj.kind
        && self_name == "self"
    {
        Some((sub_name.as_str(), member.as_str()))
    } else {
        None
    }
}

/// Recognise the cross-sub geometry pattern `self.<sub>.<member>` where
/// `<sub>` is a non-collection sub of the current entity AND `<member>` is a
/// geometry realisation on the sub's child template (per
/// `scope.sub_realization_names[sub].contains(member)`).
///
/// On a match, returns `Some(GeomRef::Sub(format!("{}.{}", sub, member)))`.
/// The compound key `"<sub>.<member>"` is the eval-side handshake: the engine
/// populates `named_steps["<sub>.<member>"]` with the child template's named
/// realisation handle before processing the parent's ops (see
/// `engine_build.rs` cross-template threading, task 3441). Returns `None` for
/// every other shape.
///
/// Collection-sub accesses (e.g. `bolts[0].body`, `self.bolts.body`) are
/// **not** recognised here; collection-sub geometry composition is deferred
/// past v0.1 because per-instance handles would require per-element realisation.
/// The parallel value-level diagnostic continues to fire in `expr.rs` at the
/// two collection-sub call sites.
pub(crate) fn try_resolve_cross_sub_geom_ref(
    expr: &reify_ast::Expr,
    scope: &CompilationScope<'_>,
) -> Option<GeomRef> {
    if let Some((sub_name, member)) = match_self_sub_member(expr)
        && !scope.collection_sub_names.contains(sub_name)
    {
        // Single source of truth shared with
        // `expr.rs::try_resolve_cross_sub_geometry_value_ref` (task 3455) — the
        // value-ref / GeomRef::Sub handshake stays in lockstep by construction.
        if scope.sub_member_is_cross_sub_geometry_or_forward_declared(sub_name, member) {
            return Some(GeomRef::Sub(format!("{}.{}", sub_name, member)));
        }
    }
    None
}

// ─────────────────────────── rendering ───────────────────────────

/// The geometry position a rejected operand occupies.
pub(crate) struct GeometrySlot<'s> {
    pub(crate) op: &'s str,
    /// 1-based argument position.
    pub(crate) position: usize,
    /// An individually meaningful slot's role (see `geometry_slot_role`).
    pub(crate) role: Option<&'s str>,
    /// The operand's span.
    pub(crate) span: SourceSpan,
}

impl GeometrySlot<'_> {
    fn describe(&self) -> String {
        match self.role {
            Some(role) => format!("{}() {role} (argument {})", self.op, self.position),
            None => format!("{}() argument {}", self.op, self.position),
        }
    }
}

/// An operand whose static type `found` is not Geometry. A
/// structure-instance operand lists that structure's Geometry members as
/// `candidates`.
pub(crate) fn not_geometry_diagnostic(
    slot: &GeometrySlot<'_>,
    found: &Type,
    scope: &CompilationScope,
) -> Diagnostic {
    not_a_geometry_expression(
        slot,
        &format!(", found {found}"),
        DiagnosticCode::GeometryOperandNotGeometry,
    )
    .with_candidates(geometry_member_names(found, scope))
}

/// An operand that did not lower as geometry and whose type is not
/// statically known. When a consumer may report a failed lowering this way:
/// [`GeometryOperand::has_no_static_verdict`].
pub(crate) fn untyped_not_geometry_diagnostic(slot: &GeometrySlot<'_>) -> Diagnostic {
    not_a_geometry_expression(slot, "", DiagnosticCode::GeometryOperandUntyped)
}

fn not_a_geometry_expression(
    slot: &GeometrySlot<'_>,
    found_suffix: &str,
    code: DiagnosticCode,
) -> Diagnostic {
    Diagnostic::error(format!(
        "{} must be a geometry expression{found_suffix}",
        slot.describe()
    ))
    .with_label(DiagnosticLabel::new(slot.span, "not a geometry expression"))
    .with_code(code)
}

/// A Geometry-typed operand with no geometry-position lowering yet.
pub(crate) fn unsupported_diagnostic(
    slot: &GeometrySlot<'_>,
    operand: &UnsupportedOperand,
) -> Diagnostic {
    let what = match operand {
        UnsupportedOperand::NestedSubMember { sub_path, member } => format!(
            "geometry member '{member}' of nested sub '{}'",
            sub_path.join(".")
        ),
        UnsupportedOperand::GeometryFunctionCall { name } => {
            format!("the Geometry returned by function '{name}'")
        }
        UnsupportedOperand::GeometryValue => {
            "a Geometry-typed value with no realization behind it".to_string()
        }
    };
    Diagnostic::error(format!(
        "{}: {what} cannot be used in a geometry position yet",
        slot.describe()
    ))
    .with_label(DiagnosticLabel::new(
        slot.span,
        "Geometry-typed, but not usable here yet",
    ))
    .with_code(DiagnosticCode::GeometryOperandUnsupported)
}

/// The externally visible Geometry-typed members of a structure instance's
/// type, in declaration order; empty for any other type.
fn geometry_member_names(ty: &Type, scope: &CompilationScope) -> Vec<String> {
    let Type::StructureRef(structure) = ty else {
        return Vec::new();
    };
    let Some(template) = scope
        .template_registry
        .and_then(|registry| registry.get(structure.as_str()))
    else {
        return Vec::new();
    };
    let declared = template
        .value_cells
        .iter()
        .map(|vc| vc.id.member.as_str())
        .chain(
            template
                .realizations
                .iter()
                .filter(|r| !r.is_query_only && r.list_binding.is_none())
                .filter_map(|r| r.name.as_deref()),
        );
    let mut names: Vec<String> = Vec::new();
    for name in declared {
        // Visibility and type come from the member-shape authority, not a
        // re-matched container scan.
        let is_visible_geometry = member_path::resolve_hop(ty, name, scope)
            .is_ok_and(|hop| hop.next_type == Type::Geometry);
        if is_visible_geometry && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CompiledGeometryOp;
    use reify_core::Severity;
    use std::cell::RefCell;
    use strum::IntoEnumIterator;

    /// One class per leaf of [`GeometryOperand`]. [`class_of`] matches without
    /// a wildcard and [`representative`] is exhaustive, so a new operand shape
    /// cannot be added without a representative in the coverage check below.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumIter)]
    enum GeometryOperandClass {
        Constructed,
        ControlFlow,
        GeometryLet,
        SubMember,
        InstanceMember,
        NestedSubMember,
        GeometryFunctionCall,
        GeometryValue,
        NotGeometry,
        CollectionSubMember,
        MemberPathRejected,
        Poisoned,
        Legacy,
    }

    fn class_of(operand: &GeometryOperand) -> GeometryOperandClass {
        use GeometryOperandClass as C;
        match operand {
            GeometryOperand::Constructed => C::Constructed,
            GeometryOperand::ControlFlow => C::ControlFlow,
            GeometryOperand::GeometryLet { .. } => C::GeometryLet,
            GeometryOperand::SubMember(_) => C::SubMember,
            GeometryOperand::InstanceMember(_) => C::InstanceMember,
            GeometryOperand::Unsupported(UnsupportedOperand::NestedSubMember { .. }) => {
                C::NestedSubMember
            }
            GeometryOperand::Unsupported(UnsupportedOperand::GeometryFunctionCall { .. }) => {
                C::GeometryFunctionCall
            }
            GeometryOperand::Unsupported(UnsupportedOperand::GeometryValue) => C::GeometryValue,
            GeometryOperand::NotGeometry(_) => C::NotGeometry,
            GeometryOperand::Deferred(DeferredOperand::CollectionSubMember { .. }) => {
                C::CollectionSubMember
            }
            GeometryOperand::Deferred(DeferredOperand::MemberPathRejected(_)) => {
                C::MemberPathRejected
            }
            GeometryOperand::Deferred(DeferredOperand::Poisoned) => C::Poisoned,
            GeometryOperand::Deferred(DeferredOperand::Legacy) => C::Legacy,
        }
    }

    thread_local! {
        /// Every consumer-level classification on this thread, by operand span.
        static OBSERVED: RefCell<Vec<(SourceSpan, GeometryOperandClass)>> =
            const { RefCell::new(Vec::new()) };
    }

    pub(super) fn observe(span: SourceSpan, operand: &GeometryOperand) {
        OBSERVED.with(|observed| observed.borrow_mut().push((span, class_of(operand))));
    }

    /// The outcome a consumer must produce for an operand.
    #[derive(Debug)]
    enum Expected {
        /// No Error; the operand lowers to exactly this reference.
        Lowered(GeomRef),
        /// No Error; the operand's ops are inlined ahead of the consumer op.
        InlineOps,
        /// An Error carrying this code.
        Coded(DiagnosticCode),
        /// The untyped rejection, `GeometryOperandUntyped`.
        LegacyGeneric,
        /// An Error from a reporter that predates codes, by message fragment.
        LegacyReporter(&'static str),
    }

    struct Representative {
        operand: &'static str,
        /// In `difference(plate, <operand>)`.
        at_boolean: Expected,
        /// In `translate(<operand>, 0mm, 0mm, 0mm)`.
        at_slot: Expected,
    }

    impl Representative {
        /// In `difference(plate, difference(plate, <operand>))`: the inner
        /// `difference` is inlined, so an accepted operand's lowering is
        /// `InlineOps`, and an error has the same reporter as at the boolean.
        fn nested_in_a_boolean(&self) -> Expected {
            match &self.at_boolean {
                Expected::Lowered(_) | Expected::InlineOps => Expected::InlineOps,
                Expected::Coded(code) => Expected::Coded(*code),
                Expected::LegacyGeneric => Expected::LegacyGeneric,
                Expected::LegacyReporter(fragment) => Expected::LegacyReporter(fragment),
            }
        }
    }

    fn representative(class: GeometryOperandClass) -> Representative {
        use Expected::*;
        use GeometryOperandClass as C;
        let both = |operand, expected: fn() -> Expected| Representative {
            operand,
            at_boolean: expected(),
            at_slot: expected(),
        };
        match class {
            C::Constructed => both("box(1mm, 1mm, 1mm)", || InlineOps),
            C::ControlFlow => both(
                "if c.d > 1mm then box(1mm, 1mm, 1mm) else box(2mm, 2mm, 2mm)",
                || InlineOps,
            ),
            // Inlined in boolean position (esc-5385-3); a sibling realization
            // reference in a slot (task #4668).
            C::GeometryLet => Representative {
                operand: "plate",
                at_boolean: InlineOps,
                at_slot: Lowered(GeomRef::Sub("plate".to_string())),
            },
            C::SubMember => both("s.body", || Lowered(GeomRef::Sub("s.body".to_string()))),
            C::InstanceMember => both("c.body", || {
                Lowered(GeomRef::InstanceMember(InstanceMemberRef {
                    instance_path: vec!["c".to_string()],
                    structure: "Cutter".to_string(),
                    member: "body".to_string(),
                }))
            }),
            C::NestedSubMember => both("m.c.body", || {
                Coded(DiagnosticCode::GeometryOperandUnsupported)
            }),
            C::GeometryFunctionCall => both("cutter_fn(3mm)", || {
                Coded(DiagnosticCode::GeometryOperandUnsupported)
            }),
            C::GeometryValue => both("g", || Coded(DiagnosticCode::GeometryOperandUnsupported)),
            C::NotGeometry => both("c.half_d", || {
                Coded(DiagnosticCode::GeometryOperandNotGeometry)
            }),
            // Task 3512's deferral in boolean position; the value-level
            // collection-sub reporter in a slot.
            C::CollectionSubMember => Representative {
                operand: "self.bolts.body",
                at_boolean: LegacyReporter(
                    "cross-sub access to geometry-typed member 'body' on sub 'bolts'",
                ),
                at_slot: LegacyReporter("member 'body' of collection sub 'bolts'"),
            },
            C::MemberPathRejected => {
                both("c.nope", || Coded(DiagnosticCode::StructureMemberNotFound))
            }
            C::Poisoned => both("nope_ident", || Coded(DiagnosticCode::UnresolvedName)),
            // The value-level compile accepts `self.plate`, so the consumer's
            // untyped rejection is its only reporter.
            C::Legacy => both("self.plate", || LegacyGeneric),
        }
    }

    const FIXTURE_PRELUDE: &str = r#"
structure def Inner { let body = box(1mm, 1mm, 1mm) }
structure def Cutter {
    param d: Length = 3mm
    priv sub hidden = Inner()
    let body = cylinder(d / 2, 10mm)
    let half_d = d / 2
}
structure def Mid { sub c = Cutter() }
structure def Bolt { let body = box(1mm, 1mm, 1mm) }
fn cutter_fn(d: Length) -> Geometry { cylinder(d, 1mm) }
"#;

    fn fixture(consumer: &str) -> String {
        format!(
            "{FIXTURE_PRELUDE}
structure def Test {{
    let c = Cutter(d: 3.4mm)
    sub s = Cutter()
    sub m = Mid()
    sub bolts : List<Bolt>
    let g = c.body
    let plate = box(20mm, 20mm, 5mm)
    let consumer = {consumer}
}}
"
        )
    }

    /// The `GeomRef::Step` inputs of `op`.
    fn step_inputs(op: &CompiledGeometryOp) -> Vec<usize> {
        let refs: Vec<&GeomRef> = match op {
            CompiledGeometryOp::Boolean { left, right, .. } => vec![left, right],
            CompiledGeometryOp::Modify { target, .. }
            | CompiledGeometryOp::Transform { target, .. }
            | CompiledGeometryOp::Pattern { target, .. } => vec![target],
            CompiledGeometryOp::Sweep { profiles, .. } => profiles.iter().collect(),
            CompiledGeometryOp::Isosurface { grid, .. } => vec![grid],
            CompiledGeometryOp::Primitive { .. }
            | CompiledGeometryOp::Curve { .. }
            | CompiledGeometryOp::Profile { .. }
            | CompiledGeometryOp::Surface { .. } => vec![],
        };
        refs.into_iter()
            .filter_map(|r| match r {
                GeomRef::Step(i) => Some(*i),
                GeomRef::Sub(_) | GeomRef::InstanceMember(_) => None,
            })
            .collect()
    }

    /// The consumer op's operand reference: `difference`'s right, or
    /// `translate`'s target.
    fn operand_ref(op: &CompiledGeometryOp) -> Option<&GeomRef> {
        match op {
            CompiledGeometryOp::Boolean { right, .. } => Some(right),
            CompiledGeometryOp::Transform { target, .. } => Some(target),
            _ => None,
        }
    }

    /// Compile `operand` at one consumer and check `expected` plus the
    /// never-silent invariant. Returns a failure description.
    fn check_site(
        class: GeometryOperandClass,
        operand: &str,
        consumer: &str,
        expected: &Expected,
    ) -> Result<(), String> {
        let source = fixture(&consumer.replace("{X}", operand));
        let start = source
            .rfind(operand)
            .expect("operand occurs in the fixture");
        let operand_span = SourceSpan::new(start as u32, (start + operand.len()) as u32);
        OBSERVED.with(|observed| observed.borrow_mut().clear());
        let module = crate::compile(&reify_syntax::parse(
            &source,
            reify_core::ModulePath::single("operand_class_coverage"),
        ));
        let at = |what: String| format!("{class:?} `{operand}` in `{consumer}`: {what}");

        let classes: Vec<GeometryOperandClass> = OBSERVED.with(|observed| {
            observed
                .borrow()
                .iter()
                .filter(|(span, _)| *span == operand_span)
                .map(|(_, class)| *class)
                .collect()
        });
        if classes.is_empty() || classes.iter().any(|c| *c != class) {
            return Err(at(format!("classified as {classes:?}")));
        }

        let errors: Vec<&Diagnostic> = module
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        let error_messages = || errors.iter().map(|d| &d.message).collect::<Vec<_>>();
        let ops: &[CompiledGeometryOp] = module
            .templates
            .iter()
            .find(|t| t.name == "Test")
            .and_then(|t| {
                t.realizations
                    .iter()
                    .find(|r| r.name.as_deref() == Some("consumer"))
            })
            .map_or(&[], |r| r.operations.as_slice());

        // Never silent: every Step input names an earlier op unless an Error
        // was reported.
        let dangling = ops
            .iter()
            .enumerate()
            .any(|(i, op)| step_inputs(op).into_iter().any(|step| step >= i));
        if dangling && errors.is_empty() {
            return Err(at(format!("silent Step fallback in {ops:?}")));
        }

        // Never mislabelled: only an operand with no static verdict may be
        // rejected without a type, so no other class may draw that form.
        let untyped_rejection = errors
            .iter()
            .any(|d| d.code == Some(DiagnosticCode::GeometryOperandUntyped));
        if untyped_rejection && class != GeometryOperandClass::Legacy {
            return Err(at(format!(
                "untyped not-geometry rejection; errors {:?}",
                error_messages()
            )));
        }

        let consumer_operand = ops.last().and_then(operand_ref);
        let ok = match expected {
            Expected::Lowered(want) => errors.is_empty() && consumer_operand == Some(want),
            Expected::InlineOps => {
                errors.is_empty()
                    && matches!(consumer_operand, Some(GeomRef::Step(i)) if *i + 1 < ops.len())
            }
            Expected::Coded(code) => errors.iter().any(|d| d.code == Some(*code)),
            Expected::LegacyGeneric => errors
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::GeometryOperandUntyped)),
            Expected::LegacyReporter(fragment) => {
                errors.iter().any(|d| d.message.contains(fragment))
            }
        };
        if ok {
            Ok(())
        } else {
            Err(at(format!(
                "expected {expected:?}; errors {:?}; operand ref {consumer_operand:?}",
                error_messages()
            )))
        }
    }

    /// Registry cross-check, class coverage (task #5425, PRD
    /// uniform-member-access C2): every operand class reaches BOTH consumers —
    /// a boolean operand and a slot — and has a non-generic, non-silent
    /// outcome at each, also when it sits inside a nested boolean operand.
    #[test]
    fn every_operand_class_has_a_non_silent_outcome_at_both_consumers() {
        let failures: Vec<String> = GeometryOperandClass::iter()
            .flat_map(|class| {
                let rep = representative(class);
                [
                    check_site(
                        class,
                        rep.operand,
                        "difference(plate, {X})",
                        &rep.at_boolean,
                    ),
                    check_site(
                        class,
                        rep.operand,
                        "translate({X}, 0mm, 0mm, 0mm)",
                        &rep.at_slot,
                    ),
                    check_site(
                        class,
                        rep.operand,
                        "difference(plate, difference(plate, {X}))",
                        &rep.nested_in_a_boolean(),
                    ),
                ]
            })
            .filter_map(Result::err)
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
