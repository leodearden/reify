//! Compiled IR and runtime vocabulary for Reify.
//!
//! This is the Phase 3 crate introduced in
//! `docs/prds/core-ast-ir-layering.md` (task ζ). It contains the 15 modules
//! that model *compiled, runtime-level* representations — resolved identifiers,
//! typed values, geometry handles, constraint solvers, warm-start state, etc.
//!
//! # B3 invariant
//!
//! This crate MUST have exactly two `reify-*` dependencies: `reify-core` and
//! `reify-ast`. No other intra-workspace `reify-*` dependency is permitted.
//! The structural invariant is locked in by
//! `crates/reify-ir/tests/dag_invariant.rs`, which reads `Cargo.toml` directly
//! and asserts both conditions. The workspace-wide assertion
//! (`scripts/assert-crate-dag.sh`) arrives under task η per PRD §10.

// `Value` carries a `SampledField` whose `oob_emitted: AtomicBool` introduces
// interior mutability that does NOT participate in `PartialEq`/`Ord`/`Hash`/
// `content_hash`. `BTreeMap<Value, _>` (notably `Value::Map`) therefore preserves
// its ordering invariants, but `clippy::mutable_key_type` still fires. See
// `value.rs::SampledField` for the full rationale.
#![allow(clippy::mutable_key_type)]

pub mod annotation;
pub mod arg_acceptance;
pub mod boundary_attachment;
pub mod color;
pub mod completeness;
pub mod constraint;
pub mod dense_sdf;
pub mod direction;
pub mod direction_decode;
pub mod expr;
pub mod geometry;
mod geometry_id;
pub mod indeterminate;
pub mod kernel_validation;
pub mod node_traits;
pub mod persistent;
pub mod product_tree;
pub mod provenance;
pub mod ranked;
pub mod realized_query;
pub mod resolution_profile;
pub mod ri_literal;
pub mod sampled;
pub mod solve_termination;
pub mod structure_registry;
pub mod structure_type_id;
#[cfg(test)]
mod test_rng;
pub mod traits;
pub mod value;
mod value_deep;
pub mod warm;
pub mod warm_registry;

// ── flat root re-exports ─────────────────────────────────────────────────────
// Mirrors the flat surface previously at the reify-types lib root for these 15
// modules. Allows `reify_ir::Value` alongside the module-path form
// `reify_ir::value::Value`.

