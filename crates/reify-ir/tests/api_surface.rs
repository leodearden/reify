//! Compile-time surface pin for `reify-ir`.
//!
//! Pins the full public API that `reify-ir` MUST export after the atomic
//! module move (step-2), in both the flat form (`reify_ir::Value`) and the
//! module-path form (`reify_ir::value::Value`).
//!
//! Both spellings remain in sync because `reify-ir/src/lib.rs` exports each
//! module as `pub mod` AND re-exports its symbols at the crate root.
//!
//! Compile-time guarantees that reify-ir's public API exposes the listed symbols
//! via both flat and module-path spellings.
//!
//! # Two tiers — the contract, and the PROVISIONAL section
//!
//! Everything above the `PROVISIONAL SURFACE` banner near the end of this file
//! is the contract: reify-ir MUST export it, and removing or narrowing one of
//! those items is an API break that has to be argued as such.
//!
//! Items BELOW that banner are explicitly **not** part of the contract. They
//! are surfaces widened ahead of a consumer that has not landed yet, recorded
//! here so the widening is at least visible and its behavioural shape is
//! not silently wrong. Narrowing one back is a normal private-helper edit, not
//! an API break — the correct response is to DELETE its block here, not to
//! treat this file's failure as a regression to be worked around.

// ── annotation (flat form) ───────────────────────────────────────────────────
use reify_ir::{Annotation, AnnotationArg, AnnotationArgValue, has_test_annotation};

// ── annotation (module-path form) ────────────────────────────────────────────
use reify_ir::annotation::{
    Annotation as AnnotationMod, AnnotationArg as AnnotationArgMod,
    AnnotationArgValue as AnnotationArgValueMod,
    has_test_annotation as has_test_annotation_mod,
};

// ── boundary_attachment (flat form) ──────────────────────────────────────────
use reify_ir::{BoundaryAssociation, NodeAttachment};

// ── boundary_attachment (module-path form) ────────────────────────────────────
use reify_ir::boundary_attachment::{
    BoundaryAssociation as BoundaryAssociationMod, NodeAttachment as NodeAttachmentMod,
};

// ── boundary_topology (flat form) ────────────────────────────────────────────
use reify_ir::{
    BoundaryTopology, EdgeKind, EdgePath, NodeFaceIncidence, TessellatedBody, TopologyBuildError,
    TopologyInvariant,
};

// ── boundary_topology (module-path form, under geometry) ─────────────────────
use reify_ir::geometry::boundary_topology::{
    BoundaryTopology as BoundaryTopologyMod, EdgeKind as EdgeKindMod, EdgePath as EdgePathMod,
    NodeFaceIncidence as NodeFaceIncidenceMod, TessellatedBody as TessellatedBodyMod,
    TopologyBuildError as TopologyBuildErrorMod, TopologyInvariant as TopologyInvariantMod,
};

// ── constraint (flat form) ───────────────────────────────────────────────────
use reify_ir::{
    AutoParam, ConstraintChecker, ConstraintDiagnostics, ConstraintDomain, ConstraintInput,
    ConstraintResult, ConstraintSolver, ObjectiveCombination, ObjectiveSense, ObjectiveSet,
    ObjectiveTerm, OptimizedImpl, OptimizedImplInput,
    OptimizedImplOutput, ResolutionProblem, SolveResult,
};

// ── constraint (module-path form) ────────────────────────────────────────────
use reify_ir::constraint::{
    AutoParam as AutoParamMod, ConstraintChecker as ConstraintCheckerMod,
    ConstraintDiagnostics as ConstraintDiagnosticsMod, ConstraintDomain as ConstraintDomainMod,
    ConstraintInput as ConstraintInputMod, ConstraintResult as ConstraintResultMod,
    ConstraintSolver as ConstraintSolverMod,
    ObjectiveCombination as ObjectiveCombinationMod, ObjectiveSense as ObjectiveSenseMod,
    ObjectiveSet as ObjectiveSetMod, ObjectiveTerm as ObjectiveTermMod,
    OptimizedImpl as OptimizedImplMod, OptimizedImplInput as OptimizedImplInputMod,
    OptimizedImplOutput as OptimizedImplOutputMod, ResolutionProblem as ResolutionProblemMod,
    SolveResult as SolveResultMod,
};

// ── expr (flat form) ─────────────────────────────────────────────────────────
use reify_ir::{
    BinOp, CompiledExpr, CompiledExprKind, CompiledFnBody, CompiledFunction, CompiledMatchArm,
    CompiledPattern, DeterminacyPredicateKind, ResolvedFunction, SelectorKind,
    TAG_AD_HOC_SELECTOR, TAG_BIN_OP, TAG_CONDITIONAL, TAG_DETERMINACY_PREDICATE,
    TAG_FUNCTION_CALL, TAG_INDEX_ACCESS, TAG_LAMBDA, TAG_LIST_LITERAL, TAG_LITERAL,
    TAG_MAP_LITERAL, TAG_MATCH, TAG_META_ACCESS, TAG_METHOD_CALL, TAG_OPTION_NONE,
    TAG_OPTION_SOME, TAG_QUANTIFIER, TAG_RANGE_CONSTRUCTOR, TAG_REFLECTIVE_CELL_LIST,
    TAG_SET_LITERAL, TAG_UN_OP, TAG_USER_FUNCTION_CALL, TAG_VALUE_REF,
    UnOp,
};

// ── expr (module-path form) ──────────────────────────────────────────────────
use reify_ir::expr::{
    BinOp as BinOpMod, CompiledExpr as CompiledExprMod, CompiledExprKind as CompiledExprKindMod,
    CompiledFnBody as CompiledFnBodyMod, CompiledFunction as CompiledFunctionMod,
    CompiledMatchArm as CompiledMatchArmMod, CompiledPattern as CompiledPatternMod,
    DeterminacyPredicateKind as DeterminacyPredicateKindMod,
    ResolvedFunction as ResolvedFunctionMod, SelectorKind as SelectorKindMod,
    TAG_AD_HOC_SELECTOR as TAG_AD_HOC_SELECTOR_MOD, TAG_BIN_OP as TAG_BIN_OP_MOD,
    TAG_CONDITIONAL as TAG_CONDITIONAL_MOD,
    TAG_DETERMINACY_PREDICATE as TAG_DETERMINACY_PREDICATE_MOD,
    TAG_FUNCTION_CALL as TAG_FUNCTION_CALL_MOD, TAG_INDEX_ACCESS as TAG_INDEX_ACCESS_MOD,
    TAG_LAMBDA as TAG_LAMBDA_MOD, TAG_LIST_LITERAL as TAG_LIST_LITERAL_MOD,
    TAG_LITERAL as TAG_LITERAL_MOD, TAG_MAP_LITERAL as TAG_MAP_LITERAL_MOD,
    TAG_MATCH as TAG_MATCH_MOD, TAG_META_ACCESS as TAG_META_ACCESS_MOD,
    TAG_METHOD_CALL as TAG_METHOD_CALL_MOD, TAG_OPTION_NONE as TAG_OPTION_NONE_MOD,
    TAG_OPTION_SOME as TAG_OPTION_SOME_MOD, TAG_QUANTIFIER as TAG_QUANTIFIER_MOD,
    TAG_RANGE_CONSTRUCTOR as TAG_RANGE_CONSTRUCTOR_MOD,
    TAG_REFLECTIVE_CELL_LIST as TAG_REFLECTIVE_CELL_LIST_MOD,
    TAG_SET_LITERAL as TAG_SET_LITERAL_MOD, TAG_UN_OP as TAG_UN_OP_MOD,
    TAG_USER_FUNCTION_CALL as TAG_USER_FUNCTION_CALL_MOD, TAG_VALUE_REF as TAG_VALUE_REF_MOD,
    UnOp as UnOpMod,
};

