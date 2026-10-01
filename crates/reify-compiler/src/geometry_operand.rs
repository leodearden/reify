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

use super::*;
use crate::member_path::{self, MemberPathError, Receiver, Resolved, TerminalKind};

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
    /// No static verdict (unknown callee, forward-declared or trait receiver,
    /// `IndexAccess` root, poisoned type, …).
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
    Classifier {
        scope,
        enum_defs,
        functions,
        geometry_lets,
    }
    .classify(arg)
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
        // A poisoned type, a trait object or a type parameter says nothing
        // about whether the runtime value is geometry: never claim a type.
        Type::Error | Type::TraitObject(_) | Type::TypeParam(_) => {
            GeometryOperand::Deferred(DeferredOperand::Legacy)
        }
        ty => GeometryOperand::NotGeometry(ty),
    }
}

// ─────────────────────────── rendering ───────────────────────────

/// The geometry position a rejected operand occupies.
pub(crate) struct GeometrySlot<'s> {
    pub(crate) op: &'s str,
    /// 1-based argument position.
    pub(crate) position: usize,
    /// The sweep family's slot role (`profile`, `path`, `guide`).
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

/// An operand that is not Geometry. `found` is its static type, or `None`
/// when the type is not statically known (the legacy untyped form). A
/// structure-instance operand lists that structure's Geometry members as
/// `candidates`.
pub(crate) fn not_geometry_diagnostic(
    slot: &GeometrySlot<'_>,
    found: Option<&Type>,
    scope: &CompilationScope,
) -> Diagnostic {
    let found_suffix = found.map(|ty| format!(", found {ty}")).unwrap_or_default();
    let candidates = found
        .map(|ty| geometry_member_names(ty, scope))
        .unwrap_or_default();
    Diagnostic::error(format!(
        "{} must be a geometry expression{found_suffix}",
        slot.describe()
    ))
    .with_label(DiagnosticLabel::new(slot.span, "not a geometry expression"))
    .with_candidates(candidates)
    .with_code(DiagnosticCode::GeometryOperandNotGeometry)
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
