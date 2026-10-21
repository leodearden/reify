pub mod boundary_topology;

use std::collections::HashMap;
use std::fmt;

use reify_core::hash::ContentHash;
use crate::boundary_attachment::BoundaryAssociation;
use crate::value::{SampledField, Value};
use boundary_topology::{TessellatedBody, TopologyBuildError};

/// Unique identifier for a geometry handle within a kernel session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeometryHandleId(pub u64);

impl GeometryHandleId {
    /// Sentinel value representing a failed geometry operation.
    ///
    /// Pushed into `step_handles` when `compile_geometry_op` returns `None`
    /// to maintain step index alignment so independent subsequent ops can
    /// still be attempted. No real geometry kernel allocates handle ID
    /// `u64::MAX` (kernels start from 1 and increment).
    pub const INVALID: GeometryHandleId = GeometryHandleId(u64::MAX);

    /// Compute a content hash for incremental caching.
    /// Domain-separated with tag byte [11] followed by the id as le_bytes.
    /// This serves as a proxy hash since OCCT shapes can't be hashed directly.
    pub fn content_hash(&self) -> ContentHash {
        debug_assert_ne!(self.0, u64::MAX, "INVALID handle must not be hashed");
        let mut buf = [0u8; 9];
        buf[0] = 11;
        buf[1..].copy_from_slice(&self.0.to_le_bytes());
        ContentHash::of(&buf)
    }
}

/// Typed kernel discriminator — re-exported from `reify_core`, which is the
/// single authoritative definition.
///
/// The canonical type lives at `reify_core::kernel::KernelId` and is re-exported
/// here so that existing paths (`reify_ir::KernelId`,
/// `reify_ir::geometry::KernelId`) continue to resolve, while reify-eval's
/// dispatcher and engine_build compile unchanged.
///
/// See `reify_core::kernel::KernelId` for full documentation, including the
/// determinism contract (derived `Ord` == dispatcher `BTreeMap` registry-name
/// iteration order) and the `#[non_exhaustive]` / `ALL` extensibility contract.
pub use reify_core::KernelId;

/// A geometry handle tagged with the kernel that produced it.
///
/// Pairs an opaque [`GeometryHandleId`] with the [`KernelId`] of the kernel
/// session that allocated it, so the executor can route a handle back to the
/// right kernel for follow-on operations. `Copy + Eq + Hash`, so it serves as
/// a `reify_eval::RealizationCache` value or a `HashMap` key/value directly.
/// Per-kernel trait methods keep operating on the bare
/// [`GeometryHandleId`]; the executor projects [`KernelHandle::id`] before a
/// trait call and re-wraps the result with that kernel's [`KernelId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KernelHandle {
    /// The kernel that produced (and owns) `id`.
    pub kernel: KernelId,
    /// The kernel-local geometry handle.
    pub id: GeometryHandleId,
}

#[cfg(test)]
mod kernel_id_tests {
    use super::*;

    /// `KernelHandle` pairs a `KernelId` with a `GeometryHandleId` and
    /// is a `Copy + Eq + Hash` value (usable as a `HashMap` key).
    #[test]
    fn kernel_handle_pairs_kernel_and_id() {
        use std::collections::HashMap;

        let h = KernelHandle {
            kernel: KernelId::Manifold,
            id: GeometryHandleId(5),
        };

        // Field access projects both halves of the pair.
        assert_eq!(h.kernel, KernelId::Manifold);
        assert_eq!(h.id, GeometryHandleId(5));

        // Copy semantics: `h` stays usable after being copied into `copy`.
        let copy = h;
        assert_eq!(copy, h);

        // Two identical handles are equal.
        let same = KernelHandle {
            kernel: KernelId::Manifold,
            id: GeometryHandleId(5),
        };
        assert_eq!(h, same);

        // Differing kernel OR id breaks equality.
        let diff_kernel = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(5),
        };
        let diff_id = KernelHandle {
            kernel: KernelId::Manifold,
            id: GeometryHandleId(6),
        };
        assert_ne!(h, diff_kernel);
        assert_ne!(h, diff_id);

        // Usable as a HashMap key (Eq + Hash): lookup by an equal handle hits,
        // a differing handle misses.
        let mut map: HashMap<KernelHandle, &str> = HashMap::new();
        map.insert(h, "bracket");
        assert_eq!(map.get(&same), Some(&"bracket"));
        assert_eq!(map.get(&diff_kernel), None);
        assert_eq!(map.get(&diff_id), None);
    }
}

/// An opaque handle to a geometry object managed by a kernel.
#[derive(Debug, Clone)]
pub struct GeometryHandle {
    pub id: GeometryHandleId,
    /// B-rep sub-shape classification for this handle.
    ///
    /// `Some(BRepKind::*)` for B-rep kernels (OCCT / OpenCASCADE) where
    /// sub-shape classification is meaningful (Solid, Shell, Wire, Compound,
    /// Edge, Face). `None` for non-B-rep kernels (Mesh/Sdf/Voxel/VolumeMesh
    /// families per [`ReprKind`]) where no B-rep sub-shape exists.
    ///
    /// Use [`ReprKind`] for the coarse kernel-family classifier; `repr` is
    /// only populated when the kernel is a genuine B-rep kernel (OCCT).
    pub repr: Option<BRepKind>,
}

/// B-rep sub-shape classifier for geometry handles managed by the OCCT kernel.
///
/// Renamed from `ReprKind` (task 2640) to free the `ReprKind` name for the
/// multi-kernel coarse classifier (`BRep | Mesh | Sdf | Voxel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BRepKind {
    /// B-rep solid.
    Solid,
    /// Shell (open or closed).
    Shell,
    /// Wire.
    Wire,
    /// Compound of multiple shapes.
    Compound,
    /// Single edge — produced by `extract_edges`.
    ///
    /// Distinct from `Wire` (which is a sequence of edges joined end-to-end).
    Edge,
    /// Single face — produced by `extract_faces`.
    ///
    /// Distinct from `Shell` (which is a collection of faces, possibly closed).
    Face,
    /// Single vertex — produced by `extract_vertices`.
    ///
    /// Distinct from `Wire`/`Shell`/`Solid` (higher-dimensional aggregates).
    /// 0-dimensional analogue of `Edge` (1-D) / `Face` (2-D). Registered by
    /// `OcctKernel::extract_vertices` (task B) for each `TopoDS_Vertex`
    /// enumerated by `TopExp::MapShapes(.., TopAbs_VERTEX, ..)`.
    Vertex,
}

/// Multi-kernel representation family classifier.
///
/// Classifies the broad representation family a geometry handle belongs to,
/// independent of any particular kernel's internal sub-shape hierarchy.
/// Use this as the outer key of [`crate::RealizationCache`] (together with
/// `entity_id` and tolerance) to keep per-family caches isolated.
///
/// Defined in PRD `docs/prds/v0_2/multi-kernel.md` "Resolved design decisions":
/// four variants at the kernel-family level. Extensible in non-breaking minor
/// versions — match arms should always include a catch-all to remain forward-
/// compatible once this enum is stabilised.
///
/// See also [`BRepKind`] for the finer-grained B-rep sub-shape classifier
/// (Solid / Shell / Wire / Compound / Edge / Face) used by the OCCT kernel.
///
/// `Ord` / `PartialOrd` are derived (in declaration order: BRep < Mesh < Sdf
/// < Voxel < VolumeMesh) so the dispatcher can seed its BFS frontier in a
/// deterministic order via `BTreeSet<ReprKind>` even when the caller passes
/// `&HashSet<ReprKind>` of `available` reprs. Without this, the seeding loop
/// would inherit HashMap salt order and selection across multi-seed cases
/// would depend on hashing rather than the registered kernel set, breaking
/// the PRD's "Selection deterministic" contract.
///
/// `VolumeMesh` is appended last in the v0.3 extension so the existing
/// `BRep < Mesh < Sdf < Voxel` ordering stays unchanged for callers that
/// pass legacy four-variant `available` sets — kernel selection on the
/// surface-mesh path remains bit-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum ReprKind {
    /// Boundary-representation solid (OCCT / OpenCASCADE B-rep kernel).
    ///
    /// `Default` is implemented with `BRep` as the `#[default]` variant
    /// (the v0.2 baseline) so that `strum::EnumIter` can synthesise the
    /// data-carrying `Operation::Convert { from: ReprKind }` variant via
    /// `ReprKind::default()` when iterating over `Operation` variants
    /// (classifier completeness test, task 4049).
    ///
    /// **Do not use `ReprKind::default()` in production demand or kernel-
    /// selection logic.** A silent default to BRep there would mask a
    /// missing-repr case rather than surfacing it as a diagnostic.
    #[default]
    BRep,
    /// Surface mesh (triangle or quad mesh, e.g. Manifold).
    Mesh,
    /// Signed-distance field / implicit surface (e.g. Fidget).
    Sdf,
    /// Volumetric voxel grid (e.g. OpenVDB).
    Voxel,
    /// Volumetric tetrahedral mesh (e.g. Gmsh HXT). Distinct from [`ReprKind::Mesh`]
    /// (boundary-only triangulation) — `VolumeMesh` carries interior tet
    /// elements for FEA assembly. Produced by the v0.3 surface→volume
    /// meshing pipeline (`reify-kernel-gmsh`).
    VolumeMesh,
}

/// Multi-kernel operation classifier.
///
/// Names every operation a geometry kernel might claim to support. The pair
/// `(Operation, ReprKind)` in [`CapabilityDescriptor::supports`] reads as
/// "this kernel can perform `Operation` and produce `ReprKind`". For ops
/// that consume a geometric input — Booleans, Modify, Transform,
/// Pattern — the `ReprKind` is **both** the input repr the kernel
/// consumes and the output repr it produces. This mirrors the dispatcher's `current_repr == demanded`
/// final-stage probe in `crates/reify-eval/src/dispatcher.rs`: the gate
/// fires only when the currently-realised repr already equals `demanded`,
/// which by this invariant is also the repr the kernel expects on input.
/// For ops with no geometric input — Primitives, Curves, and all eight
/// profile-consuming Sweep variants — the `ReprKind` names only the
/// produced output repr; callers signal this by passing
/// `available = {demanded}` so the BFS treats the demanded repr as
/// trivially in scope without a conversion step. All current Sweep
/// variants (SweepExtrude, SweepRevolve, etc.) consume a 2D
/// curve/profile not tracked in the `ReprKind` lattice, so e.g.
/// `(SweepExtrude, BRep)` for an OCCT adapter means "produces a BRep
/// body"; callers pass `available = {BRep}` accordingly. Curve ops
/// (CurveArc, CurveHelix, etc.) produce BRep edges/wires in OCCT (the
/// only kernel currently registering Curve ops); adapters declare
/// `(CurveArc, BRep)` and similar, and callers pass
/// `available = {demanded}` since curve inputs are scalar parameters,
/// not [`ReprKind`]-tracked geometry. (The v0.2 dispatcher tests do
/// not yet exercise Curve dispatch; this is forward-looking for
/// kernel-adapter authors.) For
/// [`Operation::Convert { from }`] entries, `from` is the
/// input repr and the second tuple element is the output repr — the only
/// shape where the two diverge. Conversions
/// across representation families are modelled here as
/// [`Operation::Convert { from }`] so that the dispatcher's BFS can expand
/// across reprs uniformly over a single feasibility table (PRD
/// `docs/prds/v0_2/multi-kernel.md` "Capability descriptor": `supports:
/// Vec<(Operation, ReprKind)>` is the single feasibility table — no separate
/// `conversions` field).
///
/// Variants enumerate the v0.1 op surface (Booleans×3, Primitives×4,
/// Modify×5, Transform×4, Pattern×5, Sweep×8, Curve×6) plus the v0.2
/// multi-kernel `Convert { from }` variant (one logical entry per source
/// `ReprKind`). Each variant is a coarse op classifier: parameters that vary
/// per call site (e.g. fillet radius, sphere centre) live on
/// [`GeometryOp`], not here. This enum is `Hash + Eq + Copy + Debug` so it
/// can act as a `HashMap`/`BTreeMap` key in the dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, strum::EnumIter)]
pub enum Operation {
    // ── Booleans ─────────────────────────────────────────────────────────────
    /// Boolean union of two solids/meshes/SDFs.
    BooleanUnion,
    /// Boolean difference (left − right).
    BooleanDifference,
    /// Boolean intersection.
    BooleanIntersection,

    // ── Primitives ───────────────────────────────────────────────────────────
    /// Box primitive (centred at origin, axis-aligned).
    PrimitiveBox,
    /// Cylinder primitive (along Z axis).
    PrimitiveCylinder,
    /// Sphere primitive.
    PrimitiveSphere,
    /// Tube primitive (hollow cylinder).
    PrimitiveTube,
    /// Cone (or frustum) primitive along Z axis.
    PrimitiveCone,
    /// Wedge (trapezoidal prism) primitive with bbox corner at origin.
    PrimitiveWedge,
    /// Torus primitive (ring about the Z axis; non-convex).
    PrimitiveTorus,
    /// Half-space primitive (unbounded solid on one side of a plane).
    PrimitiveHalfSpace,

    // ── Modify (local edits to a single shape) ──────────────────────────────
    /// Fillet (round) edges by radius.
    ModifyFillet,
    /// Chamfer edges by distance.
    ModifyChamfer,
    /// Shell (hollow out) by thickness.
    ModifyShell,
    /// Draft faces by angle.
    ModifyDraft,
    /// Thicken a surface by offset.
    ModifyThicken,
    /// Offset a face ±width/2 and cap into a centered slab solid.
    ModifyZoneSlab,
    /// Offset a solid outward/inward by distance.
    ModifyOffsetSolid,
    /// Offset a surface along its normal by distance (Skin/surface mode).
    ModifyOffsetSurface,
    /// Offset a planar curve by distance, producing a fresh curve.
    ModifyOffsetCurve,

    // ── Transform (rigid / scale) ───────────────────────────────────────────
    /// Translate by vector.
    TransformTranslate,
    /// Rotate around an axis (origin-centred).
    TransformRotate,
    /// Scale (uniform or non-uniform).
    TransformScale,
    /// Rotate around an arbitrary axis.
    TransformRotateAround,
    /// Apply a fully-evaluated rigid transform (unit quaternion + translation)
    /// via TopLoc_Location. Backs the `GeometryOp::ApplyTransform` IR op
    /// emitted by sub-placement / FK frames.
    TransformApplyTransform,
    /// Apply a fully-evaluated general affine map (3×3 dimensionless linear +
    /// Length translation) via gp_GTrsf. Backs the `GeometryOp::AffineApply`
    /// IR op emitted by `affine_apply`. Distinct from `TransformApplyTransform`
    /// (rigid-only, gp_Trsf): this variant carries a non-rigid map (scale,
    /// shear, reflection).
    TransformAffineApply,

    // ── Pattern (replicate) ─────────────────────────────────────────────────
    /// Linear pattern along an axis.
    PatternLinear,
    /// Circular pattern around an axis.
    PatternCircular,
    /// Mirror across a plane.
    PatternMirror,
    /// Linear pattern along two axes (grid).
    PatternLinear2D,
    /// Arbitrary placement list.
    PatternArbitrary,

    // ── Sweep (extrude / revolve / loft / pipe) ─────────────────────────────
    /// Loft through a sequence of profiles.
    SweepLoft,
    /// Extrude a profile linearly.
    SweepExtrude,
    /// Revolve a profile around an axis.
    SweepRevolve,
    /// Sweep a profile along a path.
    SweepSweep,
    /// Symmetric extrude (both directions).
    SweepExtrudeSymmetric,
    /// Infinite extrude: extrude a profile to (semi-)infinity along an axis,
    /// yielding an UNBOUNDED solid.
    SweepExtrudeInfinite,
    /// Sweep with explicit guide rails.
    SweepSweepGuided,
    /// Loft with explicit guide rails.
    SweepLoftGuided,
    /// Pipe along a path.
    SweepPipe,

    // ── Curve (1D primitives) ───────────────────────────────────────────────
    /// Line segment.
    CurveLineSegment,
    /// Arc.
    CurveArc,
    /// Helix.
    CurveHelix,
    /// Interpolated curve through points.
    CurveInterpCurve,
    /// Bezier curve from control points.
    CurveBezierCurve,
    /// NURBS curve.
    CurveNurbsCurve,

    // ── Profile (2D face producers) ─────────────────────────────────────────
    /// Axis-aligned rectangular face centred at origin in the XY plane.
    ProfileRectangle,
    /// Circular face (disk) centred at origin in the XY plane.
    ProfileCircle,
    /// Closed planar polygon face in the XY plane (variadic vertex list).
    ProfilePolygon,
    /// Ellipse face (filled ellipse disk) centred at origin in the XY plane.
    ProfileEllipse,

    // ── Surface (free-form, non-planar producers) ────────────────────────────
    /// NURBS surface (free-form patch, non-planar, non-closed).
    SurfaceNurbs,
    /// Isosurface extraction (marching cubes) from a voxel grid — the
    /// Voxel→Mesh anchor op (task 4999, PRD
    /// `docs/prds/v0_3/voxel-to-mesh-surfacing.md`). Classified Voxel-only-input
    /// (see `classify_op_input_reprs` in `reify-eval/src/engine_build.rs`);
    /// never a terminal `OcctKernel::execute()` target (C-1) — realized via a
    /// Voxel→Mesh conversion edge feeding this Mesh-repr anchor.
    Surface,

    // ── Convert (representation change) ─────────────────────────────────────
    /// Convert geometry from one [`ReprKind`] family to another. The pair
    /// `(Convert { from: BRep }, Mesh)` in a kernel's `supports` table reads
    /// as "this kernel can convert BRep input to Mesh output" (e.g. OCCT
    /// tessellation). The destination repr is the second element of the
    /// `supports` tuple, not encoded here.
    Convert { from: ReprKind },
}

/// Per-kernel feasibility table for v0.2 multi-kernel dispatch.
///
/// Each entry `(op, repr)` in [`Self::supports`] declares that this kernel
/// can perform `op` and produce a result of representation family `repr`.
/// Conversions are encoded as [`Operation::Convert { from }`] so the
/// dispatcher's BFS can expand across reprs uniformly over a single table.
///
/// PRD `docs/prds/v0_2/multi-kernel.md` "Capability descriptor": the
/// descriptor is a feasibility table only — there is no `cost_hint`, no
/// `error_factor`, and no separate `conversions` field. The dispatcher in
/// `crates/reify-eval/src/dispatcher.rs` ranks plans by conversion-stage
/// count alone, with lexicographic tie-breaking on the registered kernel
/// name.
///
/// Co-located with [`ReprKind`] and [`GeometryKernel`] so that future
/// kernel-adapter crates (`-manifold`, `-fidget`, `-openvdb`) — which
/// depend on `reify-types` for the dependency-inverted `GeometryKernel`
/// trait but deliberately NOT on `reify-compiler` or `reify-eval` — can
/// construct descriptors without pulling in dispatch logic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityDescriptor {
    /// The pairs `(op, repr)` this kernel claims to support.
    ///
    /// For ops that consume a geometric input (Booleans, Modify, Transform,
    /// Pattern), `repr` is **both** the input repr the kernel consumes and
    /// the output repr it produces. The
    /// dispatcher's `current_repr == demanded` gate
    /// (in `crates/reify-eval/src/dispatcher.rs`) confirms both
    /// simultaneously: the popped repr must equal `demanded`, and by this
    /// invariant that same equality also confirms the kernel's expected input
    /// repr. A kernel that converts `Mesh` input to a `BRep` result for
    /// [`Operation::BooleanUnion`] MUST NOT declare `(BooleanUnion, BRep)` —
    /// that entry reads as BRep→BRep. Declare
    /// `(Convert { from: Mesh }, BRep)` instead and let the dispatcher chain
    /// the conversion before a BRep-native union kernel.
    ///
    /// For ops with no geometric input — Primitives, Curves, and all
    /// profile-consuming Sweep variants — `repr` names only the produced
    /// output repr; callers signal this by passing `available = {demanded}`
    /// so the BFS treats the demanded repr as trivially in scope. All
    /// current Sweep variants consume a 2D profile/curve not tracked in
    /// the `ReprKind` lattice, so e.g. `(SweepExtrude, BRep)` names only
    /// the produced body repr. Curve ops declare the produced edge/wire
    /// repr — `BRep` in OCCT (the only kernel registering Curve ops in
    /// v0.2); callers pass `available = {demanded}` since curve inputs
    /// are scalar parameters, not [`ReprKind`]-tracked geometry.
    ///
    /// For [`Operation::Convert { from }`] entries, `from` is the input repr
    /// and the second tuple element is the output repr — the only shape where
    /// the two diverge. See the [`Operation::Convert`] variant doc for an
    /// example.
    pub supports: Vec<(Operation, ReprKind)>,
}

impl CapabilityDescriptor {
    /// Return `true` iff this descriptor's [`Self::supports`] table contains
    /// the exact pair `(op, repr)`.
    ///
    /// O(n) linear scan over `self.supports`. The table is small (4 kernels
    /// × ~10–50 entries each in v0.2), and scan order does not matter
    /// because the dispatcher already enumerates kernels in lexicographic
    /// `BTreeMap` order. Hiding the storage shape behind this helper keeps
    /// callers unconcerned with whether the underlying container changes
    /// (e.g. to a `HashSet<(Operation, ReprKind)>` for larger tables).
    pub fn supports(&self, op: Operation, repr: ReprKind) -> bool {
        self.supports.iter().any(|&(o, r)| o == op && r == repr)
    }

    /// Return `true` iff at least one entry's *output* repr — the second tuple
    /// element — equals `repr`.
    ///
    /// For [`Operation::Convert { from }`] entries the `from` field encodes the
    /// *input* repr; only the second tuple element (the produced output repr) is
    /// inspected here.  Concretely, a tessellation-only kernel declaring
    /// `(Convert { from: BRep }, Mesh)` reports `supports_any_repr(BRep)` as
    /// **false** — BRep is the FROM input, not the produced output.
    ///
    /// O(n) linear scan over `self.supports`.  The table is small (4 kernels ×
    /// ~10–50 entries each in v0.2), so no index is maintained.  Hiding the
    /// storage shape behind this helper keeps callers unconcerned with whether
    /// the underlying container changes (e.g. to a `HashSet<(Operation,
    /// ReprKind)>` for larger tables).
    ///
    /// # Callers
    ///
    /// - `pick_lexmin_brep_kernel_in` in `reify-eval` calls this with
    ///   `repr = ReprKind::BRep` to select a BRep-capable kernel during engine
    ///   construction.
    /// - Future v0.3 dispatcher-selection may key on `Mesh`, `Sdf`, or
    ///   `VolumeMesh` using the same predicate.
    pub fn supports_any_repr(&self, repr: ReprKind) -> bool {
        self.supports.iter().any(|&(_, r)| r == repr)
    }
}

/// Static registration record for a v0.2 multi-kernel adapter.
///
/// Per the PRD `docs/prds/v0_2/multi-kernel.md` "Resolved design decisions",
/// each kernel adapter crate (`reify-kernel-occt`, future `-manifold`,
/// `-fidget`, `-openvdb`) submits one of these via `inventory::submit!{ ... }`.
/// At engine startup, `reify_eval::collect_registry()` iterates
/// [`inventory::iter::<KernelRegistration>`] and materialises a
/// `BTreeMap<String, CapabilityDescriptor>` whose lexicographic key order
/// matches the dispatcher's tie-break contract
/// (see `crates/reify-eval/src/dispatcher.rs`).
///
/// # Field shapes
///
/// - `name: &'static str` — the kernel's stable identifier, used as the
///   BTreeMap key in the dispatcher registry. Lexicographic ordering of
///   `name` provides the deterministic tie-break required by the PRD's
///   "Selection deterministic given pinned runtime configuration" contract.
/// - `descriptor: fn() -> CapabilityDescriptor` — a function pointer that
///   builds the kernel's feasibility table on demand. Returns by value
///   (owned) because `CapabilityDescriptor::supports` is `Vec<...>` and
///   `Vec::push` is non-const, so a `&'static CapabilityDescriptor` would
///   require `LazyLock` indirection. Called once per `collect_registry()`
///   invocation (at engine startup), not per geometry op.
/// - `factory: fn() -> Box<dyn GeometryKernel>` — instantiates a fresh
///   kernel handle. The new
///   `Engine::with_registered_kernel(checker)` constructor calls this
///   exactly once, after iterating the registry.
///
/// # Co-location rationale
///
/// Co-located with [`CapabilityDescriptor`] (and [`GeometryKernel`]) for the
/// same dependency-inversion reason: kernel adapter crates depend on
/// `reify-types` for the trait/types they implement, but deliberately NOT
/// on `reify-compiler` or `reify-eval`. Placing the registration record
/// here lets adapters `inventory::submit!` without taking an upward dep on
/// `reify-eval` (which is the consumer of the collected set).
///
/// # Determinism
///
/// `inventory::iter::<KernelRegistration>()` does NOT guarantee link order;
/// the consumer (`reify_eval::collect_registry`) materialises into a
/// `BTreeMap` keyed on `name` so iteration becomes lexicographic
/// regardless of link ordering. Two adapters submitting with the same
/// `name` would alias-collide on the BTreeMap key — the v0.2 design
/// expects unique names per registered kernel.
pub struct KernelRegistration {
    /// Stable identifier used as the BTreeMap key in the dispatcher
    /// registry; also the lexicographic tie-break key per the PRD.
    pub name: &'static str,
    /// The native kernel library version string, stamped against the pinned
    /// upstream tag at adapter compile time (e.g. `"7.9.3"` for OCCT,
    /// `"3.5.0"` for Manifold). Plain numeric upstream versions without a
    /// leading `"v"`, matching the natural form users write in `reify.toml`
    /// `[kernels]`. Consumed by `kernel_pin_diagnostics` arm-3 (task #4679)
    /// to detect version mismatches at engine startup.
    pub version: &'static str,
    /// Builds the kernel's feasibility table on demand. Owned return
    /// avoids const-Vec construction issues — see struct doc for the full
    /// rationale.
    pub descriptor: fn() -> CapabilityDescriptor,
    /// Instantiates a fresh kernel handle. Called by
    /// `Engine::with_registered_kernel` exactly once.
    pub factory: fn() -> Box<dyn GeometryKernel>,
}

inventory::collect!(KernelRegistration);

/// Operations that can be sent to a geometry kernel.
#[derive(Debug, Clone, strum::EnumDiscriminants)]
#[strum_discriminants(name(GeometryOpDiscriminants), derive(strum::EnumIter, strum::EnumCount, Hash))]
// HalfSpace carries 6 bare `Value` fields, making it the largest variant and
// tripping clippy::large_enum_variant. Every sibling primitive variant holds
// bare `Value`s by design, so boxing only HalfSpace would be inconsistent and
// merely shift the lint to the next-largest; enum-wide boxing is a separate
// optimization, out of scope for the half_space producer.
#[allow(clippy::large_enum_variant)]
pub enum GeometryOp {
    /// Create a box primitive centered at origin.
    Box {
        width: Value,
        height: Value,
        depth: Value,
    },
    /// Create a cylinder primitive along Z axis.
    Cylinder { radius: Value, height: Value },
    /// Create a sphere primitive.
    Sphere { radius: Value },
    /// Create a tube (hollow cylinder) along Z axis.
    ///
    /// Composed at the kernel layer as `boolean_cut(make_cylinder(outer_r, h),
    /// make_cylinder(inner_r, h))`. Requires `inner_r < outer_r`.
    Tube {
        outer_r: Value,
        inner_r: Value,
        height: Value,
    },
    /// Create a cone or frustum primitive along Z axis.
    ///
    /// `bottom_radius` is the radius at Z=0; `top_radius` at Z=height.
    /// Setting `top_radius == 0` yields a pointed cone (apex at top).
    /// Requires at least one radius > 0 (both-zero is a degenerate line).
    Cone {
        bottom_radius: Value,
        top_radius: Value,
        height: Value,
    },
    /// Create a wedge (trapezoidal prism) with bbox corner at origin.
    ///
    /// The cross-section is a trapezoid with parallel sides `width` (at y=0)
    /// and `top_width` (at y=depth), separated by `depth`, extruded by `height`.
    /// `top_width == 0` is valid (degenerate triangular-prism wedge).
    /// Volume = depth * height * (width + top_width) / 2.
    Wedge {
        width: Value,
        depth: Value,
        height: Value,
        top_width: Value,
    },
    /// Create a torus primitive centered at origin about the Z axis.
    ///
    /// Built at the kernel layer via `BRepPrimAPI_MakeTorus(major_radius,
    /// minor_radius)`. Requires `minor_radius < major_radius` (a
    /// self-intersecting torus is rejected at the kernel boundary).
    Torus {
        major_radius: Value,
        minor_radius: Value,
    },
    /// Half-space primitive (unbounded solid on one side of a plane).
    ///
    /// The boundary plane passes through `(px, py, pz)` with outward normal
    /// `(nx, ny, nz)` pointing toward the retained material side.
    /// Unbounded (Bounded = false) — the first Bounded=false producer.
    HalfSpace {
        px: Value,
        py: Value,
        pz: Value,
        nx: Value,
        ny: Value,
        nz: Value,
    },
    /// Boolean union.
    Union {
        left: GeometryHandleId,
        right: GeometryHandleId,
    },
    /// Boolean difference (left - right).
    Difference {
        left: GeometryHandleId,
        right: GeometryHandleId,
    },
    /// Boolean intersection.
    Intersection {
        left: GeometryHandleId,
        right: GeometryHandleId,
    },
    /// Fillet (round) edges by radius.
    ///
    /// `edges` is the curated selection of edges to round. An **empty** list is
    /// the all-edges back-compat path (legacy 2-arg `fillet(solid, radius)`); a
    /// non-empty list names the specific edges to round (3-arg
    /// `fillet(solid, edges, radius)`).
    Fillet {
        target: GeometryHandleId,
        edges: Vec<GeometryHandleId>,
        radius: Value,
    },
    /// Chamfer edges by distance.
    ///
    /// `edges` is the curated selection of edges to chamfer. An **empty** list
    /// is the all-edges back-compat path (legacy 2-arg `chamfer(solid, distance)`);
    /// a non-empty list names the specific edges to chamfer (3-arg
    /// `chamfer(solid, edges, distance)`). Mirrors `Fillet`.
    Chamfer {
        target: GeometryHandleId,
        edges: Vec<GeometryHandleId>,
        distance: Value,
    },
    /// Chamfer edges with two distinct setbacks (asymmetric chamfer).
    ///
    /// `d1` is applied to the reference face of each selected edge and `d2` to
    /// the other adjacent face (`BRepFilletAPI_MakeChamfer::Add(d1, d2, E, F)`).
    /// `edges` is the curated selection (4-arg `chamfer_asymmetric(solid, edges,
    /// d1, d2)`); an **empty** list is the all-edges back-compat path
    /// (reachable only via direct IR — the .ri surface always carries an
    /// explicit edge selection). Mirrors `Chamfer`'s edge contract but carries
    /// distinct d1/d2 and a per-edge reference face at the kernel.
    ChamferAsymmetric {
        target: GeometryHandleId,
        edges: Vec<GeometryHandleId>,
        d1: Value,
        d2: Value,
    },
    /// Translate by vector (dx, dy, dz in meters).
    Translate {
        target: GeometryHandleId,
        dx: f64,
        dy: f64,
        dz: f64,
    },
    /// Rotate around axis by angle.
    ///
    /// **Angular unit contract** (INV-AD-4; #6184). `angle_rad` is SI RADIANS,
    /// and positive is right-handed about `axis`. The `_rad` SUFFIX IS THE
    /// CONTRACT — it is load-bearing, not decoration, and it is the same name
    /// the value carries all the way down: IR -> the cxx bridge
    /// (`reify-kernel-occt/src/ffi.rs`) -> the C++ wrapper, where OCCT's
    /// `gp_Trsf::SetRotation` takes radians too. Nothing on that path converts,
    /// because every layer is SI-coherent (rad = 1). Contrast lengths, which
    /// also cross unscaled here but ARE rescaled x1000 by the STEP writer at
    /// export.
    ///
    /// The sibling angular variants [`GeometryOp::RotateAround`] and
    /// [`GeometryOp::Revolve`] carry the same contract.
    Rotate {
        target: GeometryHandleId,
        axis: [f64; 3],
        angle_rad: f64,
    },
    /// Uniform scale by factor around a center point.
    Scale {
        target: GeometryHandleId,
        factor: f64,
    },
    /// Rotate around an arbitrary axis passing through a given point.
    ///
    /// `angle_rad` is SI RADIANS, positive right-handed about `axis` — see
    /// [`GeometryOp::Rotate`] for the full angular unit contract (#6184).
    RotateAround {
        target: GeometryHandleId,
        point: [f64; 3],
        axis: [f64; 3],
        angle_rad: f64,
    },
    /// Apply a fully-evaluated rigid transform (unit quaternion + translation)
    /// to a target shape, producing a fresh handle that references the source
    /// via a TopLoc_Location. The source handle is left unmodified, so the
    /// same child can be placed in multiple frames.
    ///
    /// **Field ordering**: `rotation = [qw, qx, qy, qz]` (scalar-first), and
    /// `translation = [tx, ty, tz]`. The kernel-side dispatch converts these
    /// into the OCCT `Transform3` struct, whose `From<&Transform3>` impl for
    /// `Transform3Props` then routes through `build_trsf`, which validates
    /// the unit-quaternion invariant and constructs `gp_Quaternion(qx, qy,
    /// qz, qw)` (OCCT's xyzw ordering).
    ///
    /// **Why raw floats**: this enum lives in `reify-ir`, which is kernel-
    /// agnostic; `Transform3` lives in `reify-kernel-occt`. Carrying raw
    /// float arrays keeps the IR layered cleanly. The pattern matches
    /// `Rotate { axis: [f64; 3], … }` and `RotateAround { point: [f64; 3],
    /// axis: [f64; 3], … }`.
    ApplyTransform {
        target: GeometryHandleId,
        rotation: [f64; 4],
        translation: [f64; 3],
    },
    /// Apply a fully-evaluated general affine map (`x ↦ linear·x +
    /// translation`) to a target shape, producing a fresh handle. Dispatches
    /// to `gp_GTrsf` / `BRepBuilderAPI_GTransform` (`ffi::gtransform_shape`)
    /// rather than `ApplyTransform`'s rigid-only `gp_Trsf` path, so it can
    /// carry non-uniform scale, shear, and reflection (det<0) — not just
    /// rotation + translation.
    ///
    /// `linear` is dimensionless row-major 3×3; `translation` is in meters —
    /// same convention as `Value::AffineMap`, which this op's field values
    /// are copied from verbatim (no re-evaluation).
    AffineApply {
        target: GeometryHandleId,
        linear: [[f64; 3]; 3],
        translation: [f64; 3],
    },
    /// Apply a per-axis (non-rigid) scale to a target shape, producing a fresh
    /// handle. Dispatches to `gp_GTrsf` / `BRepBuilderAPI_GTransform`
    /// (`ffi::gtransform_shape`) with a diagonal linear part `diag(sx,sy,sz)`
    /// and zero translation — the dedicated backing op for the documented
    /// `scale(geometry, factors: Vector3<Real>)` overload (stdlib-reference
    /// §3.7), distinct from the uniform `Scale { factor: f64 }` fast-path
    /// (`gp_Trsf` via `ffi::scale_shape`) and from `AffineApply` (general
    /// dense 3×3 linear map, e.g. shear).
    ///
    /// `sx`/`sy`/`sz` must each be finite and non-zero (zero or non-finite
    /// components are rejected before reaching OCCT — negative components,
    /// i.e. reflections, are valid).
    ScaleNonUniform {
        target: GeometryHandleId,
        sx: f64,
        sy: f64,
        sz: f64,
    },
    /// Create a linear pattern of copies along a direction.
    LinearPattern {
        target: GeometryHandleId,
        direction: [f64; 3],
        count: usize,
        spacing: Value,
    },
    /// Create a circular pattern of copies around an axis.
    CircularPattern {
        target: GeometryHandleId,
        axis_origin: [f64; 3],
        axis_dir: [f64; 3],
        count: usize,
        angle: Value,
    },
    /// Mirror a shape across a plane.
    Mirror {
        target: GeometryHandleId,
        plane_origin: [f64; 3],
        plane_normal: [f64; 3],
    },
    /// Create a 2D grid pattern of copies along two directions.
    LinearPattern2D {
        target: GeometryHandleId,
        direction1: [f64; 3],
        count1: usize,
        spacing1: Value,
        direction2: [f64; 3],
        count2: usize,
        spacing2: Value,
    },
    /// Create copies at user-specified per-instance rigid transforms.
    ///
    /// Each element is `(rotation, translation)`: `rotation` is a scalar-first
    /// unit quaternion `[qw, qx, qy, qz]` and `translation` is `[dx, dy, dz]`
    /// in SI metres — mirroring [`GeometryOp::ApplyTransform`]'s field
    /// convention so the kernel builds each instance with the same rigid
    /// transform machinery. Translation-only instances (the legacy
    /// scalar-triple call form) carry the identity quaternion
    /// `[1.0, 0.0, 0.0, 0.0]`.
    ArbitraryPattern {
        target: GeometryHandleId,
        transforms: Vec<([f64; 4], [f64; 3])>,
    },
    /// Loft through a sequence of profiles.
    Loft { profiles: Vec<GeometryHandleId> },
    /// Extrude a 2D profile along Z axis by distance.
    Extrude {
        profile: GeometryHandleId,
        distance: Value,
    },
    /// Create a revolved solid by rotating a profile around an axis.
    ///
    /// `angle_rad` is SI RADIANS, positive right-handed about `axis_dir` — see
    /// [`GeometryOp::Rotate`] for the full angular unit contract (#6184). A
    /// full revolution is therefore `2.0 * PI`, not 360.
    Revolve {
        profile: GeometryHandleId,
        axis_origin: [f64; 3],
        axis_dir: [f64; 3],
        angle_rad: f64,
    },
    /// Sweep a profile along a path wire (BRepOffsetAPI_MakePipe).
    Sweep {
        profile: GeometryHandleId,
        path: GeometryHandleId,
    },
    /// Create a pipe along `path` with circular cross-section of `radius`.
    ///
    /// Composed at the kernel layer by posing the circular cross-section on
    /// the path's **start frame** — centred at the path wire's start point,
    /// with the section plane's normal aligned to the path's start tangent —
    /// then sweeping that face along `path`. The circular cross-section and
    /// the way it is constructed remain private kernel-internal details.
    ///
    /// # Orientation
    ///
    /// **Any** finite start-tangent orientation is accepted: there is no
    /// preferred axis and no antiparallel singularity.
    ///
    /// A path whose start tangent has a non-finite component is rejected at
    /// `execute` with `GeometryError::OperationFailed`. That signals a
    /// malformed path wire, *not* an unsupported orientation.
    ///
    /// `Sweep { profile, path }` remains the right operation for a
    /// **non-circular** cross-section, where the caller supplies the profile
    /// wire and is responsible for posing it.
    Pipe {
        path: GeometryHandleId,
        radius: Value,
    },
    /// Extrude a 2D profile symmetrically along Z axis — distance/2 each way.
    ///
    /// The extruded solid's centroid (along the extrusion direction) aligns
    /// with the original profile's centroid. Implemented as a
    /// `make_prism(profile, 0, 0, distance)` followed by a
    /// `translate_shape(result, 0, 0, -distance/2)`.
    ExtrudeSymmetric {
        profile: GeometryHandleId,
        distance: Value,
    },
    /// Extrude a profile to (semi-)infinity along an axis direction, yielding
    /// an UNBOUNDED solid.  `both=true` means bi-infinite (both directions);
    /// `both=false` means semi-infinite in the direction given by `axis`.
    /// The axis is a unit-normalised [dx, dy, dz] vector (normalisation
    /// performed by the eval producer to ensure kernel correctness).
    ExtrudeInfinite {
        profile: GeometryHandleId,
        axis: [f64; 3],
        both: bool,
    },
    /// Sweep a profile along a spine path, with an auxiliary guide wire
    /// constraining orientation (BRepOffsetAPI_MakePipeShell + SetMode(aux, false)).
    SweepGuided {
        profile: GeometryHandleId,
        path: GeometryHandleId,
        guide: GeometryHandleId,
    },
    /// Loft through multiple profile sections with one or more guide wires.
    ///
    /// Uses BRepOffsetAPI_MakePipeShell: first guide becomes the spine, each
    /// profile is added as a section via `Add`, and an optional second guide
    /// is applied via `SetMode(aux_wire, false)` as an auxiliary constraint.
    /// Requires `profiles.len() >= 2` and `guides.len() >= 1`.
    LoftGuided {
        profiles: Vec<GeometryHandleId>,
        guides: Vec<GeometryHandleId>,
    },
    /// Create a line segment wire between two points.
    LineSegment {
        x1: f64,
        y1: f64,
        z1: f64,
        x2: f64,
        y2: f64,
        z2: f64,
    },
    /// Create a circular arc wire.
    ///
    /// `start_angle`/`end_angle` are SI RADIANS — see [`GeometryOp::Rotate`]
    /// for the full angular unit contract (INV-AD-4; #6184). They cross to
    /// OCCT completely unconverted, where they are the CURVE PARAMETERS of the
    /// `Geom_Circle` handed to `BRepBuilderAPI_MakeEdge(circle, U1, U2)` in
    /// `make_arc_wire` (`reify-kernel-occt/cpp/occt_wrapper.cpp`). For a
    /// `Geom_Circle` that parameter space IS radians, by OCCT's own
    /// parameterisation rather than by an explicit angle argument — so a full
    /// circle is `2.0 * PI`, not 360. Pinned end to end by
    /// `export_step_declares_si_radians_for_wireframe_curve_parameters`
    /// (`reify-kernel-occt/src/handle.rs`), which reads the two angles back out
    /// of the exported STEP `TRIMMED_CURVE` as its `PARAMETER_VALUE` bounds.
    /// Arc — not [`GeometryOp::Helix`] — is the wireframe op on that path.
    ///
    /// **Why these two carry no `_rad` suffix.** These are crate-local Rust
    /// identifiers and the enum derives no serde, so a rename is
    /// COMPILE-CHECKED: it would break loudly at every construct and
    /// destructure site — eval's shorthand struct literal, the kernel's
    /// dispatch arm, the tests — never silently. What it would also do is
    /// diverge from two INDEPENDENT identifiers that merely spell the same:
    /// the untyped string key of the compiler→eval boundary (`compile_curve_op`
    /// in `reify-compiler/src/geometry_curve.rs` mints them as owned literals;
    /// `curve_arc` in `reify-eval/src/geometry_ops.rs` looks them up by name),
    /// and the published `arc(...)` signature in
    /// `docs/reify-stdlib-reference.md`. No `.ri` source names them — the
    /// compiler checks an exact 9-argument count and assigns those keys
    /// POSITIONALLY — so no design file is involved either way. Churn plus
    /// cosmetic divergence, in exchange for a suffix: the rename was
    /// CONSIDERED AND DECLINED (#6521), so the absence is a recorded decision,
    /// not an oversight, and `Rotate`'s "the `_rad` suffix IS the contract" is
    /// discharged HERE, by this comment, instead. The eval gate below does not
    /// supersede the question either: `required_angle_args` hands back
    /// `[f64; N]`, so these two fields are still raw SI-radian `f64` past it
    /// and a `_rad` suffix would still be type-accurate.
    ///
    /// **GATED at eval.** A dimensioned `90deg` literal is resolved to radians
    /// in the units layer (`reify-core/src/units.rs`: `deg` = PI/180 tagged
    /// `DimensionVector::ANGLE`), and a BARE number is REJECTED rather than
    /// read silently as radians: `curve_arc` (`reify-eval/src/geometry_ops.rs`)
    /// reads BOTH positions through `required_angle_args(["start_angle",
    /// "end_angle"], ..)`, which classifies each against `angle_spec()` and,
    /// on a dimensionless one, pushes the contract-C1 `Diagnostic::error`
    /// coded `DimensionedArgRejected` ("expects Angle, got Real; pass a
    /// dimensioned angle such as `45deg` or `1.5rad`") and drops the op. It is
    /// the GROUP reader, so a pair of bare angles is named in ONE rebuild
    /// rather than one slot per rebuild. What reaches these two fields FROM
    /// EVAL is therefore always an ACCEPTED SI-radian magnitude — but
    /// directly-constructed IR bypasses the gate entirely, and the kernel's
    /// `Arc` dispatch (`reify-kernel-occt/src/lib.rs`) validates only `radius`
    /// and `axis`, so a non-finite angle from hand-built IR reaches
    /// `make_arc_wire` unchecked.
    ///
    /// Landed under #6924, which delivered leaves γ/δ/ε of
    /// `docs/prds/v0_6/angle-units-surface-convergence.md` in one pass;
    /// chartered by #5779 (leaf γ, these two positions) and #5780 (leaf δ,
    /// [`GeometryOp::Draft`]'s angle).
    Arc {
        center: [f64; 3],
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        axis: [f64; 3],
    },
    /// Create a helix wire.
    ///
    /// **No angular value crosses this boundary** (INV-AD-4; #6521) — that
    /// absence is the declaration, not an omission of one. `radius`, `pitch`
    /// and `height` are all LENGTHS, and all three are length-GATED at eval by
    /// `required_length_args` in `curve_helix`
    /// (`reify-eval/src/geometry_ops.rs`), whose note already records that
    /// `pitch` is a length PER TURN rather than an angle. The turn count is the
    /// dimensionless ratio `height / pitch`, so INV-AD-4's crossing clause is
    /// not triggered here.
    ///
    /// **The only angle is internal to the C++ and is RADIANS.**
    /// `make_helix_wire` (`reify-kernel-occt/cpp/occt_wrapper.cpp`) derives
    /// `n_turns = height / pitch` and then a total sweep `u_length = n_turns *
    /// 2.0 * M_PI` in the u-parameter of a `Geom_CylindricalSurface`, whose
    /// (u, v) space that source annotates "u = angle". The `2*PI` — not 360 —
    /// is what makes it radians (doctrine D4,
    /// `docs/prds/v0_6/angle-dimension-completion.md`). It is a DERIVED
    /// INTERNAL quantity, so it is declared for the reader rather than gated:
    /// there is no angular argument here to gate.
    ///
    /// **Helix is not on the wireframe STEP angle path AS EXERCISED TODAY**;
    /// [`GeometryOp::Arc`] is. #6184's wireframe pin
    /// (`export_step_declares_si_radians_for_wireframe_curve_parameters`,
    /// `reify-kernel-occt/src/handle.rs`) is fixtured on an arc, and no test in
    /// the tree exports a helix handle. That is a statement about the FIXTURES,
    /// not a property of the system: `OcctKernel::export`
    /// (`reify-kernel-occt/src/lib.rs`) is shape-type agnostic — it resolves
    /// any handle through `get_shape` and hands it straight to
    /// `ffi::export_step` — so a helix WIRE can be exported directly, exactly
    /// as that pin exports a bare arc wire, at which point its pcurve on the
    /// `Geom_CylindricalSurface` carries the radian u-parameter above into the
    /// STEP output. In practice a helix usually reaches STEP as BRep instead,
    /// after being consumed as a sweep/pipe spine into a solid.
    Helix {
        radius: f64,
        pitch: f64,
        height: f64,
    },
    /// Create an interpolated curve through points.
    InterpCurve { points: Vec<[f64; 3]> },
    /// Create a Bézier curve from control points.
    BezierCurve { control_points: Vec<[f64; 3]> },
    /// Create a NURBS curve.
    NurbsCurve {
        control_points: Vec<[f64; 3]>,
        weights: Vec<f64>,
        knots: Vec<f64>,
        degree: usize,
    },
    /// Apply draft angle to faces.
    ///
    /// `faces` is the curated selection of faces to draft. An **empty** list is
    /// the all-draftable back-compat path (legacy 3-arg `draft(solid, angle, plane)`);
    /// a non-empty list names the specific faces to draft (4-arg
    /// `draft(solid, faces, angle, neutral_plane)`).
    Draft {
        target: GeometryHandleId,
        /// Curated face selection. Empty = all draftable faces (3-arg back-compat).
        faces: Vec<GeometryHandleId>,
        /// Draft angle. The `Value`'s SI magnitude is RADIANS — see
        /// [`GeometryOp::Rotate`] for the full angular unit contract
        /// (INV-AD-4; #6184).
        ///
        /// This position is weaker than every site #6184 touched: being a
        /// `Value` rather than an `f64`, it carries neither a `_rad` suffix nor
        /// an f64's implied convention, so the contract has nowhere to live but
        /// here. The kernel DISCARDS the dimension tag — `extract_f64`
        /// in the `GeometryOp::Draft` dispatch arm
        /// (`reify-kernel-occt/src/lib.rs`) takes the SI magnitude and hands
        /// the bare f64 to `BRepOffsetAPI_DraftAngle::Add`, which reads
        /// radians. `Value::angle(x)` and `Value::Real(x)` are therefore
        /// DELIBERATELY equivalent here, not accidentally so: pinned at the
        /// `Value` layer by `angle_and_real_agree_bit_exactly_under_as_f64`
        /// (`reify-ir/src/value.rs`) and at real OCCT output by
        /// `draft_angle_dimensioned_matches_bare_real_volume`
        /// (`reify-kernel-occt/src/lib.rs`).
        ///
        /// Since the gate below landed, that equivalence reaches only
        /// DIRECTLY-CONSTRUCTED IR — which is exactly what both pins build.
        /// `required_angle_value` re-wraps the ACCEPTED radians through
        /// `reify_ir::Value::angle`, so a bare `Value::Real` no longer arrives
        /// here from eval at all. The equivalence still holds and still
        /// matters — it is what lets the kernel read this field with a
        /// tag-blind `extract_f64`, and lets a test hand-build the op either
        /// way — but it is no longer what decides how an author's bare number
        /// is read.
        ///
        /// **Magnitude pinned:** a draft angle of `0.1` means 0.1 RADIANS, not
        /// 0.1 degrees — pinned at real OCCT output by
        /// `draft_angle_magnitude_is_read_as_radians`
        /// (`crates/reify-kernel-occt/tests/harness_occt/draft_integration.rs`),
        /// which checks the drafted wall's tilt and the swept volume against
        /// closed forms. The two tests above pin tag-transparency only.
        ///
        /// **GATED at eval**, like [`GeometryOp::Arc`]'s two angles: a bare
        /// number is REJECTED, not read silently as radians. `modify_draft`
        /// (`reify-eval/src/geometry_ops.rs`) reads this slot through
        /// `required_angle_value("angle", ..)`, above the plane resolution —
        /// leaf δ's breadcrumb there records why that ONE read is the whole
        /// gate, and that the `eval_arg` closure it replaced "died with the
        /// change", so no ungated route from eval into this field survives.
        /// Landed under #6924; chartered by #5780, leaf δ of
        /// `docs/prds/v0_6/angle-units-surface-convergence.md`, whose C1
        /// gated-position list carries this position and Arc's together.
        angle: Value,
        plane: GeometryHandleId,
    },
    /// Thicken a shape by offset.
    Thicken {
        target: GeometryHandleId,
        offset: Value,
    },
    /// Offset a planar curve (wire) by `distance`, producing a fresh curve.
    ///
    /// Three overloads share this single variant; the optional `reference`
    /// and `direction` are mutually exclusive and selected at eval time:
    /// - both `None` → planar 2-D offset (BRepOffsetAPI_MakeOffset on the wire);
    /// - `reference: Some(face)` → offset on a reference Surface (a `faces()`
    ///   sub-handle, resolved to an OCCT face via `get_shape` at execute time);
    /// - `direction: Some([dx,dy,dz])` → planar offset, then displaced by
    ///   `distance` along this dimensionless UNIT vector. Its magnitude never
    ///   scales the displacement, and a zero-magnitude vector is rejected, so
    ///   `vec3(0,0,2)` and `vec3(0,0,1)` lower to identical IR.
    ///
    /// A positive `distance` grows the curve outward (e.g. radius 10mm → 12mm).
    /// Produces fresh `BRepKind::Wire` geometry via the normal single-output
    /// execute path, like [`GeometryOp::Thicken`].
    OffsetCurve {
        target: GeometryHandleId,
        distance: Value,
        reference: Option<GeometryHandleId>,
        direction: Option<[f64; 3]>,
    },
    /// Offset a face ±width/2 and cap into a centered slab solid (GD&T zone).
    ZoneSlab {
        target: GeometryHandleId,
        width: Value,
    },
    /// Offset a solid outward (positive) or inward (negative) by distance.
    /// Every face moves |distance| along its normal and sharp edges stay sharp.
    OffsetSolid {
        target: GeometryHandleId,
        distance: Value,
    },
    /// Offset a surface along its normal by `distance`, using the Skin
    /// (surface) mode of `BRepOffsetAPI_MakeOffsetShape` — distinct from
    /// [`GeometryOp::OffsetSolid`], which takes a solid, not a face. Produces
    /// fresh `BRepKind::Face` geometry via the early-return execute path,
    /// like the profile producers (e.g. [`GeometryOp::RectangleProfile`]).
    ///
    /// A positive `distance` offsets along the face's +normal (e.g. a planar
    /// face in the XY plane with +Z normal lands at z ≈ +distance).
    OffsetSurface {
        target: GeometryHandleId,
        distance: Value,
    },
    /// Shell a solid (hollow it out, removing specified faces).
    ///
    /// Invariant: at most one of `faces_to_remove` and `open_face_handles` is
    /// non-empty.  Legacy numeric `shell()` populates `faces_to_remove`;
    /// curated `shell_open()` populates `open_face_handles`.
    Shell {
        target: GeometryHandleId,
        thickness: Value,
        faces_to_remove: Vec<usize>,
        /// Curated face handles for `shell_open(solid, thickness, open_faces)`.
        /// Empty when using the legacy numeric `shell()` path.
        /// Mirrors `GeometryOp::Draft.faces` (no serde — `GeometryOp` is not
        /// serde-serialized; the field default is `vec![]` at all construction sites).
        open_face_handles: Vec<GeometryHandleId>,
    },

    /// Split a solid into pieces by an unbounded planar cutting tool.
    ///
    /// `plane_origin` and `plane_normal` define the cutting plane in the same
    /// metre-scaled coordinate system used by all other `GeometryOp` variants
    /// (mirroring [`GeometryOp::Mirror`]'s field layout).  The normal need not
    /// be unit-length; the C++ implementation normalises it before constructing
    /// the `gp_Pln`.
    ///
    /// This variant is dispatched via [`GeometryKernel::execute_split`], NOT
    /// [`GeometryKernel::execute`].  Calling `execute` with this variant returns
    /// `Err(GeometryError::OperationFailed(_))` to preserve the single-handle
    /// return contract.
    ///
    /// Joins the topology-selector family (GEOMETRY_TOPOLOGY_SELECTOR_NAMES in
    /// `reify-compiler`): `let pieces = split(solid, plane)` is typed as
    /// `List<Geometry>` at compile time and evaluated via
    /// `GeometryKernel::execute_split` at eval time.
    Split {
        target: GeometryHandleId,
        plane_origin: [f64; 3],
        plane_normal: [f64; 3],
    },

    // ── Profile (2-D face producers) ─────────────────────────────────────
    /// Axis-aligned rectangular face centred at origin in the XY plane at z=0.
    ///
    /// Corners at (±width/2, ±height/2, 0).  The resulting `BRep` face is
    /// consumable by `Extrude`, `Revolve`, `Loft`, and any other sweep that
    /// expects a `Surface`-dimension profile.
    RectangleProfile { width: Value, height: Value },
    /// Circular face (disk) centred at origin in the XY plane at z=0.
    ///
    /// The resulting `BRep` face is consumable by `Extrude`, `Revolve`,
    /// `Loft`, and any other sweep that expects a `Surface`-dimension profile.
    CircleProfile { radius: Value },
    /// Closed planar polygon face in the XY plane at z=0, centred as given by
    /// the caller-supplied vertices.  `points` is a list of 2-D (x, y) vertices
    /// in order; at least 3 non-collinear points are required.
    ///
    /// The resulting `BRep` face is consumable by `Extrude`, `Revolve`,
    /// `Loft`, and any other sweep that expects a `Surface`-dimension profile.
    PolygonProfile { points: Vec<[f64; 2]> },
    /// Ellipse face (filled ellipse disk) centred at origin in the XY plane at z=0.
    ///
    /// `semi_major` and `semi_minor` are the half-axis lengths; both must be
    /// finite and positive.  The kernel normalises `major = max(a, b)` internally.
    ///
    /// The resulting `BRep` face is consumable by `Extrude`, `Revolve`,
    /// `Loft`, and any other sweep that expects a `Surface`-dimension profile.
    EllipseProfile { semi_major: Value, semi_minor: Value },
    /// Create a NURBS surface (free-form, non-planar, non-closed).
    ///
    /// `control_points` is a 2-D grid (n_u × n_v) of 3-D pole positions;
    /// `weights` is the same shape and must be positive; `u_knots`/`v_knots`
    /// are the full clamped knot vectors (length n_u+u_degree+1 and
    /// n_v+v_degree+1 respectively); `u_degree`/`v_degree` ≥ 1.
    ///
    /// The result is a `BRepKind::Face` consumable by surface-query operations
    /// (bounding_box, STEP export) but NOT as an extrude/loft profile
    /// (closed=false → GeometryProfileRequired).
    NurbsSurface {
        control_points: Vec<Vec<[f64; 3]>>,
        weights: Vec<Vec<f64>>,
        u_knots: Vec<f64>,
        v_knots: Vec<f64>,
        u_degree: usize,
        v_degree: usize,
    },
    /// Isosurface extraction (marching cubes) from a voxel grid.
    ///
    /// `grid` is the sole parent handle (`ParentRole::SingleTarget`) — the
    /// voxel grid to surface. `iso_level` is the marching-cubes iso value in
    /// SI metres (a `Length` decoded to `f64`; default 0.0). `adaptive`
    /// selects adaptive vs. uniform marching cubes (default false). Both
    /// fields are field-compatible with `MarchingCubesOptions`
    /// (`reify-kernel-openvdb`) by design — `reify-ir` cannot name that type
    /// (it lives in a crate that already depends on `reify-ir`, so the
    /// reverse reference would be a cycle); task γ reconstructs
    /// `MarchingCubesOptions { iso_level, adaptive }` at the (Voxel, Mesh)
    /// conversion stage. This op is a Mesh-repr terminal anchor fed by that
    /// conversion edge (C-1); it is never dispatched to `OcctKernel::execute()`.
    Surface {
        grid: GeometryHandleId,
        iso_level: f64,
        adaptive: bool,
    },
}

impl GeometryOp {
    /// Stable static label for this variant — used in error messages so format
    /// strings interpolate a stable token rather than the full `Debug` print.
    ///
    /// Returning `&'static str` makes the method zero-allocation.
    ///
    /// # Completeness contract
    ///
    /// This method reads from [`GEOMETRY_OP_DESCRIPTORS`] via [`descriptor_for`]
    /// rather than an exhaustive `match`.  Completeness is **enforced by test,
    /// not the type system**: `geometry_op_descriptors_table_is_complete` asserts
    /// exactly one descriptor per [`GeometryOpDiscriminants`] discriminant and
    /// must pass for every build.  When adding a new [`GeometryOp`] variant,
    /// add a matching row to [`GEOMETRY_OP_DESCRIPTORS`] in the same diff —
    /// the compiler will not catch the omission, but the completeness test will.
    /// An unregistered variant returns the sentinel `"<unregistered>"` at
    /// runtime rather than panicking (PRD §3 panic-free requirement).
    pub fn kind_name(&self) -> &'static str {
        // Re-driven from GEOMETRY_OP_DESCRIPTORS (PRD §3, panic-free).
        // The sentinel "<unregistered>" is unreachable when the table is
        // complete — enforced by geometry_op_descriptors_table_is_complete.
        descriptor_for(GeometryOpDiscriminants::from(self))
            .map(|d| d.kind_token)
            .unwrap_or("<unregistered>")
    }
}

/// Classification of the parent handle arity for a [`GeometryOp`] variant.
///
/// Used by [`GEOMETRY_OP_DESCRIPTORS`] to encode how many geometry handles a
/// variant takes as "parent" inputs (handles whose sub-shapes propagate to
/// the result).  Mirrors the classification in `parent_handles_for_op`
/// (`reify-eval/src/engine_build.rs`) — see that function for the
/// authoritative source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentRole {
    /// No parent handles (primitives, curves, profiles, Pipe).
    None,
    /// Two parent handles — left + right (boolean ops).
    Pair,
    /// One parent handle — the target shape (modify, transform, pattern ops).
    SingleTarget,
    /// One parent handle — the profile (single-profile sweep ops).
    SingleProfile,
    /// Variadic parent handles — all profiles (loft ops).
    VariadicProfiles,
    /// Topology selector — dispatched via `execute_split`, not `execute`.
    ///
    /// No `Operation` classifier; [`OpDescriptor::operation`] is `None`.
    TopologySelector,
}

/// Per-variant descriptor row in [`GEOMETRY_OP_DESCRIPTORS`].
///
/// Each row encodes the Axis-1 classification facts for one [`GeometryOp`]
/// variant: the discriminant (for keyed lookup), the kernel-dispatch
/// [`Operation`] classifier (if any), the parent handle arity class, the
/// stable kind token (verbatim variant name), and the surface function names
/// that route to this variant at compile time.
///
/// Mirrors the `NAMED_DIMENSIONS` static-table pattern from
/// `reify-core/src/dimension.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpDescriptor {
    /// Discriminant for keyed lookup via [`descriptor_for`].
    pub disc: GeometryOpDiscriminants,
    /// Kernel-dispatch operation classifier.
    ///
    /// `None` for topology selectors (e.g. `Split`) that have no
    /// `Operation` — their `geometry_op_to_operation` arm is `unreachable!()`.
    pub operation: Option<Operation>,
    /// Parent handle arity class.
    pub parent_role: ParentRole,
    /// Stable static label matching [`GeometryOp::kind_name`].
    pub kind_token: &'static str,
    /// Surface function names that compile to this variant.
    ///
    /// Best-effort in L1 (high-confidence groupings only; ambiguous
    /// builder-routed names finalized in L3).  `Split.names = &[]`
    /// (no surface fn name — Split is dispatched via `execute_split`).
    pub names: &'static [&'static str],
}

/// Descriptor table for all 49 [`GeometryOp`] variants.
///
/// Single source of truth for per-variant classification facts (Axis 1 of
/// the geometry-op dispatch registry, PRD §3/§9).
///
/// Fact sources (copied verbatim):
/// - `operation`: `geometry_op_to_operation` in `reify-eval/src/engine_build.rs`
/// - `parent_role`: `parent_handles_for_op` in `reify-eval/src/engine_build.rs`
/// - `kind_token`: [`GeometryOp::kind_name`] in this file
/// - `names`: compiler dispatch lists in `reify-compiler/src/geometry.rs`
///
/// Use [`descriptor_for`] for keyed lookup.  The completeness test
/// `geometry_op_descriptors_table_is_complete` asserts exactly one row per
/// [`GeometryOpDiscriminants`] discriminant — adding a new [`GeometryOp`]
/// variant without a matching row hard-fails that test.
///
/// # Drift risk: `operation` and `parent_role` (unverified copy until L2)
///
/// The `operation` and `parent_role` columns are hand-transcribed from
/// `geometry_op_to_operation` and `parent_handles_for_op` in
/// `reify-eval/src/engine_build.rs`.  No cross-crate test currently validates
/// that these columns agree with those authoritative functions — only 6 of 49
/// rows are spot-checked in the completeness test.  If either source function
/// changes, the remaining ~43 rows may silently diverge.
///
/// This copy is intentional for L1 (PRD §9): the table is re-homed into
/// `reify-ir` so downstream crates can read it without depending on
/// `reify-eval`.  The drift risk is eliminated when L2 rewires
/// `geometry_op_to_operation` and `parent_handles_for_op` to read this table
/// directly (at which point the table becomes authoritative and the source
/// functions are deleted).  Until that rewire lands, treat these two columns
/// as an unverified copy and cross-check against the source functions when
/// modifying either.
pub static GEOMETRY_OP_DESCRIPTORS: &[OpDescriptor] = &[
    // ── Primitives ───────────────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Box,
        operation: Some(Operation::PrimitiveBox),
        parent_role: ParentRole::None,
        kind_token: "Box",
        names: &["box", "box_centered"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Cylinder,
        operation: Some(Operation::PrimitiveCylinder),
        parent_role: ParentRole::None,
        kind_token: "Cylinder",
        names: &["cylinder", "cylinder_centered"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Sphere,
        operation: Some(Operation::PrimitiveSphere),
        parent_role: ParentRole::None,
        kind_token: "Sphere",
        names: &["sphere"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Tube,
        operation: Some(Operation::PrimitiveTube),
        parent_role: ParentRole::None,
        kind_token: "Tube",
        names: &["tube"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Cone,
        operation: Some(Operation::PrimitiveCone),
        parent_role: ParentRole::None,
        kind_token: "Cone",
        names: &["cone"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Wedge,
        operation: Some(Operation::PrimitiveWedge),
        parent_role: ParentRole::None,
        kind_token: "Wedge",
        names: &["wedge"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Torus,
        operation: Some(Operation::PrimitiveTorus),
        parent_role: ParentRole::None,
        kind_token: "Torus",
        names: &["torus"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::HalfSpace,
        operation: Some(Operation::PrimitiveHalfSpace),
        parent_role: ParentRole::None,
        kind_token: "HalfSpace",
        names: &["half_space"],
    },
    // ── Booleans ─────────────────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Union,
        operation: Some(Operation::BooleanUnion),
        parent_role: ParentRole::Pair,
        kind_token: "Union",
        names: &["union", "union_all"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Difference,
        operation: Some(Operation::BooleanDifference),
        parent_role: ParentRole::Pair,
        kind_token: "Difference",
        names: &["difference"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Intersection,
        operation: Some(Operation::BooleanIntersection),
        parent_role: ParentRole::Pair,
        kind_token: "Intersection",
        names: &["intersection", "intersection_all"],
    },
    // ── Modify ────────────────────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Fillet,
        operation: Some(Operation::ModifyFillet),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Fillet",
        names: &["fillet", "fillet_all"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Chamfer,
        operation: Some(Operation::ModifyChamfer),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Chamfer",
        names: &["chamfer"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ChamferAsymmetric,
        operation: Some(Operation::ModifyChamfer),
        parent_role: ParentRole::SingleTarget,
        kind_token: "ChamferAsymmetric",
        names: &["chamfer_asymmetric"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Draft,
        operation: Some(Operation::ModifyDraft),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Draft",
        names: &["draft"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Thicken,
        operation: Some(Operation::ModifyThicken),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Thicken",
        names: &["thicken"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::OffsetCurve,
        operation: Some(Operation::ModifyOffsetCurve),
        parent_role: ParentRole::SingleTarget,
        kind_token: "OffsetCurve",
        names: &["offset_curve"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ZoneSlab,
        operation: Some(Operation::ModifyZoneSlab),
        parent_role: ParentRole::SingleTarget,
        kind_token: "ZoneSlab",
        names: &["zone_slab"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::OffsetSolid,
        operation: Some(Operation::ModifyOffsetSolid),
        parent_role: ParentRole::SingleTarget,
        kind_token: "OffsetSolid",
        names: &["offset_solid"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::OffsetSurface,
        operation: Some(Operation::ModifyOffsetSurface),
        parent_role: ParentRole::SingleTarget,
        kind_token: "OffsetSurface",
        names: &["offset_surface"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Shell,
        operation: Some(Operation::ModifyShell),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Shell",
        names: &["shell", "shell_open"],
    },
    // ── Transform ────────────────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Translate,
        operation: Some(Operation::TransformTranslate),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Translate",
        names: &["translate"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Rotate,
        operation: Some(Operation::TransformRotate),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Rotate",
        names: &["rotate"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Scale,
        operation: Some(Operation::TransformScale),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Scale",
        names: &["scale"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::RotateAround,
        operation: Some(Operation::TransformRotateAround),
        parent_role: ParentRole::SingleTarget,
        kind_token: "RotateAround",
        names: &["rotate_around"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ApplyTransform,
        operation: Some(Operation::TransformApplyTransform),
        parent_role: ParentRole::SingleTarget,
        kind_token: "ApplyTransform",
        names: &["apply_transform"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::AffineApply,
        operation: Some(Operation::TransformAffineApply),
        parent_role: ParentRole::SingleTarget,
        kind_token: "AffineApply",
        names: &["affine_apply"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ScaleNonUniform,
        operation: Some(Operation::TransformScale),
        parent_role: ParentRole::SingleTarget,
        kind_token: "ScaleNonUniform",
        // No distinct surface fn name: the `scale` name is owned by the
        // uniform Scale descriptor. ScaleNonUniform is reached via the
        // compiler's arg-shape dispatch (Vector3 2nd arg), not a distinct
        // function name — mirrors the Split.names=&[] precedent below.
        names: &[],
    },
    // ── Pattern ──────────────────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::LinearPattern,
        operation: Some(Operation::PatternLinear),
        parent_role: ParentRole::SingleTarget,
        kind_token: "LinearPattern",
        names: &["linear_pattern"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::CircularPattern,
        operation: Some(Operation::PatternCircular),
        parent_role: ParentRole::SingleTarget,
        kind_token: "CircularPattern",
        names: &["circular_pattern"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Mirror,
        operation: Some(Operation::PatternMirror),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Mirror",
        names: &["mirror"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::LinearPattern2D,
        operation: Some(Operation::PatternLinear2D),
        parent_role: ParentRole::SingleTarget,
        kind_token: "LinearPattern2D",
        names: &["linear_pattern_2d"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ArbitraryPattern,
        operation: Some(Operation::PatternArbitrary),
        parent_role: ParentRole::SingleTarget,
        kind_token: "ArbitraryPattern",
        names: &["arbitrary_pattern"],
    },
    // ── Sweep (single-profile + Pipe) ────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Extrude,
        operation: Some(Operation::SweepExtrude),
        parent_role: ParentRole::SingleProfile,
        kind_token: "Extrude",
        names: &["extrude"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ExtrudeSymmetric,
        operation: Some(Operation::SweepExtrudeSymmetric),
        parent_role: ParentRole::SingleProfile,
        kind_token: "ExtrudeSymmetric",
        names: &["extrude_symmetric"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::ExtrudeInfinite,
        operation: Some(Operation::SweepExtrudeInfinite),
        parent_role: ParentRole::SingleProfile,
        kind_token: "ExtrudeInfinite",
        names: &["extrude_infinite"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Revolve,
        operation: Some(Operation::SweepRevolve),
        parent_role: ParentRole::SingleProfile,
        kind_token: "Revolve",
        names: &["revolve", "revolve_full"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Sweep,
        operation: Some(Operation::SweepSweep),
        parent_role: ParentRole::SingleProfile,
        kind_token: "Sweep",
        names: &["sweep"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::SweepGuided,
        operation: Some(Operation::SweepSweepGuided),
        parent_role: ParentRole::SingleProfile,
        kind_token: "SweepGuided",
        names: &["sweep_guided"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Pipe,
        operation: Some(Operation::SweepPipe),
        parent_role: ParentRole::None,
        kind_token: "Pipe",
        names: &["pipe"],
    },
    // ── Loft (multi-profile) ─────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Loft,
        operation: Some(Operation::SweepLoft),
        parent_role: ParentRole::VariadicProfiles,
        kind_token: "Loft",
        names: &["loft"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::LoftGuided,
        operation: Some(Operation::SweepLoftGuided),
        parent_role: ParentRole::VariadicProfiles,
        kind_token: "LoftGuided",
        names: &["loft_guided"],
    },
    // ── Curve constructors ───────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::LineSegment,
        operation: Some(Operation::CurveLineSegment),
        parent_role: ParentRole::None,
        kind_token: "LineSegment",
        names: &["line_segment"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Arc,
        operation: Some(Operation::CurveArc),
        parent_role: ParentRole::None,
        kind_token: "Arc",
        names: &["arc"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Helix,
        operation: Some(Operation::CurveHelix),
        parent_role: ParentRole::None,
        kind_token: "Helix",
        names: &["helix"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::InterpCurve,
        operation: Some(Operation::CurveInterpCurve),
        parent_role: ParentRole::None,
        kind_token: "InterpCurve",
        names: &["interp"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::BezierCurve,
        operation: Some(Operation::CurveBezierCurve),
        parent_role: ParentRole::None,
        kind_token: "BezierCurve",
        names: &["bezier"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::NurbsCurve,
        operation: Some(Operation::CurveNurbsCurve),
        parent_role: ParentRole::None,
        kind_token: "NurbsCurve",
        names: &["nurbs"],
    },
    // ── Topology selector ────────────────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::Split,
        // No Operation classifier — Split is dispatched via execute_split,
        // not execute, so geometry_op_to_operation's Split arm is
        // unreachable!(). Option<Operation> faithfully encodes this.
        operation: None,
        parent_role: ParentRole::TopologySelector,
        kind_token: "Split",
        names: &[],
    },
    // ── Profile (2-D face producers) ─────────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::RectangleProfile,
        operation: Some(Operation::ProfileRectangle),
        parent_role: ParentRole::None,
        kind_token: "RectangleProfile",
        names: &["rectangle"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::CircleProfile,
        operation: Some(Operation::ProfileCircle),
        parent_role: ParentRole::None,
        kind_token: "CircleProfile",
        names: &["circle"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::PolygonProfile,
        operation: Some(Operation::ProfilePolygon),
        parent_role: ParentRole::None,
        kind_token: "PolygonProfile",
        names: &["polygon"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::EllipseProfile,
        operation: Some(Operation::ProfileEllipse),
        parent_role: ParentRole::None,
        kind_token: "EllipseProfile",
        names: &["ellipse"],
    },
    // ── Surface (free-form, non-planar) ─────────────────────────────────────
    OpDescriptor {
        disc: GeometryOpDiscriminants::NurbsSurface,
        operation: Some(Operation::SurfaceNurbs),
        parent_role: ParentRole::None,
        kind_token: "NurbsSurface",
        names: &["nurbs_surface"],
    },
    OpDescriptor {
        disc: GeometryOpDiscriminants::Surface,
        operation: Some(Operation::Surface),
        parent_role: ParentRole::SingleTarget,
        kind_token: "Surface",
        names: &["isosurface"],
    },
];

/// Look up the descriptor for a [`GeometryOp`] discriminant.
///
/// Returns `None` only if `d` is absent from [`GEOMETRY_OP_DESCRIPTORS`]
/// (impossible when the table is complete — enforced by the
/// `geometry_op_descriptors_table_is_complete` test).
///
/// Mirrors `DimensionVector::canonical_name`'s linear scan over
/// `NAMED_DIMENSIONS` (`reify-core/src/dimension.rs`).
pub fn descriptor_for(d: GeometryOpDiscriminants) -> Option<&'static OpDescriptor> {
    GEOMETRY_OP_DESCRIPTORS.iter().find(|r| r.disc == d)
}

/// Default tolerance (in metres) used when testing whether a world-space point
/// lies on a shape, matching OCCT's `Precision::Confusion()` (~1e-7 m).
///
/// This is the single source of truth for the tolerance value shared between:
/// - [`crate::GeometryQuery::PointOnShape`] — the kernel query variant whose
///   `tolerance` field is populated with this value by the dispatcher.
/// - `OcctKernel::point_on_shape` (`reify-kernel-occt/src/lib.rs`) — the
///   kernel-side implementation that interprets the tolerance.
/// - `try_eval_topology_selector` IsOn arm (`reify-eval/src/geometry_ops.rs`)
///   — the dispatcher that passes this constant as the `tolerance` field.
///
/// All consumers (dispatcher, stubs, integration tests) import this constant
/// directly from `reify_types`.  Drift-against-OCCT pinning lives in
/// `reify-kernel-occt`'s private test module
/// (`default_point_on_shape_tolerance_m_pins_occt_precision_confusion`), which
/// calls `Precision::Confusion()` via FFI and asserts equality at runtime.
///
/// A future `is_on(point, geometry, tol: Length)` 3-arg overload (PRD §3.9)
/// will allow callers to pass a custom tolerance; this constant remains the
/// no-tolerance-argument default.
pub const DEFAULT_POINT_ON_SHAPE_TOLERANCE_M: f64 = 1e-7;

/// Default tolerance for the `contains` classifier query.
///
/// Equal to `DEFAULT_POINT_ON_SHAPE_TOLERANCE_M` (= OCCT `Precision::Confusion()`, ~1e-7 m)
/// per PRD §5.2 — both predicates use the same confusion threshold as their default.
/// Pulled at dispatch time in `geometry_ops::try_eval_topology_selector`; a future
/// explicit-tolerance `contains(solid, point, tol)` overload will pass user-supplied
/// tolerance instead.
pub const DEFAULT_CONTAINS_TOLERANCE_M: f64 = 1e-7;

/// Default number of parameter-space sample points per face / edge for
/// the `geo_equiv` topology-hash + sampled-vertex equivalence check.
///
/// Threaded from the eval-side dispatcher into `OcctKernel::geo_equiv`
/// → `ffi::geo_equiv_topo_sample(…, DEFAULT_GEO_EQUIV_SAMPLE_COUNT)`
/// so this constant remains the single authoritative source.
/// `GeometryQuery::GeoEquiv` has no `sample_count` field; the eval arm
/// reads this const at dispatch time.
///
/// Per PRD §5.2 (KGQ-δ): "geo_equiv samples N=8 points per face / edge."
pub const DEFAULT_GEO_EQUIV_SAMPLE_COUNT: usize = 8;

/// Queries against geometry handles.
#[derive(Debug, Clone)]
pub enum GeometryQuery {
    /// Compute volume in m³.
    Volume(GeometryHandleId),
    /// Compute surface area in m².
    SurfaceArea(GeometryHandleId),
    /// Compute centroid position.
    Centroid(GeometryHandleId),
    /// Compute bounding box.
    BoundingBox(GeometryHandleId),
    /// Compute minimum distance between two shapes.
    ///
    /// Dual-use: backs both the geometry-level `min_clearance` / `Distance`
    /// queries and the kinematic-constraint helpers `interferes` /
    /// `interferes_with` / `min_clearance` (PRD task 8 / task 2531). The
    /// kinematic helpers classify `Distance ≤ 0` as "intersecting" and
    /// share the same OCCT primitive (`BRepExtrema_DistShapeShape`) — see
    /// `reify_eval::geometry_ops::try_eval_kinematic_query`.
    Distance {
        from: GeometryHandleId,
        to: GeometryHandleId,
    },
    /// Compute moment of inertia around an axis.
    MomentOfInertia {
        handle: GeometryHandleId,
        axis: [f64; 3],
    },
    /// Find faces sharing at least one edge with the given face.
    ///
    /// `face_index` is the 0-based index into the shape's face enumeration
    /// (TopExp_Explorer order). Returns a `Value::List` of `Value::Int`
    /// global face indices, with the queried face itself excluded.
    AdjacentFaces {
        shape: GeometryHandleId,
        face_index: usize,
    },
    /// Find edges shared between two faces of the same solid.
    ///
    /// `face_a` and `face_b` are 0-based indices into the shape's face
    /// enumeration (TopExp_Explorer order). Returns a `Value::List` of
    /// `Value::Int` global edge indices. When `face_a == face_b`, returns
    /// an empty list (per design decision).
    SharedEdges {
        shape: GeometryHandleId,
        face_a: usize,
        face_b: usize,
    },
    /// Check whether a shape is watertight (closed, no free edges).
    ///
    /// Backed by `BRepCheck_Analyzer.IsValid()`. Returns `Value::Bool(true)` for
    /// valid SOLID/COMPSOLID/SHELL shapes. Returns `Value::Bool(false)` for
    /// COMPOUND, FACE, WIRE, EDGE, VERTEX (shape-type guard). COMPOUND is
    /// intentionally excluded because `BRepCheck_Analyzer.IsValid()` on a
    /// compound checks topological consistency, not closure — a compound of
    /// open faces would spuriously pass. Callers needing per-sub-shape
    /// watertightness should iterate the compound's children.
    IsWatertight(GeometryHandleId),
    /// Check whether every edge of a shape has at most 2 parent faces.
    ///
    /// Backed by walking the cached `edge_face_map`. Returns `Value::Bool(true)`
    /// iff every edge in the shape has ≤ 2 incident faces. Shapes with no face
    /// incidence (wires, edges, vertices) trivially return `true`.
    IsManifold(GeometryHandleId),
    /// Check whether all shells in a shape are consistently oriented.
    ///
    /// Backed by `ShapeAnalysis_Shell::CheckOrientedShells(shape, alsofree=false)`.
    /// Returns `Value::Bool(true)` iff every connected edge has opposite
    /// (FORWARD/REVERSED) orientations on its two incident faces. Shapes with
    /// no shells loaded (wires, isolated faces, vertices) trivially return `true`.
    IsOrientable(GeometryHandleId),
    /// Check whether a shape is closed (no free edges; may still be non-manifold).
    ///
    /// `Closed` is the weaker half of `Watertight = Closed ∧ Manifold`.
    /// Backed by `BRepCheck_Analyzer.IsValid()` closedness check, reusing the
    /// same SOLID|COMPSOLID|SHELL shape-type guard as `IsWatertight`.
    /// Returns `Value::Bool(false)` for COMPOUND, FACE, WIRE, EDGE, VERTEX
    /// (shape-type guard). Returns `Value::Bool(true)` for SOLID/COMPSOLID/SHELL
    /// shapes whose shells have no free (boundary) edges.
    ///
    /// Capability: [`QueryCapability::BRepAndMesh`].
    IsClosed(GeometryHandleId),
    /// Check whether a shape is a single connected component.
    ///
    /// v0 implementation: returns `true` for any shape that is not a COMPOUND or
    /// COMPSOLID (a single SOLID/SHELL/primitive is trivially connected). For
    /// COMPOUND/COMPSOLID, returns `false` when there are 2+ immediate top-level
    /// children (v0 approximation — full union-find over shared-topology compounds
    /// deferred to a future task).
    ///
    /// Capability: [`QueryCapability::BRepAndMesh`].
    IsConnected(GeometryHandleId),
    /// Check whether a shape has a finite bounding box.
    ///
    /// Backed by `BRepBndLib::Add` + `Bnd_Box` finiteness check: bounded iff
    /// the result is not void (`IsVoid() == false`) and none of the six
    /// `IsOpenX/Y/Z{min,max}` directional-open flags are set.
    /// Half-spaces and other infinite solids return `Value::Bool(false)`;
    /// finite solids (boxes, spheres, cylinders) return `Value::Bool(true)`.
    ///
    /// Capability: [`QueryCapability::BRepAndMesh`].
    IsBounded(GeometryHandleId),
    /// Compute the center of mass for a uniform-density solid.
    ///
    /// For uniform-density solids, the center of mass coincides with the
    /// geometric centroid, so `density` is currently unused at the kernel
    /// level — the result is identical to `Centroid(handle)`. The `density`
    /// field is retained for API parity with the eventual stdlib
    /// `center_of_mass(s, ρ)` function and for forward-compatibility with
    /// non-uniform density models.
    ///
    /// Returns `Value::String` with JSON encoding `{"x":_,"y":_,"z":_}`,
    /// identical to the `Centroid` variant.
    CenterOfMass {
        handle: GeometryHandleId,
        density: f64,
    },
    /// Compute the full 3×3 inertia tensor (mass-weighted) about the centroid.
    ///
    /// Uses `BRepGProp::VolumeProperties` + `GProp_GProps::MatrixOfInertia()`.
    /// Each entry of OCCT's volume-weighted matrix is multiplied by `density`
    /// to yield the mass-weighted tensor in kg·m².
    ///
    /// Returns `Value::List(rows)` where each row is `Value::List(Vec<Value::Real>)`
    /// of three reals, in row-major order:
    /// ```text
    /// [[m11, m12, m13],
    ///  [m21, m22, m23],
    ///  [m31, m32, m33]]
    /// ```
    /// This 3-row 3-col layout matches the shape the eventual
    /// `Tensor<2, 3, MomentOfInertia>` stdlib type will expect.
    InertiaTensor {
        handle: GeometryHandleId,
        density: f64,
    },
    /// Compute the length of an edge in meters.
    ///
    /// Backed by `BRepGProp::LinearProperties` + `GProp_GProps::Mass()`.
    /// Returns `Value::Real(length_m)`. Intended for handles that name a
    /// single edge (e.g. those produced by `extract_edges`); on other
    /// shape types the result is the sum of all edge lengths in the shape.
    EdgeLength(GeometryHandleId),
    /// Compute the unit tangent of an edge at its parametric midpoint.
    ///
    /// Backed by `BRepAdaptor_Curve::D1` evaluated at
    /// `(FirstParameter + LastParameter) / 2`. Returns
    /// `Value::String` with JSON encoding `{"x":_,"y":_,"z":_}` of the
    /// normalised tangent vector (sign is the curve's parametric direction
    /// — callers needing direction-agnostic comparisons should accept
    /// either sign).
    EdgeTangent(GeometryHandleId),
    /// Compute the unit normal of a face at its centroid.
    ///
    /// Backed by `BRepGProp::SurfaceProperties` + `BRepAdaptor_Surface::D1`.
    /// Returns `Value::String` with JSON encoding `{"x":_,"y":_,"z":_}` of
    /// the normalised face normal (orientation follows the underlying
    /// surface's parametric +N — callers needing direction-agnostic
    /// comparisons should accept either sign).
    FaceNormal(GeometryHandleId),
    /// Classify the underlying surface of a face by its OCCT
    /// `BRepAdaptor_Surface::GetType()` (`GeomAbs_*`) result.
    ///
    /// Returns `Value::String` whose payload is the canonical surface-kind
    /// name (`"Plane"`, `"Cylinder"`, `"Cone"`, `"Sphere"`, `"Torus"`,
    /// `"BezierSurface"`, `"BSplineSurface"`, `"OffsetSurface"`, or
    /// `"Other"`). Decoded by the Rust caller into [`FaceSurfaceKind`] via
    /// `TryFrom<&str>`. The string-based wire format is intentional: cxx
    /// bridge does not natively support shared enums with a fixed tag set,
    /// and a canonical string is self-documenting and forward-compatible
    /// with new OCCT GeomAbs variants.
    ///
    /// Powers PRD line 78's `%Plane`/`%Cylinder`/… geometry-type filters
    /// via `selector_vocabulary_v2::faces_by_surface_kind`.
    FaceSurfaceKind(GeometryHandleId),
    /// Classify the underlying curve of an edge by its OCCT
    /// `BRepAdaptor_Curve::GetType()` (`GeomAbs_*`) result.
    ///
    /// Returns `Value::String` whose payload is the canonical curve-kind
    /// name (`"Line"`, `"Circle"`, `"Ellipse"`, `"Hyperbola"`, `"Parabola"`,
    /// `"BezierCurve"`, `"BSplineCurve"`, `"OffsetCurve"`, or `"Other"`).
    /// Decoded by the Rust caller into [`EdgeCurveKind`] via
    /// `TryFrom<&str>`.
    ///
    /// Powers PRD line 78's `%Line`/`%Circle`/… geometry-type filters
    /// via `selector_vocabulary_v2::edges_by_curve_kind`.
    EdgeCurveKind(GeometryHandleId),
    /// List the faces that own a given edge of a solid (the edge's "ancestor"
    /// faces in topology terms).
    ///
    /// `edge_index` is the 0-based index into the shape's edge enumeration
    /// (canonical `TopExp::MapShapes(.., TopAbs_EDGE, ..)` order — same as
    /// `extract_edges`). Returns a `Value::List` of `Value::Int` global face
    /// indices into the canonical face enumeration. For a manifold solid every
    /// edge has exactly two ancestor faces, but the kernel does not enforce
    /// this — degenerate edges may surface 1 or > 2.
    ///
    /// Powers PRD line 81's `ancestors(edge)` topological walk via
    /// `selector_vocabulary_v2::ancestor_faces_of_edge`.
    AncestorFacesOfEdge {
        shape: GeometryHandleId,
        edge_index: usize,
    },
    /// Recover the parent body handle of a sub-shape produced by
    /// [`GeometryKernel::extract_edges`] / [`GeometryKernel::extract_faces`].
    ///
    /// The kernel records the parent on every `extract_*` call so any
    /// sub-handle can answer "what solid did I come from?" without
    /// re-extraction. Returns a `Value::Int(parent_id.0 as i64)`; the
    /// caller decodes back into a `GeometryHandleId`. A handle without a
    /// recorded parent (e.g. one produced directly by `execute`) surfaces
    /// as `QueryError::QueryFailed`.
    ///
    /// Powers PRD line 81's `owner_body(sub)` topological walk via
    /// `selector_vocabulary_v2::owner_body_of`.
    OwnerBody(GeometryHandleId),
    /// Project an arbitrary world-space point onto a shape and return the
    /// closest surface (or curve / vertex) point.
    ///
    /// Backed by `BRepExtrema_DistShapeShape` between the geometry handle and
    /// a `Vertex`-shape constructed from `(px, py, pz)`. Returns
    /// `Value::String` with JSON encoding `{"x":_,"y":_,"z":_}`, identical to
    /// the `Centroid` / `FaceNormal` / `EdgeTangent` wire format. The
    /// dispatcher decodes back into `Value::Point(vec![length(x), length(y),
    /// length(z)])` via the existing
    /// `reify_eval::topology_selectors::parse_xyz_value` helper.
    ///
    /// Powers the v0.1 stdlib helper
    /// `closest_point<G: Geometry>(point: Point3<Length>, geometry: G) ->
    /// Point3<Length>` (PRD §3.9). Eval-time wiring lives in
    /// `reify_eval::geometry_ops::try_eval_topology_selector`.
    ClosestPointOnShape {
        handle: GeometryHandleId,
        px: f64,
        py: f64,
        pz: f64,
    },
    /// Test whether a world-space point lies on (or inside) a shape, within a
    /// kernel-supplied tolerance.
    ///
    /// Backed by `BRepExtrema_DistShapeShape` between the handle and a
    /// `Vertex` built from `(px, py, pz)`; "on" is `distance ≤ tolerance`.
    /// Returns `Value::Bool`. The OCCT `Precision::Confusion()` (~1e-7),
    /// exposed as [`DEFAULT_POINT_ON_SHAPE_TOLERANCE_M`], is the recommended
    /// default, supplied by the dispatcher; an explicit
    /// `is_on(point, geometry, tol: Length)` overload is deferred per PRD §3.9.
    ///
    /// Note: the underlying primitive returns `true` for any interior solid
    /// point at any positive tolerance (because the closest point on a
    /// closed solid is the point itself once it's inside) — this is the v0.1
    /// contract and is documented at the kernel-side `point_on_shape`
    /// rustdoc.
    ///
    /// Powers the v0.1 stdlib helper
    /// `is_on<G: Geometry>(point: Point3<Length>, geometry: G) -> Bool`.
    PointOnShape {
        handle: GeometryHandleId,
        px: f64,
        py: f64,
        pz: f64,
        tolerance: f64,
    },
    /// Test whether a 3D point `(px, py, pz)` is inside or on the boundary of
    /// the closed solid identified by `handle`.
    ///
    /// Backed by `BRepClass3d_SolidClassifier(shape).Perform(gp_Pnt, tolerance)`.
    /// Returns `true` when `State() == TopAbs_IN || State() == TopAbs_ON`
    /// (closed-solid membership: interior and boundary points are both "contained").
    ///
    /// The default `tolerance` is [`DEFAULT_CONTAINS_TOLERANCE_M`] (= OCCT
    /// `Precision::Confusion()`, ~1e-7 m), supplied by the dispatcher per §5.2.
    ///
    /// Powers the v0.1 stdlib helper
    /// `contains(solid: Geometry, point: Point3<Length>) -> Bool` (PRD §9 KGQ-β).
    Contains {
        handle: GeometryHandleId,
        px: f64,
        py: f64,
        pz: f64,
        tolerance: f64,
    },
    /// Test whether two shapes `left` and `right` are geometrically equivalent
    /// within `tolerance` using topology-count matching and sampled-vertex
    /// proximity.
    ///
    /// Algorithm (§5.1): (1) compare per-kind (vertex/edge/face) counts via
    /// `TopExp::MapShapes` for both shapes — a count mismatch returns `false`
    /// immediately; (2) evaluate [`DEFAULT_GEO_EQUIV_SAMPLE_COUNT`] (= 8)
    /// uniform parameter points per face / edge in canonical order and require
    /// every `|p_left − p_right| < tolerance`.
    ///
    /// The tolerance is supplied by the caller (explicit user arg per §5.2;
    /// no default-tolerance const for geo_equiv).
    ///
    /// Capability: [`QueryCapability::BRepAndMesh`] (§5.4).
    ///
    /// STRICT-VARIANT NOTE: A future `geo_equiv_strict` using symmetric
    /// Hausdorff distance is deferred to v0.4 per PRD §5.1 + Open Question §10.
    ///
    /// Powers the v0.1 stdlib helper
    /// `geo_equiv(a: Geometry, b: Geometry, tol: Length) -> Bool` (PRD §9 KGQ-δ).
    GeoEquiv {
        left: GeometryHandleId,
        right: GeometryHandleId,
        tolerance: f64,
    },
    /// Compute the unsigned dihedral angle between two surfaces (faces) of a
    /// solid (or two distinct solids) in radians ∈ `[0, π]`.
    ///
    /// Backed by `BRepAdaptor_Surface::D1` evaluated at each face's centroid,
    /// taking `acos(|n_a · n_b|)`-style absolute-cos to keep the result
    /// orientation-agnostic. Returns `Value::Real(rad)`; the eval-side
    /// dispatcher wraps as `Value::angle(rad)`.
    ///
    /// Powers the v0.1 stdlib helper
    /// `angle_between_surfaces(a: Surface, b: Surface) -> Angle` (PRD §3.9).
    SurfaceAngle {
        face_a: GeometryHandleId,
        face_b: GeometryHandleId,
    },
    /// Compute the outward unit normal of a face at a Cartesian query point
    /// `(px, py, pz)` (in metres).
    ///
    /// The query point is projected onto the face's underlying surface via
    /// `ShapeAnalysis_Surface::ValueOfUV(point, 1e-9)` to obtain parametric
    /// coordinates `(u, v)`, then the orientation-aware outward normal is
    /// computed via `BRepAdaptor_Surface::D1` at `(u, v)` with a
    /// `TopAbs_REVERSED` flip to produce the topologically-outward direction.
    ///
    /// This is the at-point variant of [`GeometryQuery::FaceNormal`] (centroid):
    /// while `FaceNormal` evaluates at the face's centroid (correct for flat
    /// faces), `FaceNormalAt` evaluates at the caller-supplied world-space
    /// point — required for curved surfaces (future KGQ-μ) where the
    /// centroid normal diverges from the local normal at the query point.
    ///
    /// Returns `Value::String` with JSON encoding `{"x":_,"y":_,"z":_}` of
    /// the outward unit normal, identical to the `FaceNormal` wire format.
    /// The eval-side dispatcher decodes this into
    /// `Value::Vector(vec![Value::Real(x), Value::Real(y), Value::Real(z)])`.
    ///
    /// Powers the v0.3 stdlib helper
    /// `normal(surface: Surface, point: Point3<Length>) -> Vector3<Dimensionless>`
    /// (PRD `docs/prds/v0_3/kernel-geometry-queries.md` §9 KGQ-ζ).
    FaceNormalAt {
        handle: GeometryHandleId,
        px: f64,
        py: f64,
        pz: f64,
    },
    /// Compute the signed curvature of an edge (curve) at the closest point on
    /// the curve to the Cartesian query point `(px, py, pz)` (in metres).
    ///
    /// The query point is projected onto the underlying curve via
    /// `GeomAPI_ProjectPointOnCurve` to obtain the curve parameter `t`, then
    /// curvature is evaluated via `BRepLProp_CLProps(...).Curvature()`. The
    /// sign convention follows the Frenet frame: positive curvature bends
    /// toward the principal normal.
    ///
    /// Returns `Value::Real` (SI units: 1/m = m⁻¹, i.e. the `Curvature`
    /// dimension = 1/Length). The eval-side dispatcher wraps this in
    /// `Value::Scalar { si_value, dimension: Dimension::Curvature }`.
    ///
    /// Powers the v0.3 stdlib helper
    /// `curvature(curve: Curve, point: Point3<Length>) -> Scalar<Curvature>`
    /// (PRD `docs/prds/v0_3/kernel-geometry-queries.md` §9 KGQ-μ).
    ///
    /// # Wire format
    /// `Value::Real(kappa)` where `kappa` is in SI units (1/m).
    ///
    /// # Capability
    /// `BRepOnly` — requires a BRep (OCCT) edge; mesh-only representations
    /// do not support differential curve properties.
    CurveCurvatureAt {
        handle: GeometryHandleId,
        px: f64,
        py: f64,
        pz: f64,
    },
    /// Compute the principal curvatures of a face (surface) at the parametric
    /// point `(u, v)`.
    ///
    /// Delegates to the existing `OcctKernel::curvature_at(handle, u, v)`
    /// safe wrapper, which calls `BRepAdaptor_Surface::D2` to compute the
    /// first and second fundamental forms, then extracts the principal
    /// curvatures via `BRepLProp_SLProps`.
    ///
    /// Returns a 2×2 diagonal principal-curvature matrix encoded as nested
    /// `Value::List`: `[[kappa_max, 0.0], [0.0, kappa_min]]` where both
    /// values are in SI units (1/m). The trace/2 equals the mean curvature H
    /// and the det equals the Gaussian curvature K = kappa_max * kappa_min.
    /// The eval-side dispatcher repackages this as `Value::Matrix`.
    ///
    /// Powers the v0.3 stdlib helper
    /// `curvature(surface: Surface, point: Point3<Length>) -> Matrix<2,2,Curvature>`
    /// (PRD `docs/prds/v0_3/kernel-geometry-queries.md` §9 KGQ-μ).
    ///
    /// # Wire format
    /// `Value::List([Value::List([Value::Real(kappa_max), Value::Real(0.0)]),
    ///               Value::List([Value::Real(0.0), Value::Real(kappa_min)])])`
    ///
    /// # Capability
    /// `BRepOnly` — requires a BRep (OCCT) face; mesh-only representations
    /// do not support differential surface properties.
    SurfaceCurvatureAt {
        handle: GeometryHandleId,
        u: f64,
        v: f64,
    },
    /// Compute the maximum deviation between an `actual` mesh (produced by
    /// tessellating `actual` at `tolerance` deflection) and the exact B-rep
    /// `nominal` shape.
    ///
    /// # Semantics
    /// Promotes `OcctKernel::measure_mesh_deviation` (built tess-QA-only by
    /// task 4198) into a repr-gated geometry query. The kernel arm:
    /// 1. Tessellates `actual` at the given `tolerance` (metres) via
    ///    `OcctKernel::tessellate(actual, tolerance)`.
    /// 2. Calls `OcctKernel::measure_mesh_deviation(nominal, &actual_mesh)` —
    ///    samples 4 interior points per triangle, projects onto the exact
    ///    nominal B-rep, returns the global maximum deviation in metres.
    ///
    /// # Wire format
    /// `Value::Real(dev_m)` where `dev_m ≥ 0` is in SI metres.
    /// The eval dispatcher wraps this into
    /// `Value::Scalar { dimension: LENGTH, si_value: dev_m }`.
    ///
    /// # Honest floor (G6)
    /// For a unit box offset by 0.5 mm the true maximum deviation is exactly
    /// 0.5 mm (= 5e-4 m). The f32-quantization error on planar faces is
    /// ≤ 1e-5 m (mesh_deviation.rs B1 bound, validated by done 4198) — ~2
    /// orders below the 0.5 mm signal. Tests assert an inequality, not
    /// exactness.
    ///
    /// # Capability
    /// `BRepOnly` — both operands require OCCT: `actual` must be tessellated
    /// by OCCT, and `nominal` projected onto its exact B-rep.
    ///
    /// ζ / PRD contract C4 (`docs/prds/v0_6/gdt-geometric-zones-and-containment.md`).
    MaxDeviation {
        /// Handle to the actual (as-built / measured) geometry.
        actual: GeometryHandleId,
        /// Handle to the nominal (design-intent) geometry.
        nominal: GeometryHandleId,
        /// Tessellation deflection for `actual` (metres). The eval
        /// dispatcher fills this from `MAX_DEVIATION_TESSELLATION_TOLERANCE_M`
        /// (= 0.0001 m, mirroring `Engine::DEFAULT_TESSELLATION_TOLERANCE`).
        tolerance: f64,
    },
    /// Project a face's underlying analytic surface to a datum `Value`
    /// (geometric-relations ε, PRD §7.2 / design §2.2).
    ///
    /// Backed by `BRepAdaptor_Surface::GetType()` (`GeomAbs_*`) classification
    /// → `gp_*::Axis()`/`Location()` extraction. Returns the projected datum
    /// `Value` selected by GeomAbs kind: `Value::Axis` for Cylinder/Cone,
    /// `Value::Plane` for Plane, `Value::Point` for the Sphere centre. The
    /// radius / semi-angle / apex parameters ride in the FFI struct's
    /// `scalar1`/`scalar2` and are retained in the bundle's trait record but
    /// are not consumed by the `.axis`/`.plane`/`.point` projections here.
    ///
    /// # Capability
    /// `BRepOnly` — analytic surface classification requires OCCT; mesh /
    /// voxel representations cannot answer it.
    FaceAnalyticDatum(GeometryHandleId),
    /// Project an edge's underlying analytic curve to a datum `Value`
    /// (geometric-relations ε).
    ///
    /// Backed by `BRepAdaptor_Curve::GetType()` (`GeomAbs_*`) classification.
    /// Returns `Value::Axis` for a `GeomAbs_Line` edge (position + direction)
    /// and for a `GeomAbs_Circle`/`Ellipse` edge (centre + axis direction; the
    /// radius rides in the FFI struct).
    ///
    /// # Capability
    /// `BRepOnly` — analytic curve classification requires OCCT.
    EdgeAnalyticDatum(GeometryHandleId),
    /// Local modelling tolerance of a sub-shape via `BRep_Tool::Tolerance`
    /// (geometric-relations ε).
    ///
    /// Returns `Value::Real(tol_m)` — the face/edge/vertex tolerance in
    /// kernel-native units (metres). Feeds the feature-datum dedup tolerance
    /// formula `max(confusion_floor, localTol(A), localTol(B))` (design §2.3).
    ///
    /// # Capability
    /// `BRepOnly` — `BRep_Tool::Tolerance` is an OCCT B-rep concept.
    ShapeLocalTolerance(GeometryHandleId),
}

impl GeometryQuery {
    /// Stable static label for this variant — used in error messages so format
    /// strings interpolate a stable token rather than the full `Debug` print.
    ///
    /// Returning `&'static str` makes the method zero-allocation. The
    /// exhaustive `match` means adding a new `GeometryQuery` variant requires
    /// adding an arm here at the same diff site; the compiler enforces
    /// this — eliminating the cross-crate drift surface where downstream
    /// kernels previously had to maintain their own copy of this table.
    pub fn kind_name(&self) -> &'static str {
        match self {
            GeometryQuery::Volume(_) => "Volume",
            GeometryQuery::SurfaceArea(_) => "SurfaceArea",
            GeometryQuery::Centroid(_) => "Centroid",
            GeometryQuery::BoundingBox(_) => "BoundingBox",
            GeometryQuery::Distance { .. } => "Distance",
            GeometryQuery::MomentOfInertia { .. } => "MomentOfInertia",
            GeometryQuery::AdjacentFaces { .. } => "AdjacentFaces",
            GeometryQuery::AncestorFacesOfEdge { .. } => "AncestorFacesOfEdge",
            GeometryQuery::SharedEdges { .. } => "SharedEdges",
            GeometryQuery::IsWatertight(_) => "IsWatertight",
            GeometryQuery::IsManifold(_) => "IsManifold",
            GeometryQuery::IsOrientable(_) => "IsOrientable",
            GeometryQuery::IsClosed(_) => "IsClosed",
            GeometryQuery::IsConnected(_) => "IsConnected",
            GeometryQuery::IsBounded(_) => "IsBounded",
            GeometryQuery::CenterOfMass { .. } => "CenterOfMass",
            GeometryQuery::InertiaTensor { .. } => "InertiaTensor",
            GeometryQuery::EdgeLength(_) => "EdgeLength",
            GeometryQuery::EdgeTangent(_) => "EdgeTangent",
            GeometryQuery::FaceNormal(_) => "FaceNormal",
            GeometryQuery::FaceSurfaceKind(_) => "FaceSurfaceKind",
            GeometryQuery::EdgeCurveKind(_) => "EdgeCurveKind",
            GeometryQuery::OwnerBody(_) => "OwnerBody",
            GeometryQuery::ClosestPointOnShape { .. } => "ClosestPointOnShape",
            GeometryQuery::PointOnShape { .. } => "PointOnShape",
            GeometryQuery::Contains { .. } => "Contains",
            GeometryQuery::GeoEquiv { .. } => "GeoEquiv",
            GeometryQuery::SurfaceAngle { .. } => "SurfaceAngle",
            GeometryQuery::FaceNormalAt { .. } => "FaceNormalAt",
            GeometryQuery::CurveCurvatureAt { .. } => "CurveCurvatureAt",
            GeometryQuery::SurfaceCurvatureAt { .. } => "SurfaceCurvatureAt",
            GeometryQuery::MaxDeviation { .. } => "MaxDeviation",
            GeometryQuery::FaceAnalyticDatum(_) => "FaceAnalyticDatum",
            GeometryQuery::EdgeAnalyticDatum(_) => "EdgeAnalyticDatum",
            GeometryQuery::ShapeLocalTolerance(_) => "ShapeLocalTolerance",
        }
    }
}

/// Per-query capability flag: which geometry representations a query can
/// operate on, as specified by PRD
/// `docs/prds/v0_3/kernel-geometry-queries.md` §5.4.
///
/// Used by the multi-kernel dispatcher to fail closed when a BRep-only query
/// is asked of a non-BRep (Mesh/Voxel/Sdf/VolumeMesh) realization. The gate
/// function that maps `(ReprKind, QueryCapability)` to a routing decision is
/// `reify_eval::geometry_ops::gate_query_capability`.
///
/// # Severity convention
///
/// | Variant       | Repr that satisfies it      |
/// |---------------|-----------------------------|
/// | `BRepOnly`    | [`ReprKind::BRep`] only     |
/// | `MeshOnly`    | [`ReprKind::Mesh`] only     |
/// | `BRepAndMesh` | Either [`ReprKind::BRep`] or [`ReprKind::Mesh`] |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueryCapability {
    /// Query can only be evaluated against a BRep (OCCT) representation.
    ///
    /// Examples from PRD §5.4: `edge_length`, `curvature` (KGQ-μ),
    /// `surface_curvature` (KGQ-μ), `perimeter` (KGQ-ν).
    BRepOnly,
    /// Query can only be evaluated against a Mesh (Manifold) representation.
    ///
    /// Reserved for future mesh-native queries; no extant variants as of v0.3.
    MeshOnly,
    /// Query can be evaluated against either BRep or Mesh representations.
    ///
    /// The dispatcher routes BRep inputs to OCCT and Mesh inputs to Manifold.
    BRepAndMesh,
}

impl GeometryQuery {
    /// Map each query variant to its capability class per PRD §5.4.
    ///
    /// The match is EXHAUSTIVE with NO `_` wildcard — mirroring the
    /// [`GeometryQuery::kind_name`] precedent. Adding a new `GeometryQuery`
    /// variant requires adding an arm here at the same diff site; the
    /// compiler enforces this, eliminating silent mis-routing of future
    /// BRep-only variants (e.g. `CurveCurvatureAt`/`SurfaceCurvatureAt`
    /// added by KGQ-μ, `Perimeter` by KGQ-ν) to the wrong kernel.
    ///
    /// # Adding new variants
    ///
    /// **BRep-only variants MUST add `=> QueryCapability::BRepOnly` here.**
    /// A wildcard `_ => BRepAndMesh` would silently mis-route future
    /// BRep-only queries to the Manifold kernel — the compiler enforces
    /// correctness at the diff site.
    // G-allow: task #3623 (done) QueryCapability enum mapping; consumer is the capability-dispatch arm in subsequent #3623 (done) steps
    pub fn capability_kind(&self) -> QueryCapability {
        match self {
            // §5.4 BRepOnly set (extant as of this commit; KGQ-ν adds Perimeter)
            GeometryQuery::EdgeLength(_) => QueryCapability::BRepOnly,
            // KGQ-μ: curvature of a curve or surface requires OCCT differential
            // property evaluation — not available on Mesh representations.
            GeometryQuery::CurveCurvatureAt { .. } => QueryCapability::BRepOnly,
            GeometryQuery::SurfaceCurvatureAt { .. } => QueryCapability::BRepOnly,
            // ζ / C4: both operands require OCCT (actual tessellated by OCCT,
            // nominal projected onto exact B-rep) — so MaxDeviation is BRepOnly.
            GeometryQuery::MaxDeviation { .. } => QueryCapability::BRepOnly,
            // ε: analytic surface/curve classification + BRep_Tool::Tolerance
            // require OCCT — BRep-only (mesh/voxel reprs cannot answer them).
            GeometryQuery::FaceAnalyticDatum(_) => QueryCapability::BRepOnly,
            GeometryQuery::EdgeAnalyticDatum(_) => QueryCapability::BRepOnly,
            GeometryQuery::ShapeLocalTolerance(_) => QueryCapability::BRepOnly,

            // All other extant variants default to BRepAndMesh.
            GeometryQuery::Volume(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::SurfaceArea(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::Centroid(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::BoundingBox(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::Distance { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::MomentOfInertia { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::AdjacentFaces { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::SharedEdges { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::IsWatertight(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::IsManifold(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::IsOrientable(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::IsClosed(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::IsConnected(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::IsBounded(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::CenterOfMass { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::InertiaTensor { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::EdgeTangent(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::FaceNormal(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::FaceSurfaceKind(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::EdgeCurveKind(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::AncestorFacesOfEdge { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::OwnerBody(_) => QueryCapability::BRepAndMesh,
            GeometryQuery::ClosestPointOnShape { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::PointOnShape { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::Contains { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::GeoEquiv { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::SurfaceAngle { .. } => QueryCapability::BRepAndMesh,
            GeometryQuery::FaceNormalAt { .. } => QueryCapability::BRepAndMesh,
        }
    }
}

/// Geometric kind of a face's underlying surface, matching OCCT's
/// `GeomAbs_*` taxonomy via `BRepAdaptor_Surface::GetType()`.
///
/// Returned (or implied via the `Value::String` wire format) by
/// [`GeometryQuery::FaceSurfaceKind`]. Consumed by
/// `selector_vocabulary_v2::faces_by_surface_kind` to implement PRD
/// line 78's `%Plane`/`%Cylinder`/`%Cone`/`%Sphere`/`%Torus` slots.
///
/// The `BezierSurface`/`BSplineSurface` arms are kept distinct (rather
/// than collapsed under a generic `Spline`) because OCCT's classification
/// distinguishes them at the type level; the `OffsetSurface` arm is
/// preserved for completeness against the OCCT taxonomy. `Other` is the
/// safety-net arm for forward compatibility — a future OCCT version that
/// adds a new GeomAbs variant will surface as `Other` here, not silently
/// classify as one of the existing arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaceSurfaceKind {
    Plane,
    Cylinder,
    Cone,
    Sphere,
    Torus,
    BezierSurface,
    BSplineSurface,
    OffsetSurface,
    Other,
}

impl FaceSurfaceKind {
    /// Decode a canonical surface-kind name into a [`FaceSurfaceKind`].
    ///
    /// Mirrors the wire format produced by
    /// [`GeometryQuery::FaceSurfaceKind`] and consumed by
    /// `selector_vocabulary_v2::faces_by_surface_kind`. Returns the
    /// originating string (so callers can embed it in error diagnostics)
    /// when the name is not one of the documented canonical strings.
    pub fn try_from_str(s: &str) -> Result<Self, &str> {
        match s {
            "Plane" => Ok(FaceSurfaceKind::Plane),
            "Cylinder" => Ok(FaceSurfaceKind::Cylinder),
            "Cone" => Ok(FaceSurfaceKind::Cone),
            "Sphere" => Ok(FaceSurfaceKind::Sphere),
            "Torus" => Ok(FaceSurfaceKind::Torus),
            "BezierSurface" => Ok(FaceSurfaceKind::BezierSurface),
            "BSplineSurface" => Ok(FaceSurfaceKind::BSplineSurface),
            "OffsetSurface" => Ok(FaceSurfaceKind::OffsetSurface),
            "Other" => Ok(FaceSurfaceKind::Other),
            _ => Err(s),
        }
    }
}

/// Geometric kind of an edge's underlying curve, matching OCCT's
/// `GeomAbs_*` taxonomy via `BRepAdaptor_Curve::GetType()`.
///
/// Returned (or implied via the `Value::String` wire format) by
/// [`GeometryQuery::EdgeCurveKind`]. Consumed by
/// `selector_vocabulary_v2::edges_by_curve_kind` to implement PRD line
/// 78's `%Line`/`%Circle`/`%Ellipse`/etc. slots.
///
/// `Other` is the safety-net arm for forward compatibility against new
/// OCCT GeomAbs variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeCurveKind {
    Line,
    Circle,
    Ellipse,
    Hyperbola,
    Parabola,
    BezierCurve,
    BSplineCurve,
    OffsetCurve,
    Other,
}

impl EdgeCurveKind {
    /// Decode a canonical curve-kind name into an [`EdgeCurveKind`].
    ///
    /// Mirrors the wire format produced by
    /// [`GeometryQuery::EdgeCurveKind`] and consumed by
    /// `selector_vocabulary_v2::edges_by_curve_kind`. Returns the
    /// originating string (so callers can embed it in error diagnostics)
    /// when the name is not one of the documented canonical strings.
    pub fn try_from_str(s: &str) -> Result<Self, &str> {
        match s {
            "Line" => Ok(EdgeCurveKind::Line),
            "Circle" => Ok(EdgeCurveKind::Circle),
            "Ellipse" => Ok(EdgeCurveKind::Ellipse),
            "Hyperbola" => Ok(EdgeCurveKind::Hyperbola),
            "Parabola" => Ok(EdgeCurveKind::Parabola),
            "BezierCurve" => Ok(EdgeCurveKind::BezierCurve),
            "BSplineCurve" => Ok(EdgeCurveKind::BSplineCurve),
            "OffsetCurve" => Ok(EdgeCurveKind::OffsetCurve),
            "Other" => Ok(EdgeCurveKind::Other),
            _ => Err(s),
        }
    }
}

/// Export formats for geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    Step,
    Stl,
    Obj,
    ThreeMF,
}

/// Kernel-neutral STEP application protocol (schema) for STEP export.
///
/// Mirrors the DSL `STEPVersion` enum (`stdlib/io.ri`): a declared
/// `STEPOutput.version` selects which STEP schema the writer emits. This
/// type is kernel-agnostic — `as_str()` yields the DSL variant names
/// (`"AP203"` / `"AP214"` / `"AP242"`), NOT any kernel-private token. The
/// OCCT-specific `write.step.schema` token mapping (AP214→`AP214DIS`,
/// AP242→`AP242DIS`) and the honest AP242→AP214 degradation live next to
/// the kernel that owns them, in `occt_wrapper.cpp` — never here, so the
/// IR crate stays free of OCCT implementation details.
///
/// The default is [`StepSchema::Ap214`], matching `STEPOutput.version`'s
/// DSL default, so an absent `version` writes the canonical AP214
/// `AUTOMOTIVE_DESIGN` schema. The OCCT writer pins this to the `AP214DIS`
/// token explicitly on every call — including the default path, for
/// per-call determinism (see `occt_wrapper.cpp`) — rather than inheriting
/// OCCT's compiled-in default (`AP214CD`, the first-registered enum value).
/// The FILE_SCHEMA *name* (`AUTOMOTIVE_DESIGN`) is unchanged, but its
/// version identifier is now deterministic rather than build-dependent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StepSchema {
    /// AP203 — Configuration Controlled 3D Design (OCCT EXPRESS schema
    /// `CONFIG_CONTROL_DESIGN`).
    Ap203,
    /// AP214 — Automotive Design (OCCT EXPRESS schema `AUTOMOTIVE_DESIGN`).
    /// The default schema.
    #[default]
    Ap214,
    /// AP242 — Managed Model-Based 3D Engineering. Best-effort: the OCCT
    /// writer requests it and, if the linked build rejects it, degrades to
    /// AP214 while raising [`ExportWarning::StepAp242Fallback`].
    Ap242,
}

impl StepSchema {
    /// The kernel-neutral string for this schema — the DSL `STEPVersion`
    /// variant name (`"AP203"` / `"AP214"` / `"AP242"`). This is NOT the
    /// OCCT `write.step.schema` token; the kernel maps it to its own token.
    pub fn as_str(&self) -> &'static str {
        match self {
            StepSchema::Ap203 => "AP203",
            StepSchema::Ap214 => "AP214",
            StepSchema::Ap242 => "AP242",
        }
    }
}

/// Per-export options threaded into [`GeometryKernel::export_with_options`].
///
/// Kept as a struct (rather than individual args) so future per-export knobs
/// can be added without churning the trait signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExportOptions {
    /// The STEP application protocol to write. Ignored by non-STEP exports.
    pub step_schema: StepSchema,
    /// Per-body sRGB color for 3MF export. When `Some`, write_3mf emits a
    /// `<basematerials>` resource. Ignored by non-3MF formats.
    pub color: Option<crate::color::Rgb8>,
    /// Include material data in 3MF output (drives `W_3MF_NO_MATERIALS` when
    /// `color` is `None`). Ignored by non-3MF formats. Default: `false`.
    pub include_materials: bool,
    /// Include per-vertex color data in 3MF output (drives `W_3MF_NO_MATERIALS`
    /// when `color` is `None`). Ignored by non-3MF formats. Default: `false`.
    pub include_colors: bool,
}

/// A kernel-neutral, non-fatal warning raised during export.
///
/// The kernel layer raises these; the reify-eval driver translates them into
/// user-facing diagnostics. Keeping warnings neutral keeps the kernel free of
/// any dependency on reify-eval's `Diagnostic` type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportWarning {
    /// AP242 was requested but the linked kernel rejected it; the export
    /// degraded to AP214 (honest degradation, not a silent lie).
    StepAp242Fallback,
    /// 3MF export: `include_materials` or `include_colors` was requested but
    /// no `color` was supplied — geometry was written; materials were omitted.
    /// Maps to the `W_3MF_NO_MATERIALS` diagnostic code in the build driver.
    ThreeMfNoMaterials,
}

/// Tessellated mesh for visualization.
///
/// **Units:** `vertices` are in SI METRES — reify model space. Every kernel
/// tessellation produces metres, and every consumer that needs another unit
/// converts at its own boundary. In particular every export writer that carries
/// a unit DECLARATION or targets a format with a settled unit CONVENTION scales
/// to millimetres at its own vertex-emit site — [`write_3mf`] to match the
/// `unit="millimeter"` it declares, [`write_stl_binary`] / [`write_stl_ascii`]
/// to match STL's de-facto millimetre convention — so callers hand these
/// writers metres and never pre-scale. Leaving this unstated is the root
/// ambiguity that produced the 1000× STEP/3MF unit mislabel, so state it here
/// rather than at each use site.
///
/// `normals` carry NO length unit: they are dimensionless unit direction
/// vectors, invariant under the uniform positive metre→millimetre scale the
/// export writers apply, so no writer converts them (and none must).
#[derive(Debug, Clone)]
pub struct Mesh {
    /// Vertex positions in SI metres, flat [x0, y0, z0, x1, y1, z1, ...].
    pub vertices: Vec<f32>,
    /// Triangle indices, flat [i0, i1, i2, i3, i4, i5, ...].
    pub indices: Vec<u32>,
    /// Optional vertex normals, flat like vertices.
    pub normals: Option<Vec<f32>>,
}

// ── MeshContract (INV-GEO-1) ─────────────────────────────────────────────────
//
// See `docs/prds/kernel-seam-contracts.md` §2/§3 for the full contract. This
// is the seam between `reify-ir` (kernel-agnostic) and the kernel crates:
// `Mesh::validate` checks the producer obligations every kernel emitting a
// `Mesh` must satisfy; `Mesh::weldedness` reports the orthogonal
// consumer-capability axis (raw index welding), which is NOT gated by
// `validate` — OCCT's per-face-block tessellation output
// (`occt_wrapper.cpp:5847`) is unwelded by design and still fully valid.

/// A [`Mesh`] that has passed [`Mesh::validate`] — a proof-carrying newtype
/// witnessing that the wrapped mesh satisfies every producer obligation of
/// the mesh contract (finite, index-valid, non-degenerate, closed, and
/// consistently wound on its position-welded quotient topology).
///
/// Minted only by [`Mesh::validate`]; there is no public constructor, so
/// holding a `ValidatedMesh` is itself evidence the checks ran and passed.
#[derive(Debug, Clone)]
pub struct ValidatedMesh(Mesh);

impl ValidatedMesh {
    /// Borrow the validated mesh.
    pub fn mesh(&self) -> &Mesh {
        &self.0
    }

    /// Consume the wrapper and recover the plain [`Mesh`].
    pub fn into_inner(self) -> Mesh {
        self.0
    }
}

/// A position-weld remap proven to come from [`Mesh::weld_remap`] — a
/// proof-carrying newtype witnessing that the wrapped `Vec<u32>` is exactly
/// some mesh's bit-exact `weld_positions().1` output, using the identical
/// keying (never a caller-hand-rolled reimplementation that might, say,
/// skip the `-0.0` normalization).
///
/// Minted only by [`Mesh::weld_remap`]; there is no public constructor, so
/// an external (cross-crate) caller cannot hand
/// [`Mesh::check_mesh_contract_welded`] a remap whose *keying* diverges from
/// `weld_positions`'s — the precondition that method documents becomes
/// structurally guaranteed rather than merely caller-trusted. This does NOT
/// prove the remap was computed from *this specific* mesh (a same-length
/// `WeldRemap` minted for a different mesh can still be threaded in); that
/// residual case is defended by `check_mesh_contract_welded`'s existing
/// length/content checks, unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeldRemap(Vec<u32>);

impl WeldRemap {
    /// Borrow the underlying old-vertex-index → canonical-vertex-index remap.
    pub fn as_slice(&self) -> &[u32] {
        &self.0
    }

    /// Consume the wrapper and recover the plain `Vec<u32>`.
    pub fn into_inner(self) -> Vec<u32> {
        self.0
    }
}

/// Consumer-CAPABILITY report: whether a mesh's raw (unwelded) index buffer
/// already references each distinct vertex position exactly once, as opposed
/// to per-face vertex blocks (each corner duplicated per incident face).
///
/// Orthogonal to [`Mesh::validate`]'s producer obligations — an unwelded mesh
/// can still be a fully valid mesh; this is reported, not gated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeldednessReport {
    /// `true` if the raw vertex buffer contained no duplicate positions
    /// (equivalently, `weld_merged_verts == 0`).
    pub raw_welded: bool,
    /// Number of raw vertices collapsed away by position-welding
    /// (`raw vertex count - welded vertex count`).
    pub weld_merged_verts: usize,
}

/// A single producer obligation checked by [`Mesh::validate`]. See
/// `docs/prds/kernel-seam-contracts.md` §2 for the full obligation ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshInvariant {
    /// Every vertex coordinate and (if present) normal component is finite
    /// (no NaN or ±Infinity).
    Finite,
    /// Buffer shapes are well-formed and self-consistent: `vertices.len()`
    /// and `indices.len()` are each a multiple of 3, every index is in
    /// bounds for `vertices`, and (if present) `normals.len() ==
    /// vertices.len()`.
    IndexValid,
    /// No triangle has a repeated welded vertex index or (near-)zero area.
    NonDegenerate,
    /// On the position-welded quotient topology, every directed edge has its
    /// reverse exactly once (no open boundary).
    Closed,
    /// On the position-welded quotient topology, no directed edge appears
    /// twice in the same direction (consistent, orientable winding).
    ConsistentWinding,
}

/// Per-category offender counts populated by [`Mesh::validate`]. Only the
/// categories belonging to the obligation that actually failed are nonzero
/// — except [`MeshInvariant::ConsistentWinding`] and [`MeshInvariant::Closed`]
/// which share one directed-edge pass and so populate both
/// `reversed_edges` and `open_edges` together regardless of which is
/// reported as `invariant`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MeshViolationCounts {
    /// Vertices (or normals) with a non-finite coordinate.
    pub nan_verts: usize,
    /// Triangle index entries referencing an out-of-bounds vertex; or, for
    /// a buffer-shape defect (a non-multiple-of-3 `indices`/`vertices`
    /// length, or a `normals` buffer whose length doesn't match
    /// `vertices`), the one dangling/malformed buffer counted as a single
    /// offender.
    pub oob_indices: usize,
    /// Triangles with a repeated welded index or (near-)zero area.
    pub degenerate_tris: usize,
    /// Directed edges (on the welded quotient) missing their reverse.
    pub open_edges: usize,
    /// Directed edges (on the welded quotient) that occur more than once in
    /// the same direction.
    pub reversed_edges: usize,
}

/// A single concrete offender pinpointing a [`MeshContractViolation`] — kept
/// minimal (§13 Q3 of the PRD: start with one witness variant per failure
/// shape, widen additively).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MeshWitness {
    /// The first non-finite vertex found: its raw index and coordinate
    /// (the coordinate carries the NaN/Inf value itself for diagnostics).
    ///
    /// Also reused by the `IndexValid` buffer-shape guard (a malformed
    /// `vertices`/`normals` length) with a `[NaN; 3]` sentinel coordinate,
    /// standing in for "no single vertex is at fault — the whole buffer's
    /// shape is."
    Vertex { index: u32, coord: [f32; 3] },
    /// The first offending triangle: its 0-based triangle index (into
    /// `indices.len() / 3`) and its raw (unwelded) vertex indices.
    Triangle { tri: usize, indices: [u32; 3] },
    /// The first offending directed edge, as welded (canonical) vertex
    /// indices `(u, v)`.
    Edge { u: u32, v: u32 },
}

/// Kernel-agnostic mesh-contract violation returned by [`Mesh::validate`].
///
/// Deliberately has no `kernel` field: `reify-ir` has no kernel dependencies
/// and cannot know which kernel produced the mesh. The kernel-aware wiring
/// site attaches the kernel name to obtain a
/// `GeometryError::MeshContractViolation` (see that variant's bridge).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshContractViolation {
    /// The first obligation that failed.
    pub invariant: MeshInvariant,
    /// Per-category offender counts (see [`MeshViolationCounts`] for which
    /// categories are populated together).
    pub counts: MeshViolationCounts,
    /// One concrete offender illustrating `invariant`.
    pub witness: MeshWitness,
}

impl MeshContractViolation {
    /// Attach the producing kernel's name, bridging this kernel-agnostic
    /// violation into a [`GeometryError::MeshContractViolation`] for the
    /// kernel-aware wiring sites (e.g. the OCCT/Manifold ingest paths) that
    /// know which kernel produced the offending mesh.
    pub fn into_geometry_error(self, kernel: &'static str) -> GeometryError {
        GeometryError::MeshContractViolation {
            kernel,
            invariant: self.invariant,
            counts: self.counts,
            witness: self.witness,
        }
    }
}

/// Enforcement posture for the mesh contract (INV-GEO-1) at the kernel
/// seam wiring sites (task #5105 δ).
///
/// After the δ rollout flip, [`MeshContractMode::Enforce`] is the default:
/// a mesh failing [`Mesh::validate`] aborts the operation with a structured
/// `GeometryError::MeshContractViolation`. `REIFY_MESH_CONTRACT=warn` is the
/// break-glass escape hatch that downgrades a violation to a diagnostic and
/// lets the mesh through.
///
/// Lives in `reify-ir` — the only crate both wiring sites can share (site 1
/// is in `reify-eval`, site 2 in `reify-kernel-manifold`, whose dependency on
/// `reify-eval` is dev-only) — next to the rest of the mesh-contract
/// mechanism. Reading an env var is not a kernel dependency, so the layering
/// stays clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MeshContractMode {
    /// Break-glass: report a violation (diagnostic / log) but let the mesh
    /// through (`REIFY_MESH_CONTRACT=warn`).
    Warn,
    /// Fail closed: a violation aborts the operation with a structured
    /// `GeometryError::MeshContractViolation`. The default.
    #[default]
    Enforce,
}

impl MeshContractMode {
    /// Environment variable consulted by [`MeshContractMode::from_env`].
    pub const ENV_VAR: &'static str = "REIFY_MESH_CONTRACT";

    /// Pure parser: map an optional configuration string to a mode.
    ///
    /// Fails **CLOSED**. Only `Some("warn")` (case-insensitive, surrounding
    /// whitespace tolerated) yields [`MeshContractMode::Warn`]; every other
    /// value — `None`, empty, `"enforce"`, garbage, a typo like `"enfroce"`
    /// — yields [`MeshContractMode::Enforce`]. Unlike the usual
    /// "unparseable → benign default" convention, the safe fallback here is
    /// the STRICT one: a typo must never silently disable INV-GEO-1.
    pub fn from_env_value(value: Option<&str>) -> Self {
        let normalized = value.map(|v| v.trim().to_ascii_lowercase());
        match normalized.as_deref() {
            Some("warn") => MeshContractMode::Warn,
            _ => MeshContractMode::Enforce,
        }
    }

    /// Production selection: read `REIFY_MESH_CONTRACT`.
    ///
    /// # Unit-test coverage
    ///
    /// This thin env-reading wrapper delegates to the pure
    /// [`MeshContractMode::from_env_value`] parser, which carries the
    /// exhaustive string→mode cases (`mesh_contract_mode_from_env_value_parsing`).
    /// Mirroring the codebase convention, the wrapper is intentionally NOT
    /// unit-tested with `std::env::set_var`/`remove_var` — both are `unsafe`
    /// in Rust 2024 and race-prone across parallel tests. A same-process
    /// "delegates to the parser" test is not written either: with `ENV_VAR`
    /// unset (the normal suite environment) both sides of such an assertion
    /// evaluate to `Enforce`, so it would pass equally against a `from_env`
    /// that hard-codes `Enforce` and ignores the environment — no
    /// discriminating power. Pinning it honestly would need a child process
    /// with the var set. The one behavioral line here is instead covered
    /// indirectly by the site-1/site-2 integration tests.
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var(Self::ENV_VAR).ok().as_deref())
    }
}

impl Mesh {
    /// Position-weld the raw vertex buffer: map every distinct `(x, y, z)`
    /// triple to one canonical index, in first-seen order.
    ///
    /// Keying is bit-exact — `(c + 0.0f32).to_bits()`, which normalizes
    /// `-0.0` to `+0.0` so origin-plane corners weld — pinned to Manifold's
    /// `from_mesh_f64` default weld for cross-consumer consistency
    /// (`docs/prds/kernel-seam-contracts.md` §13 Q2). This is the canonical
    /// implementation shared by [`Mesh::validate`] and [`Mesh::weldedness`];
    /// distance-tolerant welding is deferred (no current consumer needs it).
    ///
    /// Returns `(canonical_vertices, old_to_canonical)` where
    /// `old_to_canonical[old_idx] == canonical_idx`.
    pub fn weld_positions(&self) -> (Vec<[f32; 3]>, Vec<u32>) {
        let n = self.vertices.len() / 3;
        let mut key_to_canon: HashMap<(u32, u32, u32), u32> = HashMap::new();
        let mut canon_verts: Vec<[f32; 3]> = Vec::new();
        let mut remap = Vec::with_capacity(n);
        for i in 0..n {
            let x = self.vertices[i * 3];
            let y = self.vertices[i * 3 + 1];
            let z = self.vertices[i * 3 + 2];
            let key = (
                (x + 0.0_f32).to_bits(),
                (y + 0.0_f32).to_bits(),
                (z + 0.0_f32).to_bits(),
            );
            let next_idx = canon_verts.len() as u32;
            let canon_idx = *key_to_canon.entry(key).or_insert_with(|| {
                canon_verts.push([x, y, z]);
                next_idx
            });
            remap.push(canon_idx);
        }
        (canon_verts, remap)
    }

    /// Sealed sibling of [`Self::weld_positions`] for cross-crate callers
    /// that intend to thread the remap into
    /// [`Self::check_mesh_contract_welded`]: identical computation (calls
    /// `weld_positions` directly — single source of truth for the keying),
    /// but wraps the remap in a [`WeldRemap`] witness instead of a bare
    /// `Vec<u32>` so that method's precondition is structurally guaranteed
    /// rather than merely documented.
    ///
    /// Returns `(canonical_vertices, remap)` — the same first element as
    /// [`Self::weld_positions`]; use this when a single weld pass needs to
    /// feed both the canonical positions AND a
    /// `check_mesh_contract_welded`-ready remap (e.g. a kernel ingest hot
    /// path that also needs the canonical positions for its own output).
    pub fn weld_remap(&self) -> (Vec<[f32; 3]>, WeldRemap) {
        let (canon_verts, remap) = self.weld_positions();
        (canon_verts, WeldRemap(remap))
    }

    /// Report the CONSUMER-CAPABILITY axis: does the raw index buffer
    /// already reference each distinct vertex position exactly once?
    ///
    /// Orthogonal to [`Mesh::validate`]'s obligations — OCCT's per-face-block
    /// tessellation output (`occt_wrapper.cpp:5847`) is unwelded by design
    /// and still a fully valid mesh.
    ///
    /// `tol` is accepted for forward API symmetry with [`Mesh::validate`] but
    /// currently unused: welding is bit-exact (§13 Q2); distance-tolerant
    /// welding is deferred.
    pub fn weldedness(&self, _tol: f64) -> WeldednessReport {
        let (canon_verts, _) = self.weld_positions();
        let raw_len = self.vertices.len() / 3;
        let weld_merged_verts = raw_len.saturating_sub(canon_verts.len());
        WeldednessReport {
            raw_welded: weld_merged_verts == 0,
            weld_merged_verts,
        }
    }

    /// Shared obligation-checking body for [`Self::validate`] (borrowing;
    /// clones `self` into the witness on success) and
    /// [`Self::into_validated`] (by-value; moves `self` instead, to avoid
    /// the clone on hot paths) — see those methods' docs for the full mesh
    /// contract.
    ///
    /// `welded`, when `Some`, is a caller-supplied position-weld remap (see
    /// [`Self::weld_positions`]) threaded into the Closed/ConsistentWinding
    /// obligation in place of a redundant internal re-weld; `None`
    /// recomputes it via `weld_positions()`.
    fn check_contract(
        &self,
        tol: f64,
        welded: Option<&[u32]>,
    ) -> Result<(), MeshContractViolation> {
        // Obligation 2, part A — IndexValid (buffer shape): `vertices.len()`
        // must be a multiple of 3, and if `normals` is present its length
        // must equal `vertices.len()`. Checked FIRST, before Obligation 1
        // (Finite) below, because Finite's scan walks `vertices.len() / 3`
        // vertices and only inspects a normal when `base + 3 <=
        // normals.len()` — a shape defect here would otherwise let a
        // non-finite value hide in a truncated `vertices` tail or an
        // unmatched/out-of-sync `normals` region rather than being caught.
        // Reported as `IndexValid` (reusing its `oob_indices` counter,
        // parallel to the dangling index-tail case in part B below) rather
        // than a new invariant, since it's the same "malformed buffer
        // shape" category.
        if !self.vertices.len().is_multiple_of(3)
            || self
                .normals
                .as_ref()
                .is_some_and(|normals| normals.len() != self.vertices.len())
        {
            return Err(MeshContractViolation {
                invariant: MeshInvariant::IndexValid,
                counts: MeshViolationCounts {
                    oob_indices: 1,
                    ..Default::default()
                },
                witness: MeshWitness::Vertex {
                    index: (self.vertices.len() / 3) as u32,
                    coord: [f32::NAN, f32::NAN, f32::NAN],
                },
            });
        }

        // Obligation 1 — Finite: every vertex coordinate and (if present)
        // normal component must be finite (no NaN/±Infinity). Runs before
        // every other check since a non-finite coordinate poisons all
        // downstream geometric tests (bounds, area, winding).
        let n = self.vertices.len() / 3;
        let mut nan_verts = 0usize;
        let mut first_witness: Option<(u32, [f32; 3])> = None;
        for i in 0..n {
            let pos = [
                self.vertices[i * 3],
                self.vertices[i * 3 + 1],
                self.vertices[i * 3 + 2],
            ];
            let pos_finite = pos.iter().all(|c| c.is_finite());
            let normal = self.normals.as_ref().and_then(|normals| {
                let base = i * 3;
                (base + 3 <= normals.len())
                    .then(|| [normals[base], normals[base + 1], normals[base + 2]])
            });
            let normal_finite = normal.is_none_or(|nv| nv.iter().all(|c| c.is_finite()));
            if !pos_finite || !normal_finite {
                nan_verts += 1;
                if first_witness.is_none() {
                    // Report whichever of position/normal actually carries
                    // the non-finite value, so the witness coordinate is
                    // diagnostic rather than a finite decoy.
                    let coord = if !pos_finite { pos } else { normal.unwrap() };
                    first_witness = Some((i as u32, coord));
                }
            }
        }
        if let Some((index, coord)) = first_witness {
            return Err(MeshContractViolation {
                invariant: MeshInvariant::Finite,
                counts: MeshViolationCounts {
                    nan_verts,
                    ..Default::default()
                },
                witness: MeshWitness::Vertex { index, coord },
            });
        }

        // Obligation 2, part B — IndexValid (index bounds): `indices.len()`
        // must be a multiple of 3 and every index must reference an
        // in-bounds vertex. Runs before welding (later obligations) so an
        // out-of-bounds index cannot panic the weld remap.
        let mut oob_indices = 0usize;
        let mut index_witness: Option<(usize, [u32; 3])> = None;
        let complete_tris = self.indices.len() / 3;
        for tri in 0..complete_tris {
            let base = tri * 3;
            let tri_indices = [
                self.indices[base],
                self.indices[base + 1],
                self.indices[base + 2],
            ];
            let oob_here = tri_indices
                .iter()
                .filter(|&&idx| mesh_vertex(&self.vertices, idx).is_none())
                .count();
            if oob_here > 0 {
                oob_indices += oob_here;
                if index_witness.is_none() {
                    index_witness = Some((tri, tri_indices));
                }
            }
        }
        if !self.indices.len().is_multiple_of(3) {
            // A dangling trailing group that doesn't form a full triangle —
            // counted as the one offending group (not per leftover index).
            oob_indices += 1;
            if index_witness.is_none() {
                let base = complete_tris * 3;
                let mut tail = [u32::MAX; 3];
                for (slot, &v) in tail.iter_mut().zip(&self.indices[base..]) {
                    *slot = v;
                }
                index_witness = Some((complete_tris, tail));
            }
        }
        if let Some((tri, tri_indices)) = index_witness {
            return Err(MeshContractViolation {
                invariant: MeshInvariant::IndexValid,
                counts: MeshViolationCounts {
                    oob_indices,
                    ..Default::default()
                },
                witness: MeshWitness::Triangle {
                    tri,
                    indices: tri_indices,
                },
            });
        }

        // Obligation 3 — NonDegenerate: no triangle may have (near-)zero
        // area. This also catches a repeated raw index or two distinct
        // indices at coincident positions: either collapses one edge to
        // the zero vector, so the cross product is exactly zero regardless
        // of the third corner — no separate index-repeat check is needed.
        // Reuses the same `(b-a) × (c-a)` cross-product math as
        // `compute_facet_normal`, but keeps the raw magnitude (twice the
        // triangle's area) instead of a normalized direction, since that
        // magnitude is what `tol` gates. Indices are already bounds-checked
        // by the IndexValid obligation above, so `mesh_vertex` cannot fail
        // here.
        let mut degenerate_tris = 0usize;
        let mut degenerate_witness: Option<(usize, [u32; 3])> = None;
        let tol_area = tol * tol;
        for tri in 0..complete_tris {
            let base = tri * 3;
            let tri_indices = [
                self.indices[base],
                self.indices[base + 1],
                self.indices[base + 2],
            ];
            let [a, b, c] = tri_indices.map(|idx| {
                mesh_vertex(&self.vertices, idx)
                    .expect("index bounds already checked by the IndexValid obligation")
            });
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cross = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            let twice_area =
                (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt() as f64;
            if twice_area <= tol_area {
                degenerate_tris += 1;
                if degenerate_witness.is_none() {
                    degenerate_witness = Some((tri, tri_indices));
                }
            }
        }
        if let Some((tri, tri_indices)) = degenerate_witness {
            return Err(MeshContractViolation {
                invariant: MeshInvariant::NonDegenerate,
                counts: MeshViolationCounts {
                    degenerate_tris,
                    ..Default::default()
                },
                witness: MeshWitness::Triangle {
                    tri,
                    indices: tri_indices,
                },
            });
        }

        // Obligations 4/5 — ConsistentWinding + Closed: on the
        // position-welded quotient topology, every directed edge must have
        // its reverse exactly once. Position-welding first is essential:
        // OCCT's per-face tessellation output (`occt_wrapper.cpp:5847`)
        // emits each corner once per incident face, so the RAW index buffer
        // is (by design) never closed — only the welded quotient is. Lifted
        // from the closed-orientable-manifold invariant in
        // `tessellation_winding_integration.rs` (task 4336): a single
        // directed-edge occurrence map serves both obligations —
        // `reversed_edges` counts directed edges occurring more than once
        // in the SAME direction (two triangles agreeing on a shared edge's
        // direction, which is a winding inconsistency), `open_edges` counts
        // directed edges whose reverse never occurs at all (a boundary
        // hole). A same-direction duplicate always also leaves its true
        // reverse absent, so both counts populate together for that input
        // — but ConsistentWinding is reported first (PRD §11.1): it is the
        // more specific diagnosis of the two.
        // Reuse the caller's weld remap when threaded (already computed on
        // this exact mesh — see `check_mesh_contract_welded`'s precondition),
        // else recompute via `weld_positions()` as before. The owned
        // `Vec<u32>` is declared here (outside the match) so a borrow of it
        // can outlive the match and unify with the `Some`/fallback arms'
        // `&[u32]`.
        //
        // A length mismatch would otherwise panic on out-of-bounds indexing
        // below in release builds, where `debug_assert_eq!` alone doesn't
        // fire — so it is checked in ALL build modes and defended by
        // falling back to an internal reweld, keeping this public API
        // panic-free even if a future caller violates the precondition.
        // The `debug_assert_eq!` still fires first in debug/test builds, so
        // a length mismatch is caught loudly during development rather
        // than silently repaired.
        //
        // A same-length-but-wrong-content remap can't be defended the same
        // way — there is no `MeshContractViolation` shape for "caller
        // passed a bogus remap", so it remains an undetected "garbage in,
        // garbage out" caller bug in release builds, per
        // `check_mesh_contract_welded`'s precondition. The matching-length
        // arm below does `debug_assert_eq!` the supplied remap's CONTENT
        // against a freshly recomputed `weld_positions().1`, so a
        // divergence is still caught loudly in debug/test builds even
        // though release builds pay no cost for it.
        //
        // NOTE: that content check re-runs the full O(n) `weld_positions()`
        // on EVERY threaded call whenever `debug_assertions` are on — which
        // includes plain `cargo test` / dev-profile builds — fully negating
        // this method's hot-path saving in that profile. This is intentional
        // (see above), but it means dev-profile timing of
        // `check_mesh_contract_welded` does not reflect its release-mode
        // cost; benchmark or profile this path with `--release`.
        let recomputed_weld: Vec<u32>;
        let welded_indices: &[u32] = match welded {
            Some(w) if w.len() == self.vertices.len() / 3 => {
                debug_assert_eq!(
                    w,
                    self.weld_positions().1.as_slice(),
                    "check_contract: threaded weld remap content must match \
                     self.weld_positions().1 — a same-length-but-wrong-content \
                     remap is an undetected caller bug (GIGO) in release builds, \
                     per check_mesh_contract_welded's precondition"
                );
                w
            }
            Some(w) => {
                debug_assert_eq!(
                    w.len(),
                    self.vertices.len() / 3,
                    "check_contract: threaded weld remap length must equal vertex count \
                     — falling back to an internal reweld in release builds"
                );
                recomputed_weld = self.weld_positions().1;
                &recomputed_weld
            }
            None => {
                recomputed_weld = self.weld_positions().1;
                &recomputed_weld
            }
        };
        let remapped: Vec<u32> = self
            .indices
            .iter()
            .map(|&idx| welded_indices[idx as usize])
            .collect();
        let mut edge_count: HashMap<(u32, u32), usize> = HashMap::new();
        for tri in 0..complete_tris {
            let base = tri * 3;
            let a = remapped[base];
            let b = remapped[base + 1];
            let c = remapped[base + 2];
            *edge_count.entry((a, b)).or_insert(0) += 1;
            *edge_count.entry((b, c)).or_insert(0) += 1;
            *edge_count.entry((c, a)).or_insert(0) += 1;
        }
        // Totals: a sum of a per-key predicate over the whole map, so the
        // result doesn't depend on (nondeterministic) hash-map iteration
        // order.
        let mut reversed_edges = 0usize;
        let mut open_edges = 0usize;
        for (&(u, v), &count) in &edge_count {
            if count >= 2 {
                reversed_edges += 1;
            }
            if *edge_count.get(&(v, u)).unwrap_or(&0) == 0 {
                open_edges += 1;
            }
        }
        // Witnesses: a separate, deterministic pass in triangle-emission
        // order so the reported offender doesn't depend on hash-map
        // iteration order, even though the totals above don't need it.
        let mut winding_witness: Option<(u32, u32)> = None;
        let mut open_witness: Option<(u32, u32)> = None;
        'witness_search: for tri in 0..complete_tris {
            let base = tri * 3;
            let tri_edges = [
                (remapped[base], remapped[base + 1]),
                (remapped[base + 1], remapped[base + 2]),
                (remapped[base + 2], remapped[base]),
            ];
            for (u, v) in tri_edges {
                if winding_witness.is_none() && *edge_count.get(&(u, v)).unwrap_or(&0) >= 2 {
                    winding_witness = Some((u, v));
                }
                if open_witness.is_none() && *edge_count.get(&(v, u)).unwrap_or(&0) == 0 {
                    open_witness = Some((u, v));
                }
                if winding_witness.is_some() && open_witness.is_some() {
                    break 'witness_search;
                }
            }
        }
        if reversed_edges > 0 {
            let (u, v) =
                winding_witness.expect("reversed_edges > 0 implies a winding witness was found");
            return Err(MeshContractViolation {
                invariant: MeshInvariant::ConsistentWinding,
                counts: MeshViolationCounts {
                    open_edges,
                    reversed_edges,
                    ..Default::default()
                },
                witness: MeshWitness::Edge { u, v },
            });
        }
        if open_edges > 0 {
            let (u, v) = open_witness.expect("open_edges > 0 implies an open witness was found");
            return Err(MeshContractViolation {
                invariant: MeshInvariant::Closed,
                counts: MeshViolationCounts {
                    open_edges,
                    reversed_edges,
                    ..Default::default()
                },
                witness: MeshWitness::Edge { u, v },
            });
        }

        Ok(())
    }

    /// Check every producer obligation of the mesh contract and, on success,
    /// mint a [`ValidatedMesh`] witnessing it. See
    /// `docs/prds/kernel-seam-contracts.md` §2/§3 for the full contract;
    /// real rustdoc naming each obligation lives on
    /// [`GeometryKernel::tessellate`] and [`GeometryKernel::ingest_mesh`].
    ///
    /// `tol` is the [`MeshInvariant::NonDegenerate`] twice-area epsilon (a
    /// length-scale value; a triangle is degenerate when the magnitude of
    /// its `(b-a) × (c-a)` cross product is `<= tol * tol`). It does NOT
    /// affect [`Mesh::weld_positions`], which is always bit-exact.
    ///
    /// Clones `self` to mint the witness — this sits on the kernel
    /// tessellation/ingest hot path, so if the caller doesn't need the
    /// original `Mesh` back after a successful check, prefer
    /// [`Self::into_validated`] to move it in instead and skip the clone.
    pub fn validate(&self, tol: f64) -> Result<ValidatedMesh, MeshContractViolation> {
        self.check_contract(tol, None)?;
        Ok(ValidatedMesh(self.clone()))
    }

    /// By-value sibling of [`Self::validate`]: moves `self` into the minted
    /// [`ValidatedMesh`] on success instead of cloning it, for callers
    /// (e.g. kernel tessellation/ingest paths) that don't need to retain
    /// the original `Mesh` once it's been validated.
    ///
    /// On failure, hands `self` back alongside the [`MeshContractViolation`]
    /// so the mesh isn't lost; callers that must retain ownership on
    /// failure too should use the borrowing [`Self::validate`] instead.
    /// Boxed per `clippy::result_large_err` — the tuple carries a whole
    /// [`Mesh`], so returning it unboxed would bloat every `Ok` path too.
    pub fn into_validated(
        self,
        tol: f64,
    ) -> Result<ValidatedMesh, Box<(Mesh, MeshContractViolation)>> {
        match self.check_contract(tol, None) {
            Ok(()) => Ok(ValidatedMesh(self)),
            Err(violation) => Err(Box::new((self, violation))),
        }
    }

    /// Non-cloning by-reference sibling of [`Self::validate`]: runs the
    /// identical producer-obligation checks (see that method's docs for the
    /// full mesh contract) but returns `Result<(), MeshContractViolation>`
    /// without minting — and therefore without cloning `self` into — a
    /// [`ValidatedMesh`] witness. Prefer this over `validate` on hot paths
    /// (e.g. kernel ingest paths) that only need the `Err` side and don't
    /// need the witness back.
    ///
    /// This is the precondition-free general entry point: unlike
    /// [`Self::check_mesh_contract_welded`], it always (re)computes its own
    /// weld internally, so it is safe to call on any `Mesh` regardless of
    /// whether the caller has already welded it — the right choice for
    /// external/cross-crate callers, and for any caller that hasn't already
    /// computed a bit-exact position weld of this exact mesh.
    ///
    /// `tol` has the same [`MeshInvariant::NonDegenerate`] semantics as
    /// `validate`'s `tol`.
    pub fn check_mesh_contract(&self, tol: f64) -> Result<(), MeshContractViolation> {
        self.check_contract(tol, None)
    }

    /// Weld-threaded sibling of [`Self::check_mesh_contract`], for callers
    /// that have already position-welded this exact mesh via
    /// [`Self::weld_remap`] and want to avoid a redundant internal re-weld
    /// inside the Closed/ConsistentWinding obligation.
    ///
    /// # Precondition
    ///
    /// `welded_indices` MUST have been minted by [`Self::weld_remap`] on
    /// THIS mesh, with length `self.vertices.len() / 3`. Taking a sealed
    /// [`WeldRemap`] (rather than a bare `&[u32]`) rules out the *keying*
    /// half of that precondition structurally: a [`WeldRemap`] cannot be
    /// hand-rolled by an external caller, so it can never diverge from
    /// `weld_positions`'s bit-exact `-0.0`-normalizing keying (e.g. by
    /// skipping that normalization). It does NOT rule out threading a
    /// same-length [`WeldRemap`] minted for a *different* mesh — that
    /// residual "right shape, wrong mesh" case is still only a documented
    /// caller obligation, defended exactly as before: a length mismatch is
    /// defended in ALL build modes (debug builds assert it loudly; release
    /// builds silently fall back to an internal reweld instead of indexing
    /// out of bounds, so this method never panics), while a
    /// same-length-but-wrong-content remap is checked by content against a
    /// freshly recomputed `weld_positions().1` via `debug_assert_eq!` (loud
    /// in debug/test builds) but remains a silent caller bug (garbage in,
    /// garbage out) in release. Callers that cannot guarantee the
    /// precondition must use [`Self::check_mesh_contract`] instead, which
    /// recomputes the weld internally.
    pub fn check_mesh_contract_welded(
        &self,
        tol: f64,
        welded_indices: &WeldRemap,
    ) -> Result<(), MeshContractViolation> {
        self.check_contract(tol, Some(welded_indices.as_slice()))
    }
}

// ── STL serializers ──────────────────────────────────────────────────────────

/// Compute the geometric facet normal for a triangle given its three XYZ
/// vertices as `[f32; 3]` arrays.  Returns the normalized cross product of
/// `(b-a) × (c-a)`.  Returns `[0.0, 0.0, 0.0]` for a degenerate (zero-area)
/// triangle.  The result is independent of `Mesh::normals` (per-vertex, optional)
/// and is the canonical value written into STL binary/ascii files.
fn compute_facet_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    // Edge vectors
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    // Cross product ab × ac
    let n = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len == 0.0 {
        [0.0, 0.0, 0.0]
    } else {
        [n[0] / len, n[1] / len, n[2] / len]
    }
}

/// Millimetres per metre — the single metre→millimetre conversion point for
/// the 3MF and STL writers.
///
/// **Export length regime.** Reify model space is SI METRES. Reify's export
/// formats emit MILLIMETRES, the CAD/3MF/STL interop default, so that the unit
/// a file DECLARES — or, where the format carries no unit field, the unit its
/// consumers universally ASSUME — and the coordinates it CARRIES agree.
/// [`write_3mf`] declares `unit="millimeter"`, so it applies this factor at the
/// vertex-emit site; [`write_stl_binary`] / [`write_stl_ascii`] apply it at
/// theirs against STL's de-facto millimetre convention; the STEP writer makes
/// the same promise through OCCT's per-model length units (see `export_step` in
/// `reify-kernel-occt`'s `occt_wrapper.cpp`).
///
/// **Why this is `f32` and not `f64`.** [`Mesh::vertices`] is `Vec<f32>`, and
/// the scaling is deliberately done in the source precision. Promoting to f64
/// first (`f64::from(v) * 1000.0`) is exact — a 24-bit significand times
/// `1000 = 2^3·125` needs 31 bits — but exactness here is a MISFEATURE: it
/// preserves, and then prints, all 17 digits of the f32 input's binary
/// representation error. Multiplying in f32 instead re-rounds onto the f32
/// grid at the millimetre magnitude, whose ulp (1.9e-6 at 30) is COARSER than
/// the scaled input's deviation from the round decimal (6.7e-7 at 30), so the
/// product lands back exactly on the decimal the author wrote. Measured, with
/// `{}` (shortest round-trip) formatting:
///
/// | input (m) | `v * MM_PER_METRE_F32` | `f64::from(v) * 1000.0` |
/// |---|---|---|
/// | `0.030`  | `30`   | `29.999999329447746` |
/// | `0.0335` | `33.5` | `33.50000083446503`  |
/// | `0.1`    | `100`  | `100.00000149011612` |
///
/// The f32 route is therefore the one that emits round, diffable coordinates
/// and keeps every value exactly f32-round-trippable (the mesh's own
/// precision); the f64 route emits false precision, and in the measured cases
/// above it grows each coordinate literal from 2 to 18 characters.
///
/// The accuracy given up is bounded by 2^-23 relative — the input's own
/// ≤2^-24 plus one re-rounding of ≤2^-24 — so it is within a FACTOR OF TWO of
/// the precision the `Vec<f32>` buffer already has, and cannot meaningfully
/// degrade data that is f32 to begin with. Worst case on a 30 mm part is
/// ~3.6e-6 mm, i.e. nanometres.
const MM_PER_METRE_F32: f32 = 1000.0;

/// Fetch the XYZ position of vertex `idx` from the flat `vertices` buffer.
/// Returns `None` if `idx` is out of bounds.
fn mesh_vertex(vertices: &[f32], idx: u32) -> Option<[f32; 3]> {
    let base = (idx as usize).checked_mul(3)?;
    let end = base.checked_add(3)?;
    if end > vertices.len() {
        return None;
    }
    Some([vertices[base], vertices[base + 1], vertices[base + 2]])
}

/// Fetch the three vertex positions for a triangle index chunk.
///
/// Returns `(v0, v1, v2)` as `[f32; 3]` positions, or `Err(InvalidData)`
/// if any index is out of bounds.  Shared by `write_stl_binary` and
/// `write_stl_ascii` to avoid duplicating the vertex-lookup and error
/// construction in each serializer.
fn triangle_verts(
    vertices: &[f32],
    chunk: &[u32],
) -> std::io::Result<([f32; 3], [f32; 3], [f32; 3])> {
    use std::io::{Error, ErrorKind};
    let i0 = chunk[0];
    let i1 = chunk[1];
    let i2 = chunk[2];
    let v0 = mesh_vertex(vertices, i0)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, format!("vertex index {i0} out of bounds")))?;
    let v1 = mesh_vertex(vertices, i1)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, format!("vertex index {i1} out of bounds")))?;
    let v2 = mesh_vertex(vertices, i2)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, format!("vertex index {i2} out of bounds")))?;
    Ok((v0, v1, v2))
}

/// Write a mesh to the STL binary format.
///
/// **Units:** takes a [`Mesh`] whose vertices are SI METRES (reify model space)
/// and emits MILLIMETRES, converting the coordinates by [`MM_PER_METRE_F32`] as
/// it writes them. STL carries no unit field, so there is no declaration to
/// keep honest — but every STL consumer (PrusaSlicer, Cura, every mesh viewer)
/// reads the coordinates as millimetres, so that de-facto convention IS the
/// promise this writer makes, and a 0.030 m cube is written as 30 mm. Scaling
/// here — at the site that makes the promise — rather than in the callers is
/// what makes the promise un-bypassable: no caller can obtain a 1000×-shrunk
/// file, and callers must NOT pre-scale (doing so is 1,000,000×).
///
/// **Format** (LITTLE-ENDIAN):
/// - 80-byte header (fixed ASCII label, NOT starting with "solid")
/// - `u32`: number of triangles (`indices.len() / 3`)
/// - Per triangle (50 bytes): 3×f32 facet normal + 3×(3×f32) vertices + `u16` attribute count 0
///
/// Facet normals are computed geometrically from the edge cross-product.
/// `mesh.normals` is intentionally ignored: it is per-vertex and optional;
/// ManifoldKernel meshes always carry `None`.
///
/// Returns `Err(io::Error(InvalidData))` if `indices.len()` is not a multiple
/// of 3 (non-triangular index buffer) or if any triangle index is out of bounds.
/// Returns an 84-byte (zero-triangle) file for an empty mesh — no panic.
///
/// **Buffering:** each triangle is packed into a single 50-byte stack buffer
/// and emitted with one `write_all`.  For very large meshes over an unbuffered
/// sink, wrapping the writer in `BufWriter` before calling this function is
/// recommended.
pub fn write_stl_binary(
    mesh: &Mesh,
    writer: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};

    // Reject malformed meshes with a non-triangular index buffer up front
    // rather than silently dropping trailing indices via chunks_exact.
    if !mesh.indices.len().is_multiple_of(3) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "index buffer length {} is not a multiple of 3",
                mesh.indices.len()
            ),
        ));
    }

    // 80-byte header — deliberately does NOT start with "solid" to avoid
    // misclassification by naive ascii/binary discriminators.
    let mut header = [0u8; 80];
    let label = b"Reify binary STL";
    let copy_len = label.len().min(80);
    header[..copy_len].copy_from_slice(&label[..copy_len]);
    writer.write_all(&header)?;

    // Triangle count
    let tri_count = (mesh.indices.len() / 3) as u32;
    writer.write_all(&tri_count.to_le_bytes())?;

    // Per-triangle body: pack all 50 bytes into a stack buffer and write_all
    // once per triangle, avoiding one tiny syscall per field for unbuffered sinks.
    for chunk in mesh.indices.chunks_exact(3) {
        let (v0, v1, v2) = triangle_verts(&mesh.vertices, chunk)?;
        // Computed from the UNSCALED verts on purpose. The normal is a
        // dimensionless unit direction, invariant under the uniform positive
        // metre→millimetre scale (see [`Mesh`]), so scaling first would change
        // nothing but the arithmetic — while magnifying the cross product by
        // 1e6 and risking an f32 overflow on large meshes. Normalising the
        // unscaled cross product keeps these bytes bit-identical.
        let n = compute_facet_normal(v0, v1, v2);

        // Pack: 3×f32 normal + 3×(3×f32) vertices = 48 bytes, then 2-byte attr count.
        let mut tri = [0u8; 50];
        let mut off = 0usize;
        for &c in n.iter() {
            tri[off..off + 4].copy_from_slice(&c.to_le_bytes());
            off += 4;
        }
        // Vertices convert SI metres → millimetres AT THE EMIT SITE — no `Mesh`
        // clone, no extra allocation, exactly as `write_3mf` does. Multiply in
        // f32, NOT via an `f64::from(v) * 1000.0` promotion: the f32
        // re-rounding is what lands `0.030 m` back on `30` instead of
        // `29.999999329447746`. That is measured on `MM_PER_METRE_F32` — do not
        // "fix" it to f64 without re-reading it.
        for &c in v0.iter().chain(v1.iter()).chain(v2.iter()) {
            tri[off..off + 4].copy_from_slice(&(c * MM_PER_METRE_F32).to_le_bytes());
            off += 4;
        }
        // tri[48..50] = attribute byte count 0 (already zero-initialized)
        writer.write_all(&tri)?;
    }

    Ok(())
}

/// Write a mesh to the STL ASCII format.
///
/// **Units:** as with [`write_stl_binary`], takes a [`Mesh`] whose vertices are
/// SI METRES (reify model space) and emits MILLIMETRES, converting by
/// [`MM_PER_METRE_F32`] as it writes them. STL carries no unit field, so there
/// is no declaration to keep honest — but its consumers universally read
/// millimetres, so that de-facto convention IS the promise, and scaling here
/// rather than in the callers makes it un-bypassable. Callers must NOT
/// pre-scale.
///
/// Emits `solid reify\n … endsolid reify\n`.  Each triangle produces a
/// `facet normal …` / `outer loop` / 3× `vertex …` / `endloop` / `endfacet`
/// block.  Facet normals are computed geometrically (same as `write_stl_binary`).
///
/// Returns `Err(io::Error(InvalidData))` if `indices.len()` is not a multiple
/// of 3 (non-triangular index buffer) or if any triangle index is out of bounds.
///
/// **Buffering:** a String buffer is reused across triangles (no per-triangle
/// heap allocation) and each triangle's block is emitted with a single
/// `write_all`.  For very large meshes over an unbuffered sink, wrapping the
/// writer in `BufWriter` before calling is recommended.
// G-allow: library API: STL ASCII serializer; no CLI/GUI consumer wired yet
pub fn write_stl_ascii(
    mesh: &Mesh,
    writer: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::fmt::Write as _;

    // Reject malformed meshes with a non-triangular index buffer up front.
    if !mesh.indices.len().is_multiple_of(3) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "index buffer length {} is not a multiple of 3",
                mesh.indices.len()
            ),
        ));
    }

    writer.write_all(b"solid reify\n")?;

    // Reuse a String buffer to avoid a heap allocation per triangle.
    // String::write_fmt (used by write!) is infallible — it always returns Ok(()).
    let mut line_buf = String::with_capacity(200);
    for chunk in mesh.indices.chunks_exact(3) {
        let (v0, v1, v2) = triangle_verts(&mesh.vertices, chunk)?;
        // Normal from the UNSCALED verts, identically to `write_stl_binary`:
        // it is a dimensionless unit direction, invariant under the uniform
        // positive metre→millimetre scale, so this text stays byte-unchanged.
        let n = compute_facet_normal(v0, v1, v2);
        line_buf.clear();
        // Vertices convert SI metres → millimetres in the same single `write!`
        // — no second format call and no extra allocation, so the reused-String
        // / one-`write_all`-per-triangle buffering contract above survives.
        // Multiply in f32; see `MM_PER_METRE_F32` for why not via f64.
        let _ = write!(
            line_buf,
            "  facet normal {nx} {ny} {nz}\n    outer loop\n      vertex {x0} {y0} {z0}\n      vertex {x1} {y1} {z1}\n      vertex {x2} {y2} {z2}\n    endloop\n  endfacet\n",
            nx = n[0], ny = n[1], nz = n[2],
            x0 = v0[0] * MM_PER_METRE_F32, y0 = v0[1] * MM_PER_METRE_F32, z0 = v0[2] * MM_PER_METRE_F32,
            x1 = v1[0] * MM_PER_METRE_F32, y1 = v1[1] * MM_PER_METRE_F32, z1 = v1[2] * MM_PER_METRE_F32,
            x2 = v2[0] * MM_PER_METRE_F32, y2 = v2[1] * MM_PER_METRE_F32, z2 = v2[2] * MM_PER_METRE_F32,
        );
        writer.write_all(line_buf.as_bytes())?;
    }

    writer.write_all(b"endsolid reify\n")?;
    Ok(())
}

// ── 3MF serializer ───────────────────────────────────────────────────────────

/// Options for [`write_3mf`].
///
/// **Kernel wiring status (δ):** `color: Some(Rgb8)` causes `write_3mf` to emit
/// a `<basematerials>` resource and wire the `<object>` tag's `pid`/`pindex`
/// attributes, suppressing `W_3MF_NO_MATERIALS`. `None` (the `Default`) keeps
/// geometry-only output byte-identical to pre-δ for all existing callers.
#[derive(Debug, Clone, Default)]
pub struct ThreeMfOptions {
    /// Per-body sRGB color. When `Some`, write_3mf emits a `<basematerials>`
    /// resource and suppresses `W_3MF_NO_MATERIALS`. When `None` (default),
    /// the output is geometry-only (pre-δ byte-identical).
    pub color: Option<crate::color::Rgb8>,
    /// Embed per-body material data in the output (emits `W_3MF_NO_MATERIALS`
    /// when `color` is `None`).
    pub include_materials: bool,
    /// Embed per-vertex color data in the output (emits `W_3MF_NO_MATERIALS`
    /// when `color` is `None`).
    pub include_colors: bool,
}

/// Warnings returned by [`write_3mf`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreeMfWarning {
    /// `include_materials` or `include_colors` was requested but no
    /// material/color data is present in the mesh — geometry is still
    /// written; materials are omitted.  Per PRD §4.2 this is an
    /// "honest no-op with warning", NOT a silent ignore.
    NoMaterials,
}

impl ThreeMfWarning {
    /// Machine-stable warning code string.
    pub fn code(&self) -> &'static str {
        match self {
            ThreeMfWarning::NoMaterials => "W_3MF_NO_MATERIALS",
        }
    }
}

/// Write `mesh` to the 3MF format (OPC ZIP package).
///
/// **Units:** takes a `Mesh` whose vertices are SI METRES (reify model space)
/// and emits a package declaring `unit="millimeter"`, converting the
/// coordinates by [`MM_PER_METRE_F32`] as it writes them. The declaration and
/// the payload therefore agree: a 0.030 m cube is written as 30 mm and reads
/// back as 30 mm in any 3MF consumer. Scaling here — at the site that makes
/// the `unit=` promise — rather than in the callers is what makes the promise
/// un-bypassable: no caller can obtain a mislabelled package.
///
/// Produces a valid 3MF/OPC ZIP holding three parts:
///
/// - `[Content_Types].xml` — OPC content-type declarations
/// - `_rels/.rels` — OPC relationship pointing to the 3D model start-part
/// - `3D/3dmodel.model` — 3MF core model XML
///   (`<model>/<resources>/<object>/<mesh>/<vertices>/<triangles>`)
///
/// **Compression:** all parts use `Stored` (no compression), so the model XML
/// bytes appear literally inside the archive.  Downstream tests can
/// substring-count `<triangle ` / `3D/3dmodel.model` on raw bytes without a
/// zip reader.
///
/// **Determinism:** all ZIP entries carry a pinned DOS-epoch timestamp
/// (1980-01-01 00:00:00 via [`zip::DateTime::default()`]).  Two calls on the
/// same `Mesh` with the same `ThreeMfOptions` are byte-identical.
///
/// Returns `Err(io::Error(InvalidData))` if `indices.len()` is not a
/// multiple of 3, if `vertices.len()` is not a multiple of 3, or if any
/// triangle index is out of bounds.
/// Returns [`ThreeMfWarning::NoMaterials`] when either `include_materials` or
/// `include_colors` is set (geometry is still written).
///
/// **NaN/Inf coordinates:** non-finite `f32` values stay non-finite through
/// the metre→millimetre multiply and are written as-is via `{}` formatting
/// (matching `write_stl_ascii` behavior).  3MF consumers that require
/// IEEE-finite coordinates will reject such packages.
pub fn write_3mf(
    mesh: &Mesh,
    opts: ThreeMfOptions,
    writer: &mut dyn std::io::Write,
) -> std::io::Result<Vec<ThreeMfWarning>> {
    use std::io::{Cursor, Error, ErrorKind, Write as _};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    // Reject malformed meshes with a non-triangular index buffer up front.
    if !mesh.indices.len().is_multiple_of(3) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "index buffer length {} is not a multiple of 3",
                mesh.indices.len()
            ),
        ));
    }
    // Mirror the index check: a partial vertex triple would be silently
    // truncated by `len() / 3`, producing a mesh with a dropped float.
    // Reject it symmetrically so both buffers fail loudly on malformed input.
    if !mesh.vertices.len().is_multiple_of(3) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "vertex buffer length {} is not a multiple of 3",
                mesh.vertices.len()
            ),
        ));
    }

    // Pinned timestamp: DOS epoch (1980-01-01 00:00:00) for byte-determinism.
    // zip::DateTime::default() gives the zeroed DOS epoch without the `time` feature.
    let fixed_time = zip::DateTime::default();
    let entry_opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(fixed_time);

    // ZipWriter requires Write + Seek; build into an in-memory Cursor first.
    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut zw = ZipWriter::new(&mut cursor);

        // ── [Content_Types].xml ──────────────────────────────────────────────
        zw.start_file("[Content_Types].xml", entry_opts)?;
        zw.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
              <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
              <Default Extension=\"rels\" \
                ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
              <Default Extension=\"model\" \
                ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\
              </Types>",
        )?;

        // ── _rels/.rels ──────────────────────────────────────────────────────
        zw.start_file("_rels/.rels", entry_opts)?;
        zw.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
              <Relationships \
                xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
              <Relationship Id=\"rel0\" \
                Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\" \
                Target=\"/3D/3dmodel.model\"/>\
              </Relationships>",
        )?;

        // ── 3D/3dmodel.model ─────────────────────────────────────────────────
        zw.start_file("3D/3dmodel.model", entry_opts)?;
        zw.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
              <model unit=\"millimeter\" \
                xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\
              <resources>",
        )?;
        // Emit <basematerials> resource when a per-body color is present (δ).
        if let Some(c) = opts.color {
            let mut color_buf = String::with_capacity(64);
            let _ = std::fmt::write(
                &mut color_buf,
                format_args!(
                    "<basematerials id=\"2\"><base name=\"reify\" \
                     displaycolor=\"#{:02X}{:02X}{:02X}FF\"/></basematerials>",
                    c.r, c.g, c.b
                ),
            );
            zw.write_all(color_buf.as_bytes())?;
        }
        // Object tag: add pid/pindex when a color material resource was emitted.
        if opts.color.is_some() {
            zw.write_all(b"<object id=\"1\" type=\"model\" pid=\"2\" pindex=\"0\"><mesh><vertices>")?;
        } else {
            zw.write_all(b"<object id=\"1\" type=\"model\"><mesh><vertices>")?;
        }

        // One <vertex x="…" y="…" z="…"/> per xyz triple in the vertex buffer.
        let n_verts = mesh.vertices.len() / 3;
        let mut line_buf = String::with_capacity(80);
        for i in 0..n_verts {
            let v = mesh_vertex(&mesh.vertices, i as u32).ok_or_else(|| {
                Error::new(ErrorKind::InvalidData, format!("vertex index {i} out of bounds"))
            })?;
            line_buf.clear();
            // Metres → millimetres, so the emitted coordinates match the
            // `unit="millimeter"` declared above. See `MM_PER_METRE_F32`.
            //
            // Multiply in f32, NOT via an `f64::from(v) * 1000.0` promotion:
            // the f32 re-rounding is what lands `0.030 m` back on `30` instead
            // of printing `29.999999329447746`. That is measured, and the
            // reasoning is written out on `MM_PER_METRE_F32` — do not "fix" it
            // to f64 without re-reading it.
            //
            // Using std::fmt::Write on String is infallible.
            let _ = std::fmt::write(
                &mut line_buf,
                format_args!(
                    "<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>",
                    v[0] * MM_PER_METRE_F32,
                    v[1] * MM_PER_METRE_F32,
                    v[2] * MM_PER_METRE_F32
                ),
            );
            zw.write_all(line_buf.as_bytes())?;
        }

        zw.write_all(b"</vertices><triangles>")?;

        // One <triangle v1="…" v2="…" v3="…"/> per index triple.
        for chunk in mesh.indices.chunks_exact(3) {
            // Validate indices (reuse triangle_verts OOB check).
            let _ = triangle_verts(&mesh.vertices, chunk)?;
            line_buf.clear();
            let _ = std::fmt::write(
                &mut line_buf,
                format_args!(
                    "<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"/>",
                    chunk[0], chunk[1], chunk[2]
                ),
            );
            zw.write_all(line_buf.as_bytes())?;
        }

        zw.write_all(
            b"</triangles></mesh></object></resources>\
              <build><item objectid=\"1\"/></build></model>",
        )?;

        zw.finish()?;
    }

    // Copy the complete in-memory ZIP to the outer (non-Seek) writer.
    writer.write_all(cursor.get_ref())?;

    // Warning gate: fire iff color absent AND a material/color flag is set.
    // When color is present the basematerials resource was already emitted —
    // no honest no-op; suppress the warning (PRD §7.4 invariant).
    let mut warnings = Vec::new();
    if opts.color.is_none() && (opts.include_materials || opts.include_colors) {
        warnings.push(ThreeMfWarning::NoMaterials);
    }
    Ok(warnings)
}

/// FEA element-order discriminator for the tetrahedral
/// [`VolumeConnectivity::Tet`] family.
///
/// `P1` tetrahedra carry 4 corner nodes per element (linear shape functions,
/// 4 indices per element). `P2` tetrahedra carry 10 nodes per element — 4
/// corners plus 6 edge midpoints in Gmsh's canonical local ordering
/// (quadratic shape functions, 10 indices per element).
///
/// Used both as a field of [`VolumeConnectivity::Tet`] and as one of the
/// inputs to the volume-mesh cache key (`reify_kernel_gmsh::cache_key`), so
/// changing element order between two otherwise-identical mesh requests
/// produces a distinct cache entry. `Hex`/`Wedge` elements are P1-only in
/// v0.3.x and carry no `ElementOrderTag` — see [`VolumeConnectivity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ElementOrderTag {
    /// 4-node tetrahedral element (linear shape functions).
    P1,
    /// 10-node tetrahedral element (quadratic shape functions; 4 corners +
    /// 6 edge midpoints in Gmsh canonical order).
    P2,
}

/// Element connectivity for a [`VolumeMesh`] — exactly one element family
/// per mesh (no within-body mixing).
///
/// Modeled as a discriminated union rather than parallel optional fields on
/// `VolumeMesh` so illegal states (e.g. a mesh carrying both tet and hex
/// indices, or a hex mesh tagged with an `ElementOrderTag`) are
/// unrepresentable. `Tet` carries an explicit [`ElementOrderTag`] (P1 or
/// P2); `Hex` and `Wedge` are P1-only in v0.3.x (task 4986 — hex/wedge
/// Phase-A activation) and so carry no order field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeConnectivity {
    /// Tetrahedral connectivity: 4 indices per element for P1, 10 per
    /// element for P2 (4 corner + 6 edge midpoints in Gmsh canonical order).
    Tet {
        /// Flat per-element index buffer (stride 4 for P1, 10 for P2).
        indices: Vec<u32>,
        /// Element order discriminator (P1 = 4 nodes/elem, P2 = 10 nodes/elem).
        order: ElementOrderTag,
    },
    /// Hex8 connectivity (P1 only): 8 indices per element.
    ///
    /// Index ordering follows the canonical hex8 ordering documented in
    /// `reify_solver_elastic::assembly::hex` / `sweep::SweptConnectivity::Hex`:
    /// bottom face first (CCW), then top face in the same cyclic order.
    Hex {
        /// Flat per-element index buffer (stride 8).
        indices: Vec<u32>,
    },
    /// Wedge (PRI6) connectivity (P1 only): 6 indices per element.
    ///
    /// Index ordering follows the canonical wedge/PRI6 ordering documented in
    /// `reify_solver_elastic::assembly::wedge` / `sweep::SweptConnectivity::Wedge`:
    /// bottom face first (CCW), then top face in the same cyclic order.
    Wedge {
        /// Flat per-element index buffer (stride 6).
        indices: Vec<u32>,
    },
}

/// Volumetric mesh produced by the v0.3 surface→volume meshing pipeline
/// (e.g. Gmsh HXT tets) or the swept hex/wedge pipeline
/// (`reify_solver_elastic::sweep::sweep_2d_mesh_to_3d`, task 4986).
///
/// Mirrors [`Mesh`]'s field shape (`vertices: Vec<f32>` flat XYZ triples,
/// optional flat `normals`) so existing helpers that walk vertex positions
/// can share code. The structural difference is `connectivity`: a
/// [`VolumeConnectivity`] discriminated union carrying exactly one element
/// family's flat per-element index buffer, distinct from `Mesh::indices` (3
/// indices per surface triangle).
///
/// `connectivity` tags the per-element family and arity so downstream
/// consumers (`reify-solver-elastic` for FEA stiffness assembly, future GUI
/// volume renderers) can read the index stride without round-tripping
/// through a separate metadata channel. Convenience accessors
/// (`tet_indices`, `element_order`, `hex_indices`, `wedge_indices`,
/// `nodes_per_element`) bound the churn of matching on `connectivity` at
/// every read site.
#[derive(Debug, Clone)]
pub struct VolumeMesh {
    /// Vertex positions, flat [x0, y0, z0, x1, y1, z1, ...].
    pub vertices: Vec<f32>,
    /// Element connectivity — exactly one of Tet/Hex/Wedge (no within-body
    /// mixing). See [`VolumeConnectivity`].
    pub connectivity: VolumeConnectivity,
    /// Optional per-vertex normals (flat, same layout as `vertices`); seldom
    /// populated for volume meshes since interior nodes have no canonical
    /// surface-normal direction, but kept here as an `Option` so a future
    /// boundary-extraction step can carry surface normals through without
    /// changing the type's shape.
    pub normals: Option<Vec<f32>>,
    /// Optional per-node B-rep attribution for the realized tet mesh: maps each
    /// surface node index to the source-body face/edge/vertex it was emitted
    /// onto. `None` when the mesh was not produced with attribution (every
    /// current constructor); `Some` only when an attribution-aware producer
    /// (e.g. the gmsh `mesh_surface_to_volume_attributed` path, task 4092)
    /// threads it on. Rides through the entire `store_volume_mesh` →
    /// `volume_mesh` read-back → `RealizedContent::VolumeMesh` projection so
    /// `RealizationReadHandle::boundary()` can surface it without any
    /// `RealizedContent` churn.
    pub boundary: Option<BoundaryAssociation>,
}

impl VolumeMesh {
    /// Borrow this mesh's element connectivity.
    pub fn connectivity(&self) -> &VolumeConnectivity {
        &self.connectivity
    }

    /// Tet element indices (4/elem for P1, 10/elem for P2), or `None` if
    /// this mesh's connectivity is `Hex` or `Wedge`.
    pub fn tet_indices(&self) -> Option<&[u32]> {
        match &self.connectivity {
            VolumeConnectivity::Tet { indices, .. } => Some(indices),
            VolumeConnectivity::Hex { .. } | VolumeConnectivity::Wedge { .. } => None,
        }
    }

    /// Element order discriminator (P1/P2), or `None` if this mesh's
    /// connectivity is `Hex` or `Wedge` (both P1-only, no order field).
    pub fn element_order(&self) -> Option<ElementOrderTag> {
        match &self.connectivity {
            VolumeConnectivity::Tet { order, .. } => Some(*order),
            VolumeConnectivity::Hex { .. } | VolumeConnectivity::Wedge { .. } => None,
        }
    }

    /// Hex8 element indices (8/elem), or `None` if this mesh's connectivity
    /// is `Tet` or `Wedge`.
    pub fn hex_indices(&self) -> Option<&[u32]> {
        match &self.connectivity {
            VolumeConnectivity::Hex { indices } => Some(indices),
            VolumeConnectivity::Tet { .. } | VolumeConnectivity::Wedge { .. } => None,
        }
    }

    /// Wedge/PRI6 element indices (6/elem), or `None` if this mesh's
    /// connectivity is `Tet` or `Hex`.
    pub fn wedge_indices(&self) -> Option<&[u32]> {
        match &self.connectivity {
            VolumeConnectivity::Wedge { indices } => Some(indices),
            VolumeConnectivity::Tet { .. } | VolumeConnectivity::Hex { .. } => None,
        }
    }

    /// Nodes per element for this mesh's connectivity family: 4 (P1 tet), 10
    /// (P2 tet), 8 (hex), or 6 (wedge).
    pub fn nodes_per_element(&self) -> usize {
        match &self.connectivity {
            VolumeConnectivity::Tet {
                order: ElementOrderTag::P1,
                ..
            } => 4,
            VolumeConnectivity::Tet {
                order: ElementOrderTag::P2,
                ..
            } => 10,
            VolumeConnectivity::Hex { .. } => 8,
            VolumeConnectivity::Wedge { .. } => 6,
        }
    }

    /// Read the XYZ position of node `idx` from the flat `vertices` buffer
    /// (layout: `[x0, y0, z0, x1, y1, z1, …]`, stride 3).
    ///
    /// Returns `None` if `idx * 3 + 3` would overflow `usize` or fall
    /// outside `vertices.len()`.  Callers map `None` to whatever
    /// crate-local error variant they prefer; e.g.
    /// `compute_dirichlet_bcs` in `reify-mesh-morph::boundary` maps it to
    /// `ProjectionFailure::InvalidNodeIndex(idx)`.
    ///
    /// The raw `f32` representation is returned; widening to `f64` for FEA
    /// arithmetic is the caller's responsibility.
    pub fn vertex(&self, idx: u32) -> Option<[f32; 3]> {
        let i = idx as usize;
        let base = i.checked_mul(3)?;
        let end = base.checked_add(3)?;
        if end > self.vertices.len() {
            return None;
        }
        Some([
            self.vertices[base],
            self.vertices[base + 1],
            self.vertices[base + 2],
        ])
    }

    /// Return the XYZ coordinates of node `idx` as `[f64; 3]`, widening from
    /// the stored `f32` representation.
    ///
    /// This is a f64-widening sibling of [`Self::vertex`], intended for
    /// callers whose downstream computation runs in f64 (FEA arithmetic,
    /// Laplacian smoothing).  All bounds-checking is delegated to `vertex`;
    /// this method adds no new indexing logic.
    ///
    /// Returns `None` for the same out-of-range or overflow conditions as
    /// `vertex`.
    pub fn vertex_f64(&self, idx: u32) -> Option<[f64; 3]> {
        self.vertex(idx)
            .map(|[x, y, z]| [x as f64, y as f64, z as f64])
    }
}

/// Errors from geometry operations.
#[derive(Debug, Clone)]
pub enum GeometryError {
    /// Reference to a handle that doesn't exist.
    InvalidReference(GeometryHandleId),
    /// Operation failed (e.g., zero-dimension primitive).
    OperationFailed(String),
    /// Kernel initialization error.
    InitFailed(String),
    /// A kernel-emitted [`Mesh`] failed [`Mesh::validate`]'s producer
    /// obligations (INV-GEO-1). Kernel-aware wiring sites obtain this from
    /// the kernel-agnostic [`MeshContractViolation`] via
    /// [`MeshContractViolation::into_geometry_error`].
    MeshContractViolation {
        /// Name of the kernel that produced the offending mesh (e.g.
        /// `"occt"`, `"manifold"`).
        kernel: &'static str,
        /// The first obligation that failed.
        invariant: MeshInvariant,
        /// Per-category offender counts.
        counts: MeshViolationCounts,
        /// One concrete offender illustrating `invariant`.
        witness: MeshWitness,
    },
    /// A kernel could not build a valid
    /// [`TessellatedBody`]: its
    /// triangulations could not be welded, or the welded value violated the
    /// topology side-channel contract. `reify-ir` cannot know which kernel
    /// built the value, so the kernel-aware wiring site attaches the kernel
    /// name.
    TopologyBuildFailed {
        /// Name of the kernel that built the offending body (e.g. `"occt"`).
        kernel: &'static str,
        /// What failed, naming the offending ordinals.
        error: TopologyBuildError,
    },
}

impl fmt::Display for GeometryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GeometryError::InvalidReference(id) => {
                write!(f, "invalid geometry handle: {:?}", id)
            }
            GeometryError::OperationFailed(msg) => {
                write!(f, "geometry operation failed: {}", msg)
            }
            GeometryError::InitFailed(msg) => {
                write!(f, "geometry kernel init failed: {}", msg)
            }
            GeometryError::MeshContractViolation {
                kernel,
                invariant,
                counts,
                witness,
            } => {
                write!(
                    f,
                    "kernel '{kernel}' emitted a mesh violating the mesh contract: \
                     {invariant:?} ({counts:?}, witness: {witness:?})"
                )
            }
            GeometryError::TopologyBuildFailed { kernel, error } => write!(
                f,
                "kernel '{kernel}' could not build a tessellated body satisfying the \
                 topology side-channel contract: {error}"
            ),
        }
    }
}

impl std::error::Error for GeometryError {}

/// Errors from export operations.
#[derive(Debug, Clone)]
pub enum ExportError {
    InvalidHandle(GeometryHandleId),
    IoError(String),
    FormatError(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::InvalidHandle(id) => write!(f, "invalid handle for export: {:?}", id),
            ExportError::IoError(msg) => write!(f, "export I/O error: {}", msg),
            ExportError::FormatError(msg) => write!(f, "export format error: {}", msg),
        }
    }
}

impl std::error::Error for ExportError {}

/// Errors from tessellation.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum TessError {
    InvalidHandle(GeometryHandleId),
    TessellationFailed(String),
}

impl fmt::Display for TessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TessError::InvalidHandle(id) => write!(f, "invalid handle for tessellation: {:?}", id),
            TessError::TessellationFailed(msg) => write!(f, "tessellation failed: {}", msg),
        }
    }
}

impl std::error::Error for TessError {}

/// Errors from geometry queries.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum QueryError {
    InvalidHandle(GeometryHandleId),
    QueryFailed(String),
    /// A surface-differential query received a non-finite parametric input.
    ///
    /// Emitted by FFI guards (`OcctKernel::surface_normal_at`,
    /// `OcctKernel::curvature_at`) when `u` or `v` is NaN or ±Infinity.
    /// The variant echoes back the bad inputs so callers can surface
    /// structured diagnostics without parsing message strings.
    NonFiniteParameter {
        u: f64,
        v: f64,
    },
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueryError::InvalidHandle(id) => write!(f, "invalid handle for query: {:?}", id),
            QueryError::QueryFailed(msg) => write!(f, "geometry query failed: {}", msg),
            QueryError::NonFiniteParameter { u, v } => write!(
                f,
                "geometry query received non-finite parameter: u={u}, v={v}"
            ),
        }
    }
}

impl std::error::Error for QueryError {}

// `InvalidReference` is the only invalid-handle case; every other
// `GeometryError` is a failure carrying its cause.
impl GeometryError {
    fn into_failure_text(self) -> String {
        match self {
            GeometryError::OperationFailed(msg) => msg,
            other => other.to_string(),
        }
    }
}

impl From<GeometryError> for QueryError {
    fn from(e: GeometryError) -> Self {
        match e {
            GeometryError::InvalidReference(id) => QueryError::InvalidHandle(id),
            other => QueryError::QueryFailed(other.into_failure_text()),
        }
    }
}

impl From<GeometryError> for ExportError {
    fn from(e: GeometryError) -> Self {
        match e {
            GeometryError::InvalidReference(id) => ExportError::InvalidHandle(id),
            other => ExportError::FormatError(other.into_failure_text()),
        }
    }
}

impl From<GeometryError> for TessError {
    fn from(e: GeometryError) -> Self {
        match e {
            GeometryError::InvalidReference(id) => TessError::InvalidHandle(id),
            other => TessError::TessellationFailed(other.into_failure_text()),
        }
    }
}

/// Errors from constructing a [`BooleanOpParents`] value with mismatched
/// slice lengths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BooleanOpParentsError {
    /// The `faces` and `edges` slices passed to the constructor have different
    /// lengths. Each parent must appear in both slices at the same index.
    LengthMismatch { faces: usize, edges: usize },
}

impl fmt::Display for BooleanOpParentsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BooleanOpParentsError::LengthMismatch { faces, edges } => write!(
                f,
                "BooleanOpParents::NAry: faces.len() ({faces}) != edges.len() ({edges}); \
                 each parent must have an entry in both slices"
            ),
        }
    }
}

impl std::error::Error for BooleanOpParentsError {}

/// Per-op attribute-history record returned by
/// [`GeometryKernel::execute_with_history`].
///
/// Each variant carries the kernel-specific records needed by the
/// `reify_eval` propagation helpers to seed `TopologyAttributeTable`
/// entries for the result handles. `None` is the default for kernels
/// that do not override `execute_with_history` and for ops that do not
/// produce per-op attribute history (primitives, transforms, etc.).
///
/// Open for extension — task 5b adds `Sweep`/`Loft`, tasks 6-8 add
/// primitive/local/boolean variants. Consumers must pattern-match
/// exhaustively (no `Other(_)` escape hatch) so the dispatch site
/// surfaces missing variants at compile time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeHistory {
    /// No history available (default-impl path; non-attributable op).
    None,
    /// Records produced by `BRepPrimAPI_MakePrism` for `GeometryOp::Extrude`.
    Extrude(SweepOpHistoryRecords),
    /// Records produced by `BRepPrimAPI_MakeRevol` for `GeometryOp::Revolve`.
    Revolve(SweepOpHistoryRecords),
    /// Records produced by `BRepOffsetAPI_MakePipe` for `GeometryOp::Sweep`
    /// (single-parent profile-along-spine sweep; task 5b, #2619).
    Sweep(SweepOpHistoryRecords),
    /// Records produced by `BRepOffsetAPI_ThruSections` for
    /// `GeometryOp::Loft` (multi-parent profile-section loft; task 5b,
    /// #2619).
    Loft(LoftOpHistoryRecords),
    /// Records produced by `BRepAlgoAPI_Fuse` / `BRepAlgoAPI_Cut` /
    /// `BRepAlgoAPI_Common` for binary boolean ops
    /// (`GeometryOp::Union` / `Difference` / `Intersection`; task 8, #2656).
    Boolean(BooleanOpHistoryRecords),
    /// Records produced by `BRepFilletAPI_MakeFillet` (for
    /// `GeometryOp::Fillet`) or `BRepFilletAPI_MakeChamfer` (for
    /// `GeometryOp::Chamfer`); task 7, #2831.
    ///
    /// Uses [`LocalFeatureOpHistoryRecords`] whose per-stream parent kinds
    /// differ from the boolean case: `face_generated` parents are **edges**,
    /// and `edge_generated` parents are **vertices** (cross-kind).
    LocalFeature(LocalFeatureOpHistoryRecords),
}

/// Outcome of a [`KernelAttributeHook::propagate_attributes`] call (or of the
/// engine-side dispatcher [`propagate_via_kernel_attribute_hook`] in
/// `reify-eval`).
///
/// Three variants capture the semantically-distinct results the v0.2
/// persistent-naming-v2 PRD (docs/prds/v0_2/persistent-naming-v2.md line 70)
/// requires:
///
/// - [`KernelAttributeOutcome::Propagated`] — the hook ran and copied the
///   appropriate parent topology attributes onto the result handles. The
///   result table now contains the propagated entries.
/// - [`KernelAttributeOutcome::Discarded`] — the hook ran but **intentionally
///   did not preserve attributes** (e.g. heavy remeshing within tolerance, or
///   — in this v0.2 stub — deferred Manifold FFI). The hook itself emits the
///   `tracing::warn!` diagnostic before returning this variant; consumers do
///   NOT need to surface a duplicate diagnostic.
/// - [`KernelAttributeOutcome::FellThrough`] — the kernel does not advertise
///   a `KernelAttributeHook` at all (the trait default for
///   [`GeometryKernel::attribute_hook`] returned `None`). This is reserved for
///   the engine-side dispatcher; `KernelAttributeHook::propagate_attributes`
///   itself never returns `FellThrough` (its caller knows the hook ran). The
///   dispatcher emits a `tracing::debug!` diagnostic before returning this
///   variant — the no-hook case is informational, not a warning.
///
/// Splitting `Discarded` from `FellThrough` lets the consumer distinguish
/// "hook ran and gave up" from "no hook to run" without a separate accessor
/// call on the kernel.
///
/// No `Other(_)` escape hatch — consumers must pattern-match exhaustively so
/// future variants surface at compile time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelAttributeOutcome {
    /// The hook copied parent topology attributes onto the result handles.
    Propagated,
    /// The hook ran but intentionally lost attributes (with diagnostic).
    Discarded,
    /// No hook to run — kernel does not advertise a `KernelAttributeHook`.
    /// Returned only by the engine-side dispatcher, never by a hook impl.
    FellThrough,
}

/// Best-effort propagation of `TopologyAttribute`s through a non-OCCT kernel's
/// native operations.
///
/// Per `docs/prds/v0_2/persistent-naming-v2.md` line 70 ("Multi-kernel
/// propagation via `KernelAttributeHook` trait"), this trait lets kernels
/// whose native primitives expose a parent→child correspondence (e.g.
/// Manifold's `MeshGL` merge vectors + per-triangle `faceID` / `originalID`)
/// copy parent attributes onto result face handles after a Boolean op.
///
/// Kernels that have NO such correspondence (Fidget's SDF reps, OpenVDB's
/// voxel reps) deliberately do **not** implement this trait; they inherit
/// the [`GeometryKernel::attribute_hook`] default of `None`, and the
/// engine-side dispatcher [`propagate_via_kernel_attribute_hook`] in
/// `reify-eval` returns [`KernelAttributeOutcome::FellThrough`] for them so
/// selectors over those reps fall through to computed selectors.
///
/// `Send + Sync` matches [`GeometryKernel`] — the hook is held behind a
/// trait-object reference (`Option<&dyn KernelAttributeHook>`) returned by
/// `attribute_hook()`, and the engine may invoke it from the dispatcher
/// thread.
///
/// # Sibling helper
///
/// `reify-eval`'s
/// `reify_eval::propagate_attributes_via_brepalgoapi_history`
/// covers the BRep-side `BRepAlgoAPI_*` Modified/Generated/Deleted
/// propagation. The `KernelAttributeHook` trait is the analogue for non-BRep
/// kernels: the function signatures are deliberately analogous so that
/// reading either implementation makes the other intuitable.
pub trait KernelAttributeHook: Send + Sync {
    /// Best-effort attribute propagation across a kernel-native operation.
    ///
    /// Inputs:
    /// - `table` — the `TopologyAttributeTable` to update in place. Parent
    ///   entries are read; new entries are written for each result handle that
    ///   the kernel's native correspondence maps a parent attribute onto.
    /// - `op` — the `GeometryOp` whose result is being attributed. Used by the
    ///   hook to dispatch on the op kind (typically: Boolean Union/Difference/
    ///   Intersection on a mesh-Boolean kernel).
    /// - `parent_handles` — the parent solid handles passed to `op`, in the
    ///   order the op consumed them. Lookups against `table` use these handles.
    /// - `result_handle` — the kernel's freshly-allocated result handle. Hook
    ///   impls record entries against this handle (or against sub-handles
    ///   derived from it via the kernel's face/edge extraction; the trait does
    ///   not prescribe the exact sub-handle vocabulary because non-BRep kernels
    ///   may not use the same face/edge taxonomy as OCCT).
    /// - `splitting_feature_id` — the FeatureId whose op is being propagated,
    ///   for stamping into `ModEntry`s on splits (see `propagate_attributes_via_brepalgoapi_history` for the analogous use).
    ///
    /// Returns:
    /// - `Ok(KernelAttributeOutcome::Propagated)` if the hook copied the
    ///   parent attributes onto the result.
    /// - `Ok(KernelAttributeOutcome::Discarded)` if the hook intentionally did
    ///   not preserve attributes (heavy remeshing within tolerance, or — in
    ///   the current v0.2 Manifold stub — deferred FFI). The hook itself MUST
    ///   emit a `tracing::warn!` diagnostic before returning this variant.
    /// - `Err(QueryError)` for runtime kernel failures distinct from the
    ///   intentional Discarded path.
    ///
    /// Note: the hook impl never returns `KernelAttributeOutcome::FellThrough`
    /// — that variant is reserved for the engine-side dispatcher when no hook
    /// is advertised. Returning `FellThrough` from a hook impl would be a
    /// contract violation (and is structurally discouraged: the kernel-side
    /// caller already knows the hook ran).
    fn propagate_attributes(
        &self,
        table: &mut TopologyAttributeTable,
        op: &GeometryOp,
        parent_handles: &[GeometryHandleId],
        result_handle: GeometryHandleId,
        splitting_feature_id: &FeatureId,
    ) -> Result<KernelAttributeOutcome, QueryError>;
}

/// A kernel-agnostic **request** for the spatial resolution at which a
/// [`Mesh`] should be sampled into a voxel grid (task 6560).
///
/// # What this is (and is not)
///
/// This is a *request*, not a set of OpenVDB parameters: it says what the
/// caller needs resolved, and leaves the kernel to derive its own native
/// settings (voxel size, narrow-band width, …) from it. That is why it lives
/// in `reify-ir` rather than following the bare-scalar precedent of
/// [`GeometryKernel::realize_mesh_from_voxel`] (geometry.rs ~line 4882),
/// whose signature takes bare `f64`/`bool` args only because the type it
/// would otherwise name — `MarchingCubesOptions` — is owned by
/// `reify-kernel-openvdb`, which depends on `reify-eval` → `reify-ir`;
/// naming it in the trait would be a reverse dependency (a cycle).
/// `VoxelResolution` carries no kernel-specific vocabulary, so defining it
/// here lets `reify-eval` and every kernel crate name it directly with no
/// cycle and no bare-scalar tuple to keep in sync.
///
/// # Units — model space, SI metres
///
/// Every length this type carries is a MODEL-SPACE length in the mesh's own
/// units, i.e. SI metres per [`Mesh::vertices`]. The shells PRD states its
/// motivating dimensions in millimetres; every worked example below converts
/// them rather than passing them through, because a millimetre figure handed
/// over verbatim is a silent 1000x error — `MinFeature(1.0)` meaning "1 mm"
/// actually asks for a 1 metre feature. Leaving the unit unstated is what
/// [`Mesh`] records as "the root ambiguity that produced the 1000x STEP/3MF
/// unit mislabel".
///
/// # Why this exists
///
/// The only voxelization resolution policy before this type was
/// `MeshToVoxelOptions::honest_floor` — `voxel_size = longest_extent / 64`,
/// derived purely from the bounding box. For the shells PRD's own motivating
/// case (`docs/prds/v0_4/structural-analysis-shells.md`, "Background" — a
/// 1 mm flexure in a 100 mm part, which in model space is `MinFeature(0.001)`
/// on a 0.1 m body) that yields 0.001_5625 m/voxel (1.5625 mm) and the
/// feature is entirely sub-voxel. `VoxelResolution` is the seam through
/// which a caller that KNOWS its thinnest feature can ask for a grid that
/// actually resolves it.
///
/// # No `Eq` / `Hash`
///
/// Two variants carry `f64`, which is only `PartialEq`. This matches the
/// house rule already followed by `MeshToVoxelOptions`,
/// `MarchingCubesOptions` and `TessellateOptions` in the kernel crates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelResolution {
    /// Today's default: let the kernel derive the voxel size from the mesh's
    /// bounding box alone (`MeshToVoxelOptions::honest_floor`'s
    /// `longest_extent / VOXELS_PER_LONGEST_AXIS`). Bit-identical to the
    /// pre-6560 behaviour, so every existing caller that does not care about
    /// resolution keeps the grid it always got.
    HonestFloor,
    /// An explicit voxel side length, in the mesh's own units (SI metres, per
    /// [`Mesh::vertices`]). The kernel uses it verbatim after validating that
    /// it is finite, strictly positive, and within the kernel's dense-grid
    /// budget.
    TargetVoxelSize(f64),
    /// The thinnest feature that MUST be resolved, in the mesh's own units.
    /// The kernel derives a voxel size fine enough to resolve a feature of
    /// this size (openvdb: `t / MIN_FEATURE_VOXELS_ACROSS`). Prefer this over
    /// [`Self::TargetVoxelSize`] when the caller knows a physical dimension
    /// (a wall thickness, a flexure width) but not a grid spacing.
    ///
    /// A model-space length, per the "Units" section above: a 1 mm wall is
    /// `MinFeature(0.001)`, NOT `MinFeature(1.0)`.
    MinFeature(f64),
}

/// Trait for geometry kernels. Lives in reify-types for dependency inversion —
/// implemented in reify-kernel-occt, consumed by reify-eval via reify-geometry.
pub trait GeometryKernel: Send + Sync {
    /// Execute a geometry operation, returning a handle to the result.
    fn execute(&mut self, op: &GeometryOp) -> Result<GeometryHandle, GeometryError>;

    /// Execute a geometry operation, returning the result handle paired with
    /// any per-op attribute-history records the kernel produces.
    ///
    /// The default implementation forwards to `execute(op)` and returns
    /// `AttributeHistory::None`, so non-overriding kernels (mocks,
    /// non-OCCT backends) compile and behave identically to today's
    /// `execute`-only path. Overriding kernels (e.g. `OcctKernelHandle`,
    /// task 5a) return `AttributeHistory::Extrude` /
    /// `AttributeHistory::Revolve` for ops where they have history records;
    /// the engine's dispatch site (`Engine::execute_realization_ops`)
    /// matches on the returned variant to seed `TopologyAttributeTable`
    /// entries.
    ///
    /// This is intentionally additive (rather than replacing `execute`) so
    /// the existing `execute(&op)` call sites can continue to use it
    /// without acquiring an unwanted `AttributeHistory` they would
    /// immediately discard.
    fn execute_with_history(
        &mut self,
        op: &GeometryOp,
    ) -> Result<(GeometryHandle, AttributeHistory), GeometryError> {
        let handle = self.execute(op)?;
        Ok((handle, AttributeHistory::None))
    }

    /// Free all resident kernel state built for the previous whole-file
    /// design, returning the kernel to an empty-but-reusable state, so a
    /// long-lived kernel reused across GUI whole-file reloads does not
    /// accumulate the prior design's native geometry unbounded (task 5212).
    ///
    /// The **default** is a no-op, so mocks, stubs and every adapter that is
    /// not on the reload path stay compiling unchanged. Mirrors the
    /// default-forwarding convention of
    /// [`execute_with_history`](GeometryKernel::execute_with_history) and
    /// [`query_many`](GeometryKernel::query_many).
    ///
    /// Only the OCCT handle overrides it today — whose `OcctKernel` owns a
    /// growing `HashMap<u64, UniquePtr<OcctShape>>` of native B-rep shapes —
    /// routing an eviction over its actor channel. That is scope, not a claim
    /// that the other adapters are already bounded: OCCT is the only kernel
    /// the GUI's reload path can reach, because `Engine::with_registered_kernel`
    /// (the production boot constructor) instantiates the single lex-min
    /// BRep-capable registration. The Manifold, OpenVDB and Fidget adapters
    /// each keep their own monotonic per-handle table that nothing clears
    /// (`ManifoldKernel::shapes`/`sub_shapes`, `OpenVdbKernel::handles` —
    /// native `cxx::UniquePtr` grids — and `FidgetKernel::trees`), so each
    /// needs its own override before it may join a reload path; wiring one in
    /// without that override reintroduces exactly the leak this method exists
    /// to close. A delegating wrapper must forward instead of inheriting the
    /// default (see `reify_geometry::SingleKernelHolder::reset`).
    ///
    /// Callers must invoke this exactly once per whole-file reload (see
    /// `reify_eval::Engine::reset_geometry_for_reload`), never on a parameter
    /// (slider) edit — a reset on every tick would needlessly wipe warm shapes.
    fn reset(&mut self) {}

    /// Run a query against a handle.
    fn query(&self, query: &GeometryQuery) -> Result<Value, QueryError>;

    /// Run a batch of queries in a single round-trip and return one
    /// `Value` per query, in the same order as `queries`.
    ///
    /// # Length invariant
    ///
    /// On success, implementations **must** return a `Vec<Value>` whose
    /// length equals `queries.len()`, with `result[i]` being the answer
    /// to `queries[i]`. Callers (e.g. the topology selectors in
    /// `reify-eval`) rely on this invariant to `zip` ids with values
    /// without an explicit re-check; a misbehaving impl that returns a
    /// shorter `Vec` would silently truncate consumer results. Defensive
    /// callers may still verify `result.len() == queries.len()` and
    /// surface `QueryError::QueryFailed` on a kernel-side contract
    /// violation.
    ///
    /// The default implementation simply forwards to `query` per element
    /// and collects via `Result<Vec<_>, _>`'s fail-fast `FromIterator`
    /// impl: it **returns the first `QueryError` encountered; remaining
    /// queries are not issued.** This default trivially preserves the
    /// length invariant because a successful `Result<Vec<_>, _>::collect`
    /// produces exactly one `Value` per source `Result::Ok`.
    ///
    /// Channel-routed kernels (e.g. `OcctKernelHandle`) override this to
    /// batch the actor-channel hop and the underlying FFI work into a
    /// single send/recv round-trip, eliminating the N+1 overhead that
    /// per-element `query` incurs in tight selector loops.
    ///
    /// Overriding impls should call [`debug_assert_query_many_invariant`]
    /// before returning the reply so a kernel-side path that violates the
    /// length contract panics in dev/test builds rather than silently
    /// truncating consumer results.
    fn query_many(&self, queries: &[GeometryQuery]) -> Result<Vec<Value>, QueryError> {
        queries.iter().map(|q| self.query(q)).collect()
    }

    /// Export a handle to the given format, writing to the provided writer.
    ///
    /// **STL tessellation tolerance** is currently kernel-chosen until task δ
    /// wires `STLOutput.resolution` into the export call.  OCCT uses its own
    /// `DEFAULT_STL_TESSELLATION_TOLERANCE` (0.1 linear deflection); Manifold
    /// passes `0.0` (tolerance is ignored — manifold meshes are exact).
    /// Callers must not rely on a specific tessellation tolerance for STL output
    /// until task δ lands the demanded-tolerance plumbing.
    fn export(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        writer: &mut dyn std::io::Write,
    ) -> Result<(), ExportError>;

    /// Export a handle, honoring per-export [`ExportOptions`] (currently the
    /// STEP schema), and return any non-fatal [`ExportWarning`]s raised.
    ///
    /// The **default** implementation ignores `options` and delegates to
    /// [`export`](GeometryKernel::export), returning an empty warning vec.
    /// This keeps every non-STEP and non-OCCT kernel (Manifold, OpenVDB,
    /// the GUI kernel, mocks and stubs) compiling unchanged — only the OCCT
    /// kernel, which can actually select a STEP schema, overrides it.
    ///
    /// The schema in `options.step_schema` is kernel-neutral
    /// ([`StepSchema`]); the OCCT override maps it to the OCCT-private
    /// `write.step.schema` token and is the only path that can raise
    /// [`ExportWarning::StepAp242Fallback`].
    fn export_with_options(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        options: &ExportOptions,
        writer: &mut dyn std::io::Write,
    ) -> Result<Vec<ExportWarning>, ExportError> {
        let _ = options;
        self.export(handle, format, writer).map(|()| Vec::new())
    }

    /// Tessellate a handle into a mesh.
    ///
    /// # Mesh contract (INV-GEO-1)
    ///
    /// The returned [`Mesh`] must satisfy every producer obligation checked
    /// by [`Mesh::validate`]: finite coordinates, in-bounds indices,
    /// non-degenerate triangles, and — on the mesh's **position-welded
    /// quotient topology** — closed and consistently wound. Closed and
    /// consistently-wound are checked on the WELDED quotient, not the raw
    /// index buffer, specifically so that per-face-block output (each
    /// corner emitted once per incident face — e.g. OCCT's
    /// `tessellate_shape`, `occt_wrapper.cpp:5847`) is legal: raw-index
    /// welledness is a [`Mesh::weldedness`] ([`WeldednessReport`]) CONSUMER
    /// CAPABILITY, reported but never gated — not one of `validate`'s
    /// obligations. A [`ValidatedMesh`] is the proof-carrying witness that
    /// these obligations held.
    fn tessellate(&self, handle: GeometryHandleId, tolerance: f64) -> Result<Mesh, TessError>;

    /// Tessellate a handle into a topologically welded mesh paired with the
    /// face, edge, vertex and solid identity of its parts.
    ///
    /// The body's mesh is welded through each edge's polygon on its faces,
    /// not by distance, and carries no normals. Ordinals are
    /// `TopExp::MapShapes` positions — the order `extract_faces/edges/vertices`
    /// follow — and no handles are stored. The returned value has passed
    /// [`BoundaryTopology::validate`](boundary_topology::BoundaryTopology::validate).
    /// Contract: `docs/prds/v0_6/meshing-service.md` §5 C1–C2.
    ///
    /// Errors: [`GeometryError::TopologyBuildFailed`] when the kernel's
    /// triangulations and edge polygons cannot be welded, or the welded value
    /// fails `validate`. A body with an edge on more than two faces (a
    /// shared-face compsolid, a non-manifold shell) fails `validate` with
    /// `Invalid(EdgeFaceCountOutOfRange)`. A failure inside the kernel's own
    /// meshing or topology read, before the weld sees its output, is
    /// [`GeometryError::OperationFailed`].
    ///
    /// Default: unsupported.
    fn tessellate_with_topology(
        &self,
        _handle: GeometryHandleId,
        _tolerance: f64,
    ) -> Result<TessellatedBody, GeometryError> {
        Err(GeometryError::OperationFailed(format!(
            "{} does not tessellate with topology",
            std::any::type_name::<Self>()
        )))
    }

    /// Extract the unique edges of a shape, storing each as a new handle.
    ///
    /// Returns a `Vec<GeometryHandleId>` where each id names a freshly-stored
    /// edge sub-shape (with `BRepKind::Edge`). The ordering follows the
    /// kernel's canonical `TopExp::MapShapes(.., TopAbs_EDGE, ..)` enumeration,
    /// deduplicated by `TopoDS_Shape::IsSame`.
    ///
    /// Default implementation returns
    /// `Err(QueryError::QueryFailed("topology extraction not supported by this kernel"))`,
    /// keeping non-OCCT kernels (mocks, stubs) compiling without per-impl edits.
    fn extract_edges(
        &mut self,
        _handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        Err(QueryError::QueryFailed(
            "topology extraction not supported by this kernel".into(),
        ))
    }

    /// Extract the unique faces of a shape, storing each as a new handle.
    ///
    /// Returns a `Vec<GeometryHandleId>` where each id names a freshly-stored
    /// face sub-shape (with `BRepKind::Face`). The ordering follows the
    /// kernel's canonical `TopExp::MapShapes(.., TopAbs_FACE, ..)` enumeration,
    /// deduplicated by `TopoDS_Shape::IsSame`.
    ///
    /// Default implementation returns
    /// `Err(QueryError::QueryFailed("topology extraction not supported by this kernel"))`,
    /// keeping non-OCCT kernels (mocks, stubs) compiling without per-impl edits.
    fn extract_faces(
        &mut self,
        _handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        Err(QueryError::QueryFailed(
            "topology extraction not supported by this kernel".into(),
        ))
    }

    /// Extract the unique vertices of a shape, storing each as a new handle.
    ///
    /// Returns a `Vec<GeometryHandleId>` where each id names a freshly-stored
    /// vertex sub-shape (with `BRepKind::Vertex`). The ordering follows the
    /// kernel's canonical `TopExp::MapShapes(.., TopAbs_VERTEX, ..)` enumeration,
    /// deduplicated by `TopoDS_Shape::IsSame`.
    ///
    /// Default implementation returns
    /// `Err(QueryError::QueryFailed("topology extraction not supported by this kernel"))`,
    /// keeping non-OCCT kernels (mocks, stubs) compiling without per-impl edits.
    fn extract_vertices(
        &mut self,
        _handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        Err(QueryError::QueryFailed(
            "topology extraction not supported by this kernel".into(),
        ))
    }

    /// Densify an OpenVDB voxel grid stored under `handle` into a CPU-resident
    /// [`SampledField`].
    ///
    /// Overridden by `OpenVdbKernel` to run the FFI read-back →
    /// `build_realized_grid_source` → `lower_to_sampled` pipeline described in
    /// realization-read-api.md §3.3 (δ).  All other kernels inherit this
    /// default, which returns
    /// `Err(QueryError::QueryFailed("densify_grid_to_sampled not supported by this kernel"))`.
    fn densify_grid_to_sampled(
        &mut self,
        _handle: GeometryHandleId,
    ) -> Result<SampledField, QueryError> {
        Err(QueryError::QueryFailed(
            "densify_grid_to_sampled not supported by this kernel".into(),
        ))
    }

    /// Split a solid into pieces by an unbounded planar cutting tool
    /// (`BRepAlgoAPI_Splitter`).
    ///
    /// `op` must be a [`GeometryOp::Split`]; passing any other variant is a
    /// logic error (the caller in `reify-eval` guarantees this invariant).
    ///
    /// Returns a `Vec<GeometryHandleId>` where each id names a freshly-stored
    /// result solid (with `BRepKind::Solid`).  A plane that does not intersect
    /// the solid yields a length-1 `Vec` containing the original shape.
    ///
    /// Default implementation returns
    /// `Err(GeometryError::OperationFailed("execute_split not supported by this kernel"))`,
    /// keeping non-OCCT kernels (mocks, stubs, Manifold, Fidget) compiling
    /// without per-impl edits.  Mirrors the `make_compound` / `extract_edges` /
    /// `extract_faces` default-Err pattern.
    fn execute_split(
        &mut self,
        _op: &GeometryOp,
    ) -> Result<Vec<GeometryHandleId>, GeometryError> {
        Err(GeometryError::OperationFailed(
            "execute_split not supported by this kernel".into(),
        ))
    }

    /// Assemble N placed product solids into a single `TopoDS_Compound` handle
    /// for multi-body STEP export (T7).
    ///
    /// Each input `handle` must be a valid `BRepKind::Solid` handle in the
    /// kernel.  The resulting compound is stored with
    /// `BRepKind::Compound` and the source handles remain valid (non-destructive).
    ///
    /// Returns `Err(GeometryError::OperationFailed)` when:
    /// - `handles` is empty (a compound of zero shapes is nonsensical), or
    /// - any handle is unknown / cannot be resolved, or
    /// - the kernel does not support compound assembly.
    ///
    /// Default implementation returns
    /// `Err(GeometryError::OperationFailed("make_compound not supported by this kernel"))`,
    /// keeping non-OCCT kernels (mocks, stubs, Manifold, Fidget, …)
    /// compiling without per-impl edits.  Mirrors the `extract_edges` /
    /// `extract_faces` default-Err pattern.
    fn make_compound(
        &mut self,
        _handles: &[GeometryHandleId],
    ) -> Result<GeometryHandle, GeometryError> {
        Err(GeometryError::OperationFailed(
            "make_compound not supported by this kernel".into(),
        ))
    }

    /// Ingest an externally-supplied [`Mesh`] and return a handle to the stored
    /// geometry.
    ///
    /// # Producer-side-only mesh ingest
    ///
    /// This method is the **structural enforcement** of "producer-side-only"
    /// mesh ingest: kernels whose geometry model is _not_ based on triangle
    /// meshes (Fidget's implicit SDF representations, OpenVDB's voxel grids,
    /// OCCT's B-rep topology, mocks, stubs) inherit this default unchanged, and
    /// the `Err(OperationFailed)` return is the observable contract for that
    /// absence.  The pattern is exactly analogous to [`attribute_hook`]'s
    /// `None` default (geometry.rs ~line 1735): the absence of an override IS
    /// the "not supported" contract — no per-kernel opt-out code is needed.
    ///
    /// `ManifoldKernel` is the only current override; it accepts closed
    /// orientable triangle meshes and stores them as `Manifold` values (see
    /// `crates/reify-kernel-manifold/src/kernel.rs`).
    ///
    /// # Mesh contract (INV-GEO-1)
    ///
    /// An accepting override should require `_mesh` to satisfy every
    /// producer obligation checked by [`Mesh::validate`]: finite
    /// coordinates, in-bounds indices, non-degenerate triangles, and — on
    /// the mesh's **position-welded quotient topology** — closed and
    /// consistently wound. Closed and consistently-wound are checked on the
    /// WELDED quotient, not the raw index buffer, so per-face-block input
    /// (each corner emitted once per incident face — e.g. OCCT's
    /// `tessellate_shape` output, `occt_wrapper.cpp:5847`) is legal and
    /// unwelded-by-design. Raw-index welledness is a [`Mesh::weldedness`]
    /// ([`WeldednessReport`]) CONSUMER CAPABILITY — reported, not gated — so
    /// an override may reject an invalid mesh (bridging the
    /// `Err(MeshContractViolation)` from `validate` into
    /// `Err(GeometryError::MeshContractViolation)` via
    /// [`MeshContractViolation::into_geometry_error`]) but must not reject
    /// solely for being unwelded. A [`ValidatedMesh`] is the proof-carrying
    /// witness that these obligations held.
    ///
    /// # Object safety
    ///
    /// The trait remains object-safe — `Self` appears only in the `&mut self`
    /// receiver.  The `type_name::<Self>()` call lives in the method *body*;
    /// object safety is determined by the *signature* alone, so
    /// `Box<dyn GeometryKernel>` upcasts (e.g. `register.rs:58`,
    /// `kernel.rs:353`) keep compiling.  When invoked through a trait object,
    /// `Self = dyn GeometryKernel` and `type_name` yields `"dyn GeometryKernel"`
    /// (acceptable for the not-supported path); when called on a concrete kernel
    /// directly, `type_name` yields the concrete kernel's fully-qualified name.
    ///
    /// # This is intentionally additive
    ///
    /// Following the established pattern at
    /// [`GeometryKernel::execute_with_history`] (default
    /// `AttributeHistory::None`) and [`GeometryKernel::attribute_hook`] (default
    /// `None`), this default allows all existing kernels to continue compiling
    /// without per-impl changes.
    fn ingest_mesh(&mut self, _mesh: &Mesh) -> Result<GeometryHandle, GeometryError> {
        Err(GeometryError::OperationFailed(format!(
            "{} does not accept Mesh inputs",
            std::any::type_name::<Self>()
        )))
    }

    /// Ingest a [`Mesh`] at a caller-requested spatial resolution
    /// (task 6560 — the v0.4-shells `BRep→Voxel` resolution seam).
    ///
    /// # Contract
    ///
    /// Semantically identical to [`Self::ingest_mesh`] except that the kernel
    /// is told what resolution the caller needs. A kernel whose native
    /// representation has no notion of spatial resolution (OCCT's B-reps,
    /// Manifold's meshes, Fidget's implicit SDFs, mocks, stubs) has nothing
    /// to honour, so the **default body ignores `resolution` and delegates to
    /// [`Self::ingest_mesh`]**.
    ///
    /// That delegation — rather than the `Err(OperationFailed)` default used
    /// by [`Self::ingest_mesh`] itself — is deliberate and is the reason this
    /// method could be added without touching a single other kernel, stub or
    /// mock in the workspace: a resolution request is *advisory*, so a kernel
    /// that cannot act on one must degrade to plain ingest, not to failure.
    /// Contrast [`Self::register_mesh_handle`], which delegates for the same
    /// structural reason.
    ///
    /// `OpenVdbKernel` is the only current KERNEL-level override: it maps
    /// `resolution` through `MeshToVoxelOptions::for_resolution` to a voxel
    /// size and narrow-band width before calling its `meshToVolume`
    /// primitive, and rejects a request that is non-finite, non-positive,
    /// coarser than the body's thinnest bounding-box extent, or beyond its
    /// dense-grid budget (`Err(GeometryError::OperationFailed(_))`, with the
    /// offending value named in the message).
    /// `reify_geometry::SingleKernelHolder` additionally overrides it as a
    /// pure delegating pass-through — it honours no request itself, but must
    /// forward one rather than inherit the default, which would route through
    /// its own `ingest_mesh` override and drop `resolution` silently.
    ///
    /// # Object safety
    ///
    /// `Self` appears only in the `&mut self` receiver, so the trait stays
    /// object-safe and `Box<dyn GeometryKernel>` call sites keep compiling.
    fn ingest_mesh_at_resolution(
        &mut self,
        mesh: &Mesh,
        resolution: VoxelResolution,
    ) -> Result<GeometryHandle, GeometryError> {
        let _ = resolution;
        self.ingest_mesh(mesh)
    }

    /// Register a [`Mesh`] directly as an honestly-Mesh-repr handle, WITHOUT
    /// re-deriving or otherwise transforming it (task 5033, PRD
    /// `voxel-to-mesh-surfacing.md` §10 OQ-1 option (a)).
    ///
    /// # Why this differs from `ingest_mesh`
    ///
    /// [`Self::ingest_mesh`]'s contract is kernel-specific and may legitimately
    /// transform its input (e.g. `OpenVdbKernel::ingest_mesh` voxelizes: Mesh→
    /// Voxel). That transformation is correct when `mesh` is a genuine INPUT
    /// being adapted to the kernel's native representation. It is WRONG when
    /// `mesh` is itself the exact output a Voxel→Mesh conversion stage just
    /// produced FOR a `GeometryOp::Surface` terminal anchor on that SAME
    /// kernel — voxelizing it back would be lossy and pointless. The
    /// conversion executor (`reify-eval::engine_build`) calls this method
    /// instead of `ingest_mesh` for exactly that one case.
    ///
    /// The **default** implementation delegates to [`Self::ingest_mesh`], so
    /// every kernel whose `ingest_mesh` already stores a mesh without lossy
    /// transformation (Manifold: genuine Mesh→Mesh) or correctly rejects mesh
    /// input (the trait default: `Err(OperationFailed)`) needs no override.
    /// `OpenVdbKernel` is the only current override — it stores `mesh`
    /// verbatim in a side-table disjoint from its voxel-grid handles.
    fn register_mesh_handle(&mut self, mesh: &Mesh) -> Result<GeometryHandle, GeometryError> {
        self.ingest_mesh(mesh)
    }

    /// Optional best-effort `TopologyAttribute` propagation hook for non-OCCT
    /// kernels with native parent→child correspondence (e.g. Manifold's
    /// `MeshGL` merge vectors + per-triangle `faceID` / `originalID`).
    ///
    /// Returns `None` by default — kernels without a native attribute-tracking
    /// channel (Fidget's SDF reps, OpenVDB's voxel reps, mocks, stubs) inherit
    /// this default and selectors over their reps fall through to computed
    /// selectors via [`KernelAttributeOutcome::FellThrough`] in the engine-side
    /// dispatcher (`reify-eval::propagate_via_kernel_attribute_hook`).
    ///
    /// Per `docs/prds/v0_2/persistent-naming-v2.md` line 70, this default is
    /// the **structural enforcement** of "Fidget/OpenVDB don't implement the
    /// trait — selectors fall through to computed selectors": no per-kernel
    /// opt-out code is needed in fidget/openvdb because the absence of an
    /// override IS the fall-through contract.
    ///
    /// Manifold's adapter (`reify-kernel-manifold`) overrides this to return
    /// `Some(self)`, providing the first concrete impl of
    /// [`KernelAttributeHook`].
    ///
    /// This is intentionally additive (rather than required), following the
    /// established pattern at [`GeometryKernel::execute_with_history`]
    /// (default `AttributeHistory::None`).
    fn attribute_hook(&self) -> Option<&dyn KernelAttributeHook> {
        None
    }

    /// Returns the sampled max facet-chord deviation (SI metres) of `mesh` from
    /// the exact representation of `handle`, or `None` for kernels without an
    /// exact surface to project onto (non-OCCT kernels: mocks, stubs, Fidget,
    /// OpenVDB, Manifold).
    ///
    /// The metric samples 4 interior points per triangle (centroid + 3 edge
    /// midpoints) and projects each onto the exact BRep via
    /// `BRepExtrema_DistShapeShape`, returning the global maximum distance.
    /// Mesh vertices lie on the surface by construction and are excluded; only
    /// interior samples reveal chord error.
    ///
    /// # Sampled lower bound — implication for γ (`RepresentationWithin`)
    ///
    /// With 4 samples per triangle the returned value is a **sampled lower
    /// bound** on the true Hausdorff / chord deviation.  A mesh that actually
    /// exceeds a tolerance can still pass if all 4 per-facet sample points
    /// happen to land close to the surface.  Task γ consumers of this value
    /// should document this limitation at the assertion site and, if tighter
    /// guarantees are required, request denser sampling (deferred).
    ///
    /// This is the B3 honest-absence default: non-OCCT kernels inherit `None`
    /// with zero per-impl edits, mirroring the established
    /// `extract_edges`/`make_compound`/`ingest_mesh` default-absent pattern.
    /// The absence of an override IS the "not supported" contract.
    ///
    /// `&self` (read-only): only a projection query is needed, no shape mutation.
    fn measure_mesh_deviation(
        &self,
        _handle: GeometryHandleId,
        _mesh: &Mesh,
    ) -> Option<f64> {
        None
    }

    /// Project a realized handle back to its volumetric tetrahedral mesh
    /// ([`VolumeMesh`]).
    ///
    /// This is the realization-read accessor for the `ReprKind::VolumeMesh`
    /// projection arm (realization-read task γ): given a handle that names an
    /// already-realized volume mesh, return its `VolumeMesh` payload. The
    /// receiver is `&self` (read-only) — like [`Self::tessellate`], this is a
    /// pure read-back, not a mutation.
    ///
    /// # Absence-of-override IS the not-supported contract
    ///
    /// The default implementation returns
    /// `Err(QueryError::QueryFailed("volume_mesh projection not supported by this kernel"))`,
    /// so kernels that do not produce volume meshes (mocks, stubs, OCCT's
    /// B-rep topology, Fidget's SDF reps, OpenVDB's voxel reps, Manifold)
    /// inherit it unchanged and the `Err` return is the observable contract
    /// for that absence. The projection site degrades such kernels to
    /// `content = None` plus a `Severity::Warning` diagnostic (never panic),
    /// preserving the honest-degradation invariant. This mirrors the
    /// established [`Self::extract_edges`] / [`Self::ingest_mesh`] default-Err
    /// pattern.
    ///
    /// The real `GmshKernel` (`reify-kernel-gmsh`) is the only current
    /// override: it is store-backed (a handle→`VolumeMesh` map populated via
    /// `store_volume_mesh`), so `volume_mesh(handle)` returns the stored clone
    /// or `Err(QueryError::InvalidHandle(handle))` for an unknown handle.
    fn volume_mesh(&self, _handle: GeometryHandleId) -> Result<VolumeMesh, QueryError> {
        Err(QueryError::QueryFailed(
            "volume_mesh projection not supported by this kernel".into(),
        ))
    }

    /// Mesh a closed surface [`Mesh`] into a volumetric tetrahedral
    /// [`VolumeMesh`] **value** (task 4743 — VolumeMesh realization α, the
    /// PRODUCTION counterpart of the [`Self::volume_mesh`] read-back accessor).
    ///
    /// `surface` must be a closed, outward-winding triangle boundary mesh.
    /// `element_order` selects P1 (4-node) or P2 (10-node) tets. The returned
    /// `VolumeMesh` is a pure value — storage + handle minting is the separate
    /// [`Self::store_volume_mesh`] step, mirroring the engine's
    /// `dispatch_volume_mesh` tet-path contract (a `FnOnce() -> Result<VolumeMesh>`
    /// producer) and the real gmsh adapter's inherent
    /// `mesh_to_volume` / `store_volume_mesh` split.
    ///
    /// # Why a trait method (not a downcast)
    ///
    /// The engine's `execute_realization_ops` call edge holds `&mut dyn
    /// GeometryKernel` and reify-eval has no gmsh dependency (and the trait has
    /// no `as_any`), so gmsh's inherent `mesh_to_volume` is unreachable through
    /// the trait object. Exposing production through additive trait methods is
    /// the only seam.
    ///
    /// # Absence-of-override IS the not-supported contract
    ///
    /// The default returns `Err(GeometryError::OperationFailed(_))`, so every
    /// kernel that does not produce volume meshes (mocks, stubs, OCCT, Fidget,
    /// OpenVDB, Manifold) inherits it unchanged and the call edge degrades
    /// honestly (a `Severity::Warning` diagnostic + BRep/Mesh fallback, never a
    /// panic). The real `GmshKernel` is the only current override. This mirrors
    /// the established [`Self::ingest_mesh`] / [`Self::volume_mesh`] additive
    /// default-Err pattern. `&self` (gmsh uses interior `Mutex`).
    fn mesh_surface_to_volume(
        &self,
        _surface: &Mesh,
        _element_order: ElementOrderTag,
    ) -> Result<VolumeMesh, GeometryError> {
        Err(GeometryError::OperationFailed(format!(
            "{} does not produce volume meshes",
            std::any::type_name::<Self>()
        )))
    }

    /// Mesh a closed surface [`Mesh`] into a volumetric tetrahedral
    /// [`VolumeMesh`] **with per-node B-rep attribution** (task 4092 — the
    /// FEA face-selector boundary-condition counterpart of
    /// [`Self::mesh_surface_to_volume`]).
    ///
    /// `surface` is a closed, outward-winding triangle boundary mesh and
    /// `element_order` selects P1/P2 tets exactly as in the plain producer.
    /// `face_anchors` pairs each source-body face [`GeometryHandleId`] with the
    /// face centroid `[x, y, z]`; the attribution-aware producer nearest-matches
    /// each boundary node to the closest anchor within `match_tolerance` and
    /// records the owning face on the returned [`VolumeMesh::boundary`]. The
    /// realization edge builds `face_anchors` from `extract_faces` +
    /// `GeometryQuery::Centroid` on the SOURCE kernel.
    ///
    /// # Why raw `(GeometryHandleId, [f64; 3])` anchors (not a gmsh type)
    ///
    /// reify-kernel-gmsh is a DEV-dependency of reify-eval (production
    /// reify-eval is gmsh-build-free), so the engine realization edge can reach
    /// the gmsh kernel ONLY through this runtime-registered trait object — it
    /// cannot name gmsh's `EntityAttribution`. The trait lives in reify-ir, so
    /// the signature names only reify-ir types; the gmsh override builds its
    /// `EntityAttribution` internally and wraps the existing attribution
    /// producer.
    ///
    /// # Absence-of-override IS the not-supported contract
    ///
    /// The default returns `Err(GeometryError::OperationFailed(_))`, so every
    /// kernel that does not produce attributed volume meshes inherits it
    /// unchanged and the realization edge degrades honestly to the plain
    /// [`Self::mesh_surface_to_volume`] path (boundary `None`, a
    /// `Severity::Warning` diagnostic, never a panic). The real `GmshKernel`
    /// (gated `has_gmsh` + `mesh-morph`) is the only current override. This
    /// mirrors the established [`Self::mesh_surface_to_volume`] /
    /// [`Self::store_volume_mesh`] additive default-Err pattern. `&self` (gmsh
    /// uses interior `Mutex`).
    fn mesh_surface_to_volume_attributed(
        &self,
        _surface: &Mesh,
        _element_order: ElementOrderTag,
        _face_anchors: &[(GeometryHandleId, [f64; 3])],
        _match_tolerance: f64,
    ) -> Result<VolumeMesh, GeometryError> {
        Err(GeometryError::OperationFailed(format!(
            "{} does not produce attributed volume meshes",
            std::any::type_name::<Self>()
        )))
    }

    /// Store a produced [`VolumeMesh`] and return the [`GeometryHandleId`] under
    /// which [`Self::volume_mesh`] reads it back (task 4743 — VolumeMesh
    /// realization α).
    ///
    /// This is the storage half of VolumeMesh production: after
    /// [`Self::mesh_surface_to_volume`] yields a `VolumeMesh` value, the engine
    /// call edge stores it here, then threads the returned handle into the
    /// realization's terminal `KernelHandle` so the downstream realization-read
    /// projection (`produced_repr = VolumeMesh`, `produced_kernel = Gmsh`,
    /// `realization_handles[node] = handle`) resolves back to this kernel's
    /// `volume_mesh(handle)`.
    ///
    /// # Absence-of-override IS the not-supported contract
    ///
    /// The default returns `Err(GeometryError::OperationFailed(_))` (same
    /// honest-absence contract as [`Self::mesh_surface_to_volume`]). The real
    /// `GmshKernel` override delegates to its inherent store-backed
    /// `store_volume_mesh` (interior `Mutex<HashMap>`), so the receiver is
    /// `&self` — no exclusive borrow churn at the call site.
    fn store_volume_mesh(&self, _vm: VolumeMesh) -> Result<GeometryHandleId, GeometryError> {
        Err(GeometryError::OperationFailed(format!(
            "{} does not store volume meshes",
            std::any::type_name::<Self>()
        )))
    }

    /// Project `point` onto the closest location of the B-rep sub-shape named by
    /// `handle` (face/edge), returning the projected `[x, y, z]` (task 4744 —
    /// mesh-morph β).
    ///
    /// # Absence-of-override IS the not-supported contract
    ///
    /// The default returns `Err(QueryError::QueryFailed(_))` — the same
    /// honest-absence contract as the VolumeMesh-production methods above. The
    /// real `OcctKernel` override delegates to its inherent
    /// `closest_point_on_shape(handle, px, py, pz)` (BRepExtrema). This trait
    /// method is the engine-nameable projection capability that lets
    /// `reify-mesh-morph` project boundary nodes onto the morphed BRep through
    /// `&dyn GeometryKernel` WITHOUT naming `OcctKernel` (the cycle-free seam):
    /// `reify-eval` normal-deps `reify-kernel-occt` but `reify-mesh-morph`
    /// cannot, and the inherent methods are not reachable through the trait
    /// object — so they must be lifted here. The signature names only reify-ir
    /// types (`GeometryHandleId`, `[f64; 3]`) so the call is reachable across the
    /// dev-dep boundary. The message text is informational, not contractual.
    fn closest_point_on_shape(
        &self,
        _handle: GeometryHandleId,
        _point: [f64; 3],
    ) -> Result<[f64; 3], QueryError> {
        Err(QueryError::QueryFailed(format!(
            "{} does not support closest-point projection",
            std::any::type_name::<Self>()
        )))
    }

    /// Read the geometric position of the B-rep vertex named by `handle`
    /// (direct accessor; not a closest-point query), returning `[x, y, z]`
    /// (task 4744 — mesh-morph β).
    ///
    /// Same honest-absence default contract as
    /// [`Self::closest_point_on_shape`]; the `OcctKernel` override delegates to
    /// its inherent `vertex_point(handle)` (`BRep_Tool::Pnt`). Consumed by the
    /// morph boundary-node projector (`vertex_position`) through
    /// `&dyn GeometryKernel`.
    fn vertex_point(&self, _handle: GeometryHandleId) -> Result<[f64; 3], QueryError> {
        Err(QueryError::QueryFailed(format!(
            "{} does not support vertex-position queries",
            std::any::type_name::<Self>()
        )))
    }

    /// Surface a registered Voxel handle into a triangle-soup [`Mesh`] via
    /// marching cubes, threading the caller-supplied `iso_level` / `adaptive`
    /// options through to the kernel's marching-cubes primitive (task γ /
    /// 5001 — the `(Voxel, Mesh)` conversion-executor arm).
    ///
    /// # Why bare `(iso_level, adaptive)` args (not a shared options type)
    ///
    /// `reify-kernel-openvdb` depends on `reify-eval` (which depends on
    /// `reify-ir`), so naming `MarchingCubesOptions` here would be a reverse
    /// dependency (a cycle). Bare `f64`/`bool` args keep the options
    /// crossing the trait without the type; the real `OpenVdbKernel`
    /// override reconstructs `MarchingCubesOptions { iso_level, adaptive }`
    /// internally and forwards to its inherent
    /// `realize_mesh_from_voxel_with_options`.
    ///
    /// # Absence-of-override IS the not-supported contract
    ///
    /// The default returns `Err(GeometryError::OperationFailed(_))`, so every
    /// kernel that does not surface voxel grids (mocks, stubs, OCCT, Fidget,
    /// Manifold, Gmsh) inherits it unchanged and the conversion executor
    /// degrades honestly (a diagnostic, never a panic). The real
    /// `OpenVdbKernel` is the only current override. Mirrors the established
    /// [`Self::mesh_surface_to_volume`] / [`Self::store_volume_mesh`]
    /// additive default-Err pattern. `&self` (mirrors [`Self::tessellate`]).
    fn realize_mesh_from_voxel(
        &self,
        _handle: GeometryHandleId,
        _iso_level: f64,
        _adaptive: bool,
    ) -> Result<Mesh, GeometryError> {
        Err(GeometryError::OperationFailed(format!(
            "{} does not support voxel surfacing (marching cubes)",
            std::any::type_name::<Self>()
        )))
    }

    /// Content-hash the marching-cubes options `(iso_level, adaptive)` for
    /// use as an intermediate `RealizationCache` key (task γ / 5001).
    ///
    /// # Single source of truth
    ///
    /// The real `OpenVdbKernel` override returns
    /// `MarchingCubesOptions { iso_level, adaptive }.content_hash()` —
    /// re-deriving the hash here (or in `reify-eval`) would duplicate the
    /// ESC-3433-117 domain-tag wire format and risk silent drift from the
    /// authoritative producer. See [`Self::realize_mesh_from_voxel`] for why
    /// the options cross the trait as bare fields rather than a named type.
    ///
    /// # Default
    ///
    /// Returns `ContentHash(0)` — the `NO_OPTIONS` sentinel
    /// (`reify-eval::realization_cache::NO_OPTIONS`) — for every kernel that
    /// does not override [`Self::realize_mesh_from_voxel`], since a
    /// non-surfacing kernel never produces a Voxel→Mesh cache entry that
    /// needs a distinguishing options key.
    fn surface_options_content_hash(&self, _iso_level: f64, _adaptive: bool) -> ContentHash {
        ContentHash(0)
    }
}

/// Debug-build invariant check for kernel implementors that override
/// [`GeometryKernel::query_many`]. Asserts the kernel's reply has one
/// element per input query so a buggy actor-channel or FFI path is caught
/// in tests rather than silently truncating consumer results via `zip`'s
/// shorter-of-two behaviour. In release builds this is a no-op
/// (`debug_assert_eq!`).
///
/// Generic in both `Q` and `R` because only the slice lengths are read —
/// overriders may call this without an explicit turbofish, and the helper
/// remains valid if `query_many` ever returns a different element type.
pub fn debug_assert_query_many_invariant<Q, R>(queries: &[Q], reply: &[R]) {
    debug_assert_eq!(
        reply.len(),
        queries.len(),
        "query_many length invariant: kernel returned {} values for {} queries",
        reply.len(),
        queries.len()
    );
}

// ----------------------------------------------------------------------
// v0.2 persistent-naming-v2 (task 2590)
//
// Attribute-based topology naming primitives. Per-op auto-population lands
// across tasks 5-8; task 2 (#2570) wires selector lookup. See
// `docs/prds/v0_2/persistent-naming-v2.md` lines 46-87 for the design
// reference.
// ----------------------------------------------------------------------

/// Structured feature identifier for v0.2 persistent naming.
///
/// A `FeatureId` is either a *realization root* (a [`RealizationNodeId`], the
/// geometry output of an entity feature) or a *derived* feature built on top of
/// another `FeatureId` by a closed, append-only set of derivation kinds. The
/// recursion bottoms out at `Realization`; [`entity()`](FeatureId::entity) and
/// [`index()`](FeatureId::index) walk to that root. `Box` breaks the otherwise
/// infinite size of the recursive variant.
///
/// Replaces the former stringly-typed `FeatureId(String)` (task 4806 / P1 α,
/// PRD `docs/prds/naming-convergence/P1-structured-featureid-feature-value.md`).
/// `PartialEq`/`Eq`/`Hash` are `#[derive]`d — structural, recursing through the
/// `Box` — so identity is NEVER computed via the `Display` string.
///
/// [`RealizationNodeId`]: reify_core::identity::RealizationNodeId
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FeatureId {
    /// A realization root: the geometry output of an entity feature.
    Realization(reify_core::identity::RealizationNodeId),
    /// A feature derived from `base` by `kind` (e.g. a mid-surface).
    Derived {
        base: Box<FeatureId>,
        kind: DerivedKind,
    },
}

/// Closed, append-only set of [`FeatureId`] derivation kinds.
///
/// Intentionally has no `Other(String)` escape hatch — adding a derived kind is
/// a deliberate, compile-checked extension (mirroring the [`Role`] enum's
/// no-wildcard discipline). Today the only kind is `MidSurface`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DerivedKind {
    /// The mid-surface derived from a shell-extract parent.
    MidSurface,
}

impl FeatureId {
    /// Construct a realization-root `FeatureId` for `entity`'s realization `index`.
    ///
    /// Replaces the former stringly-typed `FeatureId::new(String)` constructor.
    pub fn realization(entity: impl Into<String>, index: u32) -> FeatureId {
        FeatureId::Realization(reify_core::identity::RealizationNodeId::new(entity, index))
    }

    /// The entity name of the realization root this feature derives from.
    ///
    /// Walks through any `Derived` wrappers to the `Realization` root.
    pub fn entity(&self) -> &str {
        match self {
            FeatureId::Realization(node) => &node.entity,
            FeatureId::Derived { base, .. } => base.entity(),
        }
    }

    /// The realization index of the realization root this feature derives from.
    ///
    /// Walks through any `Derived` wrappers to the `Realization` root.
    pub fn index(&self) -> u32 {
        match self {
            FeatureId::Realization(node) => node.index,
            FeatureId::Derived { base, .. } => base.index(),
        }
    }

    /// Derive the `FeatureId` for the mid-surface of `parent`.
    ///
    /// Wraps `parent` in `Derived { kind: MidSurface }`; the [`fmt::Display`]
    /// output is `<parent>/mid_surface`. Composition is well-defined: nesting
    /// yields a doubly-`Derived` value displaying as
    /// `<parent>/mid_surface/mid_surface`.
    ///
    /// Implements the derived-geometry naming sub-vocabulary from PRD
    /// `docs/prds/v0_4/structural-analysis-shells.md` line 81 (T20), built on
    /// top of the realization-based feature identity established by PRD
    /// `docs/prds/v0_2/persistent-naming-v2.md` line 33.
    pub fn derived_mid_surface(parent: &FeatureId) -> FeatureId {
        FeatureId::Derived {
            base: Box::new(parent.clone()),
            kind: DerivedKind::MidSurface,
        }
    }

    /// Stable byte encoding of this feature id for content-hashing.
    ///
    /// Byte 0 is an explicit per-variant discriminant: `Realization` appends a
    /// `u32`-LE length prefix + the entity bytes + the index `u32`-LE; `Derived`
    /// appends a `DerivedKind` tag byte then recurses through `base` (hence a
    /// variable-length `Vec<u8>`, unlike [`Role::content_hash_bytes`]'s fixed
    /// `[u8; 4]`). This is a deliberate replacement for a
    /// `format!("{self:?}")`/`Display`-derived hash input: neither the `Debug`
    /// string nor the `Display` grammar is a hashing contract, so a future
    /// rename (or a Display-grammar change) would silently change the hash and
    /// invalidate every cached selector resolution. The length prefix keeps the
    /// encoding unambiguous (e.g. entity `"Fo"` + index can never collide with a
    /// different entity/index split). Both matches are intentionally
    /// wildcard-free, so adding a `FeatureId` variant or a `DerivedKind` is a
    /// compile error here until a fresh discriminant is assigned.
    ///
    /// INVARIANT: never renumber an existing discriminant — only append new
    /// ones. The numbers below are a frozen serialization contract, not an
    /// enum-layout detail.
    //
    // `pub(crate)` + allow(dead_code): in this task (P1 α, #4806) the only caller
    // is the golden unit test; the production consumer is the `Value::content_hash`
    // path introduced in P1 γ (`Value::Feature`), which lives in this same crate.
    // See docs/prds/naming-convergence/P1-structured-featureid-feature-value.md.
    #[allow(dead_code)]
    pub(crate) fn content_hash_bytes(&self) -> Vec<u8> {
        fn derived_kind_tag(kind: DerivedKind) -> u8 {
            match kind {
                DerivedKind::MidSurface => 0x00,
            }
        }
        match self {
            FeatureId::Realization(node) => {
                let entity = node.entity.as_bytes();
                let mut bytes = Vec::with_capacity(1 + 4 + entity.len() + 4);
                bytes.push(0x00);
                bytes.extend_from_slice(&(entity.len() as u32).to_le_bytes());
                bytes.extend_from_slice(entity);
                bytes.extend_from_slice(&node.index.to_le_bytes());
                bytes
            }
            FeatureId::Derived { base, kind } => {
                let mut bytes = vec![0x01, derived_kind_tag(*kind)];
                bytes.extend_from_slice(&base.content_hash_bytes());
                bytes
            }
        }
    }
}

impl fmt::Display for FeatureId {
    /// Pinned OWNED grammar: the `Realization` root reuses
    /// [`RealizationNodeId`](reify_core::identity::RealizationNodeId)'s Display
    /// (`"<entity>#realization[<index>]"`) and each `Derived` step appends its
    /// per-kind suffix (`"/mid_surface"`). The `FromStr` round-trip test pins
    /// this grammar; changing it requires a codec `FORMAT_VERSION` bump.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeatureId::Realization(node) => write!(f, "{node}"),
            FeatureId::Derived { base, kind } => match kind {
                DerivedKind::MidSurface => write!(f, "{base}/mid_surface"),
            },
        }
    }
}

impl From<&reify_core::identity::RealizationNodeId> for FeatureId {
    /// Lossless: the realization node becomes the `Realization` root.
    fn from(id: &reify_core::identity::RealizationNodeId) -> Self {
        FeatureId::Realization(id.clone())
    }
}

/// Error returned by [`FeatureId`]'s [`FromStr`](std::str::FromStr) /
/// [`TryFrom<&str>`] impls when the input does not match the pinned
/// [`fmt::Display`](FeatureId) grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureIdParseError {
    /// The input was empty.
    Empty,
    /// The realization root did not match `"<entity>#realization[<index>]"`.
    BadRealization,
    /// A `"/<step>"` suffix named a derivation kind that is not recognized.
    UnknownDerivedKind,
    /// A derived step had no base feature to derive from (e.g. a bare
    /// `"/mid_surface"` with an empty prefix).
    Trailing,
}

impl fmt::Display for FeatureIdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeatureIdParseError::Empty => write!(f, "feature id must not be empty"),
            FeatureIdParseError::BadRealization => {
                write!(f, "feature id root must be '<entity>#realization[<index>]'")
            }
            FeatureIdParseError::UnknownDerivedKind => {
                write!(f, "feature id has an unrecognized derived step")
            }
            FeatureIdParseError::Trailing => {
                write!(f, "feature id derived step has no base feature")
            }
        }
    }
}

impl std::error::Error for FeatureIdParseError {}

impl std::str::FromStr for FeatureId {
    type Err = FeatureIdParseError;

    /// Parse the pinned [`fmt::Display`](FeatureId) grammar back into a
    /// structured `FeatureId`. Right-peels a trailing `"/mid_surface"` step
    /// (wrapping the parsed prefix in `Derived { kind: MidSurface }`) and
    /// otherwise parses the residual root via [`RealizationNodeId`]'s `FromStr`.
    /// This is the exact inverse of `Display` (round-trip pinned by test).
    ///
    /// [`RealizationNodeId`]: reify_core::identity::RealizationNodeId
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(FeatureIdParseError::Empty);
        }
        if let Some(prefix) = s.strip_suffix("/mid_surface") {
            if prefix.is_empty() {
                return Err(FeatureIdParseError::Trailing);
            }
            let base = prefix.parse::<FeatureId>()?;
            return Ok(FeatureId::Derived {
                base: Box::new(base),
                kind: DerivedKind::MidSurface,
            });
        }
        // Base case: a bare realization root. A residual '/' here means an
        // unrecognized derived step (a realization entity never contains '/').
        if s.contains('/') {
            return Err(FeatureIdParseError::UnknownDerivedKind);
        }
        let node = s
            .parse::<reify_core::identity::RealizationNodeId>()
            .map_err(|_| FeatureIdParseError::BadRealization)?;
        Ok(FeatureId::Realization(node))
    }
}

impl TryFrom<&str> for FeatureId {
    type Error = FeatureIdParseError;

    /// Delegates to [`FromStr`](std::str::FromStr).
    fn try_from(s: &str) -> Result<Self, Self::Error> {
        s.parse()
    }
}

/// Per-axis sign discriminator for box-primitive corner vertices.
///
/// `Pos` selects the positive face along an axis, `Neg` the negative face.
/// Used for all three axes in `Role::CornerVertex { x, y, z }` to uniquely
/// name each of a box's 8 corners as a sign triple.
/// PRD `docs/prds/v0_3/mesh-morphing-phase-2.md` §3.1 (task α).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AxisSign {
    Pos,
    Neg,
}

/// Cap orientation for the `Role::Cap` variant.
///
/// Two semantic flavours of cap exist:
///   - `Top` / `Bottom`: gravitational orientation, used by extrude
///     (where `Top` is the swept-end face / `LastShape()` and `Bottom`
///     is the profile-as-placed / `FirstShape()`).
///   - `Start` / `End`: parametric sequence along a sweep parameter,
///     used by revolve (where `Start` is the profile at angle 0 /
///     `FirstShape()` and `End` is the profile at the angle endpoint /
///     `LastShape()`). For full-2π revolutions both caps collapse and
///     no `Cap` entries are emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CapKind {
    Top,
    Bottom,
    Start,
    End,
}

/// One entry in a topology entity's mod-history postfix.
///
/// Recorded each time a feature splits a parent topology entity into
/// children — `splitting_feature_id` is the FeatureId whose op caused
/// the split, and `split_index` distinguishes the resulting children
/// (PRD lines 60, 64).
///
/// Populated by `reify_eval::propagate_attributes_via_brepalgoapi_history`
/// when a parent topology entity is split into multiple result sub-shapes
/// (count > 1 across same-kind Modified ∪ Generated). Tasks 5/7/8 add
/// per-op coverage for sweeps/local-features/booleans.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModEntry {
    pub splitting_feature_id: FeatureId,
    pub split_index: u32,
}

/// Role of a topology entity within its originating feature.
///
/// The minimal initial set per PRD line 56. Tasks 5-8 (sweeps, primitives,
/// local features, booleans) will add per-op variants here as a closed
/// extension — there is intentionally no `Other(String)` escape hatch so
/// that selector-resolution exhaustive matching remains auditable.
///
/// Per-op vocabulary:
///   - **Extrude** (`GeometryOp::Extrude`): `Cap(Top)` / `Cap(Bottom)` for
///     end faces, `Side` for lateral faces, `NewEdge` for cap-to-side edges.
///   - **Revolve** (`GeometryOp::Revolve`): `Cap(Start)` / `Cap(End)` for
///     profile faces of partial revolutions (omitted for full-2π),
///     `RevolvedFace` for lateral revolved faces, `AxisFace` reserved for
///     faces that touch the revolve axis (declared but not yet detected
///     by `populate_revolve_attributes`; see task 5a design decisions).
///   - **Sweep** (`GeometryOp::Sweep`): `Cap(Start)` / `Cap(End)` for
///     profile-as-placed and swept-end caps (single profile follows a
///     spine; parametric sequence along the spine), `SweptFace` for
///     lateral faces generated by sweeping a profile edge along the
///     spine (sweep convention; distinct from `Side` and `RevolvedFace`
///     so selectors can match per-op).
///   - **Loft** (`GeometryOp::Loft`): `Cap(Start)` / `Cap(End)` for the
///     first / last profile-section caps under `is_solid=true` (closed
///     ends of the multi-section solid), `LoftedFace` for lateral faces
///     generated between consecutive section profiles (loft convention;
///     distinct from `Side`, `RevolvedFace`, and `SweptFace` so selectors
///     can match per-op).
///   - **Mid-surface (derived geometry)**: `MidSurfaceFace` for per-region
///     mid-surface patches (`local_index = region.label`), `MidSurfaceEdge`
///     for inter-region adjacency curves (`local_index` = canonical sort
///     position of the `(min, max)` region pair). Emitted by
///     `reify_shell_extract::populate_mid_surface_attributes`; PRD
///     `docs/prds/v0_4/structural-analysis-shells.md` line 81 (T20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// A cap face (`top`/`bottom` for extrude, `start`/`end` for revolve)
    /// of the feature.
    Cap(CapKind),
    /// A lateral side face of the feature (extrude convention).
    Side,
    /// An edge created by the feature's construction (e.g. cap-to-side
    /// boundary edges of an extrude).
    NewEdge,
    /// A revolved lateral face — a face generated by sweeping a profile
    /// edge around the revolve axis (revolve convention; distinct from
    /// `Side` so selectors can match per-op).
    RevolvedFace,
    /// A face that touches the revolve axis (e.g. zero-area axis-coincident
    /// face, or a face whose surface contains the axis). Reserved for
    /// detection in a follow-up task; not currently emitted by
    /// `populate_revolve_attributes` but declared here so the variant
    /// space is stable for selector vocabulary v2 (PRD line 102).
    AxisFace,
    /// A swept lateral face — a face generated by sweeping a profile
    /// edge along the sweep spine (sweep convention; distinct from
    /// `Side` and `RevolvedFace` so selectors can match per-op).
    /// Emitted by `populate_sweep_attributes` for `GeometryOp::Sweep`
    /// (task 5b, #2619).
    SweptFace,
    /// A lofted lateral face — a face generated between consecutive
    /// profile sections of a loft (loft convention; distinct from
    /// `Side`, `RevolvedFace`, and `SweptFace` so selectors can match
    /// per-op). Emitted by `populate_loft_attributes` for
    /// `GeometryOp::Loft` (task 5b, #2619).
    LoftedFace,
    /// A mid-surface patch corresponding to one segmentation region of
    /// a body's derived mid-surface (derived-geometry naming, PRD
    /// `docs/prds/v0_4/structural-analysis-shells.md` line 81).
    /// `local_index = region.label` (BFS-discovery order from
    /// `reify_shell_extract::segmentation`). Emitted by
    /// `reify_shell_extract::populate_mid_surface_attributes`.
    MidSurfaceFace,
    /// An inter-region adjacency edge of a body's derived mid-surface.
    /// `local_index` is the canonical sort position of the `(min, max)`
    /// region pair (ascending tuple order). Emitted by
    /// `reify_shell_extract::populate_mid_surface_attributes` from PRD
    /// `docs/prds/v0_4/structural-analysis-shells.md` line 81 (T20).
    MidSurfaceEdge,
    /// A corner vertex of a box primitive — uniquely identified by the
    /// three face-signs (±X, ±Y, ±Z) that meet at it. Produces 8 distinct
    /// values per box. Emitted by per-primitive vertex seeders (task C).
    ///
    /// PRD `docs/prds/v0_3/mesh-morphing-phase-2.md` §3.1 (task α).
    CornerVertex {
        x: AxisSign,
        y: AxisSign,
        z: AxisSign,
    },
    /// A corner vertex of a swept solid where a cap face meets the lateral
    /// envelope. Emitted by per-op vertex seeders for extrude / revolve /
    /// sweep / loft (task C). `face` records which cap (top/bottom for
    /// gravitational sweeps; start/end for parametric sweeps).
    ///
    /// PRD `docs/prds/v0_3/mesh-morphing-phase-2.md` §3.1 (task α).
    CapCornerVertex { face: CapKind },
    /// A face generated by a local-feature op — fillet/chamfer blend
    /// surface; distinct so provenance selectors can match
    /// created_by/split_by per creating feature.
    LocalFeatureFace,
}

impl Role {
    /// Stable byte encoding of this role for content-hashing (task 4536
    /// amendment, reviewer suggestion 4).
    ///
    /// Byte 0 is an explicit per-variant discriminant; bytes 1..4 encode the
    /// payload (`CapKind`/`AxisSign`), 0-padded for unit variants. This is a
    /// deliberate replacement for a `format!("{self:?}")`-derived hash input:
    /// the derived `Debug` string is NOT a serialization contract, so a future
    /// rename of a `Role` variant (or one of its `CapKind`/`AxisSign` payload
    /// variants) would silently change the hash and invalidate every cached
    /// selector resolution. The `match` is intentionally wildcard-free, so
    /// adding a `Role` variant is a compile error here until a fresh
    /// discriminant is assigned.
    ///
    /// INVARIANT: never renumber an existing discriminant — only append new
    /// ones. The numbers below are a frozen serialization contract, not an
    /// enum-layout detail.
    pub(crate) fn content_hash_bytes(&self) -> [u8; 4] {
        fn cap(k: CapKind) -> u8 {
            match k {
                CapKind::Top => 1,
                CapKind::Bottom => 2,
                CapKind::Start => 3,
                CapKind::End => 4,
            }
        }
        fn sign(s: AxisSign) -> u8 {
            match s {
                AxisSign::Pos => 1,
                AxisSign::Neg => 2,
            }
        }
        match self {
            Role::Cap(k) => [0, cap(*k), 0, 0],
            Role::Side => [1, 0, 0, 0],
            Role::NewEdge => [2, 0, 0, 0],
            Role::RevolvedFace => [3, 0, 0, 0],
            Role::AxisFace => [4, 0, 0, 0],
            Role::SweptFace => [5, 0, 0, 0],
            Role::LoftedFace => [6, 0, 0, 0],
            Role::MidSurfaceFace => [7, 0, 0, 0],
            Role::MidSurfaceEdge => [8, 0, 0, 0],
            Role::CornerVertex { x, y, z } => [9, sign(*x), sign(*y), sign(*z)],
            Role::CapCornerVertex { face } => [10, cap(*face), 0, 0],
            Role::LocalFeatureFace => [11, 0, 0, 0],
        }
    }
}

/// Per-topology-entity attribute record for v0.2 persistent naming.
///
/// One of these is associated with each face/edge produced by a feature,
/// keyed by `KernelHandle` in the runtime `TopologyAttributeTable`.
///
/// Fields per PRD lines 52-61:
///   - `feature_id` — the feature that produced (or last touched) this entity.
///   - `role` — what part of the feature this entity is.
///   - `local_index` — 0-based index within `(feature_id, role)`. Tasks 5-8
///     populate this from per-op routing.
///   - `user_label` — optional user-supplied name (absorbs v0.1 `name = "..."`
///     syntax, PRD line 50). `None` is the common default.
///   - `mod_history` — lineage postfix populated on splits by task 3 (#2571).
///
/// Note: deliberately not `Hash` — `Vec<ModEntry>` would force a Hash bound
/// chain, and TopologyAttribute is never used as a HashMap key (the table
/// is keyed by KernelHandle).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopologyAttribute {
    pub feature_id: FeatureId,
    pub role: Role,
    pub local_index: u32,
    pub user_label: Option<String>,
    pub mod_history: Vec<ModEntry>,
}

impl TopologyAttribute {
    /// Returns `true` iff the parent-key fields (`feature_id`, `role`,
    /// `local_index`, `user_label`) match.
    ///
    /// The `mod_history` field is intentionally excluded — split children
    /// of the same parent share the parent-key but differ in `mod_history`;
    /// this predicate detects that clustering. Used by:
    ///   - `reify_eval::topology_attribute_resolver` to route multi-match
    ///     resolutions to `AmbiguousAfterSplit` rather than `Unresolved`
    ///     when the matched set all shares one parent.
    ///   - Future task-10 `split_by(...)` selector and task-4 local_index
    ///     reassignment diagnostic, which will reuse the same predicate.
    ///
    /// See PRD docs/prds/v0_2/persistent-naming-v2.md line 64
    /// (modification-history postfix).
    pub fn same_parent_as(&self, other: &Self) -> bool {
        self.feature_id == other.feature_id
            && self.role == other.role
            && self.local_index == other.local_index
            && self.user_label == other.user_label
    }
}

/// Kernel-agnostic descriptor key for a single result-face attribute
/// persisted by a cross-kernel `KernelAttributeHook::propagate_attributes`
/// (e.g. `ManifoldKernel`'s facet-correlation walk).
///
/// Combines two independently-motivated axes:
///   - `handle` — the whole-result `KernelHandle` (kernel + kernel-local
///     result id), task #4351's cross-kernel collision fix.
///   - `run_original_id` / `face_id` — the per-facet descriptor axis from
///     task #4262's `FacetDescriptor` (Manifold provenance coordinates:
///     which parent run a result triangle/face came from, plus its
///     per-triangle face identity).
///
/// Declared with primitive fields here rather than reusing
/// `reify_kernel_manifold::provenance::FacetDescriptor` because `reify-ir`
/// cannot depend on `reify-kernel-manifold` (the dependency direction is the
/// reverse) — kernel crates map their own descriptor types onto this one at
/// the write site (task #4637, substrate for #4263).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResultFaceDescriptor {
    /// The whole-result handle (kernel + kernel-local result id) this facet
    /// was correlated from.
    pub handle: KernelHandle,
    /// The `run_original_id` of the parent run containing this facet
    /// (matches `Manifold::original_id()` of one of the boolean's inputs).
    pub run_original_id: u32,
    /// Per-triangle/face identifier from the producing kernel (Manifold:
    /// `MeshGL64::face_id()`).
    pub face_id: u64,
}

/// Runtime table mapping kernel-scoped geometry handles to `TopologyAttribute`s.
///
/// Keyed by the full `KernelHandle` (kernel + kernel-local id) rather than a
/// bare `GeometryHandleId` — `GeometryHandleId` is unique only WITHIN a
/// kernel (each kernel mints ids from 1), so in any cross-kernel build two
/// different kernels' handles can share the same numeric id. Keying by
/// `KernelHandle` keeps those entries independently addressable instead of
/// colliding onto one slot (task #4351).
///
/// Tasks 5-8 wire per-op auto-population; task 2 (#2570) wires
/// selector lookup against this table.
// `Clone` (task 4744 β step-20): the morph-source side-table snapshots the
// live attribute table into an owned `OwnedBRepSnapshot` BEFORE a rebuild wipes
// it, so `morph_eligible` Stage-B can run against the OLD BRep on the next tick.
// The single `HashMap<KernelHandle, TopologyAttribute>` field is `Clone`
// (both key and value derive it), so this is a trivial additive derive; the
// `result_faces` field added by task #4637 is `Clone` for the same reason.
#[derive(Debug, Default, Clone)]
pub struct TopologyAttributeTable {
    entries: HashMap<KernelHandle, TopologyAttribute>,
    /// Descriptor-keyed store for per-result-face attributes persisted by
    /// cross-kernel `propagate_attributes` (task #4637, substrate for
    /// #4263). Deliberately SEPARATE from `entries`: `iter()` walks only
    /// `entries`, so writes here stay invisible to the engine's
    /// per-realization `entries`-only diagnostic scan
    /// (`reify_eval::engine_build`) — see `record_result_face`.
    result_faces: HashMap<ResultFaceDescriptor, TopologyAttribute>,
}

impl TopologyAttributeTable {
    /// Record that geometry handle `handle` carries `attr`.
    ///
    /// Overwrites any prior entry for the same handle (last-write-wins).
    /// Tasks 3 (#2571) and 4 (#2572) will add diagnostics around accidental
    /// rebinds.
    pub fn record(&mut self, handle: KernelHandle, attr: TopologyAttribute) {
        self.entries.insert(handle, attr);
    }

    /// Look up the attribute for a given kernel-scoped geometry handle, if any.
    pub fn lookup(&self, handle: KernelHandle) -> Option<&TopologyAttribute> {
        self.entries.get(&handle)
    }

    /// Number of entries currently in the table.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove the entry for `handle`, returning it if present.
    ///
    /// Retained for collection-API symmetry with [`Self::record`] /
    /// [`Self::lookup`], not because a production path calls it today: its
    /// last production caller was the task-4349 defensive cache-hit
    /// short-circuit eviction in `Engine::probe_realization_cache`, which
    /// task θ (#5064) retired in favor of a fail-closed `debug_assert!` once
    /// #4351's `KernelHandle` re-key made that eviction's target collision
    /// impossible by construction (the #3226 spec — a cache-served handle
    /// has no entries in the attribute table on the second build — is now
    /// directly assertable instead of needing defensive removal). See PRD
    /// `docs/prds/v0_6/engine-build-hardening.md` §4 D6 / §9 OQ-3 for the
    /// keep-vs-delete decision (KEEP, for API symmetry). Exercised only by
    /// its unit tests, `topology_attribute_table_remove_returns_some_and_empties_entry`
    /// and `topology_attribute_table_remove_absent_returns_none`.
    ///
    /// Returns `None` silently when `handle` is absent.
    pub fn remove(&mut self, handle: KernelHandle) -> Option<TopologyAttribute> {
        self.entries.remove(&handle)
    }

    /// Iterate over all `(KernelHandle, &TopologyAttribute)` pairs in the table.
    ///
    /// Iteration order is **unspecified** — the table is HashMap-backed, so
    /// callers needing a deterministic order must collect and sort
    /// (e.g. by `KernelHandle` or `(feature_id, role, local_index)`).
    ///
    /// Used by per-realization fragility detection in
    /// `reify_eval::engine_build` to filter the just-completed realization's
    /// attribute entries (`attr.feature_id == realization_feature_id`) for
    /// the `detect_local_index_reassignment_diagnostics` helper
    /// (PRD `docs/prds/v0_2/persistent-naming-v2.md` line 72).
    pub fn iter(&self) -> impl Iterator<Item = (KernelHandle, &TopologyAttribute)> {
        self.entries.iter().map(|(k, v)| (*k, v))
    }

    /// Record that result-face descriptor `desc` carries `attr`.
    ///
    /// Overwrites any prior entry for the same descriptor (last-write-wins,
    /// mirroring `record`'s contract on `entries`). Writes here are stored
    /// in the separate `result_faces` map — NOT `entries` — so they are
    /// never observed by `lookup`/`record`/`remove`/`iter`, which keeps
    /// them invisible to the engine's `entries`-only per-realization
    /// diagnostic scan (task #4637, substrate for #4263).
    ///
    /// # Lifecycle (no dedicated eviction — by design)
    ///
    /// Unlike `entries`, `result_faces` has no `remove_result_face`/
    /// `clear_result_faces` counterpart. This is safe today because
    /// `reify_eval::engine_build` resets the WHOLE table via
    /// `self.topology_attribute_table = TopologyAttributeTable::default()`
    /// at each realization rebuild, which clears `result_faces` along with
    /// `entries` — both are plain fields on the same `Default`-derived
    /// struct. So entries recorded here accumulate only across the
    /// `propagate_attributes` calls WITHIN a single realization, never
    /// across realizations (review follow-up, task #4637 amendment). If a
    /// future incremental/reuse path ever retains a `TopologyAttributeTable`
    /// across realizations instead of resetting it, this no-eviction
    /// assumption must be revisited — add scoped pruning or a
    /// `clear_result_faces` at that point.
    pub fn record_result_face(&mut self, desc: ResultFaceDescriptor, attr: TopologyAttribute) {
        self.result_faces.insert(desc, attr);
    }

    /// Look up the attribute for a given result-face descriptor, if any.
    ///
    /// Currently exercised only by tests (this reify-ir module's
    /// independent-key assertions) — the production caller is #4263's
    /// `extract_faces`->descriptor bridge, which has not landed yet. Kept
    /// alongside `record_result_face`/`iter_result_faces` rather than
    /// deferred (review follow-up, task #4637 amendment) because #4263 is
    /// this task's immediate next link in the decomposition and a point
    /// lookup is the natural shape for that bridge to consume; revisit if
    /// #4263 ends up needing a different read shape than a bare descriptor
    /// lookup.
    pub fn lookup_result_face(&self, desc: ResultFaceDescriptor) -> Option<&TopologyAttribute> {
        self.result_faces.get(&desc)
    }

    /// Iterate over all `(ResultFaceDescriptor, &TopologyAttribute)` pairs
    /// in the result-face store.
    ///
    /// Iteration order is **unspecified** (HashMap-backed), same caveat as
    /// `iter()`. Callers are expected to be the #4263 resolver bridge
    /// (correlating coalesced-face handles back to a descriptor) and tests.
    pub fn iter_result_faces(
        &self,
    ) -> impl Iterator<Item = (ResultFaceDescriptor, &TopologyAttribute)> {
        self.result_faces.iter().map(|(k, v)| (*k, v))
    }

    /// Number of entries currently in the result-face store.
    pub fn result_face_len(&self) -> usize {
        self.result_faces.len()
    }
}

// --- BRepAlgoAPI history records (v0.2 persistent-naming-v2, task 2590) ---
//
// These records describe the parent-to-child mapping produced by a constructive
// boolean operation (currently `BRepAlgoAPI_Fuse`; Cut/Common in task 8). The
// records are pure data — they do not depend on any kernel-specific type — and
// live in `reify-types` rather than `reify-kernel-occt` so that consumers
// (notably `reify_eval::propagate_attributes_via_brepalgoapi_history`) can
// reference them without taking a normal-dep on `reify-kernel-occt`. Pulling
// `reify-kernel-occt` into `reify-eval`'s normal compile graph would
// transitively drag it into every workspace member that dev-depends on
// `reify-test-support` (via its `eval-helpers` feature), defeating the OCCT
// gating defined in `scripts/occt-touching-crates.txt`.

/// One BRepAlgoAPI Modified or Generated record: a parent sub-shape (face
/// or edge) at index `parent_subshape_index` of parent `parent_index`
/// gives rise to a result sub-shape at index `result_subshape_index` in
/// the fused result. All indices are 0-based and follow the canonical
/// `TopExp::MapShapes(.., TopAbs_FACE | TopAbs_EDGE, ..)` order
/// (deduplicated by `IsSame`).
///
/// `parent_index` is `0` for the left operand, `1` for the right operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryRecord {
    pub parent_index: u8,
    pub parent_subshape_index: u32,
    pub result_subshape_index: u32,
}

/// One BRepAlgoAPI Deleted record: a parent sub-shape at
/// `parent_subshape_index` of parent `parent_index` was consumed by the
/// boolean operation and has no analogue in the result.
///
/// `parent_index` is `0` for the left operand, `1` for the right operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeletedRecord {
    pub parent_index: u8,
    pub parent_subshape_index: u32,
}

/// All BRepAlgoAPI history records for a single boolean operation,
/// split by sub-shape kind (face / edge) and by record kind
/// (Modified / Generated / Deleted).
///
/// Returned by `OcctKernel::boolean_fuse_with_history` and
/// `OcctKernelHandle::boolean_fuse_with_history`. Consumed by
/// `reify_eval::propagate_attributes_via_brepalgoapi_history` to copy
/// parent topology attributes onto the result handles after a
/// constructive boolean.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BooleanOpHistoryRecords {
    /// Number of Modified/Generated children that the FFI primitive observed
    /// but could not map back into the result face/edge map (i.e. the child
    /// shape reported by BRepAlgoAPI was absent from the result's TopExp map).
    /// For vanilla boolean operations this should be zero; a non-zero value
    /// indicates a kernel correspondence loss or map-type mismatch.
    ///
    /// **Bulk counter:** this is a single accumulator that aggregates drops
    /// across all four `emit_history_for_parent` invocations in
    /// `boolean_fuse_with_history` — that is, (left faces) + (right faces) +
    /// (left edges) + (right edges). It does **not** break down by shape kind
    /// (face vs. edge) or by which operand (left vs. right) produced the miss.
    ///
    /// **Diagnostic note:** the increment path inside `emit_history_for_parent`
    /// (C++ wrapper) is only tested indirectly through the zero-count assertion
    /// in the canonical happy-path integration test. A dedicated test exercising
    /// the non-zero path (e.g. a stub result map missing one child) is deferred
    /// to a follow-up task.
    ///
    /// **Wired (#4545, severity revised #5196):** a non-zero count surfaces
    /// via [`reify_core::DiagnosticCode::TopologyCorrespondenceDropped`] — see
    /// that variant's docs for severity, emitter and message contract.
    ///
    /// A future per-kind or per-operand counter split (face vs. edge, left vs.
    /// right operand) remains an option if finer-grained diagnostics are needed;
    /// the current single counter matches the C++ `BooleanOpHistory.silent_drop_count`
    /// field granularity.
    pub silent_drop_count: u32,
    pub face_modified: Vec<HistoryRecord>,
    pub face_generated: Vec<HistoryRecord>,
    pub face_deleted: Vec<DeletedRecord>,
    pub edge_modified: Vec<HistoryRecord>,
    pub edge_generated: Vec<HistoryRecord>,
    pub edge_deleted: Vec<DeletedRecord>,
}

/// All Modified / Generated / Deleted history records for a single
/// **local-feature operation** (`GeometryOp::Fillet` / `GeometryOp::Chamfer`;
/// task 7, #2831).
///
/// Structural sibling of [`BooleanOpHistoryRecords`].  The per-stream parent
/// kinds differ from the boolean case — they are **cross-kind**:
///
/// | Stream           | Parent kind | Result kind |
/// |------------------|-------------|-------------|
/// | `face_modified`  | FACE        | FACE        |
/// | `face_generated` | EDGE        | FACE        |
/// | `edge_modified`  | EDGE        | EDGE        |
/// | `edge_generated` | VERTEX      | EDGE        |
///
/// `parent_index` on every inner record is always `0` (a fillet/chamfer has
/// one target shape, not two operands), included only for layout-uniformity
/// with the boolean variant.
///
/// Returned by `OcctKernel::fillet_with_history`,
/// `OcctKernel::fillet_edges_with_history`, and
/// `OcctKernel::chamfer_with_history` (via `LocalFeatureOpHistoryRecords`
/// re-exported by `reify-kernel-occt`).  Consumed by
/// `reify_eval::propagate_attributes_via_local_feature_history`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalFeatureOpHistoryRecords {
    /// Number of Modified/Generated children that the FFI primitive observed
    /// but could not map back into the result face/edge map (i.e. the child
    /// shape reported by BRep_Builder was absent from the result's TopExp
    /// map).  For well-formed BRep operations this should be zero.
    ///
    /// **Wired (#4545, severity revised #5196):** a non-zero count surfaces
    /// via [`reify_core::DiagnosticCode::TopologyCorrespondenceDropped`] — see
    /// that variant's docs for severity, emitter and message contract.
    pub silent_drop_count: u32,
    pub face_modified: Vec<HistoryRecord>,
    pub face_generated: Vec<HistoryRecord>,
    pub face_deleted: Vec<DeletedRecord>,
    pub edge_modified: Vec<HistoryRecord>,
    pub edge_generated: Vec<HistoryRecord>,
    pub edge_deleted: Vec<DeletedRecord>,
}

/// All Modified / Generated / Deleted history records for a single
/// **single-parent sweep operation** (extrude / revolve, currently;
/// sweep / loft in task 5b).
///
/// Mirrors `BooleanOpHistoryRecords` but for ops with one parent profile
/// instead of two operands; `parent_index` on the inner records is
/// always `0` and is included only for layout-uniformity with the
/// boolean variant. The two extra fields `start_cap_face_indices` and
/// `end_cap_face_indices` capture the cap-face information that is
/// **not** exposed via Modified/Generated maps but is available via
/// `BRepBuilderAPI_Sweep::FirstShape()` and `LastShape()`.
///
/// Cap orientation conventions (per `populate_extrude_attributes` /
/// `populate_revolve_attributes`):
///   - For extrude: `start_cap_face_indices` → `Cap(Top)` (the
///     swept-end face / `LastShape()`-derived; chosen so a positive-Z
///     prism's "top" face matches gravitational orientation),
///     `end_cap_face_indices` → `Cap(Bottom)`.
///   - For revolve: `start_cap_face_indices` → `Cap(Start)` (profile at
///     angle 0, FirstShape), `end_cap_face_indices` → `Cap(End)`
///     (profile at the angle endpoint, LastShape). Both lists are empty
///     for full-2π revolutions.
///
/// Returned by `OcctKernel::extrude_with_history` and
/// `OcctKernel::revolve_with_history` (task 5a). Consumed by
/// `reify_eval::populate_extrude_attributes` and
/// `populate_revolve_attributes` to seed `TopologyAttributeTable`
/// entries on the result handles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SweepOpHistoryRecords {
    /// Count of Modified/Generated children that the FFI sweep primitive
    /// observed but could not map back into the result face/edge map (i.e.
    /// the child shape reported by BRepPrimAPI / BRepOffsetAPI was absent
    /// from the result's TopExp map). For vanilla sweep operations this
    /// should be zero; a non-zero value indicates a kernel correspondence
    /// loss or map-type mismatch.
    ///
    /// **Bulk counter:** this is a single accumulator that aggregates drops
    /// across all four `emit_sweep_*` invocations per sweep variant — that
    /// is, `make_prism_with_history` / `make_revolve_with_history` /
    /// `make_pipe_with_history` each accumulate drops from their respective
    /// Modified/Generated/face/edge emission calls into this field. It does
    /// **not** break down by shape kind (face vs. edge) or by which operand
    /// produced the miss.
    ///
    /// **Diagnostic note:** the increment path inside the C++ sweep helpers
    /// is only tested indirectly through the zero-count assertion in the
    /// canonical happy-path integration tests. A dedicated test exercising
    /// the non-zero path (e.g. a synthetic input that triggers the
    /// `result_map.FindIndex(child) < 1` branch) is a deferred follow-up;
    /// see design note: SweepOpHistory silent_drop_count non-zero path test.
    ///
    /// **Wired (#4545, severity revised #5196):** a non-zero count surfaces
    /// via [`reify_core::DiagnosticCode::TopologyCorrespondenceDropped`] — see
    /// that variant's docs for severity, emitter and message contract.
    ///
    /// A future per-kind counter split (face vs. edge) remains an option if
    /// finer-grained diagnostics are needed; the current single counter matches
    /// the C++ `SweepOpHistory.silent_drop_count` field granularity.
    pub silent_drop_count: u32,
    pub face_modified: Vec<HistoryRecord>,
    pub face_generated: Vec<HistoryRecord>,
    pub face_deleted: Vec<DeletedRecord>,
    pub edge_modified: Vec<HistoryRecord>,
    pub edge_generated: Vec<HistoryRecord>,
    pub edge_deleted: Vec<DeletedRecord>,
    /// Result-face indices (into the result shape's TopExp face map)
    /// that correspond to the profile-as-placed cap (extrude bottom /
    /// revolve start).
    pub start_cap_face_indices: Vec<u32>,
    /// Result-face indices (into the result shape's TopExp face map)
    /// that correspond to the swept-end cap (extrude top / revolve
    /// end). Empty for full-2π revolutions where the start and end
    /// profile coincide and no cap face exists.
    pub end_cap_face_indices: Vec<u32>,
    /// Count of non-degenerate, untracked profile edges that passed through
    /// `synthesize_full_revolution_radial_face_records` without producing a
    /// `face_generated` record. Covers the axial-classifier path (path 4:
    /// `dot(edge_dir, axis) > 1 − DIR_TOL`), the slanted-classifier path
    /// (path 5: `dot > DIR_TOL`), and the inner face-matching fall-through
    /// (path 6: no candidate face passes the normal-parallel + axial-coord
    /// checks). Degenerate edges are NOT counted. Always 0 for prism ops and
    /// partial revolves; non-zero indicates a synthesis gap in a full revolve.
    ///
    /// **Trace emission:** when non-zero, the C++ synthesis helper emits one
    /// `Message_Warning` via `Message::DefaultMessenger()` summarising the
    /// total count (one aggregate message per call, not per edge, so log
    /// volume is bounded regardless of how many edges are missing).
    ///
    /// **Integration test guard:** integration tests for well-formed profiles
    /// should assert `unsynthesized_profile_edge_count == 0`. The self-consistency
    /// test `full_revolve_misclassified_radial_edge_counter_best_effort`
    /// validates the increment path via a synthetic near-axial edge
    /// (`dot ≈ 2e-6`, just over `DIR_TOL = 1e-6`), using the assertion
    /// `unsynthesized_profile_edge_count == n_profile_edges − face_generated.len()`
    /// so the test is agnostic to whether OCCT covers the edge independently.
    ///
    /// **Wired (#4545, severity revised #5196):** a non-zero count surfaces
    /// via [`reify_core::DiagnosticCode::TopologyCorrespondenceDropped`] — see
    /// that variant's docs for severity, emitter and message contract.
    pub unsynthesized_profile_edge_count: u32,
    /// Count of `face_generated` records dropped by the post-sort dedup pass
    /// because their `parent_subshape_index` duplicated the immediately
    /// preceding record (after stable-sort by `parent_subshape_index`).
    /// Always 0 for well-formed profiles; non-zero indicates OCCT emitted a
    /// duplicate edge report or a synthesized record collided with an
    /// OCCT-reported one (the `tracked_parent_edges` guard prevents the
    /// latter for fully-radial edges but not for partial reports).
    ///
    /// **Drop policy:** the first occurrence under stable sort is kept;
    /// subsequent duplicates are dropped so surviving records are strictly
    /// increasing in `parent_subshape_index`. This preserves the
    /// `local_index = parent_subshape_index` invariant that
    /// `populate_revolve_attributes` relies on. Debug builds additionally
    /// `assert()` the post-dedup vector is strictly increasing, giving a
    /// loud signal during local development without crashing release builds.
    ///
    /// **Integration test guard:** assert `duplicate_parent_subshape_index_count
    /// == 0` in happy-path full-revolve tests. The FFI fixture
    /// `revolve_synthesis_post_sort_for_test` enables white-box testing of
    /// the dedup logic on synthetic flat inputs without real OCCT geometry.
    ///
    /// **Wired (#4545, severity revised #5196):** a non-zero count surfaces
    /// via [`reify_core::DiagnosticCode::TopologyCorrespondenceDropped`] — see
    /// that variant's docs for severity, emitter and message contract.
    pub duplicate_parent_subshape_index_count: u32,
}

/// All Modified / Generated / Deleted history records for a
/// **multi-parent loft operation** (`GeometryOp::Loft`).
///
/// Mirrors `SweepOpHistoryRecords`'s field layout but **without** the
/// diagnostic counters `unsynthesized_profile_edge_count` and
/// `duplicate_parent_subshape_index_count` — those are revolve-synthesis-
/// specific (task 2706) and have no analogue in loft. Loft has no
/// full-revolution synthesis post-pass, and loft's per-section emission
/// order (sequential `local_index` across all sections) naturally avoids
/// the duplicate-index pathology that motivated the dedup pass for
/// revolve.
///
/// `parent_index` semantics differ from `SweepOpHistoryRecords`: rather
/// than always being `0` (single profile), it denotes the **section
/// index** in `[0, N)` where `N = profiles.len()` of the
/// `GeometryOp::Loft { profiles }` op. `parent_subshape_index` is the
/// edge index within that section's edge map.
///
/// Cap orientation conventions:
///   - `start_cap_face_indices` → `Cap(Start)` (first profile section,
///     `BRepOffsetAPI_ThruSections::FirstShape()`-derived under
///     `is_solid=true`).
///   - `end_cap_face_indices` → `Cap(End)` (last profile section,
///     `LastShape()`-derived under `is_solid=true`).
///
/// Both lists are empty when the underlying loft is constructed with
/// `is_solid=false` (open-shell loft) — though task 5b's caller hard-
/// codes `is_solid=true` to match `GeometryOp::Loft`'s contract today.
///
/// Returned by `OcctKernel::loft_with_history` (task 5b). Consumed by
/// `reify_eval::populate_loft_attributes` to seed
/// `TopologyAttributeTable` entries on the result handles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoftOpHistoryRecords {
    pub face_modified: Vec<HistoryRecord>,
    pub face_generated: Vec<HistoryRecord>,
    pub face_deleted: Vec<DeletedRecord>,
    pub edge_modified: Vec<HistoryRecord>,
    pub edge_generated: Vec<HistoryRecord>,
    pub edge_deleted: Vec<DeletedRecord>,
    /// Result-face indices (into the result shape's TopExp face map)
    /// that correspond to the first profile-section cap (loft start
    /// under `is_solid=true`).
    pub start_cap_face_indices: Vec<u32>,
    /// Result-face indices (into the result shape's TopExp face map)
    /// that correspond to the last profile-section cap (loft end
    /// under `is_solid=true`).
    pub end_cap_face_indices: Vec<u32>,
}

/// Typed wrapper for the per-parent face/edge handle slices passed to
/// [`reify_eval::propagate_attributes_via_brepalgoapi_history`].
///
/// Introduced in v0.2 persistent-naming-v2 (task 2590 / PRD §6.5) to
/// replace the raw `&[&[GeometryHandleId]]` slice-of-slices parameters
/// and make the binary-fuse parent-index semantics explicit at the
/// call site.
///
/// ## Variant semantics
///
/// - **`Binary`** — exactly two parents, `faces[0]` / `edges[0]` is the
///   left operand and `faces[1]` / `edges[1]` is the right operand,
///   matching `HistoryRecord::parent_index` (`0` = left, `1` = right per
///   the doc on [`HistoryRecord`]).  Use this for `BRepAlgoAPI_Fuse`,
///   `BRepAlgoAPI_Cut`, and `BRepAlgoAPI_Common`.
///
/// - **`NAry`** — arbitrary number of parents for multi-input fuse
///   (`BRepAlgoAPI_BuilderAlgo`). `faces[i]` / `edges[i]` correspond to
///   parent `i` (i.e. `HistoryRecord::parent_index == i`). The two inner
///   slices must have the same length; this is a caller invariant — the
///   propagation function surfaces `QueryFailed` for any out-of-bounds
///   index.
///
/// The accessor methods [`face_slices`][Self::face_slices] and
/// [`edge_slices`][Self::edge_slices] return a unified
/// `&[&'a [GeometryHandleId]]` view regardless of variant, so the inner
/// propagation helper works on raw indices without variant awareness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOpParents<'a> {
    /// Binary boolean (fuse / cut / common): exactly two parents.
    /// `faces[0]` / `edges[0]` = left operand;
    /// `faces[1]` / `edges[1]` = right operand.
    Binary {
        faces: [&'a [GeometryHandleId]; 2],
        edges: [&'a [GeometryHandleId]; 2],
    },
    /// N-ary boolean (multi-input fuse): arbitrary number of parents.
    /// `faces[i]` / `edges[i]` correspond to `HistoryRecord::parent_index == i`.
    ///
    /// **Invariant:** `faces.len() == edges.len()`. Use
    /// [`BooleanOpParents::try_nary`] (fallible) or
    /// [`BooleanOpParents::nary`] (panicking) to construct checked instances.
    /// Direct enum-literal construction (`BooleanOpParents::NAry { … }`) is
    /// still permitted but is **unchecked** — the caller is responsible for
    /// ensuring the two slices have the same length.
    NAry {
        faces: &'a [&'a [GeometryHandleId]],
        edges: &'a [&'a [GeometryHandleId]],
    },
}

/// Debug-build invariant check shared by `BooleanOpParents::NAry` accessors.
/// Panics in debug builds (no-op in release) when `faces.len() != edges.len()`,
/// using `BooleanOpParentsError::LengthMismatch`'s Display impl as the
/// canonical wording. Module-private: the only callers are the in-module
/// `face_slices` / `edge_slices` accessors.
fn debug_check_nary_invariant(faces: &[&[GeometryHandleId]], edges: &[&[GeometryHandleId]]) {
    debug_assert!(
        faces.len() == edges.len(),
        "{}",
        BooleanOpParentsError::LengthMismatch {
            faces: faces.len(),
            edges: edges.len(),
        },
    );
}

impl<'a> BooleanOpParents<'a> {
    /// Checked constructor for the [`NAry`][Self::NAry] variant.
    ///
    /// Returns `Ok(Self::NAry { faces, edges })` when `faces.len() ==
    /// edges.len()`, otherwise `Err(BooleanOpParentsError::LengthMismatch)`.
    /// Prefer this over direct enum-literal construction when the slice
    /// lengths are not statically guaranteed to match.
    pub fn try_nary(
        faces: &'a [&'a [GeometryHandleId]],
        edges: &'a [&'a [GeometryHandleId]],
    ) -> Result<Self, BooleanOpParentsError> {
        if faces.len() != edges.len() {
            Err(BooleanOpParentsError::LengthMismatch {
                faces: faces.len(),
                edges: edges.len(),
            })
        } else {
            Ok(Self::NAry { faces, edges })
        }
    }

    /// Panicking constructor for the [`NAry`][Self::NAry] variant.
    ///
    /// Equivalent to `Self::try_nary(faces, edges).unwrap_or_else(|e| panic!("{e}"))`.
    /// Use this at call sites where a length mismatch is a programmer bug;
    /// use [`try_nary`][Self::try_nary] where a mismatch is a recoverable error.
    ///
    /// # Panics
    ///
    /// Panics with a message containing `"faces.len()"` when
    /// `faces.len() != edges.len()`.
    pub fn nary(faces: &'a [&'a [GeometryHandleId]], edges: &'a [&'a [GeometryHandleId]]) -> Self {
        Self::try_nary(faces, edges).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Returns the per-parent face-handle slices as a flat slice of slices,
    /// regardless of variant. Index `i` gives the face handles for parent `i`.
    ///
    /// For [`NAry`][Self::NAry] instances, length correctness is the caller's
    /// responsibility when using direct enum-literal construction. Use
    /// [`try_nary`][Self::try_nary] or [`nary`][Self::nary] to obtain a
    /// checked instance. A `debug_assert!` fires in debug builds if a
    /// direct-literal construction is called with mismatched lengths.
    pub fn face_slices(&self) -> &[&'a [GeometryHandleId]] {
        match self {
            Self::Binary { faces, .. } => &faces[..],
            Self::NAry { faces, edges } => {
                debug_check_nary_invariant(faces, edges);
                faces
            }
        }
    }

    /// Returns the per-parent edge-handle slices as a flat slice of slices,
    /// regardless of variant. Index `i` gives the edge handles for parent `i`.
    ///
    /// For [`NAry`][Self::NAry] instances, length correctness is the caller's
    /// responsibility when using direct enum-literal construction. Use
    /// [`try_nary`][Self::try_nary] or [`nary`][Self::nary] to obtain a
    /// checked instance. A `debug_assert!` fires in debug builds if a
    /// direct-literal construction is called with mismatched lengths.
    pub fn edge_slices(&self) -> &[&'a [GeometryHandleId]] {
        match self {
            Self::Binary { edges, .. } => &edges[..],
            Self::NAry { faces, edges } => {
                debug_check_nary_invariant(faces, edges);
                edges
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_handle_id_content_hash_deterministic() {
        let h1 = GeometryHandleId(42).content_hash();
        let h2 = GeometryHandleId(42).content_hash();
        assert_eq!(h1, h2);

        let h3 = GeometryHandleId(0).content_hash();
        let h4 = GeometryHandleId(0).content_hash();
        assert_eq!(h3, h4);
    }

    #[test]
    fn geometry_handle_id_content_hash_distinct() {
        let h1 = GeometryHandleId(0).content_hash();
        let h2 = GeometryHandleId(1).content_hash();
        // Use u64::MAX - 1 (not INVALID = u64::MAX) to avoid triggering the
        // debug_assert in content_hash() while still proving distinctness.
        let h3 = GeometryHandleId(u64::MAX - 1).content_hash();

        assert_ne!(h1, h2);
        assert_ne!(h1, h3);
        assert_ne!(h2, h3);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "INVALID handle must not be hashed")]
    fn geometry_handle_id_content_hash_invalid_panics() {
        let _ = GeometryHandleId::INVALID.content_hash();
    }

    #[test]
    fn geometry_op_revolve_variant_exists() {
        let op = GeometryOp::Revolve {
            profile: GeometryHandleId(1),
            axis_origin: [0.0, 0.0, 0.0],
            axis_dir: [0.0, 0.0, 1.0],
            angle_rad: std::f64::consts::TAU,
        };
        match &op {
            GeometryOp::Revolve {
                profile,
                axis_origin,
                axis_dir,
                angle_rad,
            } => {
                assert_eq!(*profile, GeometryHandleId(1));
                assert_eq!(*axis_origin, [0.0, 0.0, 0.0]);
                assert_eq!(*axis_dir, [0.0, 0.0, 1.0]);
                assert!((*angle_rad - std::f64::consts::TAU).abs() < 1e-15);
            }
            _ => panic!("expected Revolve variant"),
        }
    }

    #[test]
    fn geometry_op_sweep_variant_exists() {
        let op = GeometryOp::Sweep {
            profile: GeometryHandleId(1),
            path: GeometryHandleId(2),
        };
        match &op {
            GeometryOp::Sweep { profile, path } => {
                assert_eq!(*profile, GeometryHandleId(1));
                assert_eq!(*path, GeometryHandleId(2));
            }
            _ => panic!("expected Sweep variant"),
        }
    }

    #[test]
    fn geometry_handle_id_is_ordered() {
        assert!(GeometryHandleId(1) < GeometryHandleId(2));
        assert!(GeometryHandleId(5) > GeometryHandleId(3));
        assert!(GeometryHandleId(7) <= GeometryHandleId(7));
        assert!(GeometryHandleId(7) >= GeometryHandleId(7));
    }

    #[test]
    fn geometry_op_line_segment_variant_exists() {
        let op = GeometryOp::LineSegment {
            x1: 0.0,
            y1: 0.0,
            z1: 0.0,
            x2: 1.0,
            y2: 2.0,
            z2: 3.0,
        };
        match &op {
            GeometryOp::LineSegment {
                x1,
                y1,
                z1,
                x2,
                y2,
                z2,
            } => {
                assert_eq!((*x1, *y1, *z1), (0.0, 0.0, 0.0));
                assert_eq!((*x2, *y2, *z2), (1.0, 2.0, 3.0));
            }
            _ => panic!("expected LineSegment variant"),
        }
    }

    #[test]
    fn geometry_op_arc_variant_exists() {
        let op = GeometryOp::Arc {
            center: [1.0, 2.0, 3.0],
            radius: 5.0,
            start_angle: 0.0,
            end_angle: std::f64::consts::FRAC_PI_2,
            axis: [0.0, 0.0, 1.0],
        };
        match &op {
            GeometryOp::Arc {
                center,
                radius,
                start_angle,
                end_angle,
                axis,
            } => {
                assert_eq!(*center, [1.0, 2.0, 3.0]);
                assert_eq!(*radius, 5.0);
                assert_eq!(*start_angle, 0.0);
                assert!((*end_angle - std::f64::consts::FRAC_PI_2).abs() < 1e-15);
                assert_eq!(*axis, [0.0, 0.0, 1.0]);
            }
            _ => panic!("expected Arc variant"),
        }
    }

    #[test]
    fn geometry_op_helix_variant_exists() {
        let op = GeometryOp::Helix {
            radius: 10.0,
            pitch: 2.0,
            height: 20.0,
        };
        match &op {
            GeometryOp::Helix {
                radius,
                pitch,
                height,
            } => {
                assert_eq!(*radius, 10.0);
                assert_eq!(*pitch, 2.0);
                assert_eq!(*height, 20.0);
            }
            _ => panic!("expected Helix variant"),
        }
    }

    #[test]
    fn geometry_op_interp_curve_variant_exists() {
        let op = GeometryOp::InterpCurve {
            points: vec![
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [2.0, 0.0, 0.0],
                [3.0, 1.0, 0.0],
            ],
        };
        match &op {
            GeometryOp::InterpCurve { points } => {
                assert_eq!(points.len(), 4);
                assert_eq!(points[0], [0.0, 0.0, 0.0]);
                assert_eq!(points[3], [3.0, 1.0, 0.0]);
            }
            _ => panic!("expected InterpCurve variant"),
        }
    }

    #[test]
    fn geometry_op_bezier_curve_variant_exists() {
        let op = GeometryOp::BezierCurve {
            control_points: vec![
                [0.0, 0.0, 0.0],
                [1.0, 2.0, 0.0],
                [3.0, 2.0, 0.0],
                [4.0, 0.0, 0.0],
            ],
        };
        match &op {
            GeometryOp::BezierCurve { control_points } => {
                assert_eq!(control_points.len(), 4);
                assert_eq!(control_points[0], [0.0, 0.0, 0.0]);
            }
            _ => panic!("expected BezierCurve variant"),
        }
    }

    #[test]
    fn geometry_op_extrude_symmetric_variant_exists() {
        let op = GeometryOp::ExtrudeSymmetric {
            profile: GeometryHandleId(1),
            distance: Value::Real(0.01),
        };
        let cloned = op.clone();
        let debug_str = format!("{:?}", op);
        assert!(debug_str.contains("ExtrudeSymmetric"));
        match &cloned {
            GeometryOp::ExtrudeSymmetric { profile, distance } => {
                assert_eq!(*profile, GeometryHandleId(1));
                assert!((distance.as_f64().unwrap() - 0.01).abs() < 1e-15);
            }
            _ => panic!("expected ExtrudeSymmetric variant"),
        }
    }

    #[test]
    fn geometry_op_sweep_guided_variant_exists() {
        let op = GeometryOp::SweepGuided {
            profile: GeometryHandleId(1),
            path: GeometryHandleId(2),
            guide: GeometryHandleId(3),
        };
        let cloned = op.clone();
        let debug_str = format!("{:?}", op);
        assert!(debug_str.contains("SweepGuided"));
        match &cloned {
            GeometryOp::SweepGuided {
                profile,
                path,
                guide,
            } => {
                assert_eq!(*profile, GeometryHandleId(1));
                assert_eq!(*path, GeometryHandleId(2));
                assert_eq!(*guide, GeometryHandleId(3));
            }
            _ => panic!("expected SweepGuided variant"),
        }
    }

    #[test]
    fn geometry_op_loft_guided_variant_exists() {
        let op = GeometryOp::LoftGuided {
            profiles: vec![GeometryHandleId(1), GeometryHandleId(2)],
            guides: vec![GeometryHandleId(3)],
        };
        let cloned = op.clone();
        let debug_str = format!("{:?}", op);
        assert!(debug_str.contains("LoftGuided"));
        match &cloned {
            GeometryOp::LoftGuided { profiles, guides } => {
                assert_eq!(profiles.len(), 2);
                assert_eq!(profiles[0], GeometryHandleId(1));
                assert_eq!(profiles[1], GeometryHandleId(2));
                assert_eq!(guides.len(), 1);
                assert_eq!(guides[0], GeometryHandleId(3));
            }
            _ => panic!("expected LoftGuided variant"),
        }
    }

    #[test]
    fn geometry_op_tube_variant_exists() {
        let op = GeometryOp::Tube {
            outer_r: Value::Real(0.010),
            inner_r: Value::Real(0.005),
            height: Value::Real(0.020),
        };
        let cloned = op.clone();
        let debug_str = format!("{:?}", op);
        assert!(debug_str.contains("Tube"));
        match &cloned {
            GeometryOp::Tube {
                outer_r,
                inner_r,
                height,
            } => {
                assert!((outer_r.as_f64().unwrap() - 0.010).abs() < 1e-15);
                assert!((inner_r.as_f64().unwrap() - 0.005).abs() < 1e-15);
                assert!((height.as_f64().unwrap() - 0.020).abs() < 1e-15);
            }
            _ => panic!("expected Tube variant"),
        }
    }

    #[test]
    fn geometry_op_pipe_variant_exists() {
        let op = GeometryOp::Pipe {
            path: GeometryHandleId(1),
            radius: Value::Real(0.002),
        };
        let cloned = op.clone();
        let debug_str = format!("{:?}", op);
        assert!(debug_str.contains("Pipe"));
        match &cloned {
            GeometryOp::Pipe { path, radius } => {
                assert_eq!(*path, GeometryHandleId(1));
                assert!((radius.as_f64().unwrap() - 0.002).abs() < 1e-15);
            }
            _ => panic!("expected Pipe variant"),
        }
    }

    #[test]
    fn geometry_op_nurbs_curve_variant_exists() {
        let op = GeometryOp::NurbsCurve {
            control_points: vec![
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [2.0, 0.0, 0.0],
                [3.0, 1.0, 0.0],
            ],
            weights: vec![1.0, 1.0, 1.0, 1.0],
            knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            degree: 3,
        };
        match &op {
            GeometryOp::NurbsCurve {
                control_points,
                weights,
                knots,
                degree,
            } => {
                assert_eq!(control_points.len(), 4);
                assert_eq!(weights.len(), 4);
                assert_eq!(knots.len(), 8);
                assert_eq!(*degree, 3);
            }
            _ => panic!("expected NurbsCurve variant"),
        }
    }

    /// RED step-1 (task #4191): GeometryOp::NurbsSurface variant exists, kind_name
    /// returns "NurbsSurface", and descriptor_for returns a row with
    /// names=["nurbs_surface"] and operation=Some(Operation::SurfaceNurbs).
    #[test]
    fn geometry_op_nurbs_surface_variant_exists() {
        let op = GeometryOp::NurbsSurface {
            control_points: vec![
                vec![[0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
                vec![[10.0, 0.0, 0.0], [10.0, 10.0, 5.0]],
            ],
            weights: vec![vec![1.0, 1.0], vec![1.0, 1.0]],
            u_knots: vec![0.0, 0.0, 1.0, 1.0],
            v_knots: vec![0.0, 0.0, 1.0, 1.0],
            u_degree: 1,
            v_degree: 1,
        };
        match &op {
            GeometryOp::NurbsSurface {
                control_points,
                weights,
                u_knots,
                v_knots,
                u_degree,
                v_degree,
            } => {
                assert_eq!(control_points.len(), 2);
                assert_eq!(control_points[0].len(), 2);
                assert_eq!(weights.len(), 2);
                assert_eq!(weights[0].len(), 2);
                assert_eq!(u_knots.len(), 4);
                assert_eq!(v_knots.len(), 4);
                assert_eq!(*u_degree, 1);
                assert_eq!(*v_degree, 1);
            }
            _ => panic!("expected NurbsSurface variant"),
        }
        assert_eq!(op.kind_name(), "NurbsSurface");
        let desc = descriptor_for(GeometryOpDiscriminants::NurbsSurface)
            .expect("NurbsSurface must have a descriptor row");
        assert_eq!(desc.names, &["nurbs_surface"]);
        assert_eq!(desc.operation, Some(Operation::SurfaceNurbs));
    }

    /// RED step-1 (task 4999): `GeometryOp::Surface` variant exists, kind_name
    /// returns "Surface", and descriptor_for returns a row with
    /// names=["isosurface"], operation=Some(Operation::Surface), and
    /// parent_role=ParentRole::SingleTarget (grid is the sole parent handle).
    ///
    /// Op-graph shape / classifier wiring proof ONLY — no realization (PRD
    /// docs/prds/v0_3/voxel-to-mesh-surfacing.md task α).
    #[test]
    fn geometry_op_surface_variant_exists() {
        let op = GeometryOp::Surface {
            grid: GeometryHandleId(1),
            iso_level: 0.0,
            adaptive: false,
        };
        let cloned = op.clone();
        let debug_str = format!("{:?}", op);
        assert!(debug_str.contains("Surface"));
        match &cloned {
            GeometryOp::Surface {
                grid,
                iso_level,
                adaptive,
            } => {
                assert_eq!(*grid, GeometryHandleId(1));
                assert_eq!(*iso_level, 0.0);
                assert!(!*adaptive);
            }
            _ => panic!("expected Surface variant"),
        }
        assert_eq!(op.kind_name(), "Surface");
        let desc = descriptor_for(GeometryOpDiscriminants::Surface)
            .expect("Surface must have a descriptor row");
        assert_eq!(desc.names, &["isosurface"]);
        assert_eq!(desc.operation, Some(Operation::Surface));
        assert_eq!(desc.parent_role, ParentRole::SingleTarget);
    }

    #[test]
    fn geometry_kernel_query_many_default_forwards_to_query() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// A minimal in-test `GeometryKernel` that records every `query` call
        /// and replies with a fixed `Value::Real(42.0)`. It implements only the
        /// abstract `query` method — every other trait member uses its
        /// not-supported default or a stub `unimplemented!()` — so we can
        /// observe whether `query_many`'s default delegates to `query` per
        /// element and preserves order. `AtomicUsize` keeps the kernel
        /// `Send + Sync` (a bound the trait requires) without external locks.
        struct CountingKernel {
            query_calls: AtomicUsize,
            reply: Value,
        }

        impl GeometryKernel for CountingKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                unimplemented!("CountingKernel only supports query") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn query(&self, _query: &GeometryQuery) -> Result<Value, QueryError> {
                self.query_calls.fetch_add(1, Ordering::SeqCst);
                Ok(self.reply.clone())
            }

            fn export(
                &self,
                _handle: GeometryHandleId,
                _format: ExportFormat,
                _writer: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                unimplemented!("CountingKernel only supports query") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn tessellate(
                &self,
                _handle: GeometryHandleId,
                _tolerance: f64,
            ) -> Result<Mesh, TessError> {
                unimplemented!("CountingKernel only supports query") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }
        }

        let kernel = CountingKernel {
            query_calls: AtomicUsize::new(0),
            reply: Value::Real(42.0),
        };

        // (1) Two-element batch: returns ordered Values, calls `query` exactly twice.
        let queries = vec![
            GeometryQuery::Volume(GeometryHandleId(1)),
            GeometryQuery::SurfaceArea(GeometryHandleId(2)),
        ];
        let result = kernel
            .query_many(&queries)
            .expect("query_many should succeed");
        assert_eq!(
            result.len(),
            2,
            "query_many should return one Value per query"
        );
        match (&result[0], &result[1]) {
            (Value::Real(a), Value::Real(b)) => {
                assert!((a - 42.0).abs() < 1e-15);
                assert!((b - 42.0).abs() < 1e-15);
            }
            other => panic!("expected two Value::Real(42.0), got {:?}", other),
        }
        assert_eq!(
            kernel.query_calls.load(Ordering::SeqCst),
            2,
            "expected exactly 2 query calls"
        );

        // (2) Empty batch: returns Ok(vec![]) with zero additional `query` calls.
        let result = kernel
            .query_many(&[])
            .expect("empty query_many should succeed");
        assert!(result.is_empty(), "empty batch should return empty Vec");
        assert_eq!(
            kernel.query_calls.load(Ordering::SeqCst),
            2,
            "empty query_many must not call query"
        );
    }

    #[test]
    fn geometry_kernel_query_many_default_fails_fast_on_first_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// In-test `GeometryKernel` whose `query` returns `Ok(...)` until the
        /// `fail_after_call` threshold (1-based) is hit, then returns
        /// `QueryError::QueryFailed` for that call. Subsequent calls would
        /// also error if reached, but the trait default's fail-fast collect
        /// must short-circuit before that — the asserted call count proves it.
        struct FailAfterKernel {
            query_calls: AtomicUsize,
            fail_after_call: usize,
            ok_reply: Value,
        }

        impl GeometryKernel for FailAfterKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                unimplemented!("FailAfterKernel only supports query") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn query(&self, _query: &GeometryQuery) -> Result<Value, QueryError> {
                let call_index = self.query_calls.fetch_add(1, Ordering::SeqCst) + 1;
                if call_index >= self.fail_after_call {
                    Err(QueryError::QueryFailed(format!(
                        "synthetic failure on call #{}",
                        call_index
                    )))
                } else {
                    Ok(self.ok_reply.clone())
                }
            }

            fn export(
                &self,
                _handle: GeometryHandleId,
                _format: ExportFormat,
                _writer: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                unimplemented!("FailAfterKernel only supports query") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn tessellate(
                &self,
                _handle: GeometryHandleId,
                _tolerance: f64,
            ) -> Result<Mesh, TessError> {
                unimplemented!("FailAfterKernel only supports query") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }
        }

        // Three queries; the kernel returns Ok on call #1 and Err on call #2.
        // The default `query_many` must short-circuit at call #2 — never
        // issuing call #3 — and return that error.
        let kernel = FailAfterKernel {
            query_calls: AtomicUsize::new(0),
            fail_after_call: 2,
            ok_reply: Value::Real(1.0),
        };
        let queries = vec![
            GeometryQuery::Volume(GeometryHandleId(1)),
            GeometryQuery::SurfaceArea(GeometryHandleId(2)),
            GeometryQuery::EdgeLength(GeometryHandleId(3)),
        ];
        let err = kernel
            .query_many(&queries)
            .expect_err("query_many must propagate the inner error");
        match err {
            QueryError::QueryFailed(msg) => {
                assert!(
                    msg.contains("call #2"),
                    "expected fail-fast at call #2, got {:?}",
                    msg
                );
            }
            other => panic!("expected QueryFailed, got {:?}", other),
        }
        assert_eq!(
            kernel.query_calls.load(Ordering::SeqCst),
            2,
            "fail-fast must stop after the first Err — call #3 must not be issued"
        );
    }

    #[test]
    fn geometry_query_topology_variants_can_be_constructed_and_matched() {
        let adj = GeometryQuery::AdjacentFaces {
            shape: GeometryHandleId(1),
            face_index: 0,
        };
        match &adj {
            GeometryQuery::AdjacentFaces { shape, face_index } => {
                assert_eq!(*shape, GeometryHandleId(1));
                assert_eq!(*face_index, 0);
            }
            _ => panic!("expected AdjacentFaces variant"),
        }

        let shared = GeometryQuery::SharedEdges {
            shape: GeometryHandleId(1),
            face_a: 0,
            face_b: 1,
        };
        match &shared {
            GeometryQuery::SharedEdges {
                shape,
                face_a,
                face_b,
            } => {
                assert_eq!(*shape, GeometryHandleId(1));
                assert_eq!(*face_a, 0);
                assert_eq!(*face_b, 1);
            }
            _ => panic!("expected SharedEdges variant"),
        }
    }

    #[test]
    fn b_rep_kind_face_and_edge_variants_exist() {
        // Construct and pattern-match the BRepKind::Edge variant.
        let edge_repr = BRepKind::Edge;
        match edge_repr {
            BRepKind::Edge => {}
            other => panic!("expected BRepKind::Edge, got {:?}", other),
        }

        // Construct and pattern-match the BRepKind::Face variant.
        let face_repr = BRepKind::Face;
        match face_repr {
            BRepKind::Face => {}
            other => panic!("expected BRepKind::Face, got {:?}", other),
        }

        // Edge and Face must be distinguishable from each other and from
        // existing variants (Wire/Shell/Solid/Compound).
        assert_ne!(BRepKind::Edge, BRepKind::Face);
        assert_ne!(BRepKind::Edge, BRepKind::Wire);
        assert_ne!(BRepKind::Face, BRepKind::Shell);
        assert_ne!(BRepKind::Edge, BRepKind::Solid);
        assert_ne!(BRepKind::Face, BRepKind::Compound);

        // Construct and pattern-match the new GeometryQuery::EdgeLength variant.
        let edge_len = GeometryQuery::EdgeLength(GeometryHandleId(7));
        match &edge_len {
            GeometryQuery::EdgeLength(id) => {
                assert_eq!(*id, GeometryHandleId(7));
            }
            _ => panic!("expected EdgeLength variant"),
        }

        // Construct and pattern-match GeometryQuery::EdgeTangent.
        let edge_tan = GeometryQuery::EdgeTangent(GeometryHandleId(11));
        match &edge_tan {
            GeometryQuery::EdgeTangent(id) => {
                assert_eq!(*id, GeometryHandleId(11));
            }
            _ => panic!("expected EdgeTangent variant"),
        }

        // Construct and pattern-match GeometryQuery::FaceNormal.
        let face_norm = GeometryQuery::FaceNormal(GeometryHandleId(13));
        match &face_norm {
            GeometryQuery::FaceNormal(id) => {
                assert_eq!(*id, GeometryHandleId(13));
            }
            _ => panic!("expected FaceNormal variant"),
        }
    }

    #[test]
    fn brep_kind_vertex_variant_is_pattern_matchable_and_distinct() {
        let v = BRepKind::Vertex;
        match v {
            BRepKind::Vertex => {}
            other => panic!("expected BRepKind::Vertex, got {:?}", other),
        }

        // Vertex must be distinguishable from all other BRepKind variants.
        assert_ne!(BRepKind::Vertex, BRepKind::Edge);
        assert_ne!(BRepKind::Vertex, BRepKind::Face);
        assert_ne!(BRepKind::Vertex, BRepKind::Solid);
        assert_ne!(BRepKind::Vertex, BRepKind::Shell);
        assert_ne!(BRepKind::Vertex, BRepKind::Wire);
        assert_ne!(BRepKind::Vertex, BRepKind::Compound);
    }

    #[test]
    fn closest_point_on_shape_variant_is_constructible_and_matchable() {
        // Pin the shape of the new ClosestPointOnShape variant — the eval-side
        // dispatcher (task 2324) builds and reads back exactly these fields.
        let cp = GeometryQuery::ClosestPointOnShape {
            handle: GeometryHandleId(17),
            px: 1.0,
            py: 2.0,
            pz: 3.0,
        };
        match &cp {
            GeometryQuery::ClosestPointOnShape { handle, px, py, pz } => {
                assert_eq!(*handle, GeometryHandleId(17));
                assert_eq!(*px, 1.0);
                assert_eq!(*py, 2.0);
                assert_eq!(*pz, 3.0);
            }
            _ => panic!("expected ClosestPointOnShape variant"),
        }
    }

    #[test]
    fn point_on_shape_variant_is_constructible_and_matchable() {
        // Pin the shape of the new PointOnShape variant — the dispatcher
        // supplies tolerance from `DEFAULT_POINT_ON_SHAPE_TOLERANCE_M`
        // (= OCCT `Precision::Confusion()`, ~1e-7) by default.
        let pos = GeometryQuery::PointOnShape {
            handle: GeometryHandleId(19),
            px: 4.0,
            py: 5.0,
            pz: 6.0,
            tolerance: super::DEFAULT_POINT_ON_SHAPE_TOLERANCE_M,
        };
        match &pos {
            GeometryQuery::PointOnShape {
                handle,
                px,
                py,
                pz,
                tolerance,
            } => {
                assert_eq!(*handle, GeometryHandleId(19));
                assert_eq!(*px, 4.0);
                assert_eq!(*py, 5.0);
                assert_eq!(*pz, 6.0);
                assert_eq!(*tolerance, super::DEFAULT_POINT_ON_SHAPE_TOLERANCE_M);
            }
            _ => panic!("expected PointOnShape variant"),
        }
    }

    /// Pins the §5.2 tolerance-default value invariant for `contains`:
    /// `DEFAULT_CONTAINS_TOLERANCE_M` must equal `1e-7` AND equal
    /// `DEFAULT_POINT_ON_SHAPE_TOLERANCE_M` (same OCCT `Precision::Confusion()` origin).
    ///
    /// RED until step-4 adds `DEFAULT_CONTAINS_TOLERANCE_M` to this file.
    #[test]
    fn default_contains_tolerance_m_equals_1e_7_and_matches_point_on_shape_tolerance() {
        assert_eq!(
            super::DEFAULT_CONTAINS_TOLERANCE_M,
            1e-7,
            "DEFAULT_CONTAINS_TOLERANCE_M must be 1e-7 (OCCT Precision::Confusion)"
        );
        assert_eq!(
            super::DEFAULT_CONTAINS_TOLERANCE_M,
            super::DEFAULT_POINT_ON_SHAPE_TOLERANCE_M,
            "DEFAULT_CONTAINS_TOLERANCE_M must equal DEFAULT_POINT_ON_SHAPE_TOLERANCE_M \
             per §5.2 tolerance precedent"
        );
    }

    /// Pins the §5.4 capability mapping and stable label for the
    /// `GeoEquiv` variant (task 3613, KGQ-δ, PRD §5.1 + §5.4).
    ///
    /// RED until step-4 adds the `GeometryQuery::GeoEquiv` variant.
    #[test]
    fn geo_equiv_variant_has_brep_and_mesh_capability_and_stable_kind_name() {
        let q = GeometryQuery::GeoEquiv {
            left: GeometryHandleId(1),
            right: GeometryHandleId(2),
            tolerance: 1e-7,
        };
        assert_eq!(
            q.capability_kind(),
            QueryCapability::BRepAndMesh,
            "GeoEquiv must map to QueryCapability::BRepAndMesh per PRD §5.4"
        );
        assert_eq!(
            q.kind_name(),
            "GeoEquiv",
            "kind_name() for GeoEquiv must be the stable token \"GeoEquiv\""
        );
    }

    #[test]
    fn surface_angle_variant_is_constructible_and_matchable() {
        // Pin the shape of the new SurfaceAngle variant — kernel returns
        // the unsigned angle in radians ∈ [0, π].
        let sa = GeometryQuery::SurfaceAngle {
            face_a: GeometryHandleId(23),
            face_b: GeometryHandleId(29),
        };
        match &sa {
            GeometryQuery::SurfaceAngle { face_a, face_b } => {
                assert_eq!(*face_a, GeometryHandleId(23));
                assert_eq!(*face_b, GeometryHandleId(29));
            }
            _ => panic!("expected SurfaceAngle variant"),
        }
    }

    /// RED until step-2 adds `GeometryQuery::CurveCurvatureAt` variant,
    /// `kind_name()` arm, and `capability_kind()` arm.
    ///
    /// Pins (a) `kind_name() == "CurveCurvatureAt"` and (b)
    /// `capability_kind() == QueryCapability::BRepOnly` per PRD §5.4 (KGQ-μ).
    /// World-point at-point form `{handle, px, py, pz}` mirrors FaceNormalAt.
    #[test]
    fn curve_curvature_at_variant_has_brep_only_capability_and_stable_kind_name() {
        let q = GeometryQuery::CurveCurvatureAt {
            handle: GeometryHandleId(1),
            px: 0.0,
            py: 0.0,
            pz: 0.0,
        };
        assert_eq!(
            q.capability_kind(),
            QueryCapability::BRepOnly,
            "CurveCurvatureAt must map to QueryCapability::BRepOnly per PRD §5.4"
        );
        assert_eq!(
            q.kind_name(),
            "CurveCurvatureAt",
            "kind_name() for CurveCurvatureAt must be the stable token \"CurveCurvatureAt\""
        );
    }

    /// RED until step-2 adds `GeometryQuery::SurfaceCurvatureAt` variant,
    /// `kind_name()` arm, and `capability_kind()` arm.
    ///
    /// Pins (a) `kind_name() == "SurfaceCurvatureAt"` and (b)
    /// `capability_kind() == QueryCapability::BRepOnly` per PRD §5.4 (KGQ-μ).
    /// Parametric form `{handle, u, v}` mirrors the existing curvature_at(face,u,v).
    #[test]
    fn surface_curvature_at_variant_has_brep_only_capability_and_stable_kind_name() {
        let q = GeometryQuery::SurfaceCurvatureAt {
            handle: GeometryHandleId(1),
            u: 0.0,
            v: 0.0,
        };
        assert_eq!(
            q.capability_kind(),
            QueryCapability::BRepOnly,
            "SurfaceCurvatureAt must map to QueryCapability::BRepOnly per PRD §5.4"
        );
        assert_eq!(
            q.kind_name(),
            "SurfaceCurvatureAt",
            "kind_name() for SurfaceCurvatureAt must be the stable token \"SurfaceCurvatureAt\""
        );
    }

    #[test]
    fn debug_assert_query_many_invariant_passes_when_lengths_match() {
        // Empty batch: the boundary case most likely to expose an off-by-one
        // bug if the helper's comparison were inverted.
        debug_assert_query_many_invariant(&[] as &[GeometryQuery], &[] as &[Value]);

        // Single-element batch.
        debug_assert_query_many_invariant(
            &[GeometryQuery::Volume(GeometryHandleId(1))],
            &[Value::Real(0.0)],
        );

        // Multi-element batch.
        debug_assert_query_many_invariant(
            &[
                GeometryQuery::Volume(GeometryHandleId(1)),
                GeometryQuery::Volume(GeometryHandleId(2)),
                GeometryQuery::Volume(GeometryHandleId(3)),
            ],
            &[Value::Real(0.0), Value::Real(0.0), Value::Real(0.0)],
        );
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "query_many length invariant")]
    fn debug_assert_query_many_invariant_panics_on_length_mismatch() {
        let queries = vec![
            GeometryQuery::Volume(GeometryHandleId(1)),
            GeometryQuery::Volume(GeometryHandleId(2)),
            GeometryQuery::Volume(GeometryHandleId(3)),
        ];
        let reply = vec![Value::Real(0.0), Value::Real(0.0)];
        debug_assert_query_many_invariant(&queries, &reply);
    }

    // ------------------------------------------------------------------
    // v0.2 persistent-naming-v2 — task 1 (#2590) tests
    // Migrated to the structured FeatureId enum (task 4806 / P1 α).
    // ------------------------------------------------------------------

    #[test]
    fn feature_id_realization_constructs_and_displays() {
        let fid = FeatureId::realization("Bracket", 0);
        assert_eq!(format!("{}", fid), "Bracket#realization[0]");
        // pinned Display grammar for a non-zero index too.
        assert_eq!(
            format!("{}", FeatureId::realization("Foo", 3)),
            "Foo#realization[3]"
        );
    }

    #[test]
    fn feature_id_realization_accessors_return_entity_and_index() {
        let fid = FeatureId::realization("Bracket", 3);
        assert_eq!(fid.entity(), "Bracket");
        assert_eq!(fid.index(), 3);
    }

    #[test]
    fn feature_id_from_realization_node_id_is_lossless() {
        use reify_core::identity::RealizationNodeId;
        let node = RealizationNodeId::new("Bracket", 2);
        let fid = FeatureId::from(&node);
        // I1: From<&RealizationNodeId> is lossless — entity()/index() recover the
        // source node's fields and Display matches the node's Display.
        assert_eq!(fid.entity(), node.entity);
        assert_eq!(fid.index(), node.index);
        assert_eq!(format!("{}", fid), format!("{}", node));
        assert_eq!(fid, FeatureId::realization("Bracket", 2));
    }

    #[test]
    fn feature_id_equality_and_hash_are_structural() {
        use std::collections::HashMap;
        let a = FeatureId::realization("Foo", 1);
        let b = FeatureId::realization("Foo", 1);
        let c = FeatureId::realization("Foo", 2); // differing index
        let d = FeatureId::realization("Bar", 1); // differing entity
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);

        let mut map: HashMap<FeatureId, u32> = HashMap::new();
        map.insert(a.clone(), 7);
        // `b` is structurally equal => same bucket; `c`/`d` differ.
        assert_eq!(map.get(&b), Some(&7));
        assert_eq!(map.get(&c), None);
        assert_eq!(map.get(&d), None);
    }

    #[test]
    fn feature_id_clone_preserves_value() {
        let a = FeatureId::realization("Bracket", 0);
        let b = a.clone();
        assert_eq!(a, b);
        assert_eq!(format!("{}", a), format!("{}", b));
    }

    // --- task 3033 (T20): derived-geometry naming sub-vocabulary ---
    // PRD `docs/prds/v0_4/structural-analysis-shells.md` line 81 pins the
    // derived-geometry naming form `<parent>/mid_surface`. Now a structured
    // `Derived { kind: MidSurface }`; entity()/index() walk to the Realization
    // root (B1/B2) and Display still composes via the parent (B3).

    #[test]
    fn feature_id_derived_mid_surface_nests_and_preserves_root() {
        let parent = FeatureId::realization("Bracket", 0);
        let mid = FeatureId::derived_mid_surface(&parent);
        // Pinned Display grammar: parent Display + "/mid_surface".
        assert_eq!(format!("{}", mid), "Bracket#realization[0]/mid_surface");
        // B1/B2: entity()/index() walk through the Derived wrapper to the root.
        assert_eq!(mid.entity(), "Bracket");
        assert_eq!(mid.index(), 0);
        // Structural equality with an independently-constructed Derived.
        assert_eq!(
            mid,
            FeatureId::derived_mid_surface(&FeatureId::realization("Bracket", 0))
        );
        // A Derived is structurally distinct from its Realization root.
        assert_ne!(mid, parent);

        // Nested derivation composes via Display (not a single-shot suffix).
        let nested = FeatureId::derived_mid_surface(&mid);
        assert_eq!(
            format!("{}", nested),
            "Bracket#realization[0]/mid_surface/mid_surface"
        );
        assert_eq!(nested.entity(), "Bracket");
        assert_eq!(nested.index(), 0);
        assert_ne!(nested, mid);
    }

    // --- task 4806 (P1 α): FeatureId FromStr / TryFrom (B3 round-trip, B4 reject) ---

    #[test]
    fn feature_id_from_str_round_trips_display() {
        use std::str::FromStr;
        let cases = [
            FeatureId::realization("Foo", 3),
            FeatureId::derived_mid_surface(&FeatureId::realization("Foo", 3)),
            FeatureId::derived_mid_surface(&FeatureId::derived_mid_surface(
                &FeatureId::realization("Foo", 3),
            )),
        ];
        for x in cases {
            let s = x.to_string();
            // I2/B3: from_str is the exact inverse of Display.
            assert_eq!(FeatureId::from_str(&s), Ok(x.clone()), "from_str({s:?})");
            // TryFrom<&str> agrees with from_str.
            assert_eq!(
                FeatureId::try_from(s.as_str()),
                Ok(x.clone()),
                "try_from({s:?})"
            );
            // and .parse() (the FromStr entry point) too.
            assert_eq!(s.parse::<FeatureId>(), Ok(x));
        }
    }

    #[test]
    fn feature_id_from_str_rejects_malformed() {
        use std::str::FromStr;
        for bad in [
            "",                       // empty
            "Foo",                    // root not realization-shaped
            "Foo#realization[]",      // empty index
            "Foo/mid_surface",        // root not realization-shaped
            "x#realization[0]/bogus", // unknown derived step
        ] {
            assert!(FeatureId::from_str(bad).is_err(), "expected Err for {bad:?}");
            assert!(FeatureId::try_from(bad).is_err(), "expected Err for {bad:?}");
        }
    }

    #[test]
    fn feature_id_from_str_error_variants() {
        use std::str::FromStr;
        // Empty input.
        assert_eq!(FeatureId::from_str(""), Err(FeatureIdParseError::Empty));
        // A non-"/mid_surface" derived suffix is an unknown derived kind.
        assert_eq!(
            FeatureId::from_str("Foo#realization[0]/bogus"),
            Err(FeatureIdParseError::UnknownDerivedKind)
        );
        // A root that is not realization-shaped is a bad realization.
        assert_eq!(
            FeatureId::from_str("Foo"),
            Err(FeatureIdParseError::BadRealization)
        );
    }

    // --- task 4806 (P1 α): FeatureId::content_hash_bytes golden (B5) ---
    // A frozen, append-only serialization contract (mirrors Role::content_hash_bytes).
    // The expected bytes are derived directly from the pinned spec, not guessed.

    #[test]
    fn feature_id_content_hash_bytes_golden() {
        // Realization("Foo", 3): tag 0x00, u32-LE len=3, b"Foo", u32-LE index=3.
        let realization = FeatureId::realization("Foo", 3);
        let expected_realization: Vec<u8> = vec![
            0x00, // Realization variant tag
            0x03, 0x00, 0x00, 0x00, // entity length (u32-LE)
            b'F', b'o', b'o', // entity bytes
            0x03, 0x00, 0x00, 0x00, // realization index (u32-LE)
        ];
        assert_eq!(realization.content_hash_bytes(), expected_realization);

        // Derived(MidSurface) of the above: tag 0x01, DerivedKind tag 0x00,
        // then the Realization encoding recursively.
        let derived = FeatureId::derived_mid_surface(&realization);
        let mut expected_derived: Vec<u8> = vec![0x01, 0x00];
        expected_derived.extend_from_slice(&expected_realization);
        assert_eq!(derived.content_hash_bytes(), expected_derived);

        // Identical structures hash identically.
        assert_eq!(
            FeatureId::realization("Foo", 3).content_hash_bytes(),
            realization.content_hash_bytes()
        );

        // Changing the entity, the index, or wrapping in Derived changes the bytes.
        assert_ne!(
            FeatureId::realization("Bar", 3).content_hash_bytes(),
            realization.content_hash_bytes()
        );
        assert_ne!(
            FeatureId::realization("Foo", 4).content_hash_bytes(),
            realization.content_hash_bytes()
        );
        assert_ne!(derived.content_hash_bytes(), realization.content_hash_bytes());
    }

    #[test]
    fn role_cap_top_and_bottom_are_distinct() {
        assert_ne!(Role::Cap(CapKind::Top), Role::Cap(CapKind::Bottom));
    }

    #[test]
    fn role_side_and_new_edge_are_distinct() {
        assert_ne!(Role::Side, Role::NewEdge);
    }

    #[test]
    fn role_cap_top_differs_from_side() {
        assert_ne!(Role::Cap(CapKind::Top), Role::Side);
    }

    #[test]
    fn role_debug_includes_variant_name() {
        let dbg_top = format!("{:?}", Role::Cap(CapKind::Top));
        let dbg_side = format!("{:?}", Role::Side);
        let dbg_new_edge = format!("{:?}", Role::NewEdge);
        assert!(dbg_top.contains("Cap"), "expected Cap in {dbg_top}");
        assert!(dbg_top.contains("Top"), "expected Top in {dbg_top}");
        assert!(dbg_side.contains("Side"), "expected Side in {dbg_side}");
        assert!(
            dbg_new_edge.contains("NewEdge"),
            "expected NewEdge in {dbg_new_edge}"
        );
    }

    #[test]
    #[allow(clippy::clone_on_copy)] // intentional: exercises Clone impl on a Copy type
    fn role_clone_preserves_identity() {
        let r = Role::Cap(CapKind::Bottom);
        let s = r;
        assert_eq!(r, s);
        let copy = r.clone();
        assert_eq!(r, copy);
    }

    // --- task 5a (#2573): new Role + CapKind variants for revolve ---

    #[test]
    fn cap_kind_start_and_end_are_distinct() {
        assert_ne!(CapKind::Start, CapKind::End);
    }

    #[test]
    fn cap_kind_start_and_end_differ_from_top_and_bottom() {
        // Per design decision: Top/Bottom is gravitational orientation
        // (extrude convention); Start/End is parametric sequence (revolve
        // angle convention). All four must be pairwise distinct.
        assert_ne!(CapKind::Start, CapKind::Top);
        assert_ne!(CapKind::Start, CapKind::Bottom);
        assert_ne!(CapKind::End, CapKind::Top);
        assert_ne!(CapKind::End, CapKind::Bottom);
    }

    #[test]
    fn cap_kind_start_and_end_debug_format() {
        let dbg_start = format!("{:?}", CapKind::Start);
        let dbg_end = format!("{:?}", CapKind::End);
        assert!(dbg_start.contains("Start"), "expected Start in {dbg_start}");
        assert!(dbg_end.contains("End"), "expected End in {dbg_end}");
    }

    #[test]
    #[allow(clippy::clone_on_copy)] // intentional: exercises Clone impl on a Copy type
    fn cap_kind_start_and_end_clone_round_trips() {
        let s = CapKind::Start;
        let s_copy = s;
        assert_eq!(s, s_copy);
        let s_clone = s.clone();
        assert_eq!(s, s_clone);

        let e = CapKind::End;
        let e_copy = e;
        assert_eq!(e, e_copy);
        let e_clone = e.clone();
        assert_eq!(e, e_clone);
    }

    #[test]
    fn role_revolved_face_and_axis_face_are_distinct() {
        assert_ne!(Role::RevolvedFace, Role::AxisFace);
    }

    #[test]
    fn role_revolved_face_differs_from_side_and_caps() {
        // RevolvedFace is the per-op distinguisher for revolve lateral faces;
        // it must not collide with Side (extrude lateral) or any Cap variant.
        assert_ne!(Role::RevolvedFace, Role::Side);
        assert_ne!(Role::RevolvedFace, Role::NewEdge);
        assert_ne!(Role::RevolvedFace, Role::Cap(CapKind::Top));
        assert_ne!(Role::RevolvedFace, Role::Cap(CapKind::Bottom));
        assert_ne!(Role::RevolvedFace, Role::Cap(CapKind::Start));
        assert_ne!(Role::RevolvedFace, Role::Cap(CapKind::End));
    }

    #[test]
    fn role_axis_face_differs_from_side_and_caps() {
        // AxisFace is reserved for axis-touching faces (revolve only); it
        // must be distinct from every other variant including RevolvedFace.
        assert_ne!(Role::AxisFace, Role::Side);
        assert_ne!(Role::AxisFace, Role::NewEdge);
        assert_ne!(Role::AxisFace, Role::Cap(CapKind::Top));
        assert_ne!(Role::AxisFace, Role::Cap(CapKind::Bottom));
        assert_ne!(Role::AxisFace, Role::Cap(CapKind::Start));
        assert_ne!(Role::AxisFace, Role::Cap(CapKind::End));
    }

    #[test]
    fn role_cap_start_and_cap_end_distinct_from_existing_caps() {
        assert_ne!(Role::Cap(CapKind::Start), Role::Cap(CapKind::End));
        assert_ne!(Role::Cap(CapKind::Start), Role::Cap(CapKind::Top));
        assert_ne!(Role::Cap(CapKind::End), Role::Cap(CapKind::Bottom));
    }

    #[test]
    fn role_revolved_face_and_axis_face_debug_format() {
        let dbg_rf = format!("{:?}", Role::RevolvedFace);
        let dbg_af = format!("{:?}", Role::AxisFace);
        assert!(
            dbg_rf.contains("RevolvedFace"),
            "expected RevolvedFace in {dbg_rf}"
        );
        assert!(dbg_af.contains("AxisFace"), "expected AxisFace in {dbg_af}");
    }

    #[test]
    fn role_corner_vertex_distinguishes_all_eight_box_corners() {
        use std::collections::HashSet;
        let mut set: HashSet<Role> = HashSet::new();
        for x in [AxisSign::Pos, AxisSign::Neg] {
            for y in [AxisSign::Pos, AxisSign::Neg] {
                for z in [AxisSign::Pos, AxisSign::Neg] {
                    set.insert(Role::CornerVertex { x, y, z });
                }
            }
        }
        assert_eq!(
            set.len(),
            8,
            "8 sign-combo corners must be distinct Role values"
        );

        // Distinct from CapCornerVertex
        assert_ne!(
            Role::CornerVertex {
                x: AxisSign::Pos,
                y: AxisSign::Pos,
                z: AxisSign::Pos
            },
            Role::CapCornerVertex { face: CapKind::Top },
        );
        // Distinct from pre-existing Role variants
        assert_ne!(
            Role::CornerVertex {
                x: AxisSign::Pos,
                y: AxisSign::Pos,
                z: AxisSign::Pos
            },
            Role::Side,
        );
        assert_ne!(
            Role::CornerVertex {
                x: AxisSign::Pos,
                y: AxisSign::Pos,
                z: AxisSign::Pos
            },
            Role::NewEdge,
        );
        assert_ne!(
            Role::CornerVertex {
                x: AxisSign::Pos,
                y: AxisSign::Pos,
                z: AxisSign::Pos
            },
            Role::RevolvedFace,
        );
    }

    #[test]
    fn role_cap_corner_vertex_distinguishes_all_four_cap_faces() {
        use std::collections::HashSet;
        let cap_kinds = [CapKind::Top, CapKind::Bottom, CapKind::Start, CapKind::End];
        let set: HashSet<Role> = cap_kinds
            .iter()
            .map(|f| Role::CapCornerVertex { face: *f })
            .collect();
        assert_eq!(
            set.len(),
            4,
            "4 CapKind variants must yield 4 distinct CapCornerVertex roles"
        );

        // Distinct from CornerVertex
        assert_ne!(
            Role::CapCornerVertex { face: CapKind::Top },
            Role::CornerVertex {
                x: AxisSign::Pos,
                y: AxisSign::Pos,
                z: AxisSign::Pos
            },
        );
        // Distinct from pre-existing Role variants
        assert_ne!(Role::CapCornerVertex { face: CapKind::Top }, Role::Side);
        assert_ne!(Role::CapCornerVertex { face: CapKind::Top }, Role::NewEdge);
        assert_ne!(
            Role::CapCornerVertex { face: CapKind::Top },
            Role::RevolvedFace
        );
    }

    #[test]
    #[allow(clippy::clone_on_copy)] // intentional: exercises Clone impl on a Copy type
    fn role_revolved_face_and_axis_face_clone_round_trips() {
        let r = Role::RevolvedFace;
        let r_copy = r;
        assert_eq!(r, r_copy);
        let r_clone = r.clone();
        assert_eq!(r, r_clone);

        let a = Role::AxisFace;
        let a_copy = a;
        assert_eq!(a, a_copy);
        let a_clone = a.clone();
        assert_eq!(a, a_clone);
    }

    // --- task 5a (#2573): SweepOpHistoryRecords (single-parent sweep ops) ---

    #[test]
    fn sweep_op_history_records_default_is_empty() {
        let records = SweepOpHistoryRecords::default();
        assert!(records.face_modified.is_empty());
        assert!(records.face_generated.is_empty());
        assert!(records.face_deleted.is_empty());
        assert!(records.edge_modified.is_empty());
        assert!(records.edge_generated.is_empty());
        assert!(records.edge_deleted.is_empty());
        assert!(records.start_cap_face_indices.is_empty());
        assert!(records.end_cap_face_indices.is_empty());
    }

    #[test]
    fn sweep_op_history_records_construct_with_all_vec_fields() {
        // Smoke-test that every field is a populated `Vec<...>` of the expected
        // record type. Mirrors the BooleanOpHistoryRecords field shape but with
        // explicit cap-index lists for caps (Modified/Generated alone do not
        // identify which faces are caps; the cap lists come from
        // BRepBuilderAPI_Sweep::FirstShape()/LastShape()).
        let records = SweepOpHistoryRecords {
            silent_drop_count: 0,
            face_modified: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 1,
                result_subshape_index: 2,
            }],
            face_generated: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 0,
                result_subshape_index: 7,
            }],
            face_deleted: vec![DeletedRecord {
                parent_index: 0,
                parent_subshape_index: 9,
            }],
            edge_modified: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 3,
                result_subshape_index: 4,
            }],
            edge_generated: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 5,
                result_subshape_index: 6,
            }],
            edge_deleted: vec![DeletedRecord {
                parent_index: 0,
                parent_subshape_index: 8,
            }],
            start_cap_face_indices: vec![5, 6],
            end_cap_face_indices: vec![7],
            unsynthesized_profile_edge_count: 0,
            duplicate_parent_subshape_index_count: 0,
        };
        assert_eq!(records.face_modified.len(), 1);
        assert_eq!(records.face_generated.len(), 1);
        assert_eq!(records.face_deleted.len(), 1);
        assert_eq!(records.edge_modified.len(), 1);
        assert_eq!(records.edge_generated.len(), 1);
        assert_eq!(records.edge_deleted.len(), 1);
        assert_eq!(records.start_cap_face_indices, vec![5_u32, 6]);
        assert_eq!(records.end_cap_face_indices, vec![7_u32]);
    }

    #[test]
    fn sweep_op_history_records_clone_preserves_value() {
        let records = SweepOpHistoryRecords {
            silent_drop_count: 0,
            face_modified: Vec::new(),
            face_generated: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 0,
                result_subshape_index: 7,
            }],
            face_deleted: Vec::new(),
            edge_modified: Vec::new(),
            edge_generated: Vec::new(),
            edge_deleted: Vec::new(),
            start_cap_face_indices: vec![5],
            end_cap_face_indices: vec![6],
            unsynthesized_profile_edge_count: 0,
            duplicate_parent_subshape_index_count: 0,
        };
        let cloned = records.clone();
        assert_eq!(records, cloned);
        assert_eq!(cloned.start_cap_face_indices, vec![5_u32]);
        assert_eq!(cloned.end_cap_face_indices, vec![6_u32]);
    }

    #[test]
    fn sweep_op_history_records_full_revolution_has_empty_cap_lists() {
        // For a full-2π revolve, FirstShape() and LastShape() reference the
        // same closed surface; the FFI layer leaves both cap lists empty in
        // that case. The record type allows expressing this directly.
        let records = SweepOpHistoryRecords {
            face_generated: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 0,
                result_subshape_index: 0,
            }],
            ..SweepOpHistoryRecords::default()
        };
        assert!(records.start_cap_face_indices.is_empty());
        assert!(records.end_cap_face_indices.is_empty());
        assert_eq!(records.face_generated.len(), 1);
    }

    // --- task 5a (#2573): AttributeHistory enum + execute_with_history default ---

    #[test]
    fn attribute_history_variants_construct_and_match() {
        // None — used by non-OCCT kernels and non-attributable ops.
        let none = AttributeHistory::None;
        match &none {
            AttributeHistory::None => {}
            _ => panic!("expected AttributeHistory::None"),
        }

        // Extrude — wraps SweepOpHistoryRecords.
        let extrude = AttributeHistory::Extrude(SweepOpHistoryRecords {
            start_cap_face_indices: vec![5],
            end_cap_face_indices: vec![6],
            ..SweepOpHistoryRecords::default()
        });
        match &extrude {
            AttributeHistory::Extrude(records) => {
                assert_eq!(records.start_cap_face_indices, vec![5_u32]);
                assert_eq!(records.end_cap_face_indices, vec![6_u32]);
            }
            _ => panic!("expected AttributeHistory::Extrude"),
        }

        // Revolve — same shape as Extrude but a distinct variant so the
        // dispatch site can route per-op.
        let revolve = AttributeHistory::Revolve(SweepOpHistoryRecords::default());
        match &revolve {
            AttributeHistory::Revolve(records) => {
                assert!(records.start_cap_face_indices.is_empty());
                assert!(records.end_cap_face_indices.is_empty());
            }
            _ => panic!("expected AttributeHistory::Revolve"),
        }
    }

    #[test]
    fn attribute_history_variants_are_distinct_via_partial_eq() {
        let none = AttributeHistory::None;
        let extrude = AttributeHistory::Extrude(SweepOpHistoryRecords::default());
        let revolve = AttributeHistory::Revolve(SweepOpHistoryRecords::default());

        assert_ne!(none, extrude);
        assert_ne!(none, revolve);
        // Same SweepOpHistoryRecords payload, different enum tag → !=.
        assert_ne!(extrude, revolve);
    }

    #[test]
    fn attribute_history_clone_round_trips() {
        let extrude = AttributeHistory::Extrude(SweepOpHistoryRecords {
            start_cap_face_indices: vec![1, 2],
            end_cap_face_indices: vec![3],
            ..SweepOpHistoryRecords::default()
        });
        let cloned = extrude.clone();
        assert_eq!(extrude, cloned);
    }

    #[test]
    fn attribute_history_debug_includes_variant_name() {
        let dbg = format!("{:?}", AttributeHistory::None);
        assert!(dbg.contains("None"), "expected None in {dbg}");
        let dbg = format!(
            "{:?}",
            AttributeHistory::Extrude(SweepOpHistoryRecords::default())
        );
        assert!(dbg.contains("Extrude"), "expected Extrude in {dbg}");
        let dbg = format!(
            "{:?}",
            AttributeHistory::Revolve(SweepOpHistoryRecords::default())
        );
        assert!(dbg.contains("Revolve"), "expected Revolve in {dbg}");
    }

    #[test]
    fn geometry_kernel_execute_with_history_default_returns_none_history() {
        // Verify that the default `execute_with_history` impl on `GeometryKernel`
        // forwards to `execute(op)?` and pairs the resulting handle with
        // `AttributeHistory::None`. Non-OCCT/non-overriding kernels and
        // non-attributable ops must route through this default unchanged.
        struct ExecuteOnlyKernel {
            next_id: u64,
        }

        impl GeometryKernel for ExecuteOnlyKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                let id = self.next_id;
                self.next_id += 1;
                Ok(GeometryHandle {
                    id: GeometryHandleId(id),
                    repr: Some(BRepKind::Solid),
                })
            }

            fn query(&self, _query: &GeometryQuery) -> Result<Value, QueryError> {
                unimplemented!("ExecuteOnlyKernel only supports execute") // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn export(
                &self,
                _handle: GeometryHandleId,
                _format: ExportFormat,
                _writer: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn tessellate(
                &self,
                _handle: GeometryHandleId,
                _tolerance: f64,
            ) -> Result<Mesh, TessError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }
        }

        let mut kernel = ExecuteOnlyKernel { next_id: 1 };

        // Non-attributable op — expect None.
        let op = GeometryOp::Sphere {
            radius: Value::Real(1.0),
        };
        let (handle, history) = kernel
            .execute_with_history(&op)
            .expect("execute_with_history default must succeed when execute does");
        assert_eq!(handle.id, GeometryHandleId(1));
        assert_eq!(history, AttributeHistory::None);

        // Attributable op (Extrude) — default impl still returns None because
        // the kernel does not override execute_with_history. Overriding kernels
        // (OcctKernelHandle, step-8/10) supply the Extrude/Revolve variant.
        let op = GeometryOp::Extrude {
            profile: GeometryHandleId(99),
            distance: Value::Real(5.0),
        };
        let (handle, history) = kernel
            .execute_with_history(&op)
            .expect("default impl must succeed for any GeometryOp execute supports");
        assert_eq!(handle.id, GeometryHandleId(2));
        assert_eq!(history, AttributeHistory::None);

        // Same for Revolve.
        let op = GeometryOp::Revolve {
            profile: GeometryHandleId(99),
            axis_origin: [0.0, 0.0, 0.0],
            axis_dir: [0.0, 0.0, 1.0],
            angle_rad: std::f64::consts::PI,
        };
        let (handle, history) = kernel.execute_with_history(&op).unwrap();
        assert_eq!(handle.id, GeometryHandleId(3));
        assert_eq!(history, AttributeHistory::None);
    }

    #[test]
    fn geometry_kernel_execute_with_history_default_propagates_execute_error() {
        struct AlwaysFailKernel;

        impl GeometryKernel for AlwaysFailKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                Err(GeometryError::OperationFailed("simulated".into()))
            }

            fn query(&self, _query: &GeometryQuery) -> Result<Value, QueryError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn export(
                &self,
                _handle: GeometryHandleId,
                _format: ExportFormat,
                _writer: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn tessellate(
                &self,
                _handle: GeometryHandleId,
                _tolerance: f64,
            ) -> Result<Mesh, TessError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }
        }

        let mut kernel = AlwaysFailKernel;
        let op = GeometryOp::Sphere {
            radius: Value::Real(1.0),
        };
        let err = kernel
            .execute_with_history(&op)
            .expect_err("execute_with_history must propagate execute errors");
        match err {
            GeometryError::OperationFailed(msg) => assert!(msg.contains("simulated")),
            other => panic!("expected OperationFailed, got {:?}", other),
        }
    }

    // --- task 5b (#2619): SweptFace + LoftedFace Role variants ---

    #[test]
    fn role_swept_face_and_lofted_face_are_distinct() {
        assert_ne!(Role::SweptFace, Role::LoftedFace);
    }

    #[test]
    fn role_swept_face_differs_from_existing_variants() {
        // SweptFace is the per-op distinguisher for `GeometryOp::Sweep`
        // lateral faces; it must not collide with Side (extrude lateral),
        // RevolvedFace (revolve lateral), AxisFace, NewEdge, or any Cap.
        assert_ne!(Role::SweptFace, Role::Side);
        assert_ne!(Role::SweptFace, Role::NewEdge);
        assert_ne!(Role::SweptFace, Role::RevolvedFace);
        assert_ne!(Role::SweptFace, Role::AxisFace);
        assert_ne!(Role::SweptFace, Role::Cap(CapKind::Top));
        assert_ne!(Role::SweptFace, Role::Cap(CapKind::Bottom));
        assert_ne!(Role::SweptFace, Role::Cap(CapKind::Start));
        assert_ne!(Role::SweptFace, Role::Cap(CapKind::End));
    }

    #[test]
    fn role_lofted_face_differs_from_existing_variants() {
        // LoftedFace is the per-op distinguisher for `GeometryOp::Loft`
        // lateral faces; it must be distinct from every other variant.
        assert_ne!(Role::LoftedFace, Role::Side);
        assert_ne!(Role::LoftedFace, Role::NewEdge);
        assert_ne!(Role::LoftedFace, Role::RevolvedFace);
        assert_ne!(Role::LoftedFace, Role::AxisFace);
        assert_ne!(Role::LoftedFace, Role::Cap(CapKind::Top));
        assert_ne!(Role::LoftedFace, Role::Cap(CapKind::Bottom));
        assert_ne!(Role::LoftedFace, Role::Cap(CapKind::Start));
        assert_ne!(Role::LoftedFace, Role::Cap(CapKind::End));
    }

    #[test]
    fn role_swept_face_and_lofted_face_debug_format() {
        let dbg_sf = format!("{:?}", Role::SweptFace);
        let dbg_lf = format!("{:?}", Role::LoftedFace);
        assert!(
            dbg_sf.contains("SweptFace"),
            "expected SweptFace in {dbg_sf}"
        );
        assert!(
            dbg_lf.contains("LoftedFace"),
            "expected LoftedFace in {dbg_lf}"
        );
    }

    #[test]
    #[allow(clippy::clone_on_copy)] // intentional: exercises Clone impl on a Copy type
    fn role_swept_face_and_lofted_face_clone_round_trips() {
        let s = Role::SweptFace;
        let s_copy = s;
        assert_eq!(s, s_copy);
        let s_clone = s.clone();
        assert_eq!(s, s_clone);

        let l = Role::LoftedFace;
        let l_copy = l;
        assert_eq!(l, l_copy);
        let l_clone = l.clone();
        assert_eq!(l, l_clone);
    }

    #[test]
    fn role_swept_face_and_lofted_face_are_hash() {
        // Hash bound is required because TopologyAttributeTable keys are
        // GeometryHandleId but selector resolvers can group by role; assert
        // by exercising HashSet membership.
        use std::collections::HashSet;
        let mut roles: HashSet<Role> = HashSet::new();
        roles.insert(Role::SweptFace);
        roles.insert(Role::LoftedFace);
        assert!(roles.contains(&Role::SweptFace));
        assert!(roles.contains(&Role::LoftedFace));
    }

    // --- task 3033 (T20): MidSurfaceFace + MidSurfaceEdge Role variants ---

    #[test]
    fn role_mid_surface_face_and_edge_variants_are_distinct_from_each_other_and_existing_variants()
    {
        // Pairwise distinctness: the two new variants must differ from
        // each other AND from every existing Role variant. Mirrors the
        // discipline of the SweptFace/LoftedFace distinctness suite.
        // (Hash/Copy/Debug bounds are guaranteed by the `#[derive(...)]`
        // attribute on `Role` and don't need behavioral assertions here.)
        assert_ne!(Role::MidSurfaceFace, Role::MidSurfaceEdge);
        for existing in [
            Role::Cap(CapKind::Top),
            Role::Cap(CapKind::Bottom),
            Role::Cap(CapKind::Start),
            Role::Cap(CapKind::End),
            Role::Side,
            Role::NewEdge,
            Role::RevolvedFace,
            Role::AxisFace,
            Role::SweptFace,
            Role::LoftedFace,
        ] {
            assert_ne!(Role::MidSurfaceFace, existing);
            assert_ne!(Role::MidSurfaceEdge, existing);
        }
    }

    // --- task 4536 amendment: Role::content_hash_bytes stable encoding ---

    #[test]
    fn role_content_hash_bytes_are_distinct_deterministic_and_frozen() {
        use std::collections::HashSet;

        // One representative of every variant (every payload value enumerated),
        // mirroring the distinctness discipline above. This list is the proof
        // that `content_hash_bytes` is injective across the whole `Role` space —
        // the property the selector content hash relies on.
        let all = [
            Role::Cap(CapKind::Top),
            Role::Cap(CapKind::Bottom),
            Role::Cap(CapKind::Start),
            Role::Cap(CapKind::End),
            Role::Side,
            Role::NewEdge,
            Role::RevolvedFace,
            Role::AxisFace,
            Role::SweptFace,
            Role::LoftedFace,
            Role::MidSurfaceFace,
            Role::MidSurfaceEdge,
            Role::CornerVertex {
                x: AxisSign::Pos,
                y: AxisSign::Neg,
                z: AxisSign::Pos,
            },
            Role::CornerVertex {
                x: AxisSign::Neg,
                y: AxisSign::Pos,
                z: AxisSign::Neg,
            },
            Role::CapCornerVertex { face: CapKind::Top },
            Role::CapCornerVertex { face: CapKind::End },
            Role::LocalFeatureFace,
        ];

        // (1) Deterministic: the encoding does not depend on call-site state.
        for r in &all {
            assert_eq!(r.content_hash_bytes(), r.content_hash_bytes());
        }

        // (2) Injective: no two distinct Role values collide on their bytes.
        let mut seen: HashSet<[u8; 4]> = HashSet::new();
        for r in &all {
            assert!(
                seen.insert(r.content_hash_bytes()),
                "content_hash_bytes collision for {r:?}: {:?}",
                r.content_hash_bytes()
            );
        }

        // (3) Frozen contract for the roles this task's selectors address. These
        // exact bytes are a serialization contract — a deliberate edit, never an
        // incidental rename, may change them (see the INVARIANT doc).
        assert_eq!(Role::MidSurfaceFace.content_hash_bytes(), [7, 0, 0, 0]);
        assert_eq!(Role::MidSurfaceEdge.content_hash_bytes(), [8, 0, 0, 0]);
    }

    // --- task 5b (#2619): LoftOpHistoryRecords (multi-parent loft op) ---

    #[test]
    fn loft_op_history_records_default_is_empty() {
        let records = LoftOpHistoryRecords::default();
        assert!(records.face_modified.is_empty());
        assert!(records.face_generated.is_empty());
        assert!(records.face_deleted.is_empty());
        assert!(records.edge_modified.is_empty());
        assert!(records.edge_generated.is_empty());
        assert!(records.edge_deleted.is_empty());
        assert!(records.start_cap_face_indices.is_empty());
        assert!(records.end_cap_face_indices.is_empty());
    }

    #[test]
    fn loft_op_history_records_construct_with_all_vec_fields() {
        // For loft, parent_index = section index (0..N-1 across N profiles).
        // Field shape mirrors SweepOpHistoryRecords without the diagnostic
        // counters (those are revolve-synthesis-specific).
        let records = LoftOpHistoryRecords {
            face_modified: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 1,
                result_subshape_index: 2,
            }],
            face_generated: vec![
                HistoryRecord {
                    parent_index: 0,
                    parent_subshape_index: 0,
                    result_subshape_index: 4,
                },
                HistoryRecord {
                    parent_index: 1,
                    parent_subshape_index: 0,
                    result_subshape_index: 5,
                },
            ],
            face_deleted: vec![DeletedRecord {
                parent_index: 0,
                parent_subshape_index: 9,
            }],
            edge_modified: vec![HistoryRecord {
                parent_index: 1,
                parent_subshape_index: 3,
                result_subshape_index: 4,
            }],
            edge_generated: vec![HistoryRecord {
                parent_index: 0,
                parent_subshape_index: 5,
                result_subshape_index: 6,
            }],
            edge_deleted: vec![DeletedRecord {
                parent_index: 1,
                parent_subshape_index: 8,
            }],
            start_cap_face_indices: vec![5, 6],
            end_cap_face_indices: vec![7],
        };
        assert_eq!(records.face_modified.len(), 1);
        assert_eq!(records.face_generated.len(), 2);
        assert_eq!(records.face_deleted.len(), 1);
        assert_eq!(records.edge_modified.len(), 1);
        assert_eq!(records.edge_generated.len(), 1);
        assert_eq!(records.edge_deleted.len(), 1);
        assert_eq!(records.start_cap_face_indices, vec![5_u32, 6]);
        assert_eq!(records.end_cap_face_indices, vec![7_u32]);
        // Confirm parent_index distinguishes sections.
        assert_eq!(records.face_generated[0].parent_index, 0);
        assert_eq!(records.face_generated[1].parent_index, 1);
    }

    #[test]
    fn loft_op_history_records_clone_preserves_value() {
        let records = LoftOpHistoryRecords {
            face_modified: Vec::new(),
            face_generated: vec![HistoryRecord {
                parent_index: 1,
                parent_subshape_index: 0,
                result_subshape_index: 7,
            }],
            face_deleted: Vec::new(),
            edge_modified: Vec::new(),
            edge_generated: Vec::new(),
            edge_deleted: Vec::new(),
            start_cap_face_indices: vec![5],
            end_cap_face_indices: vec![6],
        };
        let cloned = records.clone();
        assert_eq!(records, cloned);
        assert_eq!(cloned.start_cap_face_indices, vec![5_u32]);
        assert_eq!(cloned.end_cap_face_indices, vec![6_u32]);
    }

    // --- task 5b (#2619): AttributeHistory::Sweep + AttributeHistory::Loft ---

    #[test]
    fn attribute_history_sweep_and_loft_variants_construct_and_match() {
        // Sweep wraps SweepOpHistoryRecords (single parent).
        let sweep = AttributeHistory::Sweep(SweepOpHistoryRecords {
            start_cap_face_indices: vec![5],
            end_cap_face_indices: vec![6],
            ..SweepOpHistoryRecords::default()
        });
        match &sweep {
            AttributeHistory::Sweep(records) => {
                assert_eq!(records.start_cap_face_indices, vec![5_u32]);
                assert_eq!(records.end_cap_face_indices, vec![6_u32]);
            }
            _ => panic!("expected AttributeHistory::Sweep"),
        }

        // Loft wraps LoftOpHistoryRecords (multi-parent).
        let loft = AttributeHistory::Loft(LoftOpHistoryRecords {
            start_cap_face_indices: vec![1],
            end_cap_face_indices: vec![2],
            ..LoftOpHistoryRecords::default()
        });
        match &loft {
            AttributeHistory::Loft(records) => {
                assert_eq!(records.start_cap_face_indices, vec![1_u32]);
                assert_eq!(records.end_cap_face_indices, vec![2_u32]);
            }
            _ => panic!("expected AttributeHistory::Loft"),
        }
    }

    #[test]
    fn attribute_history_sweep_and_loft_variants_distinct_from_extrude_revolve_none() {
        let none = AttributeHistory::None;
        let extrude = AttributeHistory::Extrude(SweepOpHistoryRecords::default());
        let revolve = AttributeHistory::Revolve(SweepOpHistoryRecords::default());
        let sweep = AttributeHistory::Sweep(SweepOpHistoryRecords::default());
        let loft = AttributeHistory::Loft(LoftOpHistoryRecords::default());

        assert_ne!(sweep, none);
        assert_ne!(sweep, extrude);
        assert_ne!(sweep, revolve);
        assert_ne!(sweep, loft);

        assert_ne!(loft, none);
        assert_ne!(loft, extrude);
        assert_ne!(loft, revolve);
    }

    #[test]
    fn attribute_history_sweep_and_loft_clone_round_trips() {
        let sweep = AttributeHistory::Sweep(SweepOpHistoryRecords {
            start_cap_face_indices: vec![1, 2],
            end_cap_face_indices: vec![3],
            ..SweepOpHistoryRecords::default()
        });
        let cloned = sweep.clone();
        assert_eq!(sweep, cloned);

        let loft = AttributeHistory::Loft(LoftOpHistoryRecords {
            start_cap_face_indices: vec![4],
            end_cap_face_indices: vec![5, 6],
            ..LoftOpHistoryRecords::default()
        });
        let cloned = loft.clone();
        assert_eq!(loft, cloned);
    }

    #[test]
    fn attribute_history_sweep_and_loft_debug_format() {
        let dbg = format!(
            "{:?}",
            AttributeHistory::Sweep(SweepOpHistoryRecords::default())
        );
        assert!(dbg.contains("Sweep"), "expected Sweep in {dbg}");
        let dbg = format!(
            "{:?}",
            AttributeHistory::Loft(LoftOpHistoryRecords::default())
        );
        assert!(dbg.contains("Loft"), "expected Loft in {dbg}");
    }

    #[test]
    fn geometry_kernel_execute_with_history_default_returns_none_for_sweep_loft_ops() {
        // Verify the default `execute_with_history` impl on `GeometryKernel`
        // still returns AttributeHistory::None for Sweep/Loft ops on
        // non-overriding kernels — task 5b does not change the default.
        struct ExecuteOnlyKernel {
            next_id: u64,
        }

        impl GeometryKernel for ExecuteOnlyKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                let id = self.next_id;
                self.next_id += 1;
                Ok(GeometryHandle {
                    id: GeometryHandleId(id),
                    repr: Some(BRepKind::Solid),
                })
            }

            fn query(&self, _query: &GeometryQuery) -> Result<Value, QueryError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn export(
                &self,
                _handle: GeometryHandleId,
                _format: ExportFormat,
                _writer: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }

            fn tessellate(
                &self,
                _handle: GeometryHandleId,
                _tolerance: f64,
            ) -> Result<Mesh, TessError> {
                unimplemented!() // ptodo:allow exhaustiveness/stub arm - not tracked debt
            }
        }

        let mut kernel = ExecuteOnlyKernel { next_id: 1 };

        let op = GeometryOp::Sweep {
            profile: GeometryHandleId(99),
            path: GeometryHandleId(100),
        };
        let (_handle, history) = kernel
            .execute_with_history(&op)
            .expect("default execute_with_history must succeed");
        assert_eq!(history, AttributeHistory::None);

        let op = GeometryOp::Loft {
            profiles: vec![GeometryHandleId(99), GeometryHandleId(100)],
        };
        let (_handle, history) = kernel
            .execute_with_history(&op)
            .expect("default execute_with_history must succeed");
        assert_eq!(history, AttributeHistory::None);
    }

    #[test]
    fn mod_entry_constructs_with_feature_id_and_split_index() {
        let entry = ModEntry {
            splitting_feature_id: FeatureId::realization("Boss", 0),
            split_index: 3,
        };
        assert_eq!(
            entry.splitting_feature_id,
            FeatureId::realization("Boss", 0)
        );
        assert_eq!(entry.split_index, 3);
    }

    #[test]
    fn mod_entry_split_index_distinguishes_entries() {
        let a = ModEntry {
            splitting_feature_id: FeatureId::realization("a", 0),
            split_index: 0,
        };
        let b = ModEntry {
            splitting_feature_id: FeatureId::realization("a", 0),
            split_index: 1,
        };
        assert_ne!(a, b);
    }

    #[test]
    fn mod_entry_feature_id_distinguishes_entries() {
        let a = ModEntry {
            splitting_feature_id: FeatureId::realization("a", 0),
            split_index: 0,
        };
        let b = ModEntry {
            splitting_feature_id: FeatureId::realization("b", 0),
            split_index: 0,
        };
        assert_ne!(a, b);
    }

    #[test]
    fn mod_entry_clone_preserves_value() {
        let a = ModEntry {
            splitting_feature_id: FeatureId::realization("a", 0),
            split_index: 7,
        };
        let b = a.clone();
        assert_eq!(a, b);
    }

    #[test]
    fn topology_attribute_full_construction_pattern_match() {
        let attr = TopologyAttribute {
            feature_id: FeatureId::realization("Boss", 0),
            role: Role::Cap(CapKind::Top),
            local_index: 4,
            user_label: Some("top_face".to_string()),
            mod_history: vec![ModEntry {
                splitting_feature_id: FeatureId::realization("Slot", 0),
                split_index: 1,
            }],
        };
        let TopologyAttribute {
            feature_id,
            role,
            local_index,
            user_label,
            mod_history,
        } = &attr;
        assert_eq!(*feature_id, FeatureId::realization("Boss", 0));
        assert_eq!(*role, Role::Cap(CapKind::Top));
        assert_eq!(*local_index, 4);
        assert_eq!(user_label.as_deref(), Some("top_face"));
        assert_eq!(mod_history.len(), 1);
    }

    #[test]
    fn topology_attribute_default_no_label_no_history() {
        let attr = TopologyAttribute {
            feature_id: FeatureId::realization("Boss", 0),
            role: Role::Side,
            local_index: 0,
            user_label: None,
            mod_history: Vec::new(),
        };
        assert!(attr.user_label.is_none());
        assert!(attr.mod_history.is_empty());
    }

    #[test]
    fn topology_attribute_equality_field_by_field() {
        let baseline = TopologyAttribute {
            feature_id: FeatureId::realization("X", 0),
            role: Role::Side,
            local_index: 1,
            user_label: None,
            mod_history: Vec::new(),
        };
        let same = baseline.clone();
        assert_eq!(baseline, same);

        let mut diff_feature = baseline.clone();
        diff_feature.feature_id = FeatureId::realization("Y", 0);
        assert_ne!(baseline, diff_feature);

        let mut diff_role = baseline.clone();
        diff_role.role = Role::NewEdge;
        assert_ne!(baseline, diff_role);

        let mut diff_idx = baseline.clone();
        diff_idx.local_index = 2;
        assert_ne!(baseline, diff_idx);

        let mut diff_label = baseline.clone();
        diff_label.user_label = Some("foo".into());
        assert_ne!(baseline, diff_label);

        let mut diff_history = baseline.clone();
        diff_history.mod_history = vec![ModEntry {
            splitting_feature_id: FeatureId::realization("S", 0),
            split_index: 0,
        }];
        assert_ne!(baseline, diff_history);
    }

    #[test]
    fn topology_attribute_clone_preserves_label_and_history() {
        let attr = TopologyAttribute {
            feature_id: FeatureId::realization("Boss", 0),
            role: Role::Cap(CapKind::Bottom),
            local_index: 2,
            user_label: Some("bottom".to_string()),
            mod_history: vec![
                ModEntry {
                    splitting_feature_id: FeatureId::realization("S1", 0),
                    split_index: 0,
                },
                ModEntry {
                    splitting_feature_id: FeatureId::realization("S2", 0),
                    split_index: 1,
                },
            ],
        };
        let cloned = attr.clone();
        assert_eq!(attr, cloned);
        assert_eq!(cloned.user_label.as_deref(), Some("bottom"));
        assert_eq!(cloned.mod_history.len(), 2);
    }

    #[test]
    fn same_parent_as_returns_true_iff_parent_key_fields_match_excluding_mod_history() {
        // Baseline: two attributes sharing identical (feature_id, role, local_index,
        // user_label) but with DIFFERENT mod_history. The split-children signature.
        let a = TopologyAttribute {
            feature_id: FeatureId::realization("Boss", 0),
            role: Role::Side,
            local_index: 7,
            user_label: Some("seam".to_string()),
            mod_history: Vec::new(),
        };
        let b = TopologyAttribute {
            feature_id: FeatureId::realization("Boss", 0),
            role: Role::Side,
            local_index: 7,
            user_label: Some("seam".to_string()),
            mod_history: vec![ModEntry {
                splitting_feature_id: FeatureId::realization("Fuse", 0),
                split_index: 0,
            }],
        };
        // mod_history differs but parent-key fields all match → predicate true.
        assert!(a.same_parent_as(&b));
        // Symmetry: predicate is order-independent.
        assert!(b.same_parent_as(&a));

        // Diverging on each parent-key field in turn flips the predicate to false.
        let mut diff_feature = b.clone();
        diff_feature.feature_id = FeatureId::realization("Slot", 0);
        assert!(!a.same_parent_as(&diff_feature));

        let mut diff_role = b.clone();
        diff_role.role = Role::NewEdge;
        assert!(!a.same_parent_as(&diff_role));

        let mut diff_idx = b.clone();
        diff_idx.local_index = 8;
        assert!(!a.same_parent_as(&diff_idx));

        let mut diff_label = b.clone();
        diff_label.user_label = Some("rim".to_string());
        assert!(!a.same_parent_as(&diff_label));

        // None vs Some on user_label is also a parent-key difference.
        let mut diff_label_none = b.clone();
        diff_label_none.user_label = None;
        assert!(!a.same_parent_as(&diff_label_none));
    }

    fn make_attr(feature: &str, idx: u32) -> TopologyAttribute {
        TopologyAttribute {
            feature_id: FeatureId::realization(feature, 0),
            role: Role::Side,
            local_index: idx,
            user_label: None,
            mod_history: Vec::new(),
        }
    }

    #[test]
    fn topology_attribute_table_default_is_empty() {
        let table = TopologyAttributeTable::default();
        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
    }

    #[test]
    fn topology_attribute_table_record_then_lookup() {
        let mut table = TopologyAttributeTable::default();
        let attr = make_attr("F", 0);
        let handle = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(1),
        };
        table.record(handle, attr.clone());
        assert_eq!(table.lookup(handle), Some(&attr));
        assert_eq!(table.len(), 1);
        assert!(!table.is_empty());
    }

    #[test]
    fn topology_attribute_table_lookup_unknown_returns_none() {
        let mut table = TopologyAttributeTable::default();
        table.record(
            KernelHandle {
                kernel: KernelId::Occt,
                id: GeometryHandleId(1),
            },
            make_attr("F", 0),
        );
        assert_eq!(
            table.lookup(KernelHandle {
                kernel: KernelId::Occt,
                id: GeometryHandleId(99),
            }),
            None
        );
    }

    #[test]
    fn topology_attribute_table_record_overwrites_last_write_wins() {
        let mut table = TopologyAttributeTable::default();
        let first = make_attr("F", 0);
        let second = make_attr("G", 7);
        let handle = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(1),
        };
        table.record(handle, first);
        table.record(handle, second.clone());
        assert_eq!(table.lookup(handle), Some(&second));
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn topology_attribute_table_iter_yields_all_recorded_entries() {
        let mut table = TopologyAttributeTable::default();
        let attr0 = make_attr("F", 0);
        let attr1 = make_attr("F", 1);
        let attr2 = make_attr("G", 0);
        let h1 = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(1),
        };
        let h2 = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(2),
        };
        let h3 = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(3),
        };
        table.record(h1, attr0.clone());
        table.record(h2, attr1.clone());
        table.record(h3, attr2.clone());

        // iter() must yield exactly len() entries.
        assert_eq!(table.iter().count(), 3);

        // Collect into a HashMap so membership is order-agnostic
        // (TopologyAttributeTable iteration order is unspecified — HashMap-backed).
        let collected: std::collections::HashMap<KernelHandle, &TopologyAttribute> =
            table.iter().collect();
        assert_eq!(collected.len(), 3);
        assert_eq!(collected.get(&h1), Some(&&attr0));
        assert_eq!(collected.get(&h2), Some(&&attr1));
        assert_eq!(collected.get(&h3), Some(&&attr2));
    }

    /// The core behavioral RED for task #4351: `GeometryHandleId` is only
    /// unique WITHIN a kernel, so the same numeric id minted by two
    /// different kernels must resolve to two independent entries once the
    /// table is keyed by the full `KernelHandle` — not collapse onto one
    /// key the way a bare-`GeometryHandleId` key would.
    #[test]
    fn topology_attribute_table_distinguishes_same_id_across_kernels() {
        let mut table = TopologyAttributeTable::default();
        let attr_a = make_attr("F", 0);
        let attr_b = make_attr("G", 1);
        let occt_handle = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(1),
        };
        let manifold_handle = KernelHandle {
            kernel: KernelId::Manifold,
            id: GeometryHandleId(1),
        };
        table.record(occt_handle, attr_a.clone());
        table.record(manifold_handle, attr_b.clone());
        assert_eq!(
            table.len(),
            2,
            "same numeric id minted by different kernels must not collide"
        );
        assert_eq!(table.lookup(occt_handle), Some(&attr_a));
        assert_eq!(table.lookup(manifold_handle), Some(&attr_b));
    }

    #[test]
    fn boolean_op_parents_binary_constructor_and_accessors() {
        let lf: Vec<GeometryHandleId> = vec![GeometryHandleId(1), GeometryHandleId(2)];
        let rf: Vec<GeometryHandleId> = vec![GeometryHandleId(3), GeometryHandleId(4)];
        let le: Vec<GeometryHandleId> = vec![GeometryHandleId(5)];
        let re: Vec<GeometryHandleId> = vec![GeometryHandleId(6)];

        let parents = BooleanOpParents::Binary {
            faces: [&lf, &rf],
            edges: [&le, &re],
        };

        assert_eq!(parents.face_slices().len(), 2);
        assert_eq!(parents.face_slices()[0], &lf[..]);
        assert_eq!(parents.face_slices()[1], &rf[..]);

        assert_eq!(parents.edge_slices().len(), 2);
        assert_eq!(parents.edge_slices()[0], &le[..]);
        assert_eq!(parents.edge_slices()[1], &re[..]);
    }

    #[test]
    fn boolean_op_parents_nary_constructor_and_accessors() {
        let f0: Vec<GeometryHandleId> = vec![GeometryHandleId(1)];
        let f1: Vec<GeometryHandleId> = vec![GeometryHandleId(2), GeometryHandleId(3)];
        let f2: Vec<GeometryHandleId> = vec![];
        let e0: Vec<GeometryHandleId> = vec![GeometryHandleId(10)];
        let e1: Vec<GeometryHandleId> = vec![];
        let e2: Vec<GeometryHandleId> = vec![GeometryHandleId(11), GeometryHandleId(12)];

        let face_inputs: [&[GeometryHandleId]; 3] = [&f0, &f1, &f2];
        let edge_inputs: [&[GeometryHandleId]; 3] = [&e0, &e1, &e2];

        let parents = BooleanOpParents::NAry {
            faces: &face_inputs,
            edges: &edge_inputs,
        };

        assert_eq!(parents.face_slices().len(), 3);
        assert_eq!(parents.face_slices()[0], &f0[..]);
        assert_eq!(parents.face_slices()[1], &f1[..]);
        assert_eq!(parents.face_slices()[2], &f2[..]);

        assert_eq!(parents.edge_slices().len(), 3);
        assert_eq!(parents.edge_slices()[0], &e0[..]);
        assert_eq!(parents.edge_slices()[1], &e1[..]);
        assert_eq!(parents.edge_slices()[2], &e2[..]);
    }

    #[test]
    fn boolean_op_parents_try_nary_accepts_matched_lengths() {
        let f0: Vec<GeometryHandleId> = vec![GeometryHandleId(1)];
        let f1: Vec<GeometryHandleId> = vec![GeometryHandleId(2), GeometryHandleId(3)];
        let f2: Vec<GeometryHandleId> = vec![];
        let e0: Vec<GeometryHandleId> = vec![GeometryHandleId(10)];
        let e1: Vec<GeometryHandleId> = vec![];
        let e2: Vec<GeometryHandleId> = vec![GeometryHandleId(11), GeometryHandleId(12)];

        let face_inputs: [&[GeometryHandleId]; 3] = [&f0, &f1, &f2];
        let edge_inputs: [&[GeometryHandleId]; 3] = [&e0, &e1, &e2];

        let parents = BooleanOpParents::try_nary(&face_inputs, &edge_inputs)
            .expect("matched-length inputs should succeed");

        assert_eq!(parents.face_slices().len(), 3);
        assert_eq!(parents.face_slices()[0], &f0[..]);
        assert_eq!(parents.face_slices()[1], &f1[..]);
        assert_eq!(parents.face_slices()[2], &f2[..]);

        assert_eq!(parents.edge_slices().len(), 3);
        assert_eq!(parents.edge_slices()[0], &e0[..]);
        assert_eq!(parents.edge_slices()[1], &e1[..]);
        assert_eq!(parents.edge_slices()[2], &e2[..]);
    }

    #[test]
    fn boolean_op_parents_try_nary_rejects_length_mismatch() {
        let f0: Vec<GeometryHandleId> = vec![GeometryHandleId(1)];
        let face_inputs: [&[GeometryHandleId]; 1] = [&f0];
        let e0: Vec<GeometryHandleId> = vec![GeometryHandleId(10)];
        let e1: Vec<GeometryHandleId> = vec![GeometryHandleId(11)];
        let edge_inputs: [&[GeometryHandleId]; 2] = [&e0, &e1];

        let result = BooleanOpParents::try_nary(&face_inputs, &edge_inputs);
        assert_eq!(
            result,
            Err(BooleanOpParentsError::LengthMismatch { faces: 1, edges: 2 })
        );
    }

    #[test]
    fn boolean_op_parents_nary_constructor_accepts_matched_lengths() {
        let f0: Vec<GeometryHandleId> = vec![GeometryHandleId(1)];
        let f1: Vec<GeometryHandleId> = vec![GeometryHandleId(2), GeometryHandleId(3)];
        let f2: Vec<GeometryHandleId> = vec![];
        let e0: Vec<GeometryHandleId> = vec![GeometryHandleId(10)];
        let e1: Vec<GeometryHandleId> = vec![];
        let e2: Vec<GeometryHandleId> = vec![GeometryHandleId(11), GeometryHandleId(12)];

        let face_inputs: [&[GeometryHandleId]; 3] = [&f0, &f1, &f2];
        let edge_inputs: [&[GeometryHandleId]; 3] = [&e0, &e1, &e2];

        let parents = BooleanOpParents::nary(&face_inputs, &edge_inputs);

        assert_eq!(parents.face_slices().len(), 3);
        assert_eq!(parents.face_slices()[0], &f0[..]);
        assert_eq!(parents.face_slices()[1], &f1[..]);
        assert_eq!(parents.face_slices()[2], &f2[..]);

        assert_eq!(parents.edge_slices().len(), 3);
        assert_eq!(parents.edge_slices()[0], &e0[..]);
        assert_eq!(parents.edge_slices()[1], &e1[..]);
        assert_eq!(parents.edge_slices()[2], &e2[..]);
    }

    #[test]
    #[should_panic(expected = "faces.len()")]
    fn boolean_op_parents_nary_constructor_panics_on_length_mismatch() {
        // faces.len() == 1, edges.len() == 2 → should panic
        BooleanOpParents::nary(&[&[][..]], &[&[][..], &[][..]]);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "faces.len()")]
    fn boolean_op_parents_face_slices_debug_asserts_length_mismatch() {
        // Direct-literal NAry construction with mismatched lengths: faces.len() == 1, edges.len() == 2.
        // Calling face_slices() must panic in debug builds via the shared helper.
        let parents = BooleanOpParents::NAry {
            faces: &[&[][..]],
            edges: &[&[][..], &[][..]],
        };
        let _ = parents.face_slices();
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "faces.len()")]
    fn boolean_op_parents_edge_slices_debug_asserts_length_mismatch() {
        // Direct-literal NAry construction with mismatched lengths.
        // Calling edge_slices() must panic in debug builds via the shared helper.
        let parents = BooleanOpParents::NAry {
            faces: &[&[][..]],
            edges: &[&[][..], &[][..]],
        };
        let _ = parents.edge_slices();
    }

    /// Verify that `BRepKind` (renamed from `ReprKind`) retains `Hash + Eq + Copy + Debug`
    /// so it can act as a `HashMap` key and be compared / logged by callers.
    ///
    /// All seven B-rep sub-shape variants must be pairwise distinct.
    #[test]
    fn b_rep_kind_variants_round_trip_through_hashmap_key() {
        use std::collections::HashMap;
        let variants = [
            BRepKind::Solid,
            BRepKind::Shell,
            BRepKind::Wire,
            BRepKind::Compound,
            BRepKind::Edge,
            BRepKind::Face,
            BRepKind::Vertex,
        ];

        // All variants are pairwise distinct.
        for i in 0..variants.len() {
            for j in 0..variants.len() {
                if i != j {
                    assert_ne!(
                        variants[i], variants[j],
                        "expected distinct variants at {i} and {j}"
                    );
                }
            }
        }

        // All seven variants survive a HashMap round-trip (requires Hash + Eq).
        let mut map: HashMap<BRepKind, u32> = HashMap::new();
        for (idx, v) in variants.iter().enumerate() {
            map.insert(*v, idx as u32); // *v requires Copy
        }
        assert_eq!(
            map.len(),
            7,
            "all 7 BRepKind variants must be stored as distinct keys"
        );
        for (idx, v) in variants.iter().enumerate() {
            assert_eq!(
                map[v], idx as u32,
                "HashMap lookup must recover inserted value for {v:?}"
            );
        }
    }

    /// Verify that the v0.3 multi-kernel `ReprKind` (BRep | Mesh | Sdf | Voxel |
    /// VolumeMesh) has `Hash + Eq + Copy + Debug` and that all five variants are
    /// pairwise distinct.
    ///
    /// The compile-time `match` arm at the end proves exhaustiveness — any future
    /// variant addition will cause a compile error here, prompting the developer to
    /// update the test and the RealizationCache's handling.
    #[test]
    fn repr_kind_kernel_family_variants_round_trip_through_hashmap_key() {
        use std::collections::HashMap;
        let variants = [
            ReprKind::BRep,
            ReprKind::Mesh,
            ReprKind::Sdf,
            ReprKind::Voxel,
            ReprKind::VolumeMesh,
        ];

        // All five variants are pairwise distinct (10 pairs).
        for i in 0..variants.len() {
            for j in 0..variants.len() {
                if i != j {
                    assert_ne!(
                        variants[i], variants[j],
                        "expected distinct variants at {i} and {j}"
                    );
                }
            }
        }

        // All five variants survive a HashMap round-trip (requires Hash + Eq + Copy).
        let mut map: HashMap<ReprKind, u32> = HashMap::new();
        for (idx, v) in variants.iter().enumerate() {
            map.insert(*v, idx as u32); // *v requires Copy
        }
        assert_eq!(
            map.len(),
            5,
            "all 5 ReprKind variants must be stored as distinct keys"
        );
        for (idx, v) in variants.iter().enumerate() {
            assert_eq!(
                map[v], idx as u32,
                "HashMap lookup must recover inserted value for {v:?}"
            );
        }

        // Compile-time exhaustiveness check: this match must cover all variants.
        // If a new variant is added, this will fail to compile.
        let v = ReprKind::BRep;
        match v {
            ReprKind::BRep => {}
            ReprKind::Mesh => {}
            ReprKind::Sdf => {}
            ReprKind::Voxel => {}
            ReprKind::VolumeMesh => {}
        }
    }

    /// Verify that the v0.2 multi-kernel `Operation` enum (Booleans, Primitives,
    /// Modify, Transform, Pattern, Sweep, Curve, Convert) has `Hash + Eq + Copy +
    /// Debug` and that all variants are pairwise distinct.
    ///
    /// Mirrors the shape of `repr_kind_kernel_family_variants_round_trip_through_hashmap_key`:
    /// pairwise-distinct + `HashMap<Operation, _>` round-trip + a final compile-time
    /// exhaustive `match` arm. Any future variant addition will cause a compile
    /// error here, prompting the developer to update the test, the dispatcher's
    /// BFS expansion logic, and any kernel adapters' descriptors.
    #[test]
    fn operation_variants_round_trip_through_hashmap_key() {
        use std::collections::HashMap;
        let variants = [
            // Booleans (3)
            Operation::BooleanUnion,
            Operation::BooleanDifference,
            Operation::BooleanIntersection,
            // Primitives (8)
            Operation::PrimitiveBox,
            Operation::PrimitiveCylinder,
            Operation::PrimitiveSphere,
            Operation::PrimitiveTube,
            Operation::PrimitiveCone,
            Operation::PrimitiveWedge,
            Operation::PrimitiveTorus,
            Operation::PrimitiveHalfSpace,
            // Modify (9)
            Operation::ModifyFillet,
            Operation::ModifyChamfer,
            Operation::ModifyShell,
            Operation::ModifyDraft,
            Operation::ModifyThicken,
            Operation::ModifyZoneSlab,
            Operation::ModifyOffsetSolid,
            Operation::ModifyOffsetSurface,
            Operation::ModifyOffsetCurve,
            // Transform (6)
            Operation::TransformTranslate,
            Operation::TransformRotate,
            Operation::TransformScale,
            Operation::TransformRotateAround,
            Operation::TransformApplyTransform,
            Operation::TransformAffineApply,
            // Pattern (5)
            Operation::PatternLinear,
            Operation::PatternCircular,
            Operation::PatternMirror,
            Operation::PatternLinear2D,
            Operation::PatternArbitrary,
            // Sweep (9)
            Operation::SweepLoft,
            Operation::SweepExtrude,
            Operation::SweepRevolve,
            Operation::SweepSweep,
            Operation::SweepExtrudeSymmetric,
            Operation::SweepExtrudeInfinite,
            Operation::SweepSweepGuided,
            Operation::SweepLoftGuided,
            Operation::SweepPipe,
            // Curve (6)
            Operation::CurveLineSegment,
            Operation::CurveArc,
            Operation::CurveHelix,
            Operation::CurveInterpCurve,
            Operation::CurveBezierCurve,
            Operation::CurveNurbsCurve,
            // Surface (2)
            Operation::SurfaceNurbs,
            Operation::Surface,
            // Convert (5 — one per ReprKind)
            Operation::Convert {
                from: ReprKind::BRep,
            },
            Operation::Convert {
                from: ReprKind::Mesh,
            },
            Operation::Convert {
                from: ReprKind::Sdf,
            },
            Operation::Convert {
                from: ReprKind::Voxel,
            },
            Operation::Convert {
                from: ReprKind::VolumeMesh,
            },
        ];

        // (No count-pinning assertion: the compile-time exhaustive `match`
        // below already enforces that every variant is covered, while a
        // hard-coded count would force every kernel-adapter task that
        // adds/renames a variant to also touch this number — pure lock-in
        // friction without checking anything the match doesn't already
        // catch.)

        // All variants are pairwise distinct.
        for i in 0..variants.len() {
            for j in 0..variants.len() {
                if i != j {
                    assert_ne!(
                        variants[i], variants[j],
                        "expected distinct variants at {i} and {j}"
                    );
                }
            }
        }

        // All variants survive a HashMap round-trip (requires Hash + Eq + Copy).
        let mut map: HashMap<Operation, u32> = HashMap::new();
        for (idx, v) in variants.iter().enumerate() {
            map.insert(*v, idx as u32); // *v requires Copy
        }
        assert_eq!(
            map.len(),
            variants.len(),
            "all {} Operation variants must be stored as distinct keys",
            variants.len()
        );
        for (idx, v) in variants.iter().enumerate() {
            assert_eq!(
                map[v], idx as u32,
                "HashMap lookup must recover inserted value for {v:?}"
            );
        }

        // Compile-time exhaustiveness check: this match must cover all variants.
        // If a new variant is added, this will fail to compile.
        let v = Operation::BooleanUnion;
        match v {
            Operation::BooleanUnion => {}
            Operation::BooleanDifference => {}
            Operation::BooleanIntersection => {}
            Operation::PrimitiveBox => {}
            Operation::PrimitiveCylinder => {}
            Operation::PrimitiveSphere => {}
            Operation::PrimitiveTube => {}
            Operation::PrimitiveCone => {}
            Operation::PrimitiveWedge => {}
            Operation::PrimitiveTorus => {}
            Operation::PrimitiveHalfSpace => {}
            Operation::ModifyFillet => {}
            Operation::ModifyChamfer => {}
            Operation::ModifyShell => {}
            Operation::ModifyDraft => {}
            Operation::ModifyThicken => {}
            Operation::ModifyZoneSlab => {}
            Operation::ModifyOffsetSolid => {}
            Operation::ModifyOffsetSurface => {}
            Operation::ModifyOffsetCurve => {}
            Operation::TransformTranslate => {}
            Operation::TransformRotate => {}
            Operation::TransformScale => {}
            Operation::TransformRotateAround => {}
            Operation::TransformApplyTransform => {}
            Operation::TransformAffineApply => {}
            Operation::PatternLinear => {}
            Operation::PatternCircular => {}
            Operation::PatternMirror => {}
            Operation::PatternLinear2D => {}
            Operation::PatternArbitrary => {}
            Operation::SweepLoft => {}
            Operation::SweepExtrude => {}
            Operation::SweepRevolve => {}
            Operation::SweepSweep => {}
            Operation::SweepExtrudeSymmetric => {}
            Operation::SweepExtrudeInfinite => {}
            Operation::SweepSweepGuided => {}
            Operation::SweepLoftGuided => {}
            Operation::SweepPipe => {}
            Operation::CurveLineSegment => {}
            Operation::CurveArc => {}
            Operation::CurveHelix => {}
            Operation::CurveInterpCurve => {}
            Operation::CurveBezierCurve => {}
            Operation::CurveNurbsCurve => {}
            Operation::ProfileRectangle => {}
            Operation::ProfileCircle => {}
            Operation::ProfilePolygon => {}
            Operation::ProfileEllipse => {}
            Operation::SurfaceNurbs => {}
            Operation::Surface => {}
            Operation::Convert { from: _ } => {}
        }
    }

    /// `CapabilityDescriptor::default()` must produce an empty `supports` table.
    /// Locks the `Default` derive contract — kernel adapters rely on starting
    /// from an empty descriptor and pushing `(op, repr)` entries.
    #[test]
    fn capability_descriptor_default_is_empty() {
        let d = CapabilityDescriptor::default();
        assert!(
            d.supports.is_empty(),
            "default descriptor must have empty supports table"
        );
    }

    /// `descriptor.supports(op, repr)` performs an exact-pair match against the
    /// underlying `supports: Vec<(Operation, ReprKind)>`. The test descriptor
    /// claims `(BooleanUnion, Mesh)` and `(Convert{from: BRep}, Mesh)`. Probes:
    /// (a) declared pair → true, (b) op declared but mismatched repr → false,
    /// (c) op never declared → false.
    #[test]
    fn capability_descriptor_supports_lookup() {
        let d = CapabilityDescriptor {
            supports: vec![
                (Operation::BooleanUnion, ReprKind::Mesh),
                (
                    Operation::Convert {
                        from: ReprKind::BRep,
                    },
                    ReprKind::Mesh,
                ),
            ],
        };

        // Declared pair → true.
        assert!(
            d.supports(Operation::BooleanUnion, ReprKind::Mesh),
            "(BooleanUnion, Mesh) is declared, expected supports() to return true"
        );
        assert!(
            d.supports(
                Operation::Convert {
                    from: ReprKind::BRep
                },
                ReprKind::Mesh
            ),
            "(Convert{{from: BRep}}, Mesh) is declared, expected supports() to return true"
        );

        // Op declared but mismatched output repr → false.
        assert!(
            !d.supports(Operation::BooleanUnion, ReprKind::BRep),
            "(BooleanUnion, BRep) NOT declared, expected supports() to return false"
        );

        // Op never declared → false.
        assert!(
            !d.supports(Operation::BooleanDifference, ReprKind::Mesh),
            "(BooleanDifference, Mesh) NOT declared, expected supports() to return false"
        );

        // Convert with a different `from` is a distinct entry — not a match.
        assert!(
            !d.supports(
                Operation::Convert {
                    from: ReprKind::Mesh
                },
                ReprKind::Mesh
            ),
            "Convert{{from: Mesh}} != Convert{{from: BRep}}, expected supports() to return false"
        );
    }

    /// `CapabilityDescriptor::supports_any_repr` returns `true` iff at least one
    /// entry's *output* repr (the second tuple element) equals `repr`.  The
    /// fixture carries mixed `BRep`, `Mesh`, and `Convert`-output entries.
    /// Probes: (a) repr present as direct output → true, (b) repr present as
    /// Convert output → true, (c) repr absent → false, (d) empty descriptor →
    /// false, (e) Convert-output-vs-from disambiguation: `supports_any_repr(BRep)`
    /// against a descriptor whose only entry is `(Convert{from: BRep}, Mesh)`
    /// must be false — the helper inspects the output (second element), not the
    /// `from` input inside `Operation::Convert`.
    #[test]
    fn capability_descriptor_supports_any_repr_lookup() {
        let d = CapabilityDescriptor {
            supports: vec![
                (Operation::PrimitiveBox, ReprKind::BRep),
                (Operation::BooleanUnion, ReprKind::Mesh),
                (
                    Operation::Convert {
                        from: ReprKind::BRep,
                    },
                    ReprKind::Mesh,
                ),
            ],
        };

        // (a) BRep is present as a direct output repr.
        assert!(
            d.supports_any_repr(ReprKind::BRep),
            "(PrimitiveBox, BRep) output is BRep — supports_any_repr(BRep) must be true"
        );

        // (b) Mesh is present both as a direct output and as a Convert output.
        assert!(
            d.supports_any_repr(ReprKind::Mesh),
            "(BooleanUnion, Mesh) and (Convert{{from:BRep}}, Mesh) both output Mesh — must be true"
        );

        // (c) Sdf is not the output repr of any entry in the fixture.
        assert!(
            !d.supports_any_repr(ReprKind::Sdf),
            "no entry produces Sdf — supports_any_repr(Sdf) must be false"
        );

        // (d) Empty descriptor → false for every repr.
        assert!(
            !CapabilityDescriptor::default().supports_any_repr(ReprKind::BRep),
            "empty descriptor — supports_any_repr must always be false"
        );

        // (e) Convert-output-vs-from disambiguation: the only entry's BRep
        //     appears in the `from` input, NOT the output repr.  The helper
        //     must inspect the output (second tuple element), so the result
        //     is false.
        let convert_only = CapabilityDescriptor {
            supports: vec![(
                Operation::Convert {
                    from: ReprKind::BRep,
                },
                ReprKind::Mesh,
            )],
        };
        assert!(
            !convert_only.supports_any_repr(ReprKind::BRep),
            "BRep is the Convert `from` input, not the output repr — must be false"
        );
    }

    /// `Clone` derive on `CapabilityDescriptor` must round-trip the entire
    /// `supports` table. Locks the `Clone` derive contract.
    #[test]
    fn capability_descriptor_clone_round_trip() {
        let d = CapabilityDescriptor {
            supports: vec![
                (Operation::BooleanUnion, ReprKind::Mesh),
                (Operation::PrimitiveBox, ReprKind::BRep),
            ],
        };
        let cloned = d.clone();
        assert_eq!(
            cloned.supports, d.supports,
            "clone must preserve supports table"
        );
        // PartialEq derive: descriptors compare by structural equality.
        assert_eq!(
            cloned, d,
            "PartialEq derive must hold for cloned descriptor"
        );
    }

    /// Minimal `GeometryKernel` impl that uses every default trait method.
    /// Used by `geometry_kernel_default_attribute_hook_returns_none` to pin the
    /// PRD line 70 contract that "Fidget/OpenVDB don't implement
    /// `KernelAttributeHook` — selectors fall through to computed selectors"
    /// is structurally enforced by the trait DEFAULT, not by per-kernel code.
    ///
    /// We define this locally rather than depending on
    /// `reify_test_support::FailingMockGeometryKernel` because `reify-types`
    /// has no `dev-dependency` on `reify-test-support` (and adding one would
    /// invert the layering — `reify-test-support` depends on `reify-types`).
    struct DefaultsOnlyKernel;

    impl GeometryKernel for DefaultsOnlyKernel {
        fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
            Err(GeometryError::OperationFailed(
                "not used by this test".into(),
            ))
        }
        fn query(&self, _q: &GeometryQuery) -> Result<Value, QueryError> {
            Err(QueryError::QueryFailed("not used by this test".into()))
        }
        fn export(
            &self,
            _h: GeometryHandleId,
            _f: ExportFormat,
            _w: &mut dyn std::io::Write,
        ) -> Result<(), ExportError> {
            Err(ExportError::FormatError("not used by this test".into()))
        }
        fn tessellate(&self, _h: GeometryHandleId, _t: f64) -> Result<Mesh, TessError> {
            Err(TessError::TessellationFailed(
                "not used by this test".into(),
            ))
        }
    }

    /// PRD docs/prds/v0_2/persistent-naming-v2.md line 70 says "Fidget/OpenVDB
    /// don't implement the trait — selectors over SDF or voxel reps fall
    /// through to computed selectors." This contract is structurally enforced
    /// by the trait DEFAULT for `attribute_hook()` returning `None`: any kernel
    /// that does NOT explicitly override the accessor inherits the `None`
    /// fall-through. This test pins the default behaviour against
    /// `DefaultsOnlyKernel` (a kernel that overrides nothing), so a future
    /// regression that flips the default to `Some(...)` would force the
    /// non-overriding kernels (Fidget, OpenVDB, mocks, stubs) to claim a hook
    /// they don't implement — and this test fails immediately.
    #[test]
    fn geometry_kernel_default_attribute_hook_returns_none() {
        let kernel = DefaultsOnlyKernel;
        let kernel_ref: &dyn GeometryKernel = &kernel;
        assert!(
            kernel_ref.attribute_hook().is_none(),
            "GeometryKernel::attribute_hook() default must return None — \
             enforces PRD line 70 'Fidget/OpenVDB selectors fall through to computed selectors' \
             without per-kernel opt-out code",
        );
    }

    /// Mirror of `extract_edges` / `extract_faces` default-impl test (PRD task α):
    /// any kernel that does NOT explicitly override `extract_vertices` must
    /// inherit the trait default and return `Err(QueryError::QueryFailed(_))`.
    /// The exact message text is informational and not part of the public contract —
    /// callers that need to branch on "topology extraction unsupported" should use
    /// a dedicated `QueryError` variant rather than substring matching.
    #[test]
    fn default_geometry_kernel_extract_vertices_returns_topology_not_supported_error() {
        let mut kernel = DefaultsOnlyKernel;
        let result = kernel.extract_vertices(GeometryHandleId(1));
        assert!(
            matches!(result, Err(QueryError::QueryFailed(_))),
            "expected Err(QueryError::QueryFailed(_)), got: {result:?}",
        );
    }

    /// Mirror of the `extract_edges` / `extract_vertices` default-impl tests
    /// (realization-read task γ): any kernel that does NOT explicitly override
    /// `volume_mesh` must inherit the trait default and return
    /// `Err(QueryError::QueryFailed(_))`. The absence of an override IS the
    /// "volume-mesh projection not supported by this kernel" contract, so
    /// stubs / non-gmsh kernels degrade honestly (content None + diagnostic at
    /// the projection site) rather than panicking. The exact message text is
    /// informational and not part of the public contract.
    #[test]
    fn volume_mesh_default_is_unsupported_err() {
        let kernel = DefaultsOnlyKernel;
        let kernel_ref: &dyn GeometryKernel = &kernel;
        let result = kernel_ref.volume_mesh(GeometryHandleId(1));
        assert!(
            matches!(result, Err(QueryError::QueryFailed(_))),
            "expected Err(QueryError::QueryFailed(_)) from the default \
             volume_mesh impl, got: {result:?}",
        );
    }

    /// Task 4743 (VolumeMesh realization α): the two new VolumeMesh-PRODUCTION
    /// trait methods (`mesh_surface_to_volume` produces a tet VolumeMesh value;
    /// `store_volume_mesh` stores it and mints the read-back handle) must have a
    /// not-supported `Err` DEFAULT, mirroring the `ingest_mesh` / `volume_mesh`
    /// additive-default pattern. The engine's execute call edge consumes these
    /// through `&mut dyn GeometryKernel`, so the absence of an override IS the
    /// "this kernel cannot produce volume meshes" contract — any non-gmsh kernel
    /// (mocks, stubs, OCCT, Fidget, OpenVDB, Manifold) inherits the default and
    /// the call edge degrades honestly (diagnostic, never panic). The exact
    /// message text is informational and not part of the public contract.
    #[test]
    fn volume_mesh_production_defaults_are_unsupported_err() {
        let kernel = DefaultsOnlyKernel;
        let kernel_ref: &dyn GeometryKernel = &kernel;

        // (a) mesh_surface_to_volume default → Err(GeometryError::_)
        let surface = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        let produced = kernel_ref.mesh_surface_to_volume(&surface, ElementOrderTag::P1);
        assert!(
            matches!(produced, Err(GeometryError::OperationFailed(_))),
            "expected Err(GeometryError::OperationFailed(_)) from the default \
             mesh_surface_to_volume impl, got: {produced:?}",
        );

        // (b) store_volume_mesh default → Err(GeometryError::_)
        let vm = VolumeMesh {
            vertices: vec![
                0.0, 0.0, 0.0, // v0
                1.0, 0.0, 0.0, // v1
                0.0, 1.0, 0.0, // v2
                0.0, 0.0, 1.0, // v3
            ],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![0, 1, 2, 3],
                order: ElementOrderTag::P1,
            },
            normals: None,
            boundary: None,
        };
        let stored = kernel_ref.store_volume_mesh(vm);
        assert!(
            matches!(stored, Err(GeometryError::OperationFailed(_))),
            "expected Err(GeometryError::OperationFailed(_)) from the default \
             store_volume_mesh impl, got: {stored:?}",
        );
    }

    /// Task 4092 (face-selector boundary conditions): the new attributed
    /// VolumeMesh-PRODUCTION trait method
    /// `mesh_surface_to_volume_attributed(surface, order, face_anchors,
    /// match_tolerance)` must have a not-supported `Err` DEFAULT, mirroring the
    /// `mesh_surface_to_volume` / `store_volume_mesh` additive-default pattern.
    /// The engine realization edge consumes it through `&dyn GeometryKernel`
    /// (reify-eval has gmsh only as a dev-dep), so the absence of an override IS
    /// the "this kernel cannot produce attributed volume meshes" contract — any
    /// non-gmsh kernel inherits the default and the call edge degrades honestly
    /// to the plain producer (boundary None). The signature names only reify-ir
    /// types (`Mesh`, `ElementOrderTag`, `GeometryHandleId`, `VolumeMesh`) so
    /// the trait object call is reachable across the dev-dep boundary. The exact
    /// message text is informational and not part of the public contract.
    #[test]
    fn mesh_surface_to_volume_attributed_default_is_unsupported_err() {
        let kernel = DefaultsOnlyKernel;
        let kernel_ref: &dyn GeometryKernel = &kernel;

        let surface = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        let face_anchors: &[(GeometryHandleId, [f64; 3])] =
            &[(GeometryHandleId(1), [0.5, 0.5, 0.0])];
        let produced = kernel_ref.mesh_surface_to_volume_attributed(
            &surface,
            ElementOrderTag::P1,
            face_anchors,
            1e-6,
        );
        assert!(
            matches!(produced, Err(GeometryError::OperationFailed(_))),
            "expected Err(GeometryError::OperationFailed(_)) from the default \
             mesh_surface_to_volume_attributed impl, got: {produced:?}",
        );
    }

    /// Task 4744 (mesh-morph β): the two NEW projection trait methods
    /// `closest_point_on_shape(handle, point)` and `vertex_point(handle)` must
    /// have a not-supported `Err` DEFAULT, mirroring the
    /// `mesh_surface_to_volume` / `store_volume_mesh` additive-default pattern.
    /// These are OcctKernel-INHERENT today (lib.rs); lifting them onto the trait
    /// (default Err, occt/stub override) gives reify-mesh-morph an
    /// engine-nameable projection capability it can drive through
    /// `&dyn GeometryKernel` (the morphed BRep's OCCT kernel) WITHOUT naming
    /// OcctKernel — the cycle-free path for projecting boundary nodes onto the
    /// new BRep. Any kernel that does not override them inherits the
    /// honest-absence default. The exact message text is informational and not
    /// part of the public contract.
    #[test]
    fn projection_query_defaults_are_unsupported_err() {
        let kernel = DefaultsOnlyKernel;
        let kernel_ref: &dyn GeometryKernel = &kernel;

        // (a) closest_point_on_shape default → Err(QueryError::_)
        let closest =
            kernel_ref.closest_point_on_shape(GeometryHandleId(1), [0.5, 0.5, 0.5]);
        assert!(
            matches!(closest, Err(QueryError::QueryFailed(_))),
            "expected Err(QueryError::QueryFailed(_)) from the default \
             closest_point_on_shape impl, got: {closest:?}",
        );

        // (b) vertex_point default → Err(QueryError::_)
        let vtx = kernel_ref.vertex_point(GeometryHandleId(2));
        assert!(
            matches!(vtx, Err(QueryError::QueryFailed(_))),
            "expected Err(QueryError::QueryFailed(_)) from the default \
             vertex_point impl, got: {vtx:?}",
        );
    }

    /// A kernel that DOES override `volume_mesh` returns `Ok(VolumeMesh)`; the
    /// returned payload's `element_order` and `tet_indices` round-trip through
    /// the trait-object call unchanged. This pins the override seam that the
    /// real `GmshKernel` (store-backed) and the content-capable test mocks use
    /// to drive the VolumeMesh projection arm.
    #[test]
    fn volume_mesh_override_returns_ok() {
        /// Minimal kernel overriding only `volume_mesh` (plus the four required
        /// methods) to return a canned single-P1-tet mesh.
        struct VolumeMeshOverrideKernel;

        impl GeometryKernel for VolumeMeshOverrideKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                Err(GeometryError::OperationFailed(
                    "not used by this test".into(),
                ))
            }
            fn query(&self, _q: &GeometryQuery) -> Result<Value, QueryError> {
                Err(QueryError::QueryFailed("not used by this test".into()))
            }
            fn export(
                &self,
                _h: GeometryHandleId,
                _f: ExportFormat,
                _w: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                Err(ExportError::FormatError("not used by this test".into()))
            }
            fn tessellate(&self, _h: GeometryHandleId, _t: f64) -> Result<Mesh, TessError> {
                Err(TessError::TessellationFailed(
                    "not used by this test".into(),
                ))
            }
            fn volume_mesh(&self, _handle: GeometryHandleId) -> Result<VolumeMesh, QueryError> {
                Ok(VolumeMesh {
                    vertices: vec![
                        0.0, 0.0, 0.0, // v0
                        1.0, 0.0, 0.0, // v1
                        0.0, 1.0, 0.0, // v2
                        0.0, 0.0, 1.0, // v3
                    ],
                    connectivity: VolumeConnectivity::Tet {
                        indices: vec![0, 1, 2, 3],
                        order: ElementOrderTag::P1,
                    },
                    normals: None,
                    boundary: None,
                })
            }
        }

        let kernel = VolumeMeshOverrideKernel;
        let kernel_ref: &dyn GeometryKernel = &kernel;
        let vm = kernel_ref
            .volume_mesh(GeometryHandleId(7))
            .expect("override must return Ok(VolumeMesh)");
        assert_eq!(
            vm.element_order(),
            Some(ElementOrderTag::P1),
            "element_order must round-trip through the trait-object call"
        );
        assert_eq!(
            vm.tet_indices(),
            Some(&[0u32, 1, 2, 3][..]),
            "tet_indices must round-trip through the trait-object call"
        );
        assert_eq!(
            vm.tet_indices().expect("tet mesh has tet_indices").len() % 4,
            0,
            "a P1 tet mesh has a multiple-of-4 index count"
        );
    }

    /// Verify the v0.3 `VolumeMesh` struct and `ElementOrderTag` enum round-trip
    /// through both P1 (4-node tetrahedron) and P2 (10-node tetrahedron) element
    /// orders, and that `Clone` + `Debug` derives are intact so the type can be
    /// stored in `RealizationCache<VolumeMesh>` and logged through tracing.
    ///
    /// The struct is the surface→volume meshing pipeline's output payload —
    /// `reify-solver-elastic` (sibling task #2914) reads it to assemble FEA
    /// stiffness matrices, so the field shape and element-order discriminator
    /// are part of the public API contract.
    #[test]
    fn volume_mesh_struct_round_trip_with_p1_and_p2_element_order_tags() {
        // P1 tetrahedron: 4 corner vertices, 4 indices per element.
        let p1_mesh = VolumeMesh {
            vertices: vec![
                0.0, 0.0, 0.0, // v0
                1.0, 0.0, 0.0, // v1
                0.0, 1.0, 0.0, // v2
                0.0, 0.0, 1.0, // v3
            ],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![0, 1, 2, 3],
                order: ElementOrderTag::P1,
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(
            p1_mesh.vertices.len(),
            12,
            "P1 tet has 4 vertices × 3 floats = 12 flat coordinates"
        );
        assert_eq!(
            p1_mesh.tet_indices().expect("tet mesh has tet_indices").len(),
            4,
            "P1 tet has 4 corner indices (one tetrahedron)"
        );
        assert_eq!(p1_mesh.element_order(), Some(ElementOrderTag::P1));

        // P2 tetrahedron: 4 corner + 6 edge-midpoint vertices = 10 nodes per element.
        let p2_mesh = VolumeMesh {
            vertices: vec![
                0.0, 0.0, 0.0, // v0 (corner)
                1.0, 0.0, 0.0, // v1 (corner)
                0.0, 1.0, 0.0, // v2 (corner)
                0.0, 0.0, 1.0, // v3 (corner)
                0.5, 0.0, 0.0, // v4 (mid 0-1)
                0.5, 0.5, 0.0, // v5 (mid 1-2)
                0.0, 0.5, 0.0, // v6 (mid 0-2)
                0.0, 0.0, 0.5, // v7 (mid 0-3)
                0.5, 0.0, 0.5, // v8 (mid 1-3)
                0.0, 0.5, 0.5, // v9 (mid 2-3)
            ],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
                order: ElementOrderTag::P2,
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(
            p2_mesh.tet_indices().expect("tet mesh has tet_indices").len(),
            10,
            "P2 tet has 10 indices per element (4 corner + 6 edge midpoints, Gmsh canonical order)"
        );
        assert_ne!(
            ElementOrderTag::P1,
            ElementOrderTag::P2,
            "P1 and P2 are distinct discriminants"
        );

        // Clone + Debug derives are part of the public surface so the type can
        // be stored in caches and logged through tracing.
        let cloned = p1_mesh.clone();
        let _ = format!("{:?}", cloned);
    }

    // ──────────────────────────────────────────────────────────────────
    // VolumeConnectivity — one-element-family-per-mesh discriminated union
    // (task 4986, C-1). `Tet` carries an `ElementOrderTag` (P1/P2); `Hex`
    // and `Wedge` are P1-only (no order field) — illegal states (e.g. a P2
    // hex, or a mesh mixing tet + hex indices) are unrepresentable by
    // construction.
    // ──────────────────────────────────────────────────────────────────

    /// Construct one `VolumeMesh` per element family (P1 tet, P2 tet, hex,
    /// wedge) via `connectivity: VolumeConnectivity::…` and verify the
    /// convenience accessors (`tet_indices`, `element_order`, `hex_indices`,
    /// `wedge_indices`) report `Some` only for their own variant's family
    /// and `None` for every other family. Also pins that `vertex`/
    /// `vertex_f64` keep reading the flat stride-3 `vertices` buffer
    /// unchanged regardless of which connectivity family is stored.
    #[test]
    fn volume_mesh_connectivity_accessors_distinguish_tet_hex_wedge() {
        let p1_tet = VolumeMesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![0, 1, 2, 3],
                order: ElementOrderTag::P1,
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(p1_tet.tet_indices(), Some(&[0u32, 1, 2, 3][..]));
        assert_eq!(p1_tet.element_order(), Some(ElementOrderTag::P1));
        assert_eq!(p1_tet.hex_indices(), None, "a tet mesh has no hex_indices");
        assert_eq!(p1_tet.wedge_indices(), None, "a tet mesh has no wedge_indices");
        // (f) vertex/vertex_f64 read the flat stride-3 buffer unchanged.
        assert_eq!(p1_tet.vertex(1), Some([1.0, 0.0, 0.0]));
        assert_eq!(p1_tet.vertex_f64(1), Some([1.0_f64, 0.0, 0.0]));

        let p2_tet = VolumeMesh {
            vertices: vec![0.0; 30],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
                order: ElementOrderTag::P2,
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(
            p2_tet.tet_indices(),
            Some(&[0u32, 1, 2, 3, 4, 5, 6, 7, 8, 9][..])
        );
        assert_eq!(p2_tet.element_order(), Some(ElementOrderTag::P2));
        assert_eq!(p2_tet.hex_indices(), None);
        assert_eq!(p2_tet.wedge_indices(), None);

        let hex = VolumeMesh {
            vertices: vec![0.0; 24],
            connectivity: VolumeConnectivity::Hex {
                indices: vec![0, 1, 2, 3, 4, 5, 6, 7],
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(hex.tet_indices(), None, "a hex mesh has no tet_indices");
        assert_eq!(
            hex.element_order(),
            None,
            "hex is P1-only — no order field to report"
        );
        assert_eq!(hex.hex_indices(), Some(&[0u32, 1, 2, 3, 4, 5, 6, 7][..]));
        assert_eq!(hex.wedge_indices(), None);

        let wedge = VolumeMesh {
            vertices: vec![0.0; 18],
            connectivity: VolumeConnectivity::Wedge {
                indices: vec![0, 1, 2, 3, 4, 5],
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(wedge.tet_indices(), None);
        assert_eq!(
            wedge.element_order(),
            None,
            "wedge is P1-only — no order field to report"
        );
        assert_eq!(wedge.hex_indices(), None);
        assert_eq!(wedge.wedge_indices(), Some(&[0u32, 1, 2, 3, 4, 5][..]));
    }

    /// Verify the nodes-per-element stride helper reports the correct arity
    /// for each element family: P1 tet = 4, P2 tet = 10, hex = 8, wedge = 6.
    #[test]
    fn volume_mesh_nodes_per_element_reports_correct_stride_per_family() {
        let with_connectivity = |connectivity: VolumeConnectivity| VolumeMesh {
            vertices: vec![],
            connectivity,
            normals: None,
            boundary: None,
        };
        assert_eq!(
            with_connectivity(VolumeConnectivity::Tet {
                indices: vec![],
                order: ElementOrderTag::P1,
            })
            .nodes_per_element(),
            4,
            "P1 tet: 4 corner nodes/element"
        );
        assert_eq!(
            with_connectivity(VolumeConnectivity::Tet {
                indices: vec![],
                order: ElementOrderTag::P2,
            })
            .nodes_per_element(),
            10,
            "P2 tet: 4 corner + 6 edge-midpoint nodes/element"
        );
        assert_eq!(
            with_connectivity(VolumeConnectivity::Hex { indices: vec![] }).nodes_per_element(),
            8,
            "hex8: 8 nodes/element"
        );
        assert_eq!(
            with_connectivity(VolumeConnectivity::Wedge { indices: vec![] }).nodes_per_element(),
            6,
            "wedge/PRI6: 6 nodes/element"
        );
    }

    // ──────────────────────────────────────────────────────────────────
    // FaceSurfaceKind / EdgeCurveKind — geometry-type filter enums (PRD line 78)
    //
    // Mirror OCCT's `GeomAbs_*` taxonomy: surface kinds and curve kinds
    // are distinct enums (their `Bezier`/`BSpline` arms come from
    // `GeomAbs_BezierSurface`/`GeomAbs_BSplineCurve` and are not
    // interchangeable). The selectors `faces_by_surface_kind` and
    // `edges_by_curve_kind` carry their input-type constraint in the type
    // signature — passing a curve kind to the face selector is a compile
    // error.
    // ──────────────────────────────────────────────────────────────────

    #[test]
    fn face_surface_kind_variants_distinct_and_derive_required_traits() {
        use std::collections::HashSet;

        // Variant-distinctness: each constructor must inhabit a unique
        // discriminant. `HashSet` capacity == 9 (one per variant) proves
        // every arm is reachable and pairwise distinct under `Eq + Hash`.
        let variants = [
            FaceSurfaceKind::Plane,
            FaceSurfaceKind::Cylinder,
            FaceSurfaceKind::Cone,
            FaceSurfaceKind::Sphere,
            FaceSurfaceKind::Torus,
            FaceSurfaceKind::BezierSurface,
            FaceSurfaceKind::BSplineSurface,
            FaceSurfaceKind::OffsetSurface,
            FaceSurfaceKind::Other,
        ];
        let set: HashSet<FaceSurfaceKind> = variants.iter().copied().collect();
        assert_eq!(
            set.len(),
            9,
            "FaceSurfaceKind must have 9 distinct variants — got {:?}",
            set
        );

        // Copy + Debug derives are part of the public surface (Copy lets
        // the selector pass kinds by value through the closure boundary;
        // Debug renders them in error messages).
        let k = FaceSurfaceKind::Plane;
        let copied: FaceSurfaceKind = k; // needs Copy
        let _ = format!("{:?}", copied);
    }

    #[test]
    fn edge_curve_kind_variants_distinct_and_derive_required_traits() {
        use std::collections::HashSet;

        let variants = [
            EdgeCurveKind::Line,
            EdgeCurveKind::Circle,
            EdgeCurveKind::Ellipse,
            EdgeCurveKind::Hyperbola,
            EdgeCurveKind::Parabola,
            EdgeCurveKind::BezierCurve,
            EdgeCurveKind::BSplineCurve,
            EdgeCurveKind::OffsetCurve,
            EdgeCurveKind::Other,
        ];
        let set: HashSet<EdgeCurveKind> = variants.iter().copied().collect();
        assert_eq!(
            set.len(),
            9,
            "EdgeCurveKind must have 9 distinct variants — got {:?}",
            set
        );

        let k = EdgeCurveKind::Line;
        let copied: EdgeCurveKind = k;
        let _ = format!("{:?}", copied);
    }

    #[test]
    fn geometry_query_face_surface_kind_and_edge_curve_kind_variants_exist() {
        // Construct + pattern-match the new GeometryQuery::FaceSurfaceKind variant.
        let face_kind = GeometryQuery::FaceSurfaceKind(GeometryHandleId(17));
        match &face_kind {
            GeometryQuery::FaceSurfaceKind(id) => {
                assert_eq!(*id, GeometryHandleId(17));
            }
            _ => panic!("expected FaceSurfaceKind variant"),
        }

        // Construct + pattern-match the new GeometryQuery::EdgeCurveKind variant.
        let edge_kind = GeometryQuery::EdgeCurveKind(GeometryHandleId(19));
        match &edge_kind {
            GeometryQuery::EdgeCurveKind(id) => {
                assert_eq!(*id, GeometryHandleId(19));
            }
            _ => panic!("expected EdgeCurveKind variant"),
        }
    }

    #[test]
    fn geometry_op_kind_name_returns_stable_token_per_variant() {
        // Every GeometryOp variant must produce a stable token via kind_name().
        // Tokens are the variant names verbatim — any rename breaks this test
        // visibly (compile-time exhaustiveness + runtime string check).
        let cases: &[(&str, GeometryOp)] = &[
            (
                "Box",
                GeometryOp::Box {
                    width: Value::Real(1.0),
                    height: Value::Real(1.0),
                    depth: Value::Real(1.0),
                },
            ),
            (
                "Cylinder",
                GeometryOp::Cylinder {
                    radius: Value::Real(1.0),
                    height: Value::Real(1.0),
                },
            ),
            (
                "Sphere",
                GeometryOp::Sphere {
                    radius: Value::Real(1.0),
                },
            ),
            (
                "Tube",
                GeometryOp::Tube {
                    outer_r: Value::Real(0.01),
                    inner_r: Value::Real(0.005),
                    height: Value::Real(0.02),
                },
            ),
            (
                "Cone",
                GeometryOp::Cone {
                    bottom_radius: Value::Real(0.01),
                    top_radius: Value::Real(0.005),
                    height: Value::Real(0.02),
                },
            ),
            (
                "Wedge",
                GeometryOp::Wedge {
                    width: Value::Real(0.02),
                    depth: Value::Real(0.01),
                    height: Value::Real(0.015),
                    top_width: Value::Real(0.005),
                },
            ),
            (
                "Torus",
                GeometryOp::Torus {
                    major_radius: Value::Real(0.02),
                    minor_radius: Value::Real(0.005),
                },
            ),
            (
                "HalfSpace",
                GeometryOp::HalfSpace {
                    px: Value::Real(0.0),
                    py: Value::Real(0.0),
                    pz: Value::Real(0.0),
                    nx: Value::Real(0.0),
                    ny: Value::Real(0.0),
                    nz: Value::Real(1.0),
                },
            ),
            (
                "Union",
                GeometryOp::Union {
                    left: GeometryHandleId(1),
                    right: GeometryHandleId(2),
                },
            ),
            (
                "Difference",
                GeometryOp::Difference {
                    left: GeometryHandleId(1),
                    right: GeometryHandleId(2),
                },
            ),
            (
                "Intersection",
                GeometryOp::Intersection {
                    left: GeometryHandleId(1),
                    right: GeometryHandleId(2),
                },
            ),
            (
                "Fillet",
                GeometryOp::Fillet {
                    target: GeometryHandleId(1),
                    edges: vec![],
                    radius: Value::Real(0.001),
                },
            ),
            (
                "Chamfer",
                GeometryOp::Chamfer {
                    target: GeometryHandleId(1),
                    edges: vec![],
                    distance: Value::Real(0.001),
                },
            ),
            (
                "ChamferAsymmetric",
                GeometryOp::ChamferAsymmetric {
                    target: GeometryHandleId(1),
                    edges: vec![],
                    d1: Value::Real(0.001),
                    d2: Value::Real(0.002),
                },
            ),
            (
                "Translate",
                GeometryOp::Translate {
                    target: GeometryHandleId(1),
                    dx: 1.0,
                    dy: 0.0,
                    dz: 0.0,
                },
            ),
            (
                "Rotate",
                GeometryOp::Rotate {
                    target: GeometryHandleId(1),
                    axis: [0.0, 0.0, 1.0],
                    angle_rad: 0.0,
                },
            ),
            (
                "Scale",
                GeometryOp::Scale {
                    target: GeometryHandleId(1),
                    factor: 2.0,
                },
            ),
            (
                "RotateAround",
                GeometryOp::RotateAround {
                    target: GeometryHandleId(1),
                    point: [0.0, 0.0, 0.0],
                    axis: [0.0, 0.0, 1.0],
                    angle_rad: 0.0,
                },
            ),
            (
                "ApplyTransform",
                GeometryOp::ApplyTransform {
                    target: GeometryHandleId(1),
                    rotation: [1.0, 0.0, 0.0, 0.0],
                    translation: [0.0, 0.0, 0.0],
                },
            ),
            (
                "AffineApply",
                GeometryOp::AffineApply {
                    target: GeometryHandleId(1),
                    linear: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation: [0.0, 0.0, 0.0],
                },
            ),
            (
                "ScaleNonUniform",
                GeometryOp::ScaleNonUniform {
                    target: GeometryHandleId(1),
                    sx: 2.0,
                    sy: 1.0,
                    sz: 0.5,
                },
            ),
            (
                "LinearPattern",
                GeometryOp::LinearPattern {
                    target: GeometryHandleId(1),
                    direction: [1.0, 0.0, 0.0],
                    count: 3,
                    spacing: Value::Real(0.01),
                },
            ),
            (
                "CircularPattern",
                GeometryOp::CircularPattern {
                    target: GeometryHandleId(1),
                    axis_origin: [0.0, 0.0, 0.0],
                    axis_dir: [0.0, 0.0, 1.0],
                    count: 4,
                    angle: Value::Real(std::f64::consts::TAU),
                },
            ),
            (
                "Mirror",
                GeometryOp::Mirror {
                    target: GeometryHandleId(1),
                    plane_origin: [0.0, 0.0, 0.0],
                    plane_normal: [1.0, 0.0, 0.0],
                },
            ),
            (
                "LinearPattern2D",
                GeometryOp::LinearPattern2D {
                    target: GeometryHandleId(1),
                    direction1: [1.0, 0.0, 0.0],
                    count1: 2,
                    spacing1: Value::Real(0.01),
                    direction2: [0.0, 1.0, 0.0],
                    count2: 2,
                    spacing2: Value::Real(0.01),
                },
            ),
            (
                "ArbitraryPattern",
                GeometryOp::ArbitraryPattern {
                    target: GeometryHandleId(1),
                    transforms: vec![([1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0])],
                },
            ),
            (
                "Loft",
                GeometryOp::Loft {
                    profiles: vec![GeometryHandleId(1), GeometryHandleId(2)],
                },
            ),
            (
                "Extrude",
                GeometryOp::Extrude {
                    profile: GeometryHandleId(1),
                    distance: Value::Real(0.01),
                },
            ),
            (
                "Revolve",
                GeometryOp::Revolve {
                    profile: GeometryHandleId(1),
                    axis_origin: [0.0, 0.0, 0.0],
                    axis_dir: [0.0, 0.0, 1.0],
                    angle_rad: std::f64::consts::TAU,
                },
            ),
            (
                "Sweep",
                GeometryOp::Sweep {
                    profile: GeometryHandleId(1),
                    path: GeometryHandleId(2),
                },
            ),
            (
                "Pipe",
                GeometryOp::Pipe {
                    path: GeometryHandleId(1),
                    radius: Value::Real(0.002),
                },
            ),
            (
                "ExtrudeSymmetric",
                GeometryOp::ExtrudeSymmetric {
                    profile: GeometryHandleId(1),
                    distance: Value::Real(0.01),
                },
            ),
            (
                "ExtrudeInfinite",
                GeometryOp::ExtrudeInfinite {
                    profile: GeometryHandleId(1),
                    axis: [0.0, 0.0, 1.0],
                    both: false,
                },
            ),
            (
                "SweepGuided",
                GeometryOp::SweepGuided {
                    profile: GeometryHandleId(1),
                    path: GeometryHandleId(2),
                    guide: GeometryHandleId(3),
                },
            ),
            (
                "LoftGuided",
                GeometryOp::LoftGuided {
                    profiles: vec![GeometryHandleId(1), GeometryHandleId(2)],
                    guides: vec![GeometryHandleId(3)],
                },
            ),
            (
                "LineSegment",
                GeometryOp::LineSegment {
                    x1: 0.0,
                    y1: 0.0,
                    z1: 0.0,
                    x2: 1.0,
                    y2: 0.0,
                    z2: 0.0,
                },
            ),
            (
                "Arc",
                GeometryOp::Arc {
                    center: [0.0, 0.0, 0.0],
                    radius: 1.0,
                    start_angle: 0.0,
                    end_angle: std::f64::consts::FRAC_PI_2,
                    axis: [0.0, 0.0, 1.0],
                },
            ),
            (
                "Helix",
                GeometryOp::Helix {
                    radius: 0.01,
                    pitch: 0.002,
                    height: 0.02,
                },
            ),
            (
                "InterpCurve",
                GeometryOp::InterpCurve {
                    points: vec![[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [2.0, 0.0, 0.0]],
                },
            ),
            (
                "BezierCurve",
                GeometryOp::BezierCurve {
                    control_points: vec![[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [2.0, 0.0, 0.0]],
                },
            ),
            (
                "NurbsCurve",
                GeometryOp::NurbsCurve {
                    control_points: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
                    weights: vec![1.0, 1.0],
                    knots: vec![0.0, 0.0, 1.0, 1.0],
                    degree: 1,
                },
            ),
            (
                "Draft",
                GeometryOp::Draft {
                    target: GeometryHandleId(1),
                    faces: vec![],
                    angle: Value::angle(0.1),
                    plane: GeometryHandleId(2),
                },
            ),
            (
                "Thicken",
                GeometryOp::Thicken {
                    target: GeometryHandleId(1),
                    offset: Value::Real(0.001),
                },
            ),
            (
                "OffsetCurve",
                GeometryOp::OffsetCurve {
                    target: GeometryHandleId(1),
                    distance: Value::Real(0.002),
                    reference: None,
                    direction: None,
                },
            ),
            (
                "ZoneSlab",
                GeometryOp::ZoneSlab {
                    target: GeometryHandleId(1),
                    width: Value::Real(0.002),
                },
            ),
            (
                "OffsetSolid",
                GeometryOp::OffsetSolid {
                    target: GeometryHandleId(1),
                    distance: Value::Real(0.002),
                },
            ),
            (
                "OffsetSurface",
                GeometryOp::OffsetSurface {
                    target: GeometryHandleId(1),
                    distance: Value::Real(0.002),
                },
            ),
            (
                "Shell",
                GeometryOp::Shell {
                    target: GeometryHandleId(1),
                    thickness: Value::Real(0.001),
                    faces_to_remove: vec![0],
                    open_face_handles: vec![],
                },
            ),
            // task-4160: 2-D profile face producers
            (
                "RectangleProfile",
                GeometryOp::RectangleProfile {
                    width: Value::Real(0.02),
                    height: Value::Real(0.01),
                },
            ),
            (
                "CircleProfile",
                GeometryOp::CircleProfile {
                    radius: Value::Real(0.008),
                },
            ),
            (
                "PolygonProfile",
                GeometryOp::PolygonProfile {
                    points: vec![[0.0, 0.0], [0.01, 0.0], [0.01, 0.01]],
                },
            ),
            (
                "EllipseProfile",
                GeometryOp::EllipseProfile {
                    semi_major: Value::Real(0.010),
                    semi_minor: Value::Real(0.005),
                },
            ),
            (
                "NurbsSurface",
                GeometryOp::NurbsSurface {
                    control_points: vec![
                        vec![[0.0, 0.0, 0.0], [0.0, 0.01, 0.0]],
                        vec![[0.01, 0.0, 0.0], [0.01, 0.01, 0.005]],
                    ],
                    weights: vec![vec![1.0, 1.0], vec![1.0, 1.0]],
                    u_knots: vec![0.0, 0.0, 1.0, 1.0],
                    v_knots: vec![0.0, 0.0, 1.0, 1.0],
                    u_degree: 1,
                    v_degree: 1,
                },
            ),
            (
                "Surface",
                GeometryOp::Surface {
                    grid: GeometryHandleId(1),
                    iso_level: 0.0,
                    adaptive: false,
                },
            ),
            (
                "Split",
                GeometryOp::Split {
                    target: GeometryHandleId(1),
                    plane_origin: [0.0, 0.0, 0.0],
                    plane_normal: [0.0, 0.0, 1.0],
                },
            ),
        ];
        // Derived count replaces the hand-maintained GEOMETRY_OP_VARIANT_COUNT
        // canary (retired in task #4670 step-5): GeometryOpDiscriminants::COUNT
        // is auto-updated by strum whenever a variant is added or removed.
        use strum::EnumCount;
        assert_eq!(
            cases.len(),
            GeometryOpDiscriminants::COUNT,
            "Update `cases` and GEOMETRY_OP_DESCRIPTORS when adding/removing GeometryOp variants",
        );
        for (expected, op) in cases {
            assert_eq!(
                op.kind_name(),
                *expected,
                "kind_name() mismatch for GeometryOp::{expected}"
            );
        }
    }

    /// RED step-1 (task 4168): `GeometryOp::ArbitraryPattern.transforms` must widen
    /// from `Vec<[f64; 3]>` (translation-only) to `Vec<([f64; 4], [f64; 3])>` — a
    /// per-instance (scalar-first quaternion `[qw,qx,qy,qz]`, SI-metre translation)
    /// pair — mirroring `ApplyTransform{rotation,translation}` so the kernel can
    /// eventually apply a full rigid transform per pattern instance instead of a
    /// translation-only offset. Translation-only instances carry the identity
    /// quaternion `[1.0, 0.0, 0.0, 0.0]`.
    ///
    /// References the not-yet-widened field shape — compile-fails RED until
    /// step-2 widens `ArbitraryPattern::transforms` to `Vec<([f64; 4], [f64; 3])>`
    /// and migrates all constructors/matchers across crates (behavior-preserving,
    /// identity quats only; rotation is not honored anywhere until step-4).
    #[test]
    fn arbitrary_pattern_transforms_field_is_per_instance_rotation_and_translation() {
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let op = GeometryOp::ArbitraryPattern {
            target: GeometryHandleId(1),
            transforms: vec![
                // Translation-only instance: identity quaternion (back-compat shape).
                ([1.0, 0.0, 0.0, 0.0], [0.02, 0.0, 0.0]),
                // Rotated instance: Y-90 quaternion (scalar-first [qw,qx,qy,qz]).
                ([s, 0.0, s, 0.0], [0.0, 0.0, 0.0]),
            ],
        };
        match &op {
            GeometryOp::ArbitraryPattern { transforms, .. } => {
                assert_eq!(transforms.len(), 2);
                // Instance 0: identity rotation, 20mm-in-SI-metres translation.
                assert_eq!(transforms[0].0, [1.0, 0.0, 0.0, 0.0]);
                assert_eq!(transforms[0].1, [0.02, 0.0, 0.0]);
                // Instance 1: Y-90 rotation quat reads back (scalar-first: qw first).
                assert!(
                    (transforms[1].0[0] - s).abs() < 1e-6,
                    "expected qw ~0.7071, got {}",
                    transforms[1].0[0]
                );
                assert!(
                    (transforms[1].0[2] - s).abs() < 1e-6,
                    "expected qy ~0.7071, got {}",
                    transforms[1].0[2]
                );
                assert_eq!(transforms[1].1, [0.0, 0.0, 0.0]);
            }
            other => panic!("expected ArbitraryPattern, got {other:?}"),
        }

        // Metadata token/discriminant is unchanged — still ONE pattern op.
        assert_eq!(op.kind_name(), "ArbitraryPattern");
    }

    /// RED step-1 (task 4190): GeometryOp::Split.kind_name() must return "Split".
    ///
    /// References the not-yet-existing variant — compile-fails RED until step-2
    /// adds `GeometryOp::Split { target, plane_origin, plane_normal }` and the
    /// "Split" arm in `kind_name()`.
    #[test]
    fn geometry_op_split_kind_name_is_split() {
        let op = GeometryOp::Split {
            target: GeometryHandleId(1),
            plane_origin: [0.0, 0.0, 0.0],
            plane_normal: [0.0, 0.0, 1.0],
        };
        assert_eq!(
            op.kind_name(),
            "Split",
            "GeometryOp::Split must return \"Split\" from kind_name()"
        );
    }

    /// RED step-5 (task 4193): `GeometryOp::OffsetCurve` must be constructible in
    /// all three overload shapes (2-D, +reference Surface, +direction Vector3) and
    /// `kind_name()` must return the stable token "OffsetCurve". Also pins that the
    /// `Operation::ModifyOffsetCurve` capability-taxonomy variant exists.
    ///
    /// References the not-yet-existing variant/Operation — compile-fails RED until
    /// step-6 adds `GeometryOp::OffsetCurve { target, distance, reference, direction }`,
    /// its "OffsetCurve" arm in `kind_name()`, and `Operation::ModifyOffsetCurve`.
    #[test]
    fn offset_curve_variant_constructs_and_kind_name_is_offset_curve() {
        // Overload 1 — planar 2-D offset (no reference, no direction).
        let plain = GeometryOp::OffsetCurve {
            target: GeometryHandleId(1),
            distance: Value::Real(0.002),
            reference: None,
            direction: None,
        };
        // Overload 2 — offset on a reference Surface (a faces() sub-handle).
        let on_surface = GeometryOp::OffsetCurve {
            target: GeometryHandleId(1),
            distance: Value::Real(0.002),
            reference: Some(GeometryHandleId(2)),
            direction: None,
        };
        // Overload 3 — offset in a given direction Vector3.
        let directional = GeometryOp::OffsetCurve {
            target: GeometryHandleId(1),
            distance: Value::Real(0.002),
            reference: None,
            direction: Some([0.0, 0.0, 1.0]),
        };
        for op in [&plain, &on_surface, &directional] {
            assert_eq!(
                op.kind_name(),
                "OffsetCurve",
                "GeometryOp::OffsetCurve must return \"OffsetCurve\" from kind_name()"
            );
        }

        // The capability-taxonomy Operation variant must exist for this op.
        let _op: Operation = Operation::ModifyOffsetCurve;
    }

    /// RED step-1 (task 4190): the default `execute_split` impl on
    /// `GeometryKernel` must return `Err(GeometryError::OperationFailed(_))`.
    ///
    /// `DefaultsOnlyKernel` overrides nothing, so it inherits the default.
    /// Mirrors the pattern of `default_geometry_kernel_extract_vertices_returns_topology_not_supported_error`
    /// (see ~line 5988) but for `execute_split`.
    ///
    /// RED until step-2 adds `GeometryKernel::execute_split` with a default Err impl.
    #[test]
    fn default_geometry_kernel_execute_split_returns_operation_failed_error() {
        let op = GeometryOp::Split {
            target: GeometryHandleId(1),
            plane_origin: [0.0, 0.0, 0.0],
            plane_normal: [0.0, 0.0, 1.0],
        };
        let mut kernel = DefaultsOnlyKernel;
        let result = kernel.execute_split(&op);
        assert!(
            matches!(result, Err(GeometryError::OperationFailed(_))),
            "expected Err(GeometryError::OperationFailed(_)), got: {result:?}",
        );
    }

    /// Standalone pin for GeometryOp::Wedge.kind_name() == "Wedge".
    /// RED until step-4 adds GeometryOp::Wedge.
    #[test]
    fn geometry_op_wedge_kind_name_is_wedge() {
        let op = GeometryOp::Wedge {
            width: Value::Real(0.020),
            depth: Value::Real(0.010),
            height: Value::Real(0.015),
            top_width: Value::Real(0.005),
        };
        assert_eq!(op.kind_name(), "Wedge");
    }

    #[test]
    fn geometry_query_kind_name_returns_stable_token_per_variant() {
        // Every GeometryQuery variant must produce a stable token via kind_name().
        // Tokens are the variant names verbatim — any rename breaks this test
        // visibly (compile-time exhaustiveness + runtime string check).
        let cases: &[(&str, GeometryQuery)] = &[
            ("Volume", GeometryQuery::Volume(GeometryHandleId(1))),
            (
                "SurfaceArea",
                GeometryQuery::SurfaceArea(GeometryHandleId(1)),
            ),
            ("Centroid", GeometryQuery::Centroid(GeometryHandleId(1))),
            (
                "BoundingBox",
                GeometryQuery::BoundingBox(GeometryHandleId(1)),
            ),
            (
                "Distance",
                GeometryQuery::Distance {
                    from: GeometryHandleId(1),
                    to: GeometryHandleId(2),
                },
            ),
            (
                "MomentOfInertia",
                GeometryQuery::MomentOfInertia {
                    handle: GeometryHandleId(1),
                    axis: [0.0, 0.0, 1.0],
                },
            ),
            (
                "AdjacentFaces",
                GeometryQuery::AdjacentFaces {
                    shape: GeometryHandleId(1),
                    face_index: 0,
                },
            ),
            (
                "AncestorFacesOfEdge",
                GeometryQuery::AncestorFacesOfEdge {
                    shape: GeometryHandleId(1),
                    edge_index: 0,
                },
            ),
            (
                "SharedEdges",
                GeometryQuery::SharedEdges {
                    shape: GeometryHandleId(1),
                    face_a: 0,
                    face_b: 1,
                },
            ),
            (
                "IsWatertight",
                GeometryQuery::IsWatertight(GeometryHandleId(1)),
            ),
            ("IsManifold", GeometryQuery::IsManifold(GeometryHandleId(1))),
            (
                "IsOrientable",
                GeometryQuery::IsOrientable(GeometryHandleId(1)),
            ),
            (
                "CenterOfMass",
                GeometryQuery::CenterOfMass {
                    handle: GeometryHandleId(1),
                    density: 1000.0,
                },
            ),
            (
                "InertiaTensor",
                GeometryQuery::InertiaTensor {
                    handle: GeometryHandleId(1),
                    density: 1000.0,
                },
            ),
            ("EdgeLength", GeometryQuery::EdgeLength(GeometryHandleId(1))),
            (
                "EdgeTangent",
                GeometryQuery::EdgeTangent(GeometryHandleId(1)),
            ),
            ("FaceNormal", GeometryQuery::FaceNormal(GeometryHandleId(1))),
            (
                "FaceSurfaceKind",
                GeometryQuery::FaceSurfaceKind(GeometryHandleId(1)),
            ),
            (
                "EdgeCurveKind",
                GeometryQuery::EdgeCurveKind(GeometryHandleId(1)),
            ),
            ("OwnerBody", GeometryQuery::OwnerBody(GeometryHandleId(1))),
            (
                "ClosestPointOnShape",
                GeometryQuery::ClosestPointOnShape {
                    handle: GeometryHandleId(1),
                    px: 0.0,
                    py: 0.0,
                    pz: 0.0,
                },
            ),
            (
                "PointOnShape",
                GeometryQuery::PointOnShape {
                    handle: GeometryHandleId(1),
                    px: 0.0,
                    py: 0.0,
                    pz: 0.0,
                    tolerance: super::DEFAULT_POINT_ON_SHAPE_TOLERANCE_M,
                },
            ),
            (
                "Contains",
                GeometryQuery::Contains {
                    handle: GeometryHandleId(1),
                    px: 0.0,
                    py: 0.0,
                    pz: 0.0,
                    tolerance: super::DEFAULT_CONTAINS_TOLERANCE_M,
                },
            ),
            (
                "GeoEquiv",
                GeometryQuery::GeoEquiv {
                    left: GeometryHandleId(1),
                    right: GeometryHandleId(2),
                    tolerance: 1e-7,
                },
            ),
            (
                "SurfaceAngle",
                GeometryQuery::SurfaceAngle {
                    face_a: GeometryHandleId(1),
                    face_b: GeometryHandleId(2),
                },
            ),
            (
                "FaceNormalAt",
                GeometryQuery::FaceNormalAt {
                    handle: GeometryHandleId(1),
                    px: 0.0,
                    py: 0.0,
                    pz: 0.0,
                },
            ),
            (
                "CurveCurvatureAt",
                GeometryQuery::CurveCurvatureAt {
                    handle: GeometryHandleId(1),
                    px: 0.0,
                    py: 0.0,
                    pz: 0.0,
                },
            ),
            (
                "SurfaceCurvatureAt",
                GeometryQuery::SurfaceCurvatureAt {
                    handle: GeometryHandleId(1),
                    u: 0.0,
                    v: 0.0,
                },
            ),
            // θ conformance predicates (#4171): closed/connected/bounded
            (
                "IsClosed",
                GeometryQuery::IsClosed(GeometryHandleId(1)),
            ),
            (
                "IsConnected",
                GeometryQuery::IsConnected(GeometryHandleId(1)),
            ),
            (
                "IsBounded",
                GeometryQuery::IsBounded(GeometryHandleId(1)),
            ),
        ];
        // Changing this constant forces the test to be updated whenever a
        // variant is added or removed from GeometryQuery — compile-time
        // exhaustiveness on kind_name() guarantees correctness, this assertion
        // guarantees the token list here stays in sync.
        const GEOMETRY_QUERY_VARIANT_COUNT: usize = 31;
        assert_eq!(
            cases.len(),
            GEOMETRY_QUERY_VARIANT_COUNT,
            "Update `cases` and kind_name() when adding/removing GeometryQuery variants",
        );
        for (expected, q) in cases {
            assert_eq!(
                q.kind_name(),
                *expected,
                "kind_name() mismatch for GeometryQuery::{expected}"
            );
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // VolumeMesh::vertex — safe flat-XYZ indexing helper
    //
    // The helper centralises the overflow-safe bounds-check/indexing
    // pattern previously inlined at reify-mesh-morph/src/boundary.rs
    // and (parallel duplicate) laplacian.rs.
    // ──────────────────────────────────────────────────────────────────

    /// Verify `VolumeMesh::vertex` returns `Some([x, y, z])` for valid indices
    /// and `None` for out-of-range or overflow inputs.
    ///
    /// Fixture: 3-node mesh with distinct coordinates so each triple is
    /// unambiguous.  The five sub-cases cover (a) first node, (b) last valid
    /// node, (c) one-past-end, (d) u32::MAX overflow guard, and (e) empty mesh.
    #[test]
    fn volume_mesh_vertex_returns_some_for_valid_indices_and_none_for_out_of_range_or_overflow() {
        let mesh = VolumeMesh {
            vertices: vec![
                1.0, 2.0, 3.0, // v0
                4.0, 5.0, 6.0, // v1
                7.0, 8.0, 9.0, // v2
            ],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![],
                order: ElementOrderTag::P1,
            },
            normals: None,
            boundary: None,
        };

        // (a) first node
        assert_eq!(mesh.vertex(0), Some([1.0, 2.0, 3.0]));
        // (b) last valid node — base = 6, end = 9 == vertices.len()
        assert_eq!(mesh.vertex(2), Some([7.0, 8.0, 9.0]));
        // (c) one past end — base = 9, end = 12 > 9
        assert_eq!(mesh.vertex(3), None);
        // (d) large index — on 32-bit targets checked_mul(3) overflows; on
        //     64-bit (typical CI) it falls through to the `end > len` check.
        //     Either path returns None, which is what matters.
        assert_eq!(mesh.vertex(u32::MAX), None);

        // (e) empty mesh — any index is out of range
        let empty = VolumeMesh {
            vertices: vec![],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![],
                order: ElementOrderTag::P1,
            },
            normals: None,
            boundary: None,
        };
        assert_eq!(empty.vertex(0), None);
    }

    /// Verify `VolumeMesh::vertex_f64` widens f32 → f64 for a valid index
    /// and passes `None` through from `vertex` for an out-of-range index.
    ///
    /// Bounds-check coverage (one-past-end, u32::MAX overflow, empty mesh) is
    /// already exercised by the f32 `vertex` test above; `vertex_f64` delegates
    /// entirely to `vertex` and only maps the widening, so duplicating those
    /// cases here would add maintenance overhead without testing new logic.
    #[test]
    fn volume_mesh_vertex_f64_widens_f32_to_f64_and_passes_through_none() {
        let mesh = VolumeMesh {
            vertices: vec![1.0f32, 2.0, 3.0],
            connectivity: VolumeConnectivity::Tet {
                indices: vec![],
                order: ElementOrderTag::P1,
            },
            normals: None,
            boundary: None,
        };
        // valid index — f32 values widened to f64
        assert_eq!(mesh.vertex_f64(0), Some([1.0_f64, 2.0, 3.0]));
        // out-of-range — None passes through from vertex
        assert_eq!(mesh.vertex_f64(1), None);
    }

    /// Pins the trait-object branch of `ingest_mesh`'s default impl: when
    /// called through a `Box<dyn GeometryKernel>`, `type_name::<Self>()`
    /// resolves to `"dyn GeometryKernel"` rather than the concrete kernel
    /// name.  The observable contract the executor cares about is that the
    /// error payload still contains "does not accept Mesh inputs".
    #[test]
    fn ingest_mesh_default_returns_does_not_accept_via_trait_object() {
        struct StubKernel;
        impl GeometryKernel for StubKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                Err(GeometryError::OperationFailed("stub".into()))
            }
            fn query(&self, _q: &GeometryQuery) -> Result<Value, QueryError> {
                Err(QueryError::QueryFailed("stub".into()))
            }
            fn export(
                &self,
                _h: GeometryHandleId,
                _f: ExportFormat,
                _w: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                Err(ExportError::FormatError("stub".into()))
            }
            fn tessellate(
                &self,
                _h: GeometryHandleId,
                _t: f64,
            ) -> Result<Mesh, TessError> {
                Err(TessError::TessellationFailed("stub".into()))
            }
        }

        let mut boxed: Box<dyn GeometryKernel> = Box::new(StubKernel);
        let mesh = Mesh { vertices: vec![], indices: vec![], normals: None };
        match boxed.ingest_mesh(&mesh) {
            Err(GeometryError::OperationFailed(msg)) => {
                assert!(
                    msg.contains("does not accept Mesh inputs"),
                    "error payload must contain 'does not accept Mesh inputs'; got: {msg:?}",
                );
            }
            other => panic!(
                "expected Err(OperationFailed(_)) from trait-object ingest_mesh; got {other:?}"
            ),
        }
    }

    /// RED (task 6560, step-1) — the DEFAULT body of
    /// `GeometryKernel::ingest_mesh_at_resolution` delegates to
    /// [`GeometryKernel::ingest_mesh`] with the mesh unmodified, and the method
    /// stays object-safe.
    ///
    /// That is the compile-time contract keeping every other kernel, stub and
    /// mock in the workspace unchanged: a kernel that cannot honour a
    /// resolution request simply never overrides the method, and the delegation
    /// makes the request a no-op rather than a hard error. `OpenVdbKernel` is
    /// the only kernel that overrides it (task 6560, step-8);
    /// `reify_geometry::SingleKernelHolder` also overrides it, as a pure
    /// delegating pass-through (step-12).
    ///
    /// `VoxelResolution`'s own `Copy`/`PartialEq`/`Debug` derives are exercised
    /// by the bindings and assertions below rather than asserted separately —
    /// pinning what `#[derive]` expands to would test rustc, not this crate.
    #[test]
    fn ingest_mesh_at_resolution_default_delegates_to_ingest_mesh() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// In-test kernel that overrides ONLY `ingest_mesh`: it counts calls
        /// and records the vertex count of the mesh it was handed, returning
        /// a handle whose id encodes the call ordinal. Every other trait
        /// member uses the not-supported default or a stub error, following
        /// the in-file `CountingKernel` / `StubKernel` shape.
        struct RecordingIngestKernel {
            ingest_calls: AtomicUsize,
            last_vertex_len: AtomicUsize,
        }

        impl GeometryKernel for RecordingIngestKernel {
            fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
                Err(GeometryError::OperationFailed("stub".into()))
            }
            fn query(&self, _q: &GeometryQuery) -> Result<Value, QueryError> {
                Err(QueryError::QueryFailed("stub".into()))
            }
            fn export(
                &self,
                _h: GeometryHandleId,
                _f: ExportFormat,
                _w: &mut dyn std::io::Write,
            ) -> Result<(), ExportError> {
                Err(ExportError::FormatError("stub".into()))
            }
            fn tessellate(&self, _h: GeometryHandleId, _t: f64) -> Result<Mesh, TessError> {
                Err(TessError::TessellationFailed("stub".into()))
            }
            fn ingest_mesh(&mut self, mesh: &Mesh) -> Result<GeometryHandle, GeometryError> {
                let ordinal = self.ingest_calls.fetch_add(1, Ordering::SeqCst) + 1;
                self.last_vertex_len
                    .store(mesh.vertices.len(), Ordering::SeqCst);
                Ok(GeometryHandle {
                    id: GeometryHandleId(ordinal as u64),
                    repr: None,
                })
            }
        }

        // One request of each variant. Binding all three by value and reusing
        // them in the loop below is what keeps `Copy` compile-enforced.
        let honest: VoxelResolution = VoxelResolution::HonestFloor;
        let target = VoxelResolution::TargetVoxelSize(0.25);
        let feature = VoxelResolution::MinFeature(1.0);
        assert_ne!(
            VoxelResolution::MinFeature(1.0),
            VoxelResolution::MinFeature(2.0),
            "the payload must participate in equality, or a resolution log \
             cannot tell two requests apart"
        );

        // The default body delegates to `ingest_mesh`, ignoring the resolution.
        let mut kernel = RecordingIngestKernel {
            ingest_calls: AtomicUsize::new(0),
            last_vertex_len: AtomicUsize::new(0),
        };
        let mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };

        for (i, resolution) in [honest, target, feature].into_iter().enumerate() {
            let handle = kernel
                .ingest_mesh_at_resolution(&mesh, resolution)
                .unwrap_or_else(|e| panic!("default must delegate to ingest_mesh; got {e:?}"));
            assert_eq!(
                kernel.ingest_calls.load(Ordering::SeqCst),
                i + 1,
                "each ingest_mesh_at_resolution call must reach ingest_mesh exactly once \
                 (resolution {resolution:?})"
            );
            assert_eq!(
                handle.id,
                GeometryHandleId((i + 1) as u64),
                "the handle must be exactly what ingest_mesh returned"
            );
            assert_eq!(
                kernel.last_vertex_len.load(Ordering::SeqCst),
                9,
                "the mesh must be forwarded unmodified"
            );
        }

        // The seam is object-safe: reachable through `Box<dyn GeometryKernel>`.
        let mut boxed: Box<dyn GeometryKernel> = Box::new(RecordingIngestKernel {
            ingest_calls: AtomicUsize::new(0),
            last_vertex_len: AtomicUsize::new(0),
        });
        assert!(
            boxed
                .ingest_mesh_at_resolution(&mesh, VoxelResolution::MinFeature(1.0))
                .is_ok(),
            "ingest_mesh_at_resolution must remain callable through a trait object"
        );
    }

    /// Default `densify_grid_to_sampled` returns `Err(QueryError::QueryFailed(_))`
    /// when called through a trait object on a kernel that does not override it.
    ///
    /// Mirrors the `ingest_mesh_default_returns_does_not_accept_via_trait_object`
    /// pattern.  Pins realization-read-api.md §3.3 (δ): kernels that never set up
    /// a voxel grid must propagate honest failure, not panic or silently return a
    /// fabricated field.
    #[test]
    fn densify_grid_to_sampled_default_returns_query_failed_via_trait_object() {
        let mut boxed: Box<dyn GeometryKernel> = Box::new(DefaultsOnlyKernel);
        let result = boxed.densify_grid_to_sampled(GeometryHandleId(1));
        assert!(
            matches!(result, Err(QueryError::QueryFailed(_))),
            "expected Err(QueryError::QueryFailed(_)) from default \
             densify_grid_to_sampled; got: {result:?}",
        );
    }

    // ── STL serializer unit tests ────────────────────────────────────────────

    /// Helper: parse a u32 from little-endian bytes at `buf[offset..offset+4]`.
    fn le_u32(buf: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap())
    }

    /// Helper: parse an f32 from little-endian bytes at `buf[offset..offset+4]`.
    fn le_f32(buf: &[u8], offset: usize) -> f32 {
        f32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap())
    }

    #[test]
    fn write_stl_binary_single_triangle_byte_layout() {
        // Single CCW triangle in the z=0 plane.
        let mesh = Mesh {
            vertices: vec![
                0.0_f32, 0.0, 0.0, // v0
                1.0, 0.0, 0.0, // v1
                0.0, 1.0, 0.0, // v2
            ],
            indices: vec![0, 1, 2],
            normals: None,
        };
        let mut buf = Vec::new();
        write_stl_binary(&mesh, &mut buf).expect("write_stl_binary should succeed");

        // Byte length: 80 header + 4 triangle count + 1*(12 normal + 36 verts + 2 attr) = 84+50
        assert_eq!(buf.len(), 134, "single triangle: expected 84+50=134 bytes");

        // Header must be exactly 80 bytes and must NOT start with b"solid"
        let header = &buf[0..80];
        assert_ne!(
            &header[0..5],
            b"solid",
            "binary STL header must NOT start with 'solid'"
        );

        // Triangle count == 1
        assert_eq!(le_u32(&buf, 80), 1, "triangle count must be 1");

        // Facet normal for z=0 CCW triangle: |nz| ≈ 1, nx ≈ ny ≈ 0
        let nx = le_f32(&buf, 84);
        let ny = le_f32(&buf, 88);
        let nz = le_f32(&buf, 92);
        assert!(
            nx.abs() < 1e-5,
            "nx should be ≈0 for z=0 triangle, got {nx}"
        );
        assert!(
            ny.abs() < 1e-5,
            "ny should be ≈0 for z=0 triangle, got {ny}"
        );
        assert!(
            nz.abs() > 0.999,
            "|nz| should be ≈1 for z=0 triangle, got {nz}"
        );

        // Vertices must round-trip exactly, converted to the writer's
        // millimetre regime: the 1 m fixture edges emit as 1000 mm.
        // Vertex 0 at bytes 96..108
        assert_eq!(le_f32(&buf, 96), 0.0_f32, "v0.x");
        assert_eq!(le_f32(&buf, 100), 0.0_f32, "v0.y");
        assert_eq!(le_f32(&buf, 104), 0.0_f32, "v0.z");
        // Vertex 1 at bytes 108..120
        assert_eq!(le_f32(&buf, 108), 1000.0_f32, "v1.x");
        assert_eq!(le_f32(&buf, 112), 0.0_f32, "v1.y");
        assert_eq!(le_f32(&buf, 116), 0.0_f32, "v1.z");
        // Vertex 2 at bytes 120..132
        assert_eq!(le_f32(&buf, 120), 0.0_f32, "v2.x");
        assert_eq!(le_f32(&buf, 124), 1000.0_f32, "v2.y");
        assert_eq!(le_f32(&buf, 128), 0.0_f32, "v2.z");

        // Attribute byte count at bytes 132..134 must be 0
        let attr = u16::from_le_bytes(buf[132..134].try_into().unwrap());
        assert_eq!(attr, 0, "attribute byte count must be 0");
    }

    #[test]
    fn write_stl_binary_two_triangle_quad() {
        // Two-triangle quad (4 verts, 2 triangles)
        let mesh = Mesh {
            vertices: vec![
                0.0_f32, 0.0, 0.0, // v0
                1.0, 0.0, 0.0, // v1
                1.0, 1.0, 0.0, // v2
                0.0, 1.0, 0.0, // v3
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            normals: None,
        };
        let mut buf = Vec::new();
        write_stl_binary(&mesh, &mut buf).expect("write_stl_binary should succeed");

        // Byte length: 84 + 2*50 = 184
        assert_eq!(buf.len(), 184, "two-triangle quad: expected 84+100=184 bytes");

        // Triangle count == 2
        assert_eq!(le_u32(&buf, 80), 2, "triangle count must be 2");
    }

    #[test]
    fn write_stl_binary_empty_mesh() {
        let mesh = Mesh {
            vertices: vec![],
            indices: vec![],
            normals: None,
        };
        let mut buf = Vec::new();
        write_stl_binary(&mesh, &mut buf).expect("empty mesh should not panic");

        // Byte length: 84 (header + 0 triangles)
        assert_eq!(buf.len(), 84, "empty mesh: expected 84 bytes");
        assert_eq!(le_u32(&buf, 80), 0, "triangle count must be 0");
    }

    #[test]
    fn write_stl_binary_out_of_bounds_index_returns_error() {
        // Triangle index 5 is out of bounds for 3-vertex mesh
        let mesh = Mesh {
            vertices: vec![0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 5], // index 5 is out of bounds
            normals: None,
        };
        let mut buf = Vec::new();
        let result = write_stl_binary(&mesh, &mut buf);
        assert!(result.is_err(), "out-of-bounds index should return Err");
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::InvalidData,
            "error kind must be InvalidData"
        );
    }

    /// The binary STL writer must emit MILLIMETRES: a `[0, 0.030]^3` cube in
    /// reify's SI-metre model space must land on exactly 0 and exactly 30 in the
    /// payload, not on 0.03 — the de-facto STL convention every consumer
    /// (PrusaSlicer, Cura, every mesh viewer) assumes is millimetres.
    ///
    /// **Why the bound is exact `==` rather than an epsilon.** The identity
    /// `0.030_f32 * MM_PER_METRE_F32 == 30.0_f32` is MEASURED, and the table
    /// establishing it is written out on [`MM_PER_METRE_F32`]: multiplying in
    /// f32 re-rounds onto the f32 grid at the millimetre magnitude, whose ulp
    /// (1.9e-6 at 30) is COARSER than the scaled input's deviation from the
    /// round decimal (6.7e-7 at 30), so the product lands back exactly on the
    /// decimal. The identical fixture and the identical multiply are already
    /// pinned GREEN for the 3MF writer by
    /// `write_3mf_emits_exact_millimetre_coordinates_without_conversion_noise`,
    /// so the exactness transfers rather than being assumed here. Any epsilon
    /// loose enough to be worth writing would also admit the f64-route noise
    /// (`29.999999329447746`) that exactness exists to reject.
    #[test]
    fn write_stl_binary_emits_exact_millimetre_vertices() {
        let mesh = cube_30mm_mesh();
        let mut buf = Vec::new();
        write_stl_binary(&mesh, &mut buf).expect("write_stl_binary should succeed");

        // Binary STL: 80-byte header, u32 triangle count at 80..84, then a
        // 50-byte record per triangle = 12-byte facet normal + 9×f32 vertices
        // + 2-byte attribute count.
        let tri_count = le_u32(&buf, 80) as usize;
        assert_eq!(tri_count, 12, "a 12-triangle cube must emit 12 triangles");

        let mut coords: Vec<[f32; 3]> = Vec::with_capacity(tri_count * 3);
        for t in 0..tri_count {
            let tri_base = 84 + t * 50 + 12; // skip the facet normal
            for v in 0..3 {
                let o = tri_base + v * 12;
                coords.push([le_f32(&buf, o), le_f32(&buf, o + 4), le_f32(&buf, o + 8)]);
            }
        }

        // (a) Every emitted coordinate is exactly 0 or exactly 30 mm.
        for (i, c) in coords.iter().enumerate() {
            for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
                let v = c[axis];
                assert!(
                    v == 0.0_f32 || v == 30.0_f32,
                    "vertex {i} {name} = {v} — a [0, 0.030] m cube must emit exactly 0 or 30 in \
                     a millimetre-regime binary STL; either the metre→millimetre conversion is \
                     missing (0.03) or it is introducing avoidable representation noise (see \
                     MM_PER_METRE_F32)"
                );
            }
        }

        // (b) Both values must actually OCCUR on every axis, so a collapsed or
        // all-zero payload cannot satisfy (a) vacuously.
        for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
            assert!(
                coords.iter().any(|c| c[axis] == 0.0_f32),
                "no vertex carries {name} = 0"
            );
            assert!(
                coords.iter().any(|c| c[axis] == 30.0_f32),
                "no vertex carries {name} = 30"
            );
        }

        // (c) ...and the per-axis AABB extent is exactly 30 mm — the physical
        // quantity a consumer actually reads off the file.
        for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
            let min = coords.iter().map(|c| c[axis]).fold(f32::INFINITY, f32::min);
            let max = coords
                .iter()
                .map(|c| c[axis])
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!(
                max - min,
                30.0_f32,
                "{name} extent must be exactly 30 mm (min {min}, max {max})"
            );
        }
    }

    // ── ASCII serializer unit tests ──────────────────────────────────────────

    #[test]
    fn write_stl_ascii_single_triangle_structure() {
        let mesh = Mesh {
            vertices: vec![
                0.0_f32, 0.0, 0.0, // v0
                1.0, 0.0, 0.0, // v1
                0.0, 1.0, 0.0, // v2
            ],
            indices: vec![0, 1, 2],
            normals: None,
        };
        let mut buf = Vec::new();
        write_stl_ascii(&mesh, &mut buf).expect("write_stl_ascii should succeed");
        let text = std::str::from_utf8(&buf).expect("ascii output must be valid UTF-8");

        // Must start with "solid" and end with "endsolid"
        assert!(
            text.starts_with("solid"),
            "ascii STL must start with 'solid'"
        );
        assert!(
            text.contains("endsolid"),
            "ascii STL must contain 'endsolid'"
        );

        // Exactly 1 "facet normal" and 1 "outer loop"
        assert_eq!(
            text.matches("facet normal").count(),
            1,
            "single triangle: expected 1 'facet normal'"
        );
        assert_eq!(
            text.matches("outer loop").count(),
            1,
            "single triangle: expected 1 'outer loop'"
        );

        // Exactly 3 "vertex " lines
        assert_eq!(
            text.matches("vertex ").count(),
            3,
            "single triangle: expected 3 'vertex ' entries"
        );

        // Each specific vertex line must appear verbatim in the output. The
        // writer emits millimetres, so the 1 m fixture edges appear as 1000.
        // (Rust formats 0.0f32 as "0" and 1000.0f32 as "1000" via Display.)
        assert!(
            text.contains("vertex 0 0 0"),
            "vertex (0,0,0) must appear in ascii output"
        );
        assert!(
            text.contains("vertex 1000 0 0"),
            "vertex (1,0,0) m must appear as 1000 mm in ascii output"
        );
        assert!(
            text.contains("vertex 0 1000 0"),
            "vertex (0,1,0) m must appear as 1000 mm in ascii output"
        );
    }

    /// The ASCII sibling of `write_stl_binary_emits_exact_millimetre_vertices`:
    /// a `[0, 0.030]^3` cube in reify's SI-metre model space must reach the
    /// emitted text as exactly 0 and exactly 30, not 0.03.
    ///
    /// **Why exact `==`.** Identical reasoning to the binary test: the identity
    /// `0.030_f32 * MM_PER_METRE_F32 == 30.0_f32` is MEASURED in the table on
    /// [`MM_PER_METRE_F32`], and the same fixture through the same multiply is
    /// already pinned GREEN for the 3MF writer. Any epsilon worth writing would
    /// also admit the f64-route noise (`29.999999329447746`).
    ///
    /// Asserted on the PARSED values, not on the literal decimal text, for the
    /// reason given on
    /// `write_3mf_emits_exact_millimetre_coordinates_without_conversion_noise`:
    /// the property under test is EXACTNESS, and pinning literal strings would
    /// additionally freeze the writer to `{}` shortest-round-trip formatting, so
    /// a legitimate formatting change would read here as a precision regression
    /// when it is not. `write_stl_ascii_single_triangle_structure` keeps its
    /// literal-string asserts — that test is about ASCII STRUCTURE.
    #[test]
    fn write_stl_ascii_emits_exact_millimetre_vertices() {
        let mesh = cube_30mm_mesh();
        let mut buf = Vec::new();
        write_stl_ascii(&mesh, &mut buf).expect("write_stl_ascii should succeed");
        let text = std::str::from_utf8(&buf).expect("ascii output must be valid UTF-8");

        // Each `vertex X Y Z` line carries three whitespace-separated f32s.
        let coords: Vec<[f32; 3]> = text
            .split("vertex ")
            .skip(1)
            .map(|tail| {
                let mut it = tail.split_whitespace();
                let mut next = || {
                    it.next()
                        .expect("a `vertex ` line must carry 3 tokens")
                        .parse::<f32>()
                        .expect("each vertex token must parse as f32")
                };
                [next(), next(), next()]
            })
            .collect();
        assert_eq!(
            coords.len(),
            36,
            "a 12-triangle cube must emit 36 `vertex ` entries"
        );

        // (a) Every emitted coordinate is exactly 0 or exactly 30 mm.
        for (i, c) in coords.iter().enumerate() {
            for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
                let v = c[axis];
                assert!(
                    v == 0.0_f32 || v == 30.0_f32,
                    "vertex {i} {name} = {v} — a [0, 0.030] m cube must emit exactly 0 or 30 in \
                     a millimetre-regime ASCII STL; either the metre→millimetre conversion is \
                     missing (0.03) or it is introducing avoidable representation noise (see \
                     MM_PER_METRE_F32)"
                );
            }
        }

        // (b) Both values must actually OCCUR on every axis, so a collapsed or
        // all-zero payload cannot satisfy (a) vacuously.
        for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
            assert!(
                coords.iter().any(|c| c[axis] == 0.0_f32),
                "no vertex carries {name} = 0"
            );
            assert!(
                coords.iter().any(|c| c[axis] == 30.0_f32),
                "no vertex carries {name} = 30"
            );
        }

        // (c) ...and the per-axis AABB extent is exactly 30 mm.
        for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
            let min = coords.iter().map(|c| c[axis]).fold(f32::INFINITY, f32::min);
            let max = coords
                .iter()
                .map(|c| c[axis])
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!(
                max - min,
                30.0_f32,
                "{name} extent must be exactly 30 mm (min {min}, max {max})"
            );
        }
    }

    #[test]
    fn write_stl_ascii_two_triangle_quad() {
        let mesh = Mesh {
            vertices: vec![
                0.0_f32, 0.0, 0.0, // v0
                1.0, 0.0, 0.0, // v1
                1.0, 1.0, 0.0, // v2
                0.0, 1.0, 0.0, // v3
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            normals: None,
        };
        let mut buf = Vec::new();
        write_stl_ascii(&mesh, &mut buf).expect("write_stl_ascii should succeed");
        let text = std::str::from_utf8(&buf).expect("ascii output must be valid UTF-8");

        assert_eq!(
            text.matches("facet normal").count(),
            2,
            "two-triangle quad: expected 2 'facet normal'"
        );
        assert_eq!(
            text.matches("outer loop").count(),
            2,
            "two-triangle quad: expected 2 'outer loop'"
        );
        assert_eq!(
            text.matches("vertex ").count(),
            6,
            "two-triangle quad: expected 6 'vertex ' entries"
        );
    }

    #[test]
    fn write_stl_ascii_empty_mesh() {
        let mesh = Mesh {
            vertices: vec![],
            indices: vec![],
            normals: None,
        };
        let mut buf = Vec::new();
        write_stl_ascii(&mesh, &mut buf).expect("empty mesh should not panic");
        let text = std::str::from_utf8(&buf).expect("must be valid UTF-8");
        assert!(text.starts_with("solid"), "must start with solid");
        assert!(text.contains("endsolid"), "must contain endsolid");
        assert_eq!(
            text.matches("facet normal").count(),
            0,
            "empty mesh: no facets"
        );
    }

    // ── % 3 validation tests ────────────────────────────────────────────────

    #[test]
    fn write_stl_binary_non_multiple_of_three_indices_returns_error() {
        // 2 indices — indices.len() % 3 == 2; trailing indices must not be silently dropped.
        let mesh = Mesh {
            vertices: vec![0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0],
            indices: vec![0, 1],
            normals: None,
        };
        let mut buf = Vec::new();
        let result = write_stl_binary(&mesh, &mut buf);
        assert!(result.is_err(), "non-multiple-of-3 index buffer must return Err");
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::InvalidData,
            "error kind must be InvalidData"
        );
    }

    #[test]
    fn write_stl_ascii_non_multiple_of_three_indices_returns_error() {
        // 4 indices — indices.len() % 3 == 1; trailing index must not be silently dropped.
        let mesh = Mesh {
            vertices: vec![0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.5, 1.0],
            indices: vec![0, 1, 2, 3],
            normals: None,
        };
        let mut buf = Vec::new();
        let result = write_stl_ascii(&mesh, &mut buf);
        assert!(result.is_err(), "non-multiple-of-3 index buffer must return Err");
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::InvalidData,
            "error kind must be InvalidData"
        );
    }

    // ── 3MF serializer tests ─────────────────────────────────────────────────

    /// Helper: build a 12-triangle unit cube mesh (8 vertices, 36 indices).
    ///
    /// Judgment call (task #7137): a deliberate local copy of the canonical
    /// `reify_test_support::mesh_fixtures::unit_cube_mesh`, kept in step by
    /// `crates/reify-ir/tests/cube_fixture_agreement.rs`, which also says why.
    fn unit_cube_mesh() -> Mesh {
        // 8 corners of a unit cube [0,1]^3
        #[rustfmt::skip]
        let vertices: Vec<f32> = vec![
            0.0, 0.0, 0.0, // v0
            1.0, 0.0, 0.0, // v1
            1.0, 1.0, 0.0, // v2
            0.0, 1.0, 0.0, // v3
            0.0, 0.0, 1.0, // v4
            1.0, 0.0, 1.0, // v5
            1.0, 1.0, 1.0, // v6
            0.0, 1.0, 1.0, // v7
        ];
        // 12 triangles (2 per face, 6 faces)
        #[rustfmt::skip]
        let indices: Vec<u32> = vec![
            // -Z face
            0, 2, 1,  0, 3, 2,
            // +Z face
            4, 5, 6,  4, 6, 7,
            // -Y face
            0, 1, 5,  0, 5, 4,
            // +Y face
            3, 7, 6,  3, 6, 2,
            // -X face
            0, 4, 7,  0, 7, 3,
            // +X face
            1, 2, 6,  1, 6, 5,
        ];
        Mesh { vertices, indices, normals: None }
    }

    /// Helper: [`unit_cube_mesh`]'s `[0,1]^3` corners expressed in reify's
    /// SI-metre model space as `[0, 0.030]^3` — a 30 mm cube, topology
    /// unchanged.
    ///
    /// Shared by every test that pins an export writer's LENGTH REGIME (3MF and
    /// both STL writers): 0.030 m is the fixture value whose f32 metre→mm
    /// conversion is measured on [`MM_PER_METRE_F32`], so the same cube pins
    /// magnitude and exactness for every writer that makes the millimetre
    /// promise.
    fn cube_30mm_mesh() -> Mesh {
        let mut mesh = unit_cube_mesh();
        for v in &mut mesh.vertices {
            *v *= 0.030_f32;
        }
        mesh
    }

    #[test]
    fn write_3mf_box_produces_valid_3mf_package() {
        use std::io::Cursor;
        let mesh = unit_cube_mesh();
        let tri_count = mesh.indices.len() / 3; // 12
        let vert_count = mesh.vertices.len() / 3; // 8

        let mut buf = Vec::new();
        write_3mf(&mesh, ThreeMfOptions::default(), &mut buf)
            .expect("write_3mf should succeed");

        // --- ZIP structure assertions ---
        let mut archive = zip::ZipArchive::new(Cursor::new(&buf))
            .expect("output should be a valid ZIP archive");

        // Required OPC parts
        let names: std::collections::HashSet<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().to_string())
            .collect();
        assert!(names.contains("[Content_Types].xml"), "missing [Content_Types].xml");
        assert!(names.contains("_rels/.rels"), "missing _rels/.rels");
        assert!(names.contains("3D/3dmodel.model"), "missing 3D/3dmodel.model");

        // --- 3dmodel.model content assertions ---
        let mut model_file = archive.by_name("3D/3dmodel.model").unwrap();
        let mut model_xml = String::new();
        std::io::Read::read_to_string(&mut model_file, &mut model_xml).unwrap();

        let actual_triangles = model_xml.matches("<triangle ").count();
        assert_eq!(actual_triangles, tri_count,
            "expected {tri_count} <triangle> elements, got {actual_triangles}");

        let actual_verts = model_xml.matches("<vertex ").count();
        assert_eq!(actual_verts, vert_count,
            "expected {vert_count} <vertex> elements, got {actual_verts}");

        // --- Determinism: two calls on the same mesh produce byte-identical output ---
        let mut buf2 = Vec::new();
        write_3mf(&mesh, ThreeMfOptions::default(), &mut buf2)
            .expect("second write_3mf should succeed");
        assert_eq!(buf, buf2, "write_3mf must be byte-deterministic");
    }

    /// Write a 30 mm cube through [`write_3mf`] and read the package back:
    /// returns the `3D/3dmodel.model` XML plus every `<vertex>`'s parsed
    /// `[x, y, z]`.
    ///
    /// The mesh is the unit cube's `[0,1]^3` corners expressed in reify's
    /// SI-metre model space as `[0, 0.030]^3` — topology unchanged. Shared by
    /// the two tests that pin the writer's length regime: one asserts the unit
    /// DECLARATION and the coordinate MAGNITUDES agree, the other that the
    /// metre→millimetre conversion adds no representation noise.
    fn read_back_30mm_cube_3mf() -> (String, Vec<[f64; 3]>) {
        use std::io::Cursor;

        let mesh = cube_30mm_mesh();

        let mut buf = Vec::new();
        write_3mf(&mesh, ThreeMfOptions::default(), &mut buf)
            .expect("write_3mf should succeed");

        // `write_3mf` stores entries with CompressionMethod::Stored, so the
        // default-features-off `zip` dependency can read them back as-is.
        let mut archive = zip::ZipArchive::new(Cursor::new(&buf))
            .expect("output should be a valid ZIP archive");
        let mut model_file = archive.by_name("3D/3dmodel.model").unwrap();
        let mut model_xml = String::new();
        std::io::Read::read_to_string(&mut model_file, &mut model_xml).unwrap();
        drop(model_file);

        fn attr(tail: &str, name: &str) -> f64 {
            // Attributes appear in x, y, z order inside one element, and this
            // element's three attributes all precede the next element's, so
            // the FIRST match after the split point is the right one.
            let key = format!("{name}=\"");
            let start = tail.find(&key).expect("vertex must carry the attribute") + key.len();
            let end = tail[start..].find('"').expect("attribute must be quoted") + start;
            tail[start..end]
                .parse::<f64>()
                .unwrap_or_else(|_| panic!("vertex {name} must be a parsable number"))
        }

        let coords = model_xml
            .split("<vertex ")
            .skip(1)
            .map(|tail| [attr(tail, "x"), attr(tail, "y"), attr(tail, "z")])
            .collect();
        (model_xml, coords)
    }

    /// 3MF export must keep its unit DECLARATION and its vertex PAYLOAD in
    /// agreement: reify model space is SI metres, the package declares
    /// `unit="millimeter"`, so the vertices it carries must be millimetres.
    ///
    /// The two halves DISAGREE today, and that asymmetry IS the defect. The
    /// declaration half already passes — `write_3mf` hardcodes
    /// `unit="millimeter"` — while the payload half fails, because the vertex
    /// buffer is emitted verbatim with no metre→millimetre conversion. A 30 mm
    /// cube is written as 0.030 and read by any 3MF consumer as 30 µm — a
    /// 1000× shrink, the same mislabel as the STEP half of this bug.
    ///
    /// The 1e-5 mm bound is derived, not guessed. `Mesh::vertices` is
    /// `Vec<f32>` and the conversion is done in f32 (see `MM_PER_METRE_F32`),
    /// so each emitted coordinate carries at most 2^-23 relative error — the
    /// input's own representation error plus one re-rounding at the millimetre
    /// magnitude. Across the two AABB endpoints that is 2·30·2^-23 ≈ 7.2e-6 mm
    /// worst case, so 1e-5 is the tightest honest bound; 1e-6 (the f64 STEP
    /// path's bound) is NOT derivable here. In practice the error is 0.0 — the
    /// f32 re-rounding puts `0.030 m` exactly on `30` mm and `0.0` on `0.0` —
    /// but that exactness is pinned by
    /// `write_3mf_emits_exact_millimetre_coordinates_without_conversion_noise`,
    /// NOT here: this test stays about the unit regime alone, so a change to
    /// how coordinates are formatted can never fail it as a unit regression.
    /// 1e-5 sits ~6 orders below the 0.030-vs-30.0 gap it guards, so it cannot
    /// pass while the bug lives.
    #[test]
    fn write_3mf_declares_millimetres_and_scales_metre_vertices() {
        let (model_xml, coords) = read_back_30mm_cube_3mf();

        // (1) DECLARATION half — passes today, and is otherwise unasserted
        // anywhere in the tree.
        assert!(
            model_xml.contains("unit=\"millimeter\""),
            "3MF model part should declare unit=\"millimeter\""
        );

        // (2) PAYLOAD half — every <vertex x=".." y=".." z=".."/> value,
        // folded into a per-axis AABB.
        assert_eq!(coords.len(), 8, "a cube should emit 8 <vertex> elements");
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for c in &coords {
            for axis in 0..3 {
                min[axis] = min[axis].min(c[axis]);
                max[axis] = max[axis].max(c[axis]);
            }
        }

        for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
            let extent = max[axis] - min[axis];
            assert!(
                (extent - 30.0).abs() < 1e-5,
                "a 30 mm cube (0.030 m in reify model space) should span 30.0 mm on {name} in a \
                 millimetre-declared 3MF package, but the vertex AABB extent is {extent} \
                 (min {}, max {}) — declaration and payload disagree",
                min[axis],
                max[axis]
            );
        }
    }

    /// The metre→millimetre conversion must land EXACTLY on the millimetre
    /// values the author wrote: the conversion arithmetic itself must add no
    /// representation noise.
    ///
    /// This is what makes the f32-vs-f64 choice at the emit site a TESTED
    /// behaviour rather than a comment. Doing the multiply as
    /// `f64::from(v) * 1000.0` emits `29.999999329447746` for a `0.030 m`
    /// coordinate — comfortably inside the sibling unit-regime test's 1e-5 mm
    /// AABB tolerance, so that test stays green, while every emitted
    /// coordinate grows from 2 to 18 characters of false precision. The
    /// measured table and the full reasoning live on `MM_PER_METRE_F32`.
    ///
    /// Asserted on the PARSED values, not on the emitted decimal strings: the
    /// property is exactness, and pinning the literal text would additionally
    /// freeze the writer to f32 `{}` (shortest-round-trip) formatting, so a
    /// legitimate formatting change — `{:.6}` for a picky consumer, a fixed
    /// decimal count for byte-determinism — would fail here and read as a
    /// precision regression when it is not.
    ///
    /// The `==` comparisons are exact ON PURPOSE. Both endpoints are exactly
    /// representable in f32 and in f64, so exact equality is the correct
    /// predicate here, and any epsilon loose enough to be worth writing would
    /// also admit the `29.999999329447746` this test exists to reject.
    #[test]
    fn write_3mf_emits_exact_millimetre_coordinates_without_conversion_noise() {
        let (_model_xml, coords) = read_back_30mm_cube_3mf();
        assert_eq!(coords.len(), 8, "a cube should emit 8 <vertex> elements");

        // The cube's corners are [0, 0.030]^3 m, so in millimetres every
        // emitted coordinate must be exactly 0 or exactly 30.
        for (i, c) in coords.iter().enumerate() {
            for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
                let v = c[axis];
                assert!(
                    v == 0.0 || v == 30.0,
                    "vertex {i} {name} = {v} — a [0, 0.030] m cube must emit exactly 0 or 30 in \
                     a millimetre-declared 3MF package; the metre→millimetre conversion is \
                     introducing avoidable representation noise (see MM_PER_METRE_F32)"
                );
            }
        }

        // ...and both values must actually OCCUR on every axis, so a collapsed
        // or all-zero payload cannot satisfy the check above vacuously.
        for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
            assert!(
                coords.iter().any(|c| c[axis] == 0.0),
                "no vertex carries {name} = 0"
            );
            assert!(
                coords.iter().any(|c| c[axis] == 30.0),
                "no vertex carries {name} = 30"
            );
        }
    }

    #[test]
    fn write_3mf_malformed_mesh_returns_err() {
        // 4 indices — not a multiple of 3; must be rejected.
        let mesh = Mesh {
            vertices: vec![0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.5, 1.0],
            indices: vec![0, 1, 2, 3],
            normals: None,
        };
        let mut buf = Vec::new();
        let result = write_3mf(&mesh, ThreeMfOptions::default(), &mut buf);
        assert!(result.is_err(), "non-multiple-of-3 index buffer must return Err");
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::InvalidData,
            "error kind must be InvalidData"
        );
    }

    #[test]
    fn write_3mf_malformed_vertex_buffer_returns_err() {
        // 7 floats — not a multiple of 3; the trailing dangling float must be
        // rejected rather than silently truncated (asymmetric-validation fix).
        let mesh = Mesh {
            vertices: vec![0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.5],
            indices: vec![],
            normals: None,
        };
        let mut buf = Vec::new();
        let result = write_3mf(&mesh, ThreeMfOptions::default(), &mut buf);
        assert!(result.is_err(), "non-multiple-of-3 vertex buffer must return Err");
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::InvalidData,
            "error kind must be InvalidData"
        );
    }

    #[test]
    fn write_3mf_materials_gate_emits_w_3mf_no_materials() {
        use std::io::Cursor;
        let mesh = unit_cube_mesh();

        // (a) include_materials: true → warning emitted, geometry still written
        {
            let mut buf = Vec::new();
            let warnings = write_3mf(
                &mesh,
                ThreeMfOptions { color: None, include_materials: true, include_colors: false },
                &mut buf,
            )
            .expect("write_3mf with include_materials should succeed");

            assert_eq!(warnings, vec![ThreeMfWarning::NoMaterials],
                "include_materials:true must emit NoMaterials warning");
            assert_eq!(warnings[0].code(), "W_3MF_NO_MATERIALS",
                "NoMaterials.code() must return 'W_3MF_NO_MATERIALS'");

            // Geometry must still be present
            let mut archive = zip::ZipArchive::new(Cursor::new(&buf)).unwrap();
            let mut model_file = archive.by_name("3D/3dmodel.model").unwrap();
            let mut xml = String::new();
            std::io::Read::read_to_string(&mut model_file, &mut xml).unwrap();
            assert!(xml.matches("<triangle ").count() > 0,
                "geometry must be written even when include_materials:true");
        }

        // (b) include_colors: true → warning emitted
        {
            let mut buf = Vec::new();
            let warnings = write_3mf(
                &mesh,
                ThreeMfOptions { color: None, include_materials: false, include_colors: true },
                &mut buf,
            )
            .expect("write_3mf with include_colors should succeed");

            assert_eq!(warnings, vec![ThreeMfWarning::NoMaterials],
                "include_colors:true must emit NoMaterials warning");
        }

        // (c) default (both false) → no warnings
        {
            let mut buf = Vec::new();
            let warnings = write_3mf(&mesh, ThreeMfOptions::default(), &mut buf)
                .expect("write_3mf with defaults should succeed");

            assert!(warnings.is_empty(),
                "default ThreeMfOptions (both flags false) must produce no warnings");
        }
    }

    /// [RED step-1 / task δ #4763] `write_3mf` with `color: Some(Rgb8)` must:
    /// (a) emit a `<basematerials id="2">` resource with `displaycolor="#8899AAFF"`
    ///     (uppercase hex + fixed FF alpha);
    /// (b) add `pid="2" pindex="0"` to the `<object>` tag;
    /// (c) write 12 triangles (geometry present);
    /// (d) return an EMPTY warnings Vec (color present ⇒ NoMaterials suppressed
    ///     even when include_materials/include_colors are both true).
    ///
    /// Fails to compile until step-2 adds `color: Option<Rgb8>` to ThreeMfOptions.
    #[test]
    fn write_3mf_color_emits_basematerials_and_suppresses_warning() {
        use crate::color::Rgb8;
        use std::io::Cursor;
        let mesh = unit_cube_mesh();
        let mut buf = Vec::new();
        let warnings = write_3mf(
            &mesh,
            ThreeMfOptions {
                color: Some(Rgb8 { r: 0x88, g: 0x99, b: 0xAA }),
                include_materials: true,
                include_colors: true,
            },
            &mut buf,
        )
        .expect("write_3mf with color should succeed");

        // (d) color present → warning suppressed even with include_* true
        assert!(
            warnings.is_empty(),
            "color present must suppress NoMaterials warning; got: {warnings:?}"
        );

        let mut archive = zip::ZipArchive::new(Cursor::new(&buf)).unwrap();
        let mut model_file = archive.by_name("3D/3dmodel.model").unwrap();
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut model_file, &mut xml).unwrap();

        // (a) basematerials resource with exact displaycolor
        assert!(xml.contains("<basematerials"), "XML must contain <basematerials; xml:\n{xml}");
        assert!(
            xml.contains("displaycolor=\"#8899AAFF\""),
            "displaycolor must be uppercase hex + FF alpha; xml:\n{xml}"
        );

        // (b) object tag carries pid and pindex
        assert!(xml.contains("pid=\"2\""), "object must carry pid=\"2\"; xml:\n{xml}");
        assert!(xml.contains("pindex=\"0\""), "object must carry pindex=\"0\"; xml:\n{xml}");

        // (c) geometry still present
        let tri_count = xml.matches("<triangle ").count();
        assert_eq!(tri_count, 12, "unit cube must have 12 triangles; got {tri_count}");
    }

    // ── TopologyAttributeTable::remove unit tests (task 4349) ─────────────────

    fn make_topology_attribute() -> TopologyAttribute {
        TopologyAttribute {
            feature_id: FeatureId::realization("test_entity", 0),
            role: Role::Side,
            local_index: 0,
            user_label: None,
            mod_history: Vec::new(),
        }
    }

    /// `remove` returns `Some(attr)` after a `record` and the entry is gone.
    #[test]
    fn topology_attribute_table_remove_returns_some_and_empties_entry() {
        let mut table = TopologyAttributeTable::default();
        let id = KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(1),
        };
        table.record(id, make_topology_attribute());
        let removed = table.remove(id);
        assert!(removed.is_some(), "remove must return Some after record");
        assert!(table.lookup(id).is_none(), "entry must be gone after remove");
        assert!(table.is_empty(), "table must be empty after removing the only entry");
    }

    /// `remove` returns `None` when the id was never recorded.
    #[test]
    fn topology_attribute_table_remove_absent_returns_none() {
        let mut table = TopologyAttributeTable::default();
        let removed = table.remove(KernelHandle {
            kernel: KernelId::Occt,
            id: GeometryHandleId(99),
        });
        assert!(removed.is_none(), "remove of absent id must return None");
    }

    // ── TopologyAttributeTable::result_faces descriptor store (task 4637) ──

    /// A second, distinct `TopologyAttribute` — pairs with
    /// `make_topology_attribute`'s `Role::Side`/`local_index: 0` so tests can
    /// tell the two apart.
    fn make_topology_attribute_b() -> TopologyAttribute {
        TopologyAttribute {
            feature_id: FeatureId::realization("test_entity_b", 1),
            role: Role::NewEdge,
            local_index: 1,
            user_label: None,
            mod_history: Vec::new(),
        }
    }

    /// `result_faces` is a separate descriptor-keyed store (task #4637,
    /// substrate for #4263): independently keyed by `ResultFaceDescriptor`
    /// (`KernelHandle` + `run_original_id` + `face_id`), last-write-wins on
    /// `record_result_face`, and orthogonal to the existing `entries` map —
    /// `record`/`lookup`/`iter` must never observe a `record_result_face`
    /// write. That orthogonality is load-bearing: the engine's per-
    /// realization diagnostic scan (`reify_eval::engine_build`) walks
    /// `entries` via `iter()` only, so keeping result-face writes out of
    /// `entries` keeps them invisible to that scan.
    #[test]
    fn topology_attribute_table_result_face_store_records_and_looks_up() {
        let handle = KernelHandle {
            kernel: KernelId::Manifold,
            id: GeometryHandleId(7),
        };
        let d1 = ResultFaceDescriptor {
            handle,
            run_original_id: 10,
            face_id: 100,
        };
        // d2 differs only in face_id.
        let d2 = ResultFaceDescriptor { face_id: 200, ..d1 };
        // d3 differs only in handle.
        let d3 = ResultFaceDescriptor {
            handle: KernelHandle {
                kernel: KernelId::Manifold,
                id: GeometryHandleId(8),
            },
            ..d1
        };

        let attr_a = make_topology_attribute();
        let attr_b = make_topology_attribute_b();

        let mut table = TopologyAttributeTable::default();
        assert!(
            table.lookup_result_face(d1).is_none(),
            "result-face store must start empty"
        );

        table.record_result_face(d1, attr_a.clone());
        assert_eq!(
            table.lookup_result_face(d1),
            Some(&attr_a),
            "d1 must resolve to attr_a after record_result_face"
        );
        assert!(
            table.lookup_result_face(d2).is_none(),
            "d2 (distinct face_id) must remain independent of d1"
        );

        table.record_result_face(d2, attr_b.clone());
        table.record_result_face(d3, attr_a.clone());
        assert_eq!(
            table.iter_result_faces().count(),
            3,
            "three independently-keyed descriptors must yield three entries"
        );
        assert_eq!(table.result_face_len(), 3);

        // Last-write-wins on a repeat `record_result_face` for the same key.
        table.record_result_face(d1, attr_b.clone());
        assert_eq!(
            table.lookup_result_face(d1),
            Some(&attr_b),
            "record_result_face must overwrite d1's prior entry (last-write-wins)"
        );
        assert_eq!(
            table.result_face_len(),
            3,
            "overwriting d1 must not add a fourth entry"
        );

        // Orthogonal to `entries`: none of the above writes are visible there.
        assert!(
            table.lookup(handle).is_none(),
            "result-face writes must not create an `entries` entry at the same KernelHandle"
        );
        assert_eq!(
            table.iter().count(),
            0,
            "result-face writes must not be visible via the `entries`-only iter()"
        );
    }

    /// `GeometryOp::Fillet` records a curated `edges` selection alongside
    /// `target`/`radius`. A non-empty list names the specific edges to round;
    /// an empty list is the all-edges back-compat path (legacy 2-arg fillet).
    #[test]
    fn fillet_records_curated_edges_selection() {
        // Curated selection: four named edges.
        let curated = GeometryOp::Fillet {
            target: GeometryHandleId(1),
            edges: vec![
                GeometryHandleId(2),
                GeometryHandleId(3),
                GeometryHandleId(4),
                GeometryHandleId(5),
            ],
            radius: Value::Real(0.002),
        };
        match curated {
            GeometryOp::Fillet { edges, .. } => {
                assert_eq!(edges.len(), 4, "curated fillet must record all 4 edges");
            }
            _ => panic!("expected GeometryOp::Fillet"),
        }

        // Back-compat: empty edges = all-edges fillet.
        let all_edges = GeometryOp::Fillet {
            target: GeometryHandleId(1),
            edges: vec![],
            radius: Value::Real(0.002),
        };
        match all_edges {
            GeometryOp::Fillet { edges, .. } => {
                assert!(
                    edges.is_empty(),
                    "2-arg back-compat fillet must record an empty edge selection"
                );
            }
            _ => panic!("expected GeometryOp::Fillet"),
        }
    }

    /// `GeometryOp::Chamfer` records a curated `edges` selection alongside
    /// `target`/`distance`. A non-empty list names the specific edges to chamfer;
    /// an empty list is the all-edges back-compat path (legacy 2-arg chamfer).
    /// β parallel of `fillet_records_curated_edges_selection` (task 4185).
    #[test]
    fn chamfer_records_curated_edges_selection() {
        // Curated selection: four named edges.
        let curated = GeometryOp::Chamfer {
            target: GeometryHandleId(1),
            edges: vec![
                GeometryHandleId(2),
                GeometryHandleId(3),
                GeometryHandleId(4),
                GeometryHandleId(5),
            ],
            distance: Value::Real(0.002),
        };
        match curated {
            GeometryOp::Chamfer { edges, .. } => {
                assert_eq!(edges.len(), 4, "curated chamfer must record all 4 edges");
            }
            _ => panic!("expected GeometryOp::Chamfer"),
        }

        // Back-compat: empty edges = all-edges chamfer.
        let all_edges = GeometryOp::Chamfer {
            target: GeometryHandleId(1),
            edges: vec![],
            distance: Value::Real(0.002),
        };
        match all_edges {
            GeometryOp::Chamfer { edges, .. } => {
                assert!(
                    edges.is_empty(),
                    "2-arg back-compat chamfer must record an empty edge selection"
                );
            }
            _ => panic!("expected GeometryOp::Chamfer"),
        }
    }

    /// `GeometryOp::ChamferAsymmetric` records all four fields: `target`, a
    /// curated `edges` selection, and the two distinct setbacks `d1`/`d2`. The
    /// asymmetric op always carries an explicit edge selection at the .ri
    /// surface; an empty list is the all-edges back-compat path (direct-IR
    /// only). β (task 4185).
    #[test]
    fn chamfer_asymmetric_records_fields() {
        let op = GeometryOp::ChamferAsymmetric {
            target: GeometryHandleId(1),
            edges: vec![
                GeometryHandleId(2),
                GeometryHandleId(3),
                GeometryHandleId(4),
                GeometryHandleId(5),
            ],
            d1: Value::Real(0.001),
            d2: Value::Real(0.002),
        };
        match op {
            GeometryOp::ChamferAsymmetric {
                target,
                edges,
                d1,
                d2,
            } => {
                assert_eq!(target, GeometryHandleId(1), "target must round-trip");
                assert_eq!(edges.len(), 4, "asymmetric chamfer must record all 4 edges");
                assert_eq!(d1, Value::Real(0.001), "d1 setback must round-trip");
                assert_eq!(d2, Value::Real(0.002), "d2 setback must round-trip");
            }
            _ => panic!("expected GeometryOp::ChamferAsymmetric"),
        }
    }

    /// δ / contract: `GeometryOp::Draft` records a curated `faces` selection
    /// alongside `target`/`angle`/`plane`. A non-empty list names the specific
    /// faces to draft; an empty list is the all-draftable back-compat path
    /// (legacy 3-arg `draft(solid, angle, plane)`).
    ///
    /// RED until step-2 adds the `faces` field.
    #[test]
    fn draft_records_curated_faces_selection() {
        // Curated selection: one named face.
        let curated = GeometryOp::Draft {
            target: GeometryHandleId(1),
            faces: vec![GeometryHandleId(2)],
            angle: Value::angle(0.05),
            plane: GeometryHandleId(3),
        };
        match curated {
            GeometryOp::Draft { faces, .. } => {
                assert_eq!(
                    faces.len(),
                    1,
                    "curated draft must record the 1 curated face"
                );
            }
            _ => panic!("expected GeometryOp::Draft"),
        }

        // Back-compat: empty faces = all-draftable.
        let all_faces = GeometryOp::Draft {
            target: GeometryHandleId(1),
            faces: vec![],
            angle: Value::angle(0.05),
            plane: GeometryHandleId(3),
        };
        match all_faces {
            GeometryOp::Draft { faces, .. } => {
                assert!(
                    faces.is_empty(),
                    "3-arg back-compat draft must record an empty face selection"
                );
            }
            _ => panic!("expected GeometryOp::Draft"),
        }
    }

    /// ζ / contract C4: `MaxDeviation` is repr-gate-classified `BRepOnly` and
    /// has the canonical kind label "MaxDeviation".
    ///
    /// RED until step-2 adds the variant.
    #[test]
    fn max_deviation_query_has_brep_only_capability_and_kind_name() {
        let q = GeometryQuery::MaxDeviation {
            actual: GeometryHandleId(1),
            nominal: GeometryHandleId(2),
            tolerance: 1e-4,
        };
        assert_eq!(
            q.capability_kind(),
            QueryCapability::BRepOnly,
            "MaxDeviation must be BRepOnly: both operands require an exact B-rep (OCCT)"
        );
        assert_eq!(
            q.kind_name(),
            "MaxDeviation",
            "MaxDeviation kind_name must be the canonical string \"MaxDeviation\""
        );
    }

    /// Verify that the three θ conformance predicates IsClosed/IsConnected/IsBounded
    /// map to `QueryCapability::BRepAndMesh` and carry the expected `kind_name()` tokens.
    ///
    /// RED until step-2 (#4171) adds the three `GeometryQuery` variants,
    /// `kind_name()` arms, and `capability_kind()` arms.
    #[test]
    fn is_closed_is_connected_is_bounded_have_brep_and_mesh_capability_and_correct_kind_name() {
        let h = GeometryHandleId(1);

        assert_eq!(
            GeometryQuery::IsClosed(h).capability_kind(),
            QueryCapability::BRepAndMesh,
            "IsClosed must map to QueryCapability::BRepAndMesh"
        );
        assert_eq!(
            GeometryQuery::IsClosed(h).kind_name(),
            "IsClosed",
            "IsClosed kind_name must be \"IsClosed\""
        );

        assert_eq!(
            GeometryQuery::IsConnected(h).capability_kind(),
            QueryCapability::BRepAndMesh,
            "IsConnected must map to QueryCapability::BRepAndMesh"
        );
        assert_eq!(
            GeometryQuery::IsConnected(h).kind_name(),
            "IsConnected",
            "IsConnected kind_name must be \"IsConnected\""
        );

        assert_eq!(
            GeometryQuery::IsBounded(h).capability_kind(),
            QueryCapability::BRepAndMesh,
            "IsBounded must map to QueryCapability::BRepAndMesh"
        );
        assert_eq!(
            GeometryQuery::IsBounded(h).kind_name(),
            "IsBounded",
            "IsBounded kind_name must be \"IsBounded\""
        );
    }

    // ── Export-options surface (task ε: STEPVersion → schema selection) ──────

    /// Pins the kernel-neutral export-options surface introduced for STEP
    /// schema selection. `StepSchema` is a kernel-agnostic enum whose
    /// `as_str()` yields the DSL `STEPVersion` variant names ("AP203" /
    /// "AP214" / "AP242"); the OCCT-private token mapping (AP214→AP214DIS,
    /// AP242→AP242DIS) lives in `occt_wrapper.cpp`, NOT here. The default
    /// schema is AP214, matching the DSL `STEPOutput.version` default.
    #[test]
    fn step_schema_default_and_as_str() {
        // Default schema is AP214 (mirrors STEPOutput.version's DSL default).
        assert_eq!(StepSchema::default(), StepSchema::Ap214);

        // as_str() yields the DSL variant names (kernel-neutral), NOT the
        // OCCT-private write.step.schema tokens.
        assert_eq!(StepSchema::Ap203.as_str(), "AP203");
        assert_eq!(StepSchema::Ap214.as_str(), "AP214");
        assert_eq!(StepSchema::Ap242.as_str(), "AP242");
    }

    /// `ExportOptions` carries per-export knobs; its `Default` selects the
    /// default STEP schema (AP214), so an absent DSL `version` round-trips to
    /// the same schema OCCT would write today.
    #[test]
    fn export_options_default_is_ap214() {
        let opts = ExportOptions::default();
        assert_eq!(opts.step_schema, StepSchema::Ap214);
    }

    /// `ExportWarning` is the kernel-neutral signal the OCCT writer raises on
    /// honest AP242→AP214 degradation; the reify-eval driver translates it
    /// into a user-facing diagnostic. It must be constructible and `Eq`.
    #[test]
    fn export_warning_is_constructible_and_eq() {
        let w = ExportWarning::StepAp242Fallback;
        assert_eq!(w, ExportWarning::StepAp242Fallback);
    }

    /// A minimal kernel that only implements the required `export`: it writes
    /// a deterministic marker so the default `export_with_options` delegation
    /// can be proven byte-for-byte. It does NOT override
    /// `export_with_options`, so it exercises the trait DEFAULT.
    struct EchoExportKernel;

    impl GeometryKernel for EchoExportKernel {
        fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
            Err(GeometryError::OperationFailed(
                "not used by this test".into(),
            ))
        }
        fn query(&self, _q: &GeometryQuery) -> Result<Value, QueryError> {
            Err(QueryError::QueryFailed("not used by this test".into()))
        }
        fn export(
            &self,
            handle: GeometryHandleId,
            format: ExportFormat,
            writer: &mut dyn std::io::Write,
        ) -> Result<(), ExportError> {
            // Deterministic, input-dependent bytes so delegation is provable.
            write!(writer, "EXPORT:{:?}:{}", format, handle.0)
                .map_err(|e| ExportError::IoError(e.to_string()))
        }
        fn tessellate(&self, _h: GeometryHandleId, _t: f64) -> Result<Mesh, TessError> {
            Err(TessError::TessellationFailed(
                "not used by this test".into(),
            ))
        }
    }

    /// The trait DEFAULT `export_with_options` must delegate to `export`:
    /// it writes exactly the bytes a plain `export` writes and returns an
    /// empty `Vec<ExportWarning>` (no kernel knows about options unless it
    /// overrides the method). This is what keeps every non-OCCT kernel
    /// (manifold, openvdb, mocks, GUI) compiling unchanged.
    #[test]
    fn default_export_with_options_delegates_to_export() {
        let kernel = EchoExportKernel;
        let handle = GeometryHandleId(7);
        let format = ExportFormat::Step;

        // Reference bytes from the plain `export`.
        let mut expected = Vec::new();
        kernel.export(handle, format, &mut expected).unwrap();

        // The default `export_with_options` must produce the same bytes and
        // no warnings, ignoring the supplied options.
        let mut actual = Vec::new();
        let warnings = kernel
            .export_with_options(handle, format, &ExportOptions::default(), &mut actual)
            .unwrap();

        assert_eq!(actual, expected, "default delegation must write identical bytes");
        assert!(warnings.is_empty(), "default delegation must return no warnings");

        // A non-default schema is likewise ignored by the default impl.
        let mut actual_ap203 = Vec::new();
        let warnings_ap203 = kernel
            .export_with_options(
                handle,
                format,
                &ExportOptions { step_schema: StepSchema::Ap203, ..ExportOptions::default() },
                &mut actual_ap203,
            )
            .unwrap();
        assert_eq!(
            actual_ap203, expected,
            "default impl ignores options entirely — bytes are schema-independent"
        );
        assert!(warnings_ap203.is_empty());
    }

    /// RED step-3 (task 4670): GEOMETRY_OP_DESCRIPTORS completeness + spot-checks.
    ///
    /// (a) For every GeometryOpDiscriminants::iter() discriminant d, exactly one
    ///     row must exist in GEOMETRY_OP_DESCRIPTORS (catches missing AND duplicate
    ///     rows — RED if a variant is added without a row).
    /// (b) GEOMETRY_OP_DESCRIPTORS.len() == GeometryOpDiscriminants::COUNT.
    /// (c) Spot-checks representative rows via descriptor_for, one per ParentRole
    ///     class.
    ///
    /// RED until step-4 defines ParentRole, OpDescriptor, GEOMETRY_OP_DESCRIPTORS,
    /// and descriptor_for.
    #[test]
    fn geometry_op_descriptors_table_is_complete() {
        use strum::{EnumCount, IntoEnumIterator};

        // (a) Exactly one row per discriminant.
        for d in GeometryOpDiscriminants::iter() {
            let count = GEOMETRY_OP_DESCRIPTORS.iter().filter(|r| r.disc == d).count();
            assert_eq!(
                count,
                1,
                "GEOMETRY_OP_DESCRIPTORS must have exactly 1 row for {:?}, found {}",
                d,
                count
            );
        }

        // (b) Total length matches COUNT.
        assert_eq!(
            GEOMETRY_OP_DESCRIPTORS.len(),
            GeometryOpDiscriminants::COUNT,
            "GEOMETRY_OP_DESCRIPTORS.len() must equal GeometryOpDiscriminants::COUNT"
        );

        // (c) Spot-check one row per ParentRole class.
        let box_desc = descriptor_for(GeometryOpDiscriminants::Box).expect("Box must have a descriptor");
        assert_eq!(box_desc.operation, Some(Operation::PrimitiveBox));
        assert_eq!(box_desc.parent_role, ParentRole::None);
        assert_eq!(box_desc.kind_token, "Box");

        let union_desc = descriptor_for(GeometryOpDiscriminants::Union).expect("Union must have a descriptor");
        assert_eq!(union_desc.operation, Some(Operation::BooleanUnion));
        assert_eq!(union_desc.parent_role, ParentRole::Pair);
        assert_eq!(union_desc.kind_token, "Union");

        let fillet_desc = descriptor_for(GeometryOpDiscriminants::Fillet).expect("Fillet must have a descriptor");
        assert_eq!(fillet_desc.operation, Some(Operation::ModifyFillet));
        assert_eq!(fillet_desc.parent_role, ParentRole::SingleTarget);
        assert_eq!(fillet_desc.kind_token, "Fillet");

        let extrude_desc = descriptor_for(GeometryOpDiscriminants::Extrude).expect("Extrude must have a descriptor");
        assert_eq!(extrude_desc.operation, Some(Operation::SweepExtrude));
        assert_eq!(extrude_desc.parent_role, ParentRole::SingleProfile);
        assert_eq!(extrude_desc.kind_token, "Extrude");

        let loft_desc = descriptor_for(GeometryOpDiscriminants::Loft).expect("Loft must have a descriptor");
        assert_eq!(loft_desc.operation, Some(Operation::SweepLoft));
        assert_eq!(loft_desc.parent_role, ParentRole::VariadicProfiles);
        assert_eq!(loft_desc.kind_token, "Loft");

        let split_desc = descriptor_for(GeometryOpDiscriminants::Split).expect("Split must have a descriptor");
        assert_eq!(split_desc.operation, None);
        assert_eq!(split_desc.parent_role, ParentRole::TopologySelector);
        assert_eq!(split_desc.kind_token, "Split");
    }

    /// RED step-1 (task 4670): GeometryOpDiscriminants enum must be iterable
    /// and its count must equal its COUNT constant. Spot-checks that iter()
    /// yields discriminants for Box, Split, and EllipseProfile variants.
    ///
    /// RED until step-2 adds strum::EnumDiscriminants to GeometryOp's derive
    /// and the #[strum_discriminants(...)] attribute above pub enum GeometryOp.
    #[test]
    fn geometry_op_discriminants_enumerate_all_variants() {
        use strum::{EnumCount, IntoEnumIterator};
        assert_eq!(
            GeometryOpDiscriminants::iter().count(),
            GeometryOpDiscriminants::COUNT,
            "GeometryOpDiscriminants::iter() count must match COUNT"
        );
        assert!(
            GeometryOpDiscriminants::iter().any(|d| d == GeometryOpDiscriminants::Box),
            "iter() must yield GeometryOpDiscriminants::Box"
        );
        assert!(
            GeometryOpDiscriminants::iter().any(|d| d == GeometryOpDiscriminants::Split),
            "iter() must yield GeometryOpDiscriminants::Split"
        );
        assert!(
            GeometryOpDiscriminants::iter()
                .any(|d| d == GeometryOpDiscriminants::EllipseProfile),
            "iter() must yield GeometryOpDiscriminants::EllipseProfile"
        );
    }

    // ── MeshContract (INV-GEO-1): validate() / weld_positions() / weldedness() ──

    /// V0=(0,0,0) V1=(1,0,0) V2=(0,1,0) V3=(0,0,1) — a minimal outward-wound
    /// closed tetrahedron shared by every `MeshContract` test below.
    fn tetra_positions() -> [[f32; 3]; 4] {
        [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ]
    }

    /// The four outward-wound faces of [`tetra_positions`] (verified by
    /// cross-product sign against the tetrahedron centroid).
    fn tetra_faces() -> [[u32; 3]; 4] {
        [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]
    }

    /// The tetrahedron with each corner referenced once — already
    /// position-welded.
    fn welded_tetra_mesh() -> Mesh {
        let positions = tetra_positions();
        let vertices: Vec<f32> = positions.iter().flat_map(|v| v.iter().copied()).collect();
        let indices: Vec<u32> = tetra_faces().into_iter().flatten().collect();
        Mesh {
            vertices,
            indices,
            normals: None,
        }
    }

    /// The same tetrahedron emitted as 12 per-face-block vertices (each
    /// corner duplicated per incident face), mirroring OCCT's per-face
    /// tessellation output (occt_wrapper.cpp:5847), which is unwelded by
    /// design.
    fn per_face_block_tetra_mesh() -> Mesh {
        let positions = tetra_positions();
        let mut vertices = Vec::with_capacity(12 * 3);
        for face in tetra_faces() {
            for corner in face {
                vertices.extend_from_slice(&positions[corner as usize]);
            }
        }
        let indices: Vec<u32> = (0..12).collect();
        Mesh {
            vertices,
            indices,
            normals: None,
        }
    }

    #[test]
    fn validate_accepts_valid_closed_welded_tetra() {
        let mesh = welded_tetra_mesh();
        let validated = mesh
            .validate(0.0)
            .expect("closed outward-wound welded tetra must satisfy the mesh contract");
        assert_eq!(validated.mesh().vertices, mesh.vertices);
        assert_eq!(validated.mesh().indices, mesh.indices);
    }

    #[test]
    fn validate_accepts_unwelded_per_face_blocks() {
        let mesh = per_face_block_tetra_mesh();
        mesh.validate(0.0).expect(
            "unwelded per-face-block tetra (OCCT-style) must be accepted; internal \
             position-welding makes it closed and consistently wound",
        );
    }

    #[test]
    fn weldedness_reports_merges() {
        let unwelded = per_face_block_tetra_mesh().weldedness(0.0);
        assert!(!unwelded.raw_welded);
        assert_eq!(unwelded.weld_merged_verts, 8);

        let welded = welded_tetra_mesh().weldedness(0.0);
        assert!(welded.raw_welded);
        assert_eq!(welded.weld_merged_verts, 0);

        // `tol` is documented as unused — welding is always bit-exact (§13
        // Q2 of the PRD) — so wildly different `tol` values must produce an
        // identical report; pins that documented behavior against drift.
        assert_eq!(
            per_face_block_tetra_mesh().weldedness(0.0),
            per_face_block_tetra_mesh().weldedness(999.0)
        );
        assert_eq!(
            welded_tetra_mesh().weldedness(0.0),
            welded_tetra_mesh().weldedness(999.0)
        );
    }

    /// Pins [`Mesh::weld_positions`]'s two documented keying edge cases: a
    /// corner encoded as `-0.0` in one triangle vs `+0.0` in another (must
    /// normalize to the same canonical vertex) and a bit-for-bit duplicate
    /// corner (plain shared-vertex welding). Without a direct test of the
    /// remap's actual content, only end-to-end `validate`/
    /// `check_mesh_contract*` tests exercise `weld_positions` indirectly —
    /// those only check the final Ok/Err verdict, so a keying regression
    /// (e.g. dropping the `-0.0` normalization) could silently produce a
    /// different-but-still-valid remap without any of them failing.
    #[test]
    fn weld_positions_normalizes_signed_zero_and_dedups_bit_exact_duplicates() {
        let mesh = Mesh {
            vertices: vec![
                // triangle 0
                -0.0, 0.0, 0.0, // corner A, encoded as -0.0
                1.0, 0.0, 0.0, // corner B
                0.0, 1.0, 0.0, // corner C
                // triangle 1
                0.0, 0.0, 0.0, // corner A again, encoded as +0.0 this time
                1.0, 0.0, 0.0, // corner B again, bit-for-bit duplicate
                0.0, 0.0, 1.0, // corner D
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            normals: None,
        };

        let (_, remap) = mesh.weld_positions();

        assert_eq!(
            remap,
            vec![0, 1, 2, 0, 1, 3],
            "weld_positions must collapse the -0.0/+0.0 corner pair (idx 0 \
             and 3) and the bit-exact duplicate (idx 1 and 4) to shared \
             canonical indices in first-seen order; got {remap:?}"
        );
    }

    #[test]
    fn validate_rejects_non_finite() {
        // A NaN vertex coordinate on vertex 1 (x-component).
        let mut nan_vertex_mesh = welded_tetra_mesh();
        nan_vertex_mesh.vertices[3] = f32::NAN; // vertex 1, x-component (index * stride 3)
        let err = nan_vertex_mesh
            .validate(0.0)
            .expect_err("a mesh with a NaN vertex coordinate must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::Finite);
        assert!(err.counts.nan_verts >= 1);
        match err.witness {
            MeshWitness::Vertex { index, .. } => {
                assert_eq!(index, 1, "witness must name the offending vertex")
            }
            other => panic!("expected MeshWitness::Vertex naming the offender, got {other:?}"),
        }

        // A +Inf normal component (y-component of vertex 2's normal) — the
        // vertex positions themselves stay all-finite.
        let mut inf_normal_mesh = welded_tetra_mesh();
        let normal_len = inf_normal_mesh.vertices.len();
        inf_normal_mesh.normals = Some(vec![0.0_f32; normal_len]);
        inf_normal_mesh.normals.as_mut().unwrap()[2 * 3 + 1] = f32::INFINITY;
        let err = inf_normal_mesh
            .validate(0.0)
            .expect_err("a mesh with a +Inf normal component must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::Finite);
        assert!(err.counts.nan_verts >= 1);
        match err.witness {
            MeshWitness::Vertex { coord, .. } => assert!(
                coord.iter().any(|c| !c.is_finite()),
                "witness coord must carry the non-finite NORMAL value, not a finite \
                 position decoy: {coord:?}"
            ),
            other => panic!("expected MeshWitness::Vertex naming the offender, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_out_of_bounds_index() {
        // The last triangle's last index is bumped to 4, but the tetra only
        // has 4 vertices (valid indices 0..=3).
        let mut oob_mesh = welded_tetra_mesh();
        let last = oob_mesh.indices.len() - 1;
        oob_mesh.indices[last] = 4;
        let err = oob_mesh
            .validate(0.0)
            .expect_err("a mesh with an out-of-bounds triangle index must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::IndexValid);
        assert!(err.counts.oob_indices >= 1);
        match err.witness {
            MeshWitness::Triangle { .. } => {}
            other => panic!("expected MeshWitness::Triangle naming the offender, got {other:?}"),
        }

        // A dangling trailing group (indices.len() % 3 != 0) is also
        // reported as IndexValid.
        let mut truncated_mesh = welded_tetra_mesh();
        truncated_mesh.indices.pop();
        assert_ne!(truncated_mesh.indices.len() % 3, 0);
        let err = truncated_mesh.validate(0.0).expect_err(
            "a mesh whose index buffer length is not a multiple of 3 must fail the mesh contract",
        );
        assert_eq!(err.invariant, MeshInvariant::IndexValid);
    }

    #[test]
    fn validate_rejects_malformed_vertex_buffer_length() {
        // A `vertices` buffer whose length isn't a multiple of 3 (one
        // dangling trailing float) must be a first-class IndexValid
        // violation rather than silently truncated away by `len() / 3`,
        // mirroring the analogous `indices` check above.
        let mut mesh = welded_tetra_mesh();
        mesh.vertices.push(0.0);
        assert_ne!(mesh.vertices.len() % 3, 0);
        let err = mesh.validate(0.0).expect_err(
            "a vertices buffer whose length isn't a multiple of 3 must fail the mesh contract",
        );
        assert_eq!(err.invariant, MeshInvariant::IndexValid);
        assert!(err.counts.oob_indices >= 1);
    }

    #[test]
    fn validate_rejects_mismatched_normals_length() {
        // A `normals` buffer present but not the same length as `vertices`
        // must be rejected rather than silently under/over-scanned by the
        // Finite check's `base + 3 <= normals.len()` guard (which would
        // otherwise let a non-finite value hide in the unmatched region).
        let mut short_normals = welded_tetra_mesh();
        let full_len = short_normals.vertices.len();
        short_normals.normals = Some(vec![0.0_f32; full_len - 3]); // one vertex short
        let err = short_normals
            .validate(0.0)
            .expect_err("a normals buffer shorter than vertices must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::IndexValid);

        let mut long_normals = welded_tetra_mesh();
        long_normals.normals = Some(vec![0.0_f32; full_len + 3]); // one vertex too many
        let err = long_normals
            .validate(0.0)
            .expect_err("a normals buffer longer than vertices must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::IndexValid);
    }

    #[test]
    fn validate_rejects_degenerate_triangle() {
        // (a) A repeated raw index within a triangle collapses two corners
        // onto the same position — zero area regardless of tol.
        let repeated_index_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 1],
            normals: None,
        };
        let err = repeated_index_mesh
            .validate(0.0)
            .expect_err("a triangle with a repeated index must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::NonDegenerate);
        assert!(err.counts.degenerate_tris >= 1);
        match err.witness {
            MeshWitness::Triangle { .. } => {}
            other => panic!("expected MeshWitness::Triangle naming the offender, got {other:?}"),
        }

        // (b) Three distinct raw indices, but two reference coincident
        // vertex positions — also zero area at tol=0.0.
        let coincident_position_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        let err = coincident_position_mesh.validate(0.0).expect_err(
            "a triangle with coincident vertex positions must fail the mesh contract",
        );
        assert_eq!(err.invariant, MeshInvariant::NonDegenerate);
        assert!(err.counts.degenerate_tris >= 1);

        // A real (non-degenerate) tetra face must NOT be flagged at
        // tol=0.0 — guards against false-rejecting valid geometry.
        welded_tetra_mesh()
            .validate(0.0)
            .expect("a closed outward-wound tetra has no degenerate triangles");
    }

    #[test]
    fn validate_rejects_open_boundary() {
        // A single non-degenerate triangle has three directed edges, none
        // of which has a reverse anywhere in the mesh — an open boundary.
        let open_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        let err = open_mesh
            .validate(0.0)
            .expect_err("a single open triangle must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::Closed);
        assert!(err.counts.open_edges > 0);
        match err.witness {
            MeshWitness::Edge { .. } => {}
            other => panic!("expected MeshWitness::Edge naming the offender, got {other:?}"),
        }
    }

    #[test]
    fn validate_rejects_reversed_winding() {
        // The valid welded tetra with exactly ONE face's winding reversed:
        // face (0,2,1) becomes (0,1,2). This makes three directed edges
        // occur twice in the same direction, while their true reverses
        // never appear anywhere — tripping both ConsistentWinding
        // (same-direction duplicate) and Closed (missing reverse). Winding
        // must be reported with priority over closedness.
        let mut faces = tetra_faces();
        faces[0] = [faces[0][0], faces[0][2], faces[0][1]];
        let positions = tetra_positions();
        let vertices: Vec<f32> = positions.iter().flat_map(|v| v.iter().copied()).collect();
        let indices: Vec<u32> = faces.into_iter().flatten().collect();
        let mesh = Mesh {
            vertices,
            indices,
            normals: None,
        };
        let err = mesh
            .validate(0.0)
            .expect_err("a mesh with one face's winding reversed must fail the mesh contract");
        assert_eq!(
            err.invariant,
            MeshInvariant::ConsistentWinding,
            "winding must be reported with priority over closedness when both trip"
        );
        assert!(err.counts.reversed_edges > 0);
        assert!(
            err.counts.open_edges > 0,
            "the doubled edge's true reverse is entirely absent, so open_edges must also be \
             nonzero even though ConsistentWinding is the reported invariant"
        );
        match err.witness {
            MeshWitness::Edge { .. } => {}
            other => panic!("expected MeshWitness::Edge naming the offender, got {other:?}"),
        }
    }

    /// Verdict-equivalence comparison shared by every `check_mesh_contract*`
    /// equivalence test: given two `Result<(), MeshContractViolation>`
    /// verdicts that are expected to agree (because both call sites
    /// ultimately wrap the same private `check_contract` body), assert they
    /// do — same `Ok`/`Err`, and on `Err` the same `invariant`/`counts`,
    /// with a witness naming the same offender (compared via
    /// [`assert_witness_bits_eq`]). `ctx` names the two methods being
    /// compared, for the panic messages.
    fn assert_verdicts_equivalent(
        a: Result<(), MeshContractViolation>,
        b: Result<(), MeshContractViolation>,
        ctx: &str,
    ) {
        match (a, b) {
            (Ok(()), Ok(())) => {}
            (Err(a), Err(b)) => {
                assert_eq!(
                    a.invariant, b.invariant,
                    "{ctx} must report the same invariant"
                );
                assert_eq!(a.counts, b.counts, "{ctx} must report the same counts");
                assert_witness_bits_eq(a.witness, b.witness);
            }
            (a, b) => panic!("{ctx} must agree on verdict: {a:?} vs {b:?}"),
        }
    }

    /// [`Mesh::check_mesh_contract`] must return the same verdict as
    /// [`Mesh::validate`] (mapped to drop the witness) — see
    /// [`assert_verdicts_equivalent`] for the comparison semantics.
    fn assert_check_mesh_contract_matches_validate(mesh: &Mesh, tol: f64) {
        let via_check = mesh.check_mesh_contract(tol);
        let via_validate = mesh.validate(tol).map(|_| ());
        assert_verdicts_equivalent(via_check, via_validate, "check_mesh_contract and validate");
    }

    /// NaN-safe structural comparison of two [`MeshWitness`] values — used
    /// by [`assert_verdicts_equivalent`] because several witnesses embed
    /// the mesh's own injected `f32::NAN` coordinate (or a synthetic
    /// `[NAN, NAN, NAN]` marker), and IEEE-754 NaN is never equal to itself
    /// under `PartialEq` — this is exactly why `MeshWitness` derives
    /// `PartialEq` but not `Eq`.
    fn assert_witness_bits_eq(a: MeshWitness, b: MeshWitness) {
        match (a, b) {
            (
                MeshWitness::Vertex {
                    index: i1,
                    coord: c1,
                },
                MeshWitness::Vertex {
                    index: i2,
                    coord: c2,
                },
            ) => {
                assert_eq!(i1, i2, "witness must name the same vertex");
                assert_eq!(
                    c1.map(f32::to_bits),
                    c2.map(f32::to_bits),
                    "witness coord bit patterns must match"
                );
            }
            (
                MeshWitness::Triangle {
                    tri: t1,
                    indices: idx1,
                },
                MeshWitness::Triangle {
                    tri: t2,
                    indices: idx2,
                },
            ) => {
                assert_eq!(t1, t2, "witness must name the same triangle");
                assert_eq!(idx1, idx2, "witness must name the same triangle indices");
            }
            (MeshWitness::Edge { u: u1, v: v1 }, MeshWitness::Edge { u: u2, v: v2 }) => {
                assert_eq!(u1, u2, "witness must name the same edge start");
                assert_eq!(v1, v2, "witness must name the same edge end");
            }
            // Same-variant pair that didn't match one of the explicit arms
            // above: a `MeshWitness` variant added after this function was
            // written. Panic instead of silently falling back to derived
            // `PartialEq` — the whole reason this function exists is that
            // derived `PartialEq` mishandles NaN in `f32` fields (as
            // `Vertex`'s `[f32; 3]` coord does today), so a new variant
            // carrying its own float field would reintroduce that exact
            // pitfall and could let a genuine mismatch pass. Forcing a panic
            // here means adding a variant requires consciously adding an
            // explicit bit-exact arm above, not just falling through. A
            // genuine cross-variant mismatch (different discriminants)
            // still falls through to the panic below.
            (a, b) if std::mem::discriminant(&a) == std::mem::discriminant(&b) => {
                panic!("unhandled MeshWitness variant {a:?} vs {b:?} — add an explicit bit-exact comparison arm")
            }
            (a, b) => panic!("witness variant mismatch: {a:?} vs {b:?}"),
        }
    }

    /// [`Mesh::check_mesh_contract`] must return the same verdict as
    /// [`Mesh::validate`] (mapped to drop the witness) across every fixture
    /// exercised by the `validate_accepts_*` / `validate_rejects_*` tests
    /// above — it wraps the identical private `check_contract` body, just
    /// without minting/cloning a `ValidatedMesh`.
    ///
    /// RED: fails to compile until `check_mesh_contract` is added to `Mesh`.
    #[test]
    fn check_mesh_contract_matches_validate_verdict() {
        // Valid meshes — both methods must accept.
        assert_check_mesh_contract_matches_validate(&welded_tetra_mesh(), 0.0);
        assert_check_mesh_contract_matches_validate(&per_face_block_tetra_mesh(), 0.0);

        // NaN vertex coordinate — mirrors `validate_rejects_non_finite`.
        let mut nan_vertex_mesh = welded_tetra_mesh();
        nan_vertex_mesh.vertices[3] = f32::NAN;
        assert_check_mesh_contract_matches_validate(&nan_vertex_mesh, 0.0);

        // +Inf normal component — mirrors `validate_rejects_non_finite`.
        let mut inf_normal_mesh = welded_tetra_mesh();
        let normal_len = inf_normal_mesh.vertices.len();
        inf_normal_mesh.normals = Some(vec![0.0_f32; normal_len]);
        inf_normal_mesh.normals.as_mut().unwrap()[2 * 3 + 1] = f32::INFINITY;
        assert_check_mesh_contract_matches_validate(&inf_normal_mesh, 0.0);

        // Out-of-bounds triangle index — mirrors
        // `validate_rejects_out_of_bounds_index`.
        let mut oob_mesh = welded_tetra_mesh();
        let last = oob_mesh.indices.len() - 1;
        oob_mesh.indices[last] = 4;
        assert_check_mesh_contract_matches_validate(&oob_mesh, 0.0);

        // Dangling trailing index group — same test.
        let mut truncated_mesh = welded_tetra_mesh();
        truncated_mesh.indices.pop();
        assert_check_mesh_contract_matches_validate(&truncated_mesh, 0.0);

        // Non-multiple-of-3 vertex buffer — mirrors
        // `validate_rejects_malformed_vertex_buffer_length`.
        let mut malformed_vertices_mesh = welded_tetra_mesh();
        malformed_vertices_mesh.vertices.push(0.0);
        assert_check_mesh_contract_matches_validate(&malformed_vertices_mesh, 0.0);

        // Mismatched normals length (short and long) — mirrors
        // `validate_rejects_mismatched_normals_length`.
        let mut short_normals = welded_tetra_mesh();
        let full_len = short_normals.vertices.len();
        short_normals.normals = Some(vec![0.0_f32; full_len - 3]);
        assert_check_mesh_contract_matches_validate(&short_normals, 0.0);

        let mut long_normals = welded_tetra_mesh();
        long_normals.normals = Some(vec![0.0_f32; full_len + 3]);
        assert_check_mesh_contract_matches_validate(&long_normals, 0.0);

        // Degenerate triangle: repeated raw index — mirrors
        // `validate_rejects_degenerate_triangle`.
        let repeated_index_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 1],
            normals: None,
        };
        assert_check_mesh_contract_matches_validate(&repeated_index_mesh, 0.0);

        // Degenerate triangle: coincident positions, distinct indices —
        // same test.
        let coincident_position_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        assert_check_mesh_contract_matches_validate(&coincident_position_mesh, 0.0);

        // Open boundary — mirrors `validate_rejects_open_boundary`.
        let open_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        assert_check_mesh_contract_matches_validate(&open_mesh, 0.0);

        // Reversed winding — mirrors `validate_rejects_reversed_winding`.
        let mut faces = tetra_faces();
        faces[0] = [faces[0][0], faces[0][2], faces[0][1]];
        let positions = tetra_positions();
        let vertices: Vec<f32> = positions.iter().flat_map(|v| v.iter().copied()).collect();
        let indices: Vec<u32> = faces.into_iter().flatten().collect();
        let reversed_winding_mesh = Mesh {
            vertices,
            indices,
            normals: None,
        };
        assert_check_mesh_contract_matches_validate(&reversed_winding_mesh, 0.0);
    }

    /// [`Mesh::check_mesh_contract_welded`] must return the same verdict as
    /// [`Mesh::check_mesh_contract`] when handed the mesh's own
    /// `weld_positions().1` remap — verifying verdict-equivalence between
    /// the threaded and recompute-internally paths. Note this does NOT by
    /// itself prove the threaded remap is *consumed* rather than silently
    /// ignored-and-recomputed: because the remap passed here is exactly
    /// what the unthreaded path would compute internally, an
    /// implementation that dropped the parameter and always recomputed
    /// would produce byte-identical verdicts and still pass this test.
    /// `per_face_block_tetra_mesh()` is still the most meaningful case:
    /// its raw index buffer is open, and only the welded quotient is
    /// closed, so it exercises a real (non-identity) remap rather than a
    /// no-op one.
    ///
    /// RED: fails to compile until `check_mesh_contract_welded` is added to
    /// `Mesh`.
    #[test]
    fn check_mesh_contract_welded_matches_unthreaded() {
        fn assert_welded_matches_unthreaded(mesh: &Mesh, tol: f64) {
            let (_, remap) = mesh.weld_remap();
            let via_welded = mesh.check_mesh_contract_welded(tol, &remap);
            let via_unthreaded = mesh.check_mesh_contract(tol);
            assert_verdicts_equivalent(
                via_welded,
                via_unthreaded,
                "check_mesh_contract_welded and check_mesh_contract",
            );
        }

        // Already-welded valid tetra — both methods must accept.
        assert_welded_matches_unthreaded(&welded_tetra_mesh(), 0.0);

        // Unwelded per-face-block tetra: the raw buffer is open; only the
        // welded quotient is closed. This is the most meaningful case — it
        // exercises a real (non-identity) remap, though (per the docstring
        // above) it still can't distinguish "consumed" from "ignored and
        // recomputed".
        assert_welded_matches_unthreaded(&per_face_block_tetra_mesh(), 0.0);

        // Open boundary — mirrors `validate_rejects_open_boundary`.
        let open_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        assert_welded_matches_unthreaded(&open_mesh, 0.0);

        // Reversed winding — mirrors `validate_rejects_reversed_winding`.
        let mut faces = tetra_faces();
        faces[0] = [faces[0][0], faces[0][2], faces[0][1]];
        let positions = tetra_positions();
        let vertices: Vec<f32> = positions.iter().flat_map(|v| v.iter().copied()).collect();
        let indices: Vec<u32> = faces.into_iter().flatten().collect();
        let reversed_winding_mesh = Mesh {
            vertices,
            indices,
            normals: None,
        };
        assert_welded_matches_unthreaded(&reversed_winding_mesh, 0.0);
    }

    /// Debug-buildable happy-path smoke test for
    /// [`Mesh::check_mesh_contract_welded`]: threads a genuinely
    /// non-identity [`WeldRemap`] — minted by [`Mesh::weld_remap`] on
    /// `per_face_block_tetra_mesh()`, whose 12 raw per-face-block vertices
    /// collapse to 4 canonical corners — and asserts the call is accepted.
    ///
    /// The two tests below (`check_mesh_contract_welded_consumes_threaded_remap`
    /// and `check_mesh_contract_welded_falls_back_on_length_mismatch`) are
    /// `#[cfg(not(debug_assertions))]` because they deliberately feed a
    /// *bogus* remap to observe release-only fallback behavior that a debug
    /// `debug_assert_eq!` would otherwise trip — so neither runs under a
    /// plain `cargo test` / task-role debug verify (see their docs). This
    /// test threads a *correct* remap instead, so it has nothing to elide
    /// and runs in every build profile, giving debug builds at least one
    /// signal that `check_mesh_contract_welded`'s happy-path plumbing —
    /// mint a real `WeldRemap`, thread it through, get `Ok(())` back —
    /// hasn't broken. It cannot, on its own, distinguish "consumed" from
    /// "ignored-and-recomputed" (see `check_mesh_contract_welded_matches_unthreaded`
    /// above and `check_mesh_contract_welded_consumes_threaded_remap` below
    /// for that guarantee).
    #[test]
    fn check_mesh_contract_welded_accepts_correct_non_identity_remap() {
        let mesh = per_face_block_tetra_mesh();
        let (_, remap) = mesh.weld_remap();

        // Confirm the remap is genuinely non-identity (welds 12 raw
        // vertices down to 4 canonical corners) so this smoke test can't
        // silently degenerate into a vacuous already-welded check.
        let mut canonical_indices = remap.as_slice().to_vec();
        canonical_indices.sort_unstable();
        canonical_indices.dedup();
        assert_eq!(
            canonical_indices.len(),
            4,
            "per_face_block_tetra_mesh's weld remap must collapse 12 raw \
             vertices to 4 canonical corners; got {:?}",
            remap.as_slice()
        );

        mesh.check_mesh_contract_welded(0.0, &remap).expect(
            "a correct non-identity weld remap on a valid (if unwelded) mesh \
             must be accepted",
        );
    }

    /// [`Mesh::check_mesh_contract_welded`] must actually CONSUME the
    /// threaded remap rather than silently ignoring it and recomputing its
    /// own weld. `check_mesh_contract_welded_matches_unthreaded` above
    /// cannot prove this on its own — as its docstring candidly notes,
    /// every remap it passes is exactly what the unthreaded path would
    /// recompute anyway, so an implementation that dropped the parameter
    /// entirely would still pass it.
    ///
    /// Here the remap is deliberately WRONG: `per_face_block_tetra_mesh()`
    /// is unwelded (12 vertices, a private corner triple per triangle; only
    /// the welded quotient — 4 canonical corners — is closed), and the
    /// identity remap `[0, 1, .., 11]` falsely claims no two vertices are
    /// shared. If `check_mesh_contract_welded` threads this remap through
    /// (as it must), the Closed obligation sees 4 pairwise-disjoint
    /// triangles sharing no edges at all and must reject with `Closed`
    /// (every one of the 12 directed edges lacks a reverse). If it instead
    /// ignored the parameter and recomputed the TRUE weld internally, it
    /// would collapse to the 4-corner tetrahedron and report `Ok(())`
    /// instead — the verdict already pinned for the *correct* remap by
    /// `check_mesh_contract_welded_matches_unthreaded` above. Asserting
    /// `Err(Closed)` here therefore distinguishes "consumed" from
    /// "ignored-and-recomputed".
    ///
    /// Constructs a [`WeldRemap`] directly from a bogus `Vec<u32>` via its
    /// private tuple field — only possible because this test module is a
    /// descendant of `geometry` (Rust's module-privacy rules give
    /// descendants access to a private field), i.e. exactly the kind of
    /// in-crate access [`WeldRemap`]'s sealing is not meant to stop; it is
    /// used here purely to drive this negative test of the
    /// defense-in-depth fallback.
    ///
    /// `#[cfg(not(debug_assertions))]`: a same-length-but-wrong-content
    /// remap trips the matching-length arm's `debug_assert_eq!` (inside
    /// `check_contract`) against a freshly recomputed `weld_positions().1`
    /// — that assert exists precisely to catch this kind of bogus remap in
    /// debug/test builds, so this test observes the release-mode behavior
    /// where the assert is elided (per `check_mesh_contract_welded`'s
    /// documented release-mode contract for a same-length-but-wrong-content
    /// remap).
    ///
    /// Release-only here is not a silent coverage gap: a task's own
    /// fast-feedback verify runs `DF_VERIFY_ROLE=task`, which
    /// `scripts/verify.sh` defaults to `profile=debug`, so this test is
    /// legitimately skipped there — but landing on `main` always goes
    /// through `scripts/land.sh` (or the orchestrator merge queue), both of
    /// which stamp `DF_VERIFY_ROLE=merge`; `verify.sh` then defaults
    /// unstamped profile to `both` and force-widens scope to `all` (its
    /// merge-gate contract C2), so this test still runs — and gates the
    /// merge — before this "consumed, not ignored" guarantee ever reaches
    /// `main`.
    #[cfg(not(debug_assertions))]
    #[test]
    fn check_mesh_contract_welded_consumes_threaded_remap() {
        let mesh = per_face_block_tetra_mesh();
        let identity_remap: Vec<u32> = (0..(mesh.vertices.len() / 3) as u32).collect();

        let err = mesh
            .check_mesh_contract_welded(0.0, &WeldRemap(identity_remap))
            .expect_err(
                "a bogus identity remap on an unwelded mesh must be reported as \
                 an open mesh if actually consumed — Ok(()) here would mean the \
                 true weld was recomputed internally and the parameter ignored",
            );
        assert_eq!(
            err.invariant,
            MeshInvariant::Closed,
            "an identity remap over 12 pairwise-disjoint per-face vertices leaves \
             every edge without a reverse; got {err:?}"
        );
        assert_eq!(
            err.counts.open_edges, 12,
            "all 4 triangles' 3 edges each lack a reverse under the identity \
             remap; got {:?}",
            err.counts
        );
        assert_eq!(
            err.counts.reversed_edges, 0,
            "an identity remap introduces no duplicate-direction edges, only \
             missing reverses; got {:?}",
            err.counts
        );
    }

    /// Release-mode characterization of `check_mesh_contract_welded`'s
    /// defensive length-mismatch fallback: a caller-supplied remap whose
    /// length differs from `self.vertices.len() / 3` must not panic, and
    /// must fall back to the exact verdict an internal reweld
    /// (`check_mesh_contract`) would produce — the release-build guarantee
    /// documented on `check_mesh_contract_welded`.
    ///
    /// Exercises both an `Ok` fixture (`per_face_block_tetra_mesh` — closed
    /// only on the welded quotient, so the fallback must actually recompute
    /// the weld rather than e.g. defaulting to `Ok`) and an `Err` fixture
    /// (a single open triangle, `MeshInvariant::Closed`), each with both a
    /// too-short and a too-long bogus remap.
    ///
    /// `#[cfg(not(debug_assertions))]`: in debug/test builds the length
    /// `debug_assert_eq!` inside `check_contract` fires first — loudly, as
    /// intended, to catch this same caller bug during development — before
    /// the fallback branch's own logic ever runs, so the fallback path is
    /// only observable (and only needs to be exercised) in release builds.
    ///
    /// Same release-gate coverage note as
    /// `check_mesh_contract_welded_consumes_threaded_remap` above: skipped
    /// under a task's own `DF_VERIFY_ROLE=task` (`profile=debug`)
    /// fast-feedback verify, but exercised — and gating — at
    /// `DF_VERIFY_ROLE=merge` (`scripts/land.sh` / the orchestrator merge
    /// queue), which `scripts/verify.sh` defaults to `profile=both`, before
    /// landing on `main`.
    #[cfg(not(debug_assertions))]
    #[test]
    fn check_mesh_contract_welded_falls_back_on_length_mismatch() {
        fn assert_fallback_matches(mesh: &Mesh, bogus_remap: &[u32]) {
            // `WeldRemap`'s field is private (accessible from this
            // descendant test module, not `pub(crate)`-restricted for
            // external callers) — see
            // `check_mesh_contract_welded_consumes_threaded_remap`'s doc
            // for why constructing one directly here is expected and
            // doesn't defeat the sealing.
            assert_verdicts_equivalent(
                mesh.check_mesh_contract_welded(0.0, &WeldRemap(bogus_remap.to_vec())),
                mesh.check_mesh_contract(0.0),
                "check_mesh_contract_welded with a length-mismatched remap \
                 (release fallback) and check_mesh_contract",
            );
        }

        let closed_mesh = per_face_block_tetra_mesh();
        assert_fallback_matches(&closed_mesh, &[0_u32; 1]); // too short
        assert_fallback_matches(&closed_mesh, &[0_u32; 100]); // too long

        let open_mesh = Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            normals: None,
        };
        assert_fallback_matches(&open_mesh, &[0_u32; 1]); // too short
        assert_fallback_matches(&open_mesh, &[0_u32; 100]); // too long
    }

    // --- MeshContractMode env-knob parser (task #5105 δ, INV-GEO-1) ---

    /// Exhaustive string→mode cases for the pure `from_env_value` parser.
    ///
    /// Mirrors `build_scheduler_from_env_value_parsing` (engine_fixpoint.rs).
    /// The critical property is that the parser fails **CLOSED**: only an
    /// exact (trimmed, case-insensitive) `warn` downgrades the contract to a
    /// diagnostic; unset / empty / unrecognized values all resolve to
    /// `Enforce` so a typo can never silently disable INV-GEO-1.
    #[test]
    fn mesh_contract_mode_from_env_value_parsing() {
        // Unset: post-flip default is the strict mode.
        assert_eq!(
            MeshContractMode::from_env_value(None),
            MeshContractMode::Enforce,
            "an unset REIFY_MESH_CONTRACT must enforce (post-flip default)"
        );
        // Shell `VAR=` yields an empty string — treated as absent.
        assert_eq!(
            MeshContractMode::from_env_value(Some("")),
            MeshContractMode::Enforce,
            "an empty REIFY_MESH_CONTRACT must be treated as absent, i.e. enforce"
        );

        // The one break-glass string that flips the default off.
        assert_eq!(
            MeshContractMode::from_env_value(Some("warn")),
            MeshContractMode::Warn
        );
        assert_eq!(
            MeshContractMode::from_env_value(Some("WARN")),
            MeshContractMode::Warn,
            "matching must be case-insensitive"
        );
        assert_eq!(
            MeshContractMode::from_env_value(Some("  warn  ")),
            MeshContractMode::Warn,
            "surrounding whitespace must be tolerated"
        );

        // Explicit strict spelling.
        assert_eq!(
            MeshContractMode::from_env_value(Some("enforce")),
            MeshContractMode::Enforce
        );

        // Fail-closed: an unrecognized value must NEVER disable the contract.
        assert_eq!(
            MeshContractMode::from_env_value(Some("bogus")),
            MeshContractMode::Enforce,
            "an unknown REIFY_MESH_CONTRACT value must fail CLOSED, never silently \
             disable the mesh contract"
        );
        assert_eq!(
            MeshContractMode::from_env_value(Some("enfroce")),
            MeshContractMode::Enforce,
            "a typo'd strict spelling must still enforce"
        );
    }

    /// `Default` must agree with the unset-env parse: enforce.
    #[test]
    fn mesh_contract_mode_default_is_enforce() {
        assert_eq!(MeshContractMode::default(), MeshContractMode::Enforce);
        assert_eq!(
            MeshContractMode::default(),
            MeshContractMode::from_env_value(None)
        );
    }

    #[test]
    fn geometry_error_mesh_contract_violation_display_and_bridge() {
        let counts = MeshViolationCounts {
            reversed_edges: 3,
            open_edges: 3,
            ..Default::default()
        };
        let witness = MeshWitness::Edge { u: 0, v: 1 };
        let violation = MeshContractViolation {
            invariant: MeshInvariant::ConsistentWinding,
            counts,
            witness,
        };

        let occt_error = GeometryError::MeshContractViolation {
            kernel: "occt",
            invariant: violation.invariant,
            counts: violation.counts,
            witness: violation.witness,
        };
        let rendered = occt_error.to_string();
        assert!(
            rendered.contains("occt"),
            "Display must name the kernel: {rendered}"
        );
        assert!(
            rendered.contains("ConsistentWinding"),
            "Display must name the invariant: {rendered}"
        );
        assert!(
            rendered.contains('3'),
            "Display must include the violation counts: {rendered}"
        );

        match violation.into_geometry_error("manifold") {
            GeometryError::MeshContractViolation {
                kernel,
                invariant,
                counts: bridged_counts,
                witness: bridged_witness,
            } => {
                assert_eq!(kernel, "manifold");
                assert_eq!(invariant, MeshInvariant::ConsistentWinding);
                assert_eq!(bridged_counts, counts);
                assert_eq!(bridged_witness, witness);
            }
            other => panic!("expected MeshContractViolation, got {other:?}"),
        }
    }

    #[test]
    fn into_validated_moves_mesh_without_cloning_on_success() {
        let mesh = welded_tetra_mesh();
        let expected_vertices = mesh.vertices.clone();
        let expected_indices = mesh.indices.clone();
        let validated = mesh
            .into_validated(0.0)
            .expect("closed outward-wound welded tetra must satisfy the mesh contract");
        assert_eq!(validated.mesh().vertices, expected_vertices);
        assert_eq!(validated.mesh().indices, expected_indices);
    }

    #[test]
    fn into_validated_returns_mesh_back_on_failure() {
        let mut mesh = welded_tetra_mesh();
        mesh.vertices[3] = f32::NAN;
        let expected_vertices = mesh.vertices.clone();
        let expected_indices = mesh.indices.clone();
        let (returned_mesh, err) = *mesh
            .into_validated(0.0)
            .expect_err("a mesh with a NaN vertex coordinate must fail the mesh contract");
        assert_eq!(err.invariant, MeshInvariant::Finite);
        // Bit-pattern comparison, not `assert_eq!` on the `Vec<f32>` directly:
        // `expected_vertices` carries the injected NaN (cloned from `mesh`
        // after poisoning it above), and IEEE-754 NaN != NaN under `==`, so a
        // plain float comparison would fail here even when the mesh really
        // is byte-for-byte unchanged.
        assert_eq!(
            returned_mesh
                .vertices
                .iter()
                .map(|f| f.to_bits())
                .collect::<Vec<_>>(),
            expected_vertices
                .iter()
                .map(|f| f.to_bits())
                .collect::<Vec<_>>(),
            "the mesh must be handed back unchanged on failure"
        );
        assert_eq!(returned_mesh.indices, expected_indices);
    }
}