// ── geometry (flat form) ─────────────────────────────────────────────────────
use reify_ir::{
    AttributeHistory, AxisSign, BRepKind, BooleanOpHistoryRecords, BooleanOpParents,
    BooleanOpParentsError, CapKind, CapabilityDescriptor, DEFAULT_POINT_ON_SHAPE_TOLERANCE_M,
    DeletedRecord, EdgeCurveKind, ElementOrderTag, ExportError, ExportFormat, FaceSurfaceKind,
    FeatureId, GeometryError, GeometryHandle, GeometryHandleId,
    GeometryKernel, GeometryOp, GeometryQuery, HistoryRecord, KernelAttributeHook,
    KernelAttributeOutcome, KernelRegistration, LoftOpHistoryRecords, Mesh, ModEntry, Operation,
    QueryCapability, QueryError, ReprKind, Role, SweepOpHistoryRecords, TessError,
    TopologyAttribute, TopologyAttributeTable, VolumeConnectivity, VolumeMesh,
    debug_assert_query_many_invariant,
};

// ── geometry (module-path form) ──────────────────────────────────────────────
use reify_ir::geometry::{
    AttributeHistory as AttributeHistoryMod, AxisSign as AxisSignMod, BRepKind as BRepKindMod,
    BooleanOpHistoryRecords as BooleanOpHistoryRecordsMod,
    BooleanOpParents as BooleanOpParentsMod,
    BooleanOpParentsError as BooleanOpParentsErrorMod, CapKind as CapKindMod,
    CapabilityDescriptor as CapabilityDescriptorMod,
    DEFAULT_POINT_ON_SHAPE_TOLERANCE_M as DEFAULT_POINT_ON_SHAPE_TOLERANCE_M_MOD,
    DeletedRecord as DeletedRecordMod, EdgeCurveKind as EdgeCurveKindMod,
    ElementOrderTag as ElementOrderTagMod, ExportError as ExportErrorMod,
    ExportFormat as ExportFormatMod, FaceSurfaceKind as FaceSurfaceKindMod,
    FeatureId as FeatureIdMod, GeometryError as GeometryErrorMod,
    GeometryHandle as GeometryHandleMod, GeometryHandleId as GeometryHandleIdMod,
    GeometryKernel as GeometryKernelMod, GeometryOp as GeometryOpMod,
    GeometryQuery as GeometryQueryMod, HistoryRecord as HistoryRecordMod,
    KernelAttributeHook as KernelAttributeHookMod,
    KernelAttributeOutcome as KernelAttributeOutcomeMod,
    KernelRegistration as KernelRegistrationMod,
    LoftOpHistoryRecords as LoftOpHistoryRecordsMod, Mesh as MeshMod, ModEntry as ModEntryMod,
    Operation as OperationMod, QueryCapability as QueryCapabilityMod,
    QueryError as QueryErrorMod, ReprKind as ReprKindMod, Role as RoleMod,
    SweepOpHistoryRecords as SweepOpHistoryRecordsMod,
    TessError as TessErrorMod, TopologyAttribute as TopologyAttributeMod,
    TopologyAttributeTable as TopologyAttributeTableMod,
    VolumeConnectivity as VolumeConnectivityMod, VolumeMesh as VolumeMeshMod,
    debug_assert_query_many_invariant as debug_assert_query_many_invariant_mod,
};

// ── indeterminate (flat form) ────────────────────────────────────────────────
use reify_ir::{IndeterminateReason, StructuralReason, TransientReason};

// ── indeterminate (module-path form) ─────────────────────────────────────────
use reify_ir::indeterminate::{
    IndeterminateReason as IndeterminateReasonMod, StructuralReason as StructuralReasonMod,
    TransientReason as TransientReasonMod,
};

// ── kernel_validation (flat form) ────────────────────────────────────────────
use reify_ir::{
    BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE, SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE,
};

// ── kernel_validation (module-path form) ─────────────────────────────────────
use reify_ir::kernel_validation::{
    BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE as BOX_MSG_MOD,
    SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE as SPHERE_MSG_MOD,
};

// ── node_traits (flat form) ──────────────────────────────────────────────────
use reify_ir::{HasNodeKind, NodeKind, NodeTraits, NodeTraitsMap};

// ── node_traits (module-path form) ───────────────────────────────────────────
use reify_ir::node_traits::{
    HasNodeKind as HasNodeKindMod, NodeKind as NodeKindMod, NodeTraits as NodeTraitsMod,
    NodeTraitsMap as NodeTraitsMapMod,
};

// ── persistent (flat form) ───────────────────────────────────────────────────
use reify_ir::PersistentMap;

// ── persistent (module-path form) ────────────────────────────────────────────
use reify_ir::persistent::PersistentMap as PersistentMapMod;

// ── provenance (flat form) ───────────────────────────────────────────────────
use reify_ir::{FieldImportProvenance, SnapshotProvenance};

// ── provenance (module-path form) ────────────────────────────────────────────
use reify_ir::provenance::{
    FieldImportProvenance as FieldImportProvenanceMod,
    SnapshotProvenance as SnapshotProvenanceMod,
};

// ── sampled (flat form) ──────────────────────────────────────────────────────
// (sampled module: SampledField, SampledGridKind, InterpolationKind come
//  through value, but the module itself must be accessible too)
use reify_ir::sampled;

// ── structure_registry (flat form) ───────────────────────────────────────────
use reify_ir::{StructureMeta, StructureRegistry, StructureTypeId};

// ── structure_registry (module-path form) ────────────────────────────────────
use reify_ir::structure_registry::{
    StructureMeta as StructureMetaMod, StructureRegistry as StructureRegistryMod,
    StructureTypeId as StructureTypeIdMod,
};

// ── traits (flat form) ───────────────────────────────────────────────────────
use reify_ir::{EnumDef, EnumVariantDef, VariantPayload, TraitBound, TraitDef, TraitMember, TraitRef, TypeParam};

// ── traits (module-path form) ────────────────────────────────────────────────
use reify_ir::traits::{
    EnumDef as EnumDefMod, EnumVariantDef as EnumVariantDefMod, VariantPayload as VariantPayloadMod,
    TraitBound as TraitBoundMod, TraitDef as TraitDefMod,
    TraitMember as TraitMemberMod, TraitRef as TraitRefMod, TypeParam as TypeParamMod,
};

