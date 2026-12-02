//! Parsed expression/type AST for Reify.
//!
//! This is the Phase 2 crate introduced in
//! `docs/prds/core-ast-ir-layering.md` (task δ). It contains the parsed
//! AST types that model *source as written* — identifiers unresolved,
//! operators as strings, no types attached.
//!
//! # B2 invariant
//!
//! This crate MUST have exactly one `reify-*` dependency: `reify-core`.
//! No tree-sitter dependency is permitted. The structural invariant is
//! locked in by `crates/reify-ast/tests/dag_invariant.rs`, which reads
//! `Cargo.toml` directly and asserts both conditions. The workspace-wide
//! assertion (`scripts/assert-crate-dag.sh`) arrives under task η per PRD §10.
//!
//! The `decl.rs` reference graph was audited during ε (PRD task ε): it references
//! only reify-core primitives and the in-crate `ast.rs` Expr/TypeExpr. No ir-tier
//! type references exist in decl.rs — confirmed by `cargo build -p reify-ast`.

// Mirrors the reify-core lint-attribute prelude for parity across the
// core stack; reify-ast itself has no current trigger.
#![allow(clippy::mutable_key_type)]

pub mod ast;
pub mod decl;
pub mod import_kind;
pub mod type_param_syntax;

// ── flat root re-exports ─────────────────────────────────────────────────────
// Flat re-export so code using `reify_ast::Expr` (etc.) resolves alongside the
// module-path form `reify_ast::ast::Expr`.
pub use ast::{
    DimOp, Expr, ExprKind, LambdaParam, MatchArm, MatchPattern, QuantifierKind, StringPart,
    TypeExpr, TypeExprKind, UnitExpr,
};

// ── declaration AST flat re-exports ─────────────────────────────────────────
// Mirrors the flat surface previously in reify-syntax::lib so that code using
// `reify_ast::ParsedModule` (etc.) resolves correctly alongside the module-path
// form `reify_ast::decl::ParsedModule`.
pub use decl::{
    Annotation, AssociatedTypeDecl, ChainDecl, ConnectDecl, ConnectOp, ConstraintDecl,
    ConstraintDef, ConstraintInstDecl, Declaration, DefaultDecl, EnumDecl, EnumVariantDecl,
    FieldDef, FieldSource, FnBody, FnDef, FnParam, ForallConnectBody, ForallConnectDecl,
    ForallConstraintBody, ForallConstraintDecl, GuardedGroupDecl, ImportDecl,
    JointDef, JointDofField,
    LetDecl, MAX_MEMBER_NESTING_DEPTH, MatchArmDeclArmDecl, MatchArmDeclGroupDecl, MaximizeDecl,
    MemberDecl, MemberSpanInfo, MetaBlockDecl, MinimizeDecl, ModuleDecl, NumberClass,
    OccurrenceDef, ParamDecl, ParseError, ParsedModule, PortDecl, PortRef, Pragma, PragmaArg,
    PragmaValue, KeyedSubMemberEntry, PurposeApplicationDecl, PurposeDef, PurposeParam, RelateDecl,
    SketchDecl,
    StructureDef, SubDecl, SubDerivation, SubDerivationKind, SubDisposition, SubDispositionKind,
    SubParamOverride,
    TraitBoundRef, TraitDecl, TypeAliasDecl, TypeParamDecl, UnitDecl, VariantPayload, WhereClause,
    classify_number_literal, find_named_member_span, find_param_default_expr,
    find_param_default_span, has_test_annotation,
    walk_all_member_bodies, walk_specialization_scope_members,
};

pub use import_kind::{EntityBinding, ImportBinding, ImportKind};

pub use type_param_syntax::render_type_param;