pub use annotation::{Annotation, AnnotationArg, AnnotationArgValue, has_test_annotation};
pub use color::Rgb8;
pub use dense_sdf::{DenseSdfGrid, ImplicitGridError, ImplicitOptions};
pub use direction::{DirectionFault, UnitVec3};
pub use direction_decode::{
    DecodeDirectionError, NotARotation, basis_quaternion, decode_direction, frame_basis,
};
pub use boundary_attachment::{BoundaryAssociation, NodeAttachment};
pub use geometry::boundary_topology::{
    BoundaryTopology, EdgeKind, EdgePath, NodeFaceIncidence, TessellatedBody, TopologyBuildError,
    TopologyInvariant,
};
pub use constraint::{
    AutoParam, ComputeDispatch, ComputeDispatchFailure, ComputeDispatchOutcome,
    ConstraintChecker, ConstraintDiagnostics, ConstraintDomain,
    ConstraintInput, ConstraintResult, ConstraintSolver, DimensionIncoherence,
    ObjectiveCombination, ObjectiveProvenance, ObjectiveSense, ObjectiveSet, ObjectiveTerm,
    OptimizedImpl, OptimizedImplInput, OptimizedImplOutput, ResolutionProblem, SolveResult,
    TermContribution, dimension_of, objective_terms_coherent,
};
pub use resolution_profile::{IterationBudget, ResolutionProfile, StalenessPolicy};
pub use solve_termination::{
    BudgetExhaustion, InfeasibilityCertificate, NonFiniteEntry, NonFiniteEvaluation,
    ResidualSource, RowBlame, SolveFailureCause, SolveStall,
};
pub use expr::{
    BinOp, CompiledExpr, CompiledExprKind, CompiledFnBody, CompiledFunction, CompiledMatchArm,
    CompiledPattern, CtorGeometryLet, DeterminacyPredicateKind, ResolvedFunction, SelectorKind, TAG_AD_HOC_SELECTOR,
    TAG_BIN_OP, TAG_CONDITIONAL, TAG_DETERMINACY_PREDICATE, TAG_FUNCTION_CALL, TAG_INDEX_ACCESS,
    TAG_LAMBDA, TAG_LIST_LITERAL, TAG_LITERAL, TAG_MAP_LITERAL, TAG_MATCH, TAG_META_ACCESS,
    TAG_METHOD_CALL, TAG_OPTION_NONE, TAG_OPTION_SOME, TAG_QUANTIFIER, TAG_RANGE_CONSTRUCTOR,
    TAG_REFLECTIVE_CELL_LIST, TAG_RESOLVE_SELECTOR, TAG_SET_LITERAL, TAG_UN_OP,
    TAG_USER_FUNCTION_CALL, TAG_VALUE_REF, UnOp,
};
pub use geometry::{
    AttributeHistory, AxisSign, BRepKind, BooleanOpHistoryRecords, BooleanOpParents,
    BooleanOpParentsError, CapKind, CapabilityDescriptor, DEFAULT_CONTAINS_TOLERANCE_M,
    DEFAULT_GEO_EQUIV_SAMPLE_COUNT, DEFAULT_POINT_ON_SHAPE_TOLERANCE_M,
    DeletedRecord, EdgeCurveKind, ElementOrderTag, ExportError, ExportFormat, ExportOptions,
    ExportWarning, FaceSurfaceKind,
    FeatureId, GeometryError, GeometryHandle, GeometryHandleId,
    GeometryKernel, GeometryOp, GeometryQuery, HistoryRecord, KernelAttributeHook,
    KernelAttributeOutcome, KernelHandle, KernelId, KernelRegistration, LocalFeatureOpHistoryRecords,
    LoftOpHistoryRecords, Mesh, ModEntry, Operation, ThreeMfOptions, ThreeMfWarning, write_3mf, write_stl_ascii, write_stl_binary,
    QueryCapability, QueryError, ReprKind, ResultFaceDescriptor, Role, StepSchema, SweepOpHistoryRecords, TessError,
    TopologyAttribute, TopologyAttributeTable, VolumeConnectivity, VolumeMesh, VoxelResolution, debug_assert_query_many_invariant,
    unsupported_dense_sdf_ingest,
};
pub use indeterminate::{
    ComputeFailureKind, IndeterminateReason, RefusedOperation, StructuralReason, TransientReason,
};
pub use kernel_validation::{
    BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE, SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE,
    check_length_field, non_length_kernel_field_message, non_numeric_kernel_field_message,
};
// TEST-ONLY arming facility for the C4 length tripwire. Hidden from the
// advertised API surface of a crate 13+ crates depend on: arming from
// production code would, in a debug build, turn every legacy bare-`Value`
// kernel op on that thread into a panic (the PRD D5 breakage the
// default-disarmed design exists to avoid). See
// `kernel_validation::arm_length_tripwire_assert`.
#[doc(hidden)]
pub use kernel_validation::{
    LengthTripwireAssertGuard, arm_length_tripwire_assert, length_tripwire_assert_armed,
};
pub use node_traits::{HasNodeKind, NodeKind, NodeTraits, NodeTraitsMap};
pub use persistent::PersistentMap;
pub use product_tree::{
    Component, Placement, ProductKind, ProductNode, ProductRef, ProductTree, ProductTreeError,
};
pub use provenance::{FieldImportProvenance, SnapshotProvenance};
pub use completeness::{Completeness, PartialReason, SolutionSet};
pub use ranked::{BestFoundReason, OptimalityStatus, RankedCandidate, RankedSolveResult};
pub use structure_registry::{StructureMeta, StructureRegistry};
pub use structure_type_id::StructureTypeId;
pub use traits::{EnumDef, EnumVariantDef, VariantPayload, TraitBound, TraitDef, TraitMember, TraitRef, TypeParam};
pub use ri_literal::{RiLiteralError, value_to_ri_literal, value_to_ri_literal_with_unit};
pub use value::{
    DeterminacyState, ErrorRef, EvalError, FieldSourceKind, Freshness, InterpolationKind,
    KeyedMember, MATERIALIZED_ANNOTATIONS_KEY, MaterializedAnnotation, MemberKey, RegionRef,
    ResultRef, SOURCE_SPAN_KEY, SampledField, SampledGridKind, Satisfaction,
    StructureInstanceData, UndefCause, Value, ValueMap, dimension_unit_label, keyed_member_cell,
    quaternion_is_finite,
};
pub use warm::{OpaqueState, WarmStartable};
pub use warm_registry::{WarmStartableRegistration, WarmStartableRegistry};