// ── ri_literal (flat form) ───────────────────────────────────────────────────
use reify_ir::{
    RiLiteralError, UnitScope, value_to_ri_literal, value_to_ri_literal_in_scope,
    value_to_ri_literal_with_unit,
};

// ── ri_literal (module-path form) ────────────────────────────────────────────
use reify_ir::ri_literal::{
    RiLiteralError as RiLiteralErrorMod, UnitScope as UnitScopeMod,
    value_to_ri_literal as value_to_ri_literal_mod,
    value_to_ri_literal_in_scope as value_to_ri_literal_in_scope_mod,
    value_to_ri_literal_with_unit as value_to_ri_literal_with_unit_mod,
};

// ── value (flat form) ────────────────────────────────────────────────────────
use reify_ir::{
    DeterminacyState, ErrorRef, EvalError, FieldSourceKind, Freshness, InterpolationKind,
    MATERIALIZED_ANNOTATIONS_KEY, MaterializedAnnotation,
    RegionRef, ResultRef, SOURCE_SPAN_KEY, SampledField, SampledGridKind, Satisfaction, StructureInstanceData,
    Value, ValueMap, quaternion_is_finite,
};

// ── value (module-path form) ─────────────────────────────────────────────────
use reify_ir::value::{
    DeterminacyState as DeterminacyStateMod, ErrorRef as ErrorRefMod, EvalError as EvalErrorMod,
    FieldSourceKind as FieldSourceKindMod, Freshness as FreshnessMod,
    InterpolationKind as InterpolationKindMod,
    MATERIALIZED_ANNOTATIONS_KEY as MATERIALIZED_ANNOTATIONS_KEY_MOD,
    MaterializedAnnotation as MaterializedAnnotationMod,
    RegionRef as RegionRefMod,
    ResultRef as ResultRefMod, SOURCE_SPAN_KEY as SOURCE_SPAN_KEY_MOD, SampledField as SampledFieldMod,
    SampledGridKind as SampledGridKindMod, Satisfaction as SatisfactionMod,
    StructureInstanceData as StructureInstanceDataMod, Value as ValueMod, ValueMap as ValueMapMod,
    quaternion_is_finite as quaternion_is_finite_mod,
};

// ── warm (flat form) ─────────────────────────────────────────────────────────
use reify_ir::{OpaqueState, WarmStartable};

// ── warm (module-path form) ──────────────────────────────────────────────────
use reify_ir::warm::{OpaqueState as OpaqueStateMod, WarmStartable as WarmStartableMod};

// ── warm_registry (flat form) ────────────────────────────────────────────────
use reify_ir::{WarmStartableRegistration, WarmStartableRegistry};

// ── warm_registry (module-path form) ─────────────────────────────────────────
use reify_ir::warm_registry::{
    WarmStartableRegistration as WarmStartableRegistrationMod,
    WarmStartableRegistry as WarmStartableRegistryMod,
};

// ── ranked (flat form) ───────────────────────────────────────────────────────
use reify_ir::{BestFoundReason, OptimalityStatus, RankedCandidate, RankedSolveResult};

// ── ranked (module-path form) ────────────────────────────────────────────────
use reify_ir::ranked::{
    BestFoundReason as BestFoundReasonMod,
    OptimalityStatus as OptimalityStatusMod,
    RankedCandidate as RankedCandidateMod,
    RankedSolveResult as RankedSolveResultMod,
};

// ── completeness (flat form) ─────────────────────────────────────────────────
use reify_ir::{Completeness, PartialReason};

// ── completeness (module-path form) ──────────────────────────────────────────
use reify_ir::completeness::{
    Completeness as CompletenessMod,
    PartialReason as PartialReasonMod,
};

// ── cross-crate deps ─────────────────────────────────────────────────────────
use reify_ast::{Expr, ExprKind};
use reify_core::{DimensionVector, SourceSpan};

// =============================================================================
// Surface assertions
// =============================================================================

#[test]
fn annotation_flat_and_module_path_constructible() {
    let span = SourceSpan::new(0, 6);

    // Build an Annotation via flat path.
    let ann: Annotation = Annotation {
        name: "test".to_string(),
        args: vec![],
        span,
    };
    assert!(ann.is_test());

    // Build an Annotation via module-path.
    let _ann_mod: AnnotationMod = AnnotationMod {
        name: "other".to_string(),
        args: vec![],
        span,
    };

    // has_test_annotation: both spellings work.
    assert!(has_test_annotation(&[ann]));
    assert!(!has_test_annotation_mod(&[]));

    // AnnotationArg constructibility.
    let arg: AnnotationArg = AnnotationArg::positional(AnnotationArgValue::Bool(true));
    let _arg_mod: AnnotationArgMod = AnnotationArgMod::positional(AnnotationArgValueMod::Bool(false));
    assert_eq!(arg.name, None);
}

#[test]
fn annotation_arg_value_cross_assignment_proves_same_type() {
    let flat: AnnotationArgValue = AnnotationArgValue::String("hi".into());
    let _same: AnnotationArgValueMod = flat;
}

/// B7 smoke test (inline): assert AnnotationArgValue::Expr wraps a reify_ast::Expr.
/// The dedicated round-trip is in tests/embed_roundtrip.rs; this proves the embed
/// type-checks at the import boundary already in api_surface.rs.
#[test]
fn annotation_arg_value_expr_embed_compiles() {
    let span = SourceSpan::new(0, 3);
    let expr: Expr = Expr {
        kind: ExprKind::NumberLiteral { value: 42.0, is_real: false },
        span,
    };
    let arg_val = AnnotationArgValue::Expr(expr);
    match arg_val {
        AnnotationArgValue::Expr(inner) => {
            assert!(matches!(inner.kind, ExprKind::NumberLiteral { value, .. } if value == 42.0));
        }
        _ => panic!("expected Expr variant"),
    }
}

#[test]
fn boundary_attachment_types_in_scope() {
    let _: fn() -> Option<BoundaryAssociation> = || None;
    let _: fn() -> Option<NodeAttachment> = || None;
    let _: fn() -> Option<BoundaryAssociationMod> = || None;
    let _: fn() -> Option<NodeAttachmentMod> = || None;
}

#[test]
fn boundary_topology_types_in_scope() {
    let _: fn() -> Option<BoundaryTopology> = || None;
    let _: fn() -> Option<EdgeKind> = || None;
    let _: fn() -> Option<EdgePath> = || None;
    let _: fn() -> Option<NodeFaceIncidence> = || None;
    let _: fn() -> Option<TessellatedBody> = || None;
    let _: fn() -> Option<TopologyInvariant> = || None;
    let _: fn() -> Option<TopologyBuildError> = || None;
    let _: fn() -> Option<BoundaryTopologyMod> = || None;
    let _: fn() -> Option<EdgeKindMod> = || None;
    let _: fn() -> Option<EdgePathMod> = || None;
    let _: fn() -> Option<NodeFaceIncidenceMod> = || None;
    let _: fn() -> Option<TessellatedBodyMod> = || None;
    let _: fn() -> Option<TopologyInvariantMod> = || None;
    let _: fn() -> Option<TopologyBuildErrorMod> = || None;
}

#[test]
fn volume_mesh_carries_optional_boundary_field() {
    // Pin (task 4092 step-1): `reify_ir::VolumeMesh` exposes a public
    // `boundary: Option<BoundaryAssociation>` field. The realized tet mesh
    // threads per-node B-rep attribution through this field; it is `None` when
    // the mesh was not produced with attribution (all current constructors).
    let without = VolumeMesh {
        vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        connectivity: VolumeConnectivity::Tet {
            indices: vec![0, 1, 2, 3],
            order: ElementOrderTag::P1,
        },
        normals: None,
        boundary: None,
    };
    assert!(without.boundary.is_none());

    let with = VolumeMesh {
        vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        connectivity: VolumeConnectivity::Tet {
            indices: vec![0, 1, 2, 3],
            order: ElementOrderTag::P1,
        },
        normals: None,
        boundary: Some(BoundaryAssociation::default()),
    };
    // The field is readable as `Option<BoundaryAssociation>` and round-trips
    // the threaded association.
    let read: Option<&BoundaryAssociation> = with.boundary.as_ref();
    assert_eq!(read, Some(&BoundaryAssociation::default()));
}

#[test]
fn constraint_types_in_scope() {
    let _: fn() -> Option<ConstraintInput<'static>> = || None;
    let _: fn() -> Option<ConstraintResult> = || None;
    let _: fn() -> Option<ConstraintDiagnostics> = || None;
    let _: fn() -> Option<ConstraintDomain> = || None;
    let _: fn() -> Option<AutoParam> = || None;
    let _: fn() -> Option<SolveResult> = || None;
    let _: fn() -> Option<ResolutionProblem> = || None;
    let _: fn() -> Option<ObjectiveSense> = || None;
    let _: fn() -> Option<ObjectiveTerm> = || None;
    let _: fn() -> Option<ObjectiveCombination> = || None;
    let _: fn() -> Option<ObjectiveSet> = || None;
    let _: fn() -> Option<OptimizedImplInput<'static>> = || None;
    let _: fn() -> Option<OptimizedImplOutput> = || None;
    // Trait bounds only require the name to resolve.
    let _: fn() -> Option<Box<dyn ConstraintChecker>> = || None;
    let _: fn() -> Option<Box<dyn OptimizedImpl>> = || None;
    let _: fn() -> Option<Box<dyn ConstraintSolver>> = || None;
    // Module-path forms.
    let _: fn() -> Option<ConstraintInputMod<'static>> = || None;
    let _: fn() -> Option<ConstraintResultMod> = || None;
    let _: fn() -> Option<ConstraintDiagnosticsMod> = || None;
    let _: fn() -> Option<ConstraintDomainMod> = || None;
    let _: fn() -> Option<AutoParamMod> = || None;
    let _: fn() -> Option<SolveResultMod> = || None;
    let _: fn() -> Option<ResolutionProblemMod> = || None;
    let _: fn() -> Option<ObjectiveSenseMod> = || None;
    let _: fn() -> Option<ObjectiveTermMod> = || None;
    let _: fn() -> Option<ObjectiveCombinationMod> = || None;
    let _: fn() -> Option<ObjectiveSetMod> = || None;
    let _: fn() -> Option<OptimizedImplInputMod<'static>> = || None;
    let _: fn() -> Option<OptimizedImplOutputMod> = || None;
    let _: fn() -> Option<Box<dyn ConstraintCheckerMod>> = || None;
    let _: fn() -> Option<Box<dyn OptimizedImplMod>> = || None;
    let _: fn() -> Option<Box<dyn ConstraintSolverMod>> = || None;
}

#[test]
fn expr_types_in_scope() {
    let _: fn() -> Option<CompiledExpr> = || None;
    let _: fn() -> Option<CompiledExprKind> = || None;
    let _: fn() -> Option<CompiledFnBody> = || None;
    let _: fn() -> Option<CompiledFunction> = || None;
    let _: fn() -> Option<CompiledMatchArm> = || None;
    let _: fn() -> Option<DeterminacyPredicateKind> = || None;
    let _: fn() -> Option<ResolvedFunction> = || None;
    let _: fn() -> Option<SelectorKind> = || None;
    let _: fn() -> Option<BinOp> = || None;
    let _: fn() -> Option<UnOp> = || None;
    // Module-path forms.
    let _: fn() -> Option<CompiledExprMod> = || None;
    let _: fn() -> Option<CompiledExprKindMod> = || None;
    let _: fn() -> Option<CompiledFnBodyMod> = || None;
    let _: fn() -> Option<CompiledFunctionMod> = || None;
    let _: fn() -> Option<CompiledMatchArmMod> = || None;
    let _: fn() -> Option<DeterminacyPredicateKindMod> = || None;
    let _: fn() -> Option<ResolvedFunctionMod> = || None;
    let _: fn() -> Option<SelectorKindMod> = || None;
    let _: fn() -> Option<BinOpMod> = || None;
    let _: fn() -> Option<UnOpMod> = || None;
}

#[test]
fn expr_tag_constants_have_expected_values() {
    // Confirm TAG_* constants are in scope and round-trip.
    let _: u8 = TAG_LITERAL;
    let _: u8 = TAG_VALUE_REF;
    let _: u8 = TAG_BIN_OP;
    let _: u8 = TAG_UN_OP;
    let _: u8 = TAG_FUNCTION_CALL;
    let _: u8 = TAG_METHOD_CALL;
    let _: u8 = TAG_LAMBDA;
    let _: u8 = TAG_CONDITIONAL;
    let _: u8 = TAG_MATCH;
    let _: u8 = TAG_INDEX_ACCESS;
    let _: u8 = TAG_LIST_LITERAL;
    let _: u8 = TAG_MAP_LITERAL;
    let _: u8 = TAG_SET_LITERAL;
    let _: u8 = TAG_AD_HOC_SELECTOR;
    let _: u8 = TAG_QUANTIFIER;
    let _: u8 = TAG_RANGE_CONSTRUCTOR;
    let _: u8 = TAG_META_ACCESS;
    let _: u8 = TAG_OPTION_SOME;
    let _: u8 = TAG_OPTION_NONE;
    let _: u8 = TAG_DETERMINACY_PREDICATE;
    let _: u8 = TAG_USER_FUNCTION_CALL;
    let _: u8 = TAG_REFLECTIVE_CELL_LIST;
    // Module-path forms.
    assert_eq!(TAG_LITERAL, TAG_LITERAL_MOD);
    assert_eq!(TAG_VALUE_REF, TAG_VALUE_REF_MOD);
    assert_eq!(TAG_BIN_OP, TAG_BIN_OP_MOD);
    assert_eq!(TAG_UN_OP, TAG_UN_OP_MOD);
    assert_eq!(TAG_FUNCTION_CALL, TAG_FUNCTION_CALL_MOD);
    assert_eq!(TAG_METHOD_CALL, TAG_METHOD_CALL_MOD);
    assert_eq!(TAG_LAMBDA, TAG_LAMBDA_MOD);
    assert_eq!(TAG_CONDITIONAL, TAG_CONDITIONAL_MOD);
    assert_eq!(TAG_MATCH, TAG_MATCH_MOD);
    assert_eq!(TAG_INDEX_ACCESS, TAG_INDEX_ACCESS_MOD);
    assert_eq!(TAG_LIST_LITERAL, TAG_LIST_LITERAL_MOD);
    assert_eq!(TAG_MAP_LITERAL, TAG_MAP_LITERAL_MOD);
    assert_eq!(TAG_SET_LITERAL, TAG_SET_LITERAL_MOD);
    assert_eq!(TAG_AD_HOC_SELECTOR, TAG_AD_HOC_SELECTOR_MOD);
    assert_eq!(TAG_QUANTIFIER, TAG_QUANTIFIER_MOD);
    assert_eq!(TAG_RANGE_CONSTRUCTOR, TAG_RANGE_CONSTRUCTOR_MOD);
    assert_eq!(TAG_META_ACCESS, TAG_META_ACCESS_MOD);
    assert_eq!(TAG_OPTION_SOME, TAG_OPTION_SOME_MOD);
    assert_eq!(TAG_OPTION_NONE, TAG_OPTION_NONE_MOD);
    assert_eq!(TAG_DETERMINACY_PREDICATE, TAG_DETERMINACY_PREDICATE_MOD);
    assert_eq!(TAG_USER_FUNCTION_CALL, TAG_USER_FUNCTION_CALL_MOD);
    assert_eq!(TAG_REFLECTIVE_CELL_LIST, TAG_REFLECTIVE_CELL_LIST_MOD);
}

#[test]
fn geometry_types_in_scope() {
    let _: fn() -> Option<Mesh> = || None;
    let _: fn() -> Option<GeometryHandle> = || None;
    let _: fn() -> Option<GeometryHandleId> = || None;
    let _: fn() -> Option<Box<dyn GeometryKernel>> = || None;
    let _: fn() -> Option<Box<dyn KernelAttributeHook>> = || None;
    let _: fn() -> Option<KernelRegistration> = || None;
    let _: fn() -> Option<AttributeHistory> = || None;
    let _: fn() -> Option<AxisSign> = || None;
    let _: fn() -> Option<BRepKind> = || None;
    let _: fn() -> Option<BooleanOpHistoryRecords> = || None;
    let _: fn() -> Option<BooleanOpParents<'static>> = || None;
    let _: fn() -> Option<BooleanOpParentsError> = || None;
    let _: fn() -> Option<CapKind> = || None;
    let _: fn() -> Option<CapabilityDescriptor> = || None;
    let _: fn() -> Option<DeletedRecord> = || None;
    let _: fn() -> Option<EdgeCurveKind> = || None;
    let _: fn() -> Option<ElementOrderTag> = || None;
    let _: fn() -> Option<ExportError> = || None;
    let _: fn() -> Option<ExportFormat> = || None;
    let _: fn() -> Option<FaceSurfaceKind> = || None;
    let _: fn() -> Option<FeatureId> = || None;
    let _: fn() -> Option<GeometryError> = || None;
    let _: fn() -> Option<GeometryOp> = || None;
    let _: fn() -> Option<GeometryQuery> = || None;
    let _: fn() -> Option<HistoryRecord> = || None;
    let _: fn() -> Option<KernelAttributeOutcome> = || None;
    let _: fn() -> Option<LoftOpHistoryRecords> = || None;
    let _: fn() -> Option<ModEntry> = || None;
    let _: fn() -> Option<Operation> = || None;
    let _: fn() -> Option<QueryCapability> = || None;
    let _: fn() -> Option<QueryError> = || None;
    let _: fn() -> Option<ReprKind> = || None;
    let _: fn() -> Option<Role> = || None;
    let _: fn() -> Option<SweepOpHistoryRecords> = || None;
    let _: fn() -> Option<TessError> = || None;
    let _: fn() -> Option<TopologyAttribute> = || None;
    let _: fn() -> Option<TopologyAttributeTable> = || None;
    let _: fn() -> Option<VolumeConnectivity> = || None;
    let _: fn() -> Option<VolumeMesh> = || None;
    // Module-path forms.
    let _: fn() -> Option<MeshMod> = || None;
    let _: fn() -> Option<GeometryHandleMod> = || None;
    let _: fn() -> Option<GeometryHandleIdMod> = || None;
    let _: fn() -> Option<Box<dyn GeometryKernelMod>> = || None;
    let _: fn() -> Option<Box<dyn KernelAttributeHookMod>> = || None;
    let _: fn() -> Option<KernelRegistrationMod> = || None;
    let _: fn() -> Option<AttributeHistoryMod> = || None;
    let _: fn() -> Option<AxisSignMod> = || None;
    let _: fn() -> Option<BRepKindMod> = || None;
    let _: fn() -> Option<BooleanOpHistoryRecordsMod> = || None;
    let _: fn() -> Option<BooleanOpParentsMod<'static>> = || None;
    let _: fn() -> Option<BooleanOpParentsErrorMod> = || None;
    let _: fn() -> Option<CapKindMod> = || None;
    let _: fn() -> Option<CapabilityDescriptorMod> = || None;
    let _: fn() -> Option<DeletedRecordMod> = || None;
    let _: fn() -> Option<EdgeCurveKindMod> = || None;
    let _: fn() -> Option<ElementOrderTagMod> = || None;
    let _: fn() -> Option<ExportErrorMod> = || None;
    let _: fn() -> Option<ExportFormatMod> = || None;
    let _: fn() -> Option<FaceSurfaceKindMod> = || None;
    let _: fn() -> Option<FeatureIdMod> = || None;
    let _: fn() -> Option<GeometryErrorMod> = || None;
    let _: fn() -> Option<GeometryOpMod> = || None;
    let _: fn() -> Option<GeometryQueryMod> = || None;
    let _: fn() -> Option<HistoryRecordMod> = || None;
    let _: fn() -> Option<KernelAttributeOutcomeMod> = || None;
    let _: fn() -> Option<LoftOpHistoryRecordsMod> = || None;
    let _: fn() -> Option<ModEntryMod> = || None;
    let _: fn() -> Option<OperationMod> = || None;
    let _: fn() -> Option<QueryCapabilityMod> = || None;
    let _: fn() -> Option<QueryErrorMod> = || None;
    let _: fn() -> Option<ReprKindMod> = || None;
    let _: fn() -> Option<RoleMod> = || None;
    let _: fn() -> Option<SweepOpHistoryRecordsMod> = || None;
    let _: fn() -> Option<TessErrorMod> = || None;
    let _: fn() -> Option<TopologyAttributeMod> = || None;
    let _: fn() -> Option<TopologyAttributeTableMod> = || None;
    let _: fn() -> Option<VolumeConnectivityMod> = || None;
    let _: fn() -> Option<VolumeMeshMod> = || None;
    // DEFAULT_POINT_ON_SHAPE_TOLERANCE_M — same value in both spellings.
    assert_eq!(
        DEFAULT_POINT_ON_SHAPE_TOLERANCE_M,
        DEFAULT_POINT_ON_SHAPE_TOLERANCE_M_MOD
    );
    // fn item just needs to resolve as a symbol.
    let _ = debug_assert_query_many_invariant::<GeometryQuery, GeometryOp>;
    let _ = debug_assert_query_many_invariant_mod::<GeometryQueryMod, GeometryOpMod>;
}

#[test]
fn indeterminate_types_in_scope() {
    let _: fn() -> Option<IndeterminateReason> = || None;
    let _: fn() -> Option<TransientReason> = || None;
    let _: fn() -> Option<StructuralReason> = || None;
    let _: fn() -> Option<IndeterminateReasonMod> = || None;
    let _: fn() -> Option<TransientReasonMod> = || None;
    let _: fn() -> Option<StructuralReasonMod> = || None;
}

#[test]
fn kernel_validation_constants() {
    assert!(!BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE.is_empty());
    assert!(!SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE.is_empty());
    assert_eq!(BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE, BOX_MSG_MOD);
    assert_eq!(SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE, SPHERE_MSG_MOD);
}

#[test]
fn node_traits_types_in_scope() {
    let _: fn() -> Option<NodeKind> = || None;
    let _: fn() -> Option<NodeTraits> = || None;
    // HasNodeKind and NodeTraitsMap just need to resolve.
    let _: fn() -> Option<NodeKindMod> = || None;
    let _: fn() -> Option<NodeTraitsMod> = || None;
    // Parameterised — trait object is simplest.
    let _: fn() -> Option<Box<dyn HasNodeKind>> = || None;
    let _: fn() -> Option<Box<dyn HasNodeKindMod>> = || None;
    // NodeTraitsMap requires K: Eq + Hash + HasNodeKind.
    // NodeKind itself does not impl HasNodeKind — use a local witness.
    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    struct TestHnk;
    impl HasNodeKind for TestHnk {
        fn node_kind(&self) -> NodeKind { NodeKind::Value }
    }
    let _: fn() -> Option<NodeTraitsMap<TestHnk>> = || None;
    let _: fn() -> Option<NodeTraitsMapMod<TestHnk>> = || None;
}

#[test]
fn persistent_map_in_scope() {
    let _: fn() -> Option<PersistentMap<(), ()>> = || None;
    let _: fn() -> Option<PersistentMapMod<(), ()>> = || None;
}

#[test]
fn provenance_types_in_scope() {
    let _: fn() -> Option<FieldImportProvenance> = || None;
    let _: fn() -> Option<SnapshotProvenance> = || None;
    let _: fn() -> Option<FieldImportProvenanceMod> = || None;
    let _: fn() -> Option<SnapshotProvenanceMod> = || None;
}

#[test]
fn sampled_module_accessible() {
    // The sampled module must be re-exported so code can write
    // `reify_ir::sampled::…` or `reify_types::sampled::…`.
    // We just verify the module path is accessible (no public items to pin here
    // beyond those already covered in the value tests above).
    const { assert!(sampled::LINSPACE_MAX_INTERVALS > 0) };
}

#[test]
fn structure_registry_types_in_scope() {
    let _: fn() -> Option<StructureMeta> = || None;
    let _: fn() -> Option<StructureRegistry> = || None;
    let _: fn() -> Option<StructureTypeId> = || None;
    let _: fn() -> Option<StructureMetaMod> = || None;
    let _: fn() -> Option<StructureRegistryMod> = || None;
    let _: fn() -> Option<StructureTypeIdMod> = || None;
}

#[test]
fn traits_types_in_scope() {
    let _: fn() -> Option<EnumDef> = || None;
    let _: fn() -> Option<TraitBound> = || None;
    let _: fn() -> Option<TraitDef> = || None;
    let _: fn() -> Option<TraitMember> = || None;
    let _: fn() -> Option<TraitRef> = || None;
    let _: fn() -> Option<TypeParam> = || None;
    let _: fn() -> Option<EnumDefMod> = || None;
    let _: fn() -> Option<TraitBoundMod> = || None;
    let _: fn() -> Option<TraitDefMod> = || None;
    let _: fn() -> Option<TraitMemberMod> = || None;
    let _: fn() -> Option<TraitRefMod> = || None;
    let _: fn() -> Option<TypeParamMod> = || None;
}

#[test]
fn value_types_in_scope() {
    let _: fn() -> Option<Value> = || None;
    let _: fn() -> Option<ValueMap> = || None;
    let _: fn() -> Option<DeterminacyState> = || None;
    let _: fn() -> Option<ErrorRef> = || None;
    let _: fn() -> Option<EvalError> = || None;
    let _: fn() -> Option<FieldSourceKind> = || None;
    let _: fn() -> Option<Freshness> = || None;
    let _: fn() -> Option<InterpolationKind> = || None;
    let _: fn() -> Option<RegionRef> = || None;
    let _: fn() -> Option<ResultRef> = || None;
    let _: fn() -> Option<SampledField> = || None;
    let _: fn() -> Option<SampledGridKind> = || None;
    let _: fn() -> Option<Satisfaction> = || None;
    let _: fn() -> Option<StructureInstanceData> = || None;
    let _: fn() -> Option<MaterializedAnnotation<'static>> = || None;
    let _: &str = MATERIALIZED_ANNOTATIONS_KEY;
    let _: &str = SOURCE_SPAN_KEY;
    // Module-path forms.
    let _: fn() -> Option<ValueMod> = || None;
    let _: fn() -> Option<ValueMapMod> = || None;
    let _: fn() -> Option<DeterminacyStateMod> = || None;
    let _: fn() -> Option<ErrorRefMod> = || None;
    let _: fn() -> Option<EvalErrorMod> = || None;
    let _: fn() -> Option<FieldSourceKindMod> = || None;
    let _: fn() -> Option<FreshnessMod> = || None;
    let _: fn() -> Option<InterpolationKindMod> = || None;
    let _: fn() -> Option<RegionRefMod> = || None;
    let _: fn() -> Option<ResultRefMod> = || None;
    let _: fn() -> Option<SampledFieldMod> = || None;
    let _: fn() -> Option<SampledGridKindMod> = || None;
    let _: fn() -> Option<SatisfactionMod> = || None;
    let _: fn() -> Option<StructureInstanceDataMod> = || None;
    let _: fn() -> Option<MaterializedAnnotationMod<'static>> = || None;
    assert_eq!(MATERIALIZED_ANNOTATIONS_KEY, MATERIALIZED_ANNOTATIONS_KEY_MOD);
    assert_eq!(SOURCE_SPAN_KEY, SOURCE_SPAN_KEY_MOD);
    // function.
    assert!(quaternion_is_finite(1.0, 0.0, 0.0, 0.0));
    assert!(quaternion_is_finite_mod(1.0, 0.0, 0.0, 0.0));

    // Value::kind_name (task #6466): exhaustive discriminant-name method,
    // hoisted so reify-ir/ri_literal.rs and reify-constraints delegate to
    // one table instead of each spelling out their own.
    //
    // Reachability + signature only. The fn-pointer coercion pins the exact
    // shape (`&Value -> &'static str`), so a return-type change to `String`
    // reds here. Asserting the same call through `ValueMod` would be
    // tautological — `ValueMod` is proven identical to `Value` by the
    // type-identity assertions above — and the name TABLE is pinned
    // variant-by-variant by `kind_name_is_pinned_for_every_variant` in
    // reify-ir/src/value.rs, not here.
    let _: fn(&Value) -> &'static str = Value::kind_name;
    let bb: Value = Value::BoundingBox {
        min: Box::new(Value::Undef),
        max: Box::new(Value::Undef),
    };
    assert_eq!(bb.kind_name(), "BoundingBox");
}

#[test]
fn warm_types_in_scope() {
    let _: fn() -> Option<OpaqueState> = || None;
    let _: fn() -> Option<Box<dyn WarmStartable>> = || None;
    let _: fn() -> Option<OpaqueStateMod> = || None;
    let _: fn() -> Option<Box<dyn WarmStartableMod>> = || None;
}

#[test]
fn warm_registry_types_in_scope() {
    let _: fn() -> Option<WarmStartableRegistry> = || None;
    let _: fn() -> Option<WarmStartableRegistration> = || None;
    let _: fn() -> Option<WarmStartableRegistryMod> = || None;
    let _: fn() -> Option<WarmStartableRegistrationMod> = || None;
}

#[test]
fn ranked_types_in_scope() {
    let _: fn() -> Option<BestFoundReason> = || None;
    let _: fn() -> Option<OptimalityStatus> = || None;
    let _: fn() -> Option<RankedCandidate> = || None;
    let _: fn() -> Option<RankedSolveResult> = || None;
    let _: fn() -> Option<BestFoundReasonMod> = || None;
    let _: fn() -> Option<OptimalityStatusMod> = || None;
    let _: fn() -> Option<RankedCandidateMod> = || None;
    let _: fn() -> Option<RankedSolveResultMod> = || None;
}

/// `Completeness` / `PartialReason` are CONTRACT: the completeness verdict is the
/// vocabulary every producer and every consumer of a ranked solve speaks
/// (solution-set-completeness §3.1), and `RankedSolveResult::Ranked` already
/// carries one, so the shape is load-bearing cross-crate from task α onward.
#[test]
fn completeness_types_in_scope() {
    let _: fn() -> Option<Completeness> = || None;
    let _: fn() -> Option<PartialReason> = || None;
    let _: fn() -> Option<CompletenessMod> = || None;
    let _: fn() -> Option<PartialReasonMod> = || None;
}

/// S1 RED — §7.1 IR contract: widened EnumVariantDef / VariantPayload /
/// CompiledPattern types (task γ #3940).
///
/// Fails to COMPILE until S2 introduces these types and re-exports them from
/// the crate root (`reify_ir::{EnumVariantDef, VariantPayload, CompiledPattern}`).
#[test]
fn ir_gamma_widened_types_in_scope() {
    use reify_core::identity::ValueCellId;
    use reify_core::ty::Type;

    // ── EnumVariantDef + VariantPayload — flat-form constructibility ─────────
    // unit() constructor mirrors reify-ast's EnumVariantDecl::unit().
    let unit_var: EnumVariantDef = EnumVariantDef::unit("Foo");
    assert_eq!(unit_var.name, "Foo");
    assert!(matches!(unit_var.payload, VariantPayload::Unit));

    // From<&str> / From<String> shorthand keeps `vec!["A".into()]` compiling.
    let _from_str: EnumVariantDef = EnumVariantDef::from("Bar");
    let _from_string: EnumVariantDef = EnumVariantDef::from(String::from("Baz"));

    // Named-field variant: IR holds RESOLVED reify_core::ty::Type (not TypeExpr).
    let _named_var: EnumVariantDef = EnumVariantDef {
        name: "Circle".to_string(),
        payload: VariantPayload::Named(vec![("radius".to_string(), Type::dimensionless_scalar())]),
    };

    // Module-path forms resolve.
    let _: fn() -> Option<EnumVariantDefMod> = || None;
    let _: fn() -> Option<VariantPayloadMod> = || None;

    // ── EnumDef.variants is Vec<EnumVariantDef> + type_params: Vec<TypeParam> ─
    let edef = EnumDef {
        name: "Shape".to_string(),
        variants: vec![EnumVariantDef::unit("Circle"), EnumVariantDef::unit("Square")],
        doc: None,
        // β: type_params reuses the IDENTICAL TypeParam struct as TraitDef (INV-1).
        type_params: vec![TypeParam { name: "T".into(), bounds: vec![], default: None }],
    };
    assert!(edef.contains_variant("Circle"));
    assert!(!edef.contains_variant("Triangle"));
    // Access .name on variant elements.
    assert_eq!(edef.variants[0].name, "Circle");
    assert_eq!(edef.variants[1].name, "Square");
    // β: type_params field is present and holds the declared param.
    assert_eq!(edef.type_params.len(), 1);
    assert_eq!(edef.type_params[0].name, "T");
    // INV-1: identity binding — EnumDef.type_params reuses Vec<reify_ir::TypeParam>,
    // the identical type that TraitDef.type_params uses (no enum-specific type).
    let _: &Vec<reify_ir::TypeParam> = &edef.type_params;

    // ── Value::Enum gains payload field ──────────────────────────────────────
    // enum_unit() helper: empty payload preserves INV-5 bare-enum behaviour.
    let bare = Value::enum_unit("Shape".to_string(), "Circle".to_string());
    assert!(matches!(&bare, Value::Enum { payload, .. } if payload.is_empty()));

    // Explicit struct construction with non-empty payload.
    let with_payload = Value::Enum {
        type_name: "Shape".to_string(),
        variant: "Circle".to_string(),
        payload: vec![("radius".to_string(), Value::Bool(true))],
    };
    assert!(matches!(&with_payload, Value::Enum { payload, .. } if !payload.is_empty()));

    // ── CompiledPattern in scope ──────────────────────────────────────────────
    let wildcard = CompiledPattern::Wildcard;
    let variant_pat = CompiledPattern::Variant { name: "Circle".to_string() };
    let bind_pat = CompiledPattern::VariantBind {
        name: "Circle".to_string(),
        binders: vec![("radius".to_string(), ValueCellId::new("e", "r"))],
    };

    // selects(): Wildcard always matches; Variant/VariantBind check by name.
    assert!(wildcard.selects("Anything"));
    assert!(variant_pat.selects("Circle"));
    assert!(!variant_pat.selects("Square"));
    assert!(bind_pat.selects("Circle"));
    assert!(!bind_pat.selects("Square"));

    // tag_name(): Wildcard → None; Variant/VariantBind → Some(name).
    assert_eq!(wildcard.tag_name(), None);
    assert_eq!(variant_pat.tag_name(), Some("Circle"));
    assert_eq!(bind_pat.tag_name(), Some("Circle"));

    // Module-path form resolves.
    let _: fn() -> Option<CompiledPatternMod> = || None;

    // ── CompiledMatchArm.patterns is Vec<CompiledPattern> ────────────────────
    // Type witness: extracting .patterns yields Vec<CompiledPattern>.
    let _check: fn(CompiledMatchArm) -> Vec<CompiledPattern> = |arm| arm.patterns;

    let _ = (wildcard, variant_pat, bind_pat);
}

#[test]
fn ri_literal_flat_and_module_path() {
    // `.ri` source-literal serialization (task #5095). γ's MCP edit path
    // depends on this surface, so pin it at compile time rather than
    // incidentally.
    let v = Value::length(0.08);
    assert_eq!(value_to_ri_literal(&v).unwrap(), "80mm");
    assert_eq!(value_to_ri_literal_mod(&v).unwrap(), "80mm");
    assert_eq!(
        value_to_ri_literal_with_unit(&v, Some("cm")).unwrap(),
        "8cm"
    );
    assert_eq!(
        value_to_ri_literal_with_unit_mod(&v, None).unwrap(),
        "80mm"
    );

    let e: RiLiteralError = value_to_ri_literal(&Value::Undef).unwrap_err();
    let e2: RiLiteralErrorMod = value_to_ri_literal_mod(&Value::Undef).unwrap_err();
    assert_eq!(e, e2);
    assert_eq!(
        e,
        RiLiteralError::UnsupportedValueKind { kind: "Undef" }
    );

    // The opt-in COMPOUND regime (task #6400), in both spellings. The
    // `UnitScope` argument is what a caller must consciously supply to assert
    // the target module's registry seeds the SI base symbols, so its
    // reachability is part of the contract, not incidental.
    //
    // The annotation below is load-bearing: it fails to compile if the scope
    // parameter is dropped, reordered, or widened to a non-`Copy` handle.
    let in_scope: fn(&Value, Option<&str>, UnitScope) -> Result<String, RiLiteralError> =
        value_to_ri_literal_in_scope;
    let area = Value::Scalar {
        si_value: 2.5,
        dimension: reify_core::DimensionVector::AREA,
    };
    let seeded = in_scope(&area, None, UnitScope::SiBaseUnitsSeeded);
    assert!(seeded.is_ok(), "AREA must be emittable under SiBaseUnitsSeeded");
    assert_eq!(
        value_to_ri_literal_in_scope_mod(&area, None, UnitScopeMod::SiBaseUnitsSeeded),
        seeded
    );
    // …and the shipped scope is unchanged.
    assert_eq!(
        in_scope(&area, None, UnitScope::BareBuiltinsOnly),
        value_to_ri_literal(&area)
    );
    assert_eq!(UnitScope::BareBuiltinsOnly, UnitScopeMod::BareBuiltinsOnly);
}


// ═════════════════════════════════════════════════════════════════════════════
// PROVISIONAL SURFACE — NOT part of the pinned contract above.
//
// Everything below is a surface widened ahead of a consumer that has not
// landed. It is recorded here so the widening is visible and its behavioural
// shape is not silently wrong — NOT to freeze it. Narrowing one of these items
// back is a normal private-helper edit, not an API break: delete its `use`
// lines and its test together and move on. Do not migrate an item up into the
// contract without an explicit decision that its shape has settled.
// ═════════════════════════════════════════════════════════════════════════════

use reify_ir::dimension_unit_label;
use reify_ir::value::dimension_unit_label as dimension_unit_label_mod;

/// PROVISIONAL (see the banner above). Task λ (#5788) §11 Q2:
/// `dimension_unit_label` is reachable CROSS-CRATE, in both spellings, and
/// returns contract C2's ASCII exponent alphabet.
///
/// §11 Q2 offered two resolutions — widen to `pub` (its suggested one) or keep
/// it private and assert S3 structurally — and delegated the choice to λ/μ. λ
/// took the suggested one, so task μ can observe S3 directly instead of through
/// a structural proxy.
///
/// Task #6674 landed the first real call site — `Value`'s `Display` impl, which
/// sources the `reify eval` cell's unit label from this function — so the
/// SIGNATURE is no longer unexercised. That consumer is IN-CRATE, so it says
/// nothing about the part this file actually records: the CROSS-CRATE `pub`
/// widening λ made for μ still has no non-test caller outside the crate. This
/// therefore stays below the banner rather than moving into the contract — it
/// remains a visibility RECORD, not a stability promise, and narrowing back to
/// `pub(crate)` would still be a normal edit.
///
/// WHY the record has to live in an integration test at all. This is a
/// *visibility* assertion, and visibility is only observable from OUTSIDE the
/// crate — an in-crate `#[cfg(test)] mod tests` can call a private `fn` and
/// would pass vacuously no matter what the item's visibility said. `tests/`
/// compiles as a separate crate, so the two `use` lines above are the
/// assertion: while `dimension_unit_label` was a private top-level `fn` in
/// `value.rs`, neither resolved and this file failed to BUILD with E0603. That
/// build failure was the RED.
///
/// Both spellings are recorded because lib.rs exports each module as `pub mod`
/// AND re-exports its symbols at the crate root — recording only one would let
/// the other rot silently.
#[test]
fn dimension_unit_label_reachable_cross_crate_with_ascii_labels() {
    assert_eq!(dimension_unit_label(&DimensionVector::AREA), "m^2");
    assert_eq!(dimension_unit_label(&DimensionVector::VOLUME), "m^3");

    // Both spellings name the same function.
    assert_eq!(
        dimension_unit_label(&DimensionVector::AREA),
        dimension_unit_label_mod(&DimensionVector::AREA)
    );
}

use reify_ir::SolutionSet;
use reify_ir::completeness::SolutionSet as SolutionSetMod;

/// PROVISIONAL (see the banner above). `SolutionSet` lands with the
/// solution-set-completeness carrier at task α (#6706), but **nothing consumes it
/// yet**: `RankedSolveResult::Ranked` carries a bare `completeness` field, not a
/// `SolutionSet`, and the first real consumers are ζ #6711 → #6902 (box-based basin
/// identity, which supplies the deduplicated `solutions` this struct's
/// `proven_count`/`unique` presuppose) and PRD 2 θ #5474 (rendering the composed
/// verdict).
///
/// It is recorded here rather than in the contract precisely because of that gap:
/// the widening should be VISIBLE — this file exists to make an
/// exported-ahead-of-its-consumer surface legible — without being frozen before a
/// call site has exercised it. If ζ finds the pairing wants a different shape,
/// narrowing it back is a normal edit: delete these two `use` lines and this test.
///
/// Both spellings are recorded because lib.rs exports the module as `pub mod` AND
/// re-exports the symbol at the crate root; recording only one would let the other
/// rot silently.
#[test]
fn solution_set_provisional_surface() {
    let _: fn() -> Option<SolutionSet> = || None;
    let _: fn() -> Option<SolutionSetMod> = || None;
}
