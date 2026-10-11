//! CXX bridge to the OCCT C++ wrapper.

#[allow(clippy::module_inception, clippy::too_many_arguments)]
#[cxx::bridge(namespace = "occt")]
pub mod ffi {
    /// 3D point returned from queries.
    struct Point3 {
        x: f64,
        y: f64,
        z: f64,
    }

    /// Bounding box returned from queries.
    struct BBox {
        xmin: f64,
        ymin: f64,
        zmin: f64,
        xmax: f64,
        ymax: f64,
        zmax: f64,
    }

    /// Tessellation result returned across FFI.
    struct TessResult {
        vertices: Vec<f32>,
        indices: Vec<u32>,
        normals: Vec<f32>,
    }

    /// How an edge sits on its faces, as `tessellate_shape_with_topology`
    /// classifies it.
    #[derive(Debug)]
    #[repr(u8)]
    enum TopologyEdgeKind {
        Regular,
        /// `BRep_Tool::IsClosed(edge, face)` on some face.
        Seam,
        /// `BRep_Tool::Degenerated(edge)`.
        Degenerate,
    }

    /// One face's triangulation, in face-local node numbering.
    struct FaceTriangulationBlock {
        /// `false` when the face has no triangulation; the other fields are
        /// then empty.
        triangulated: bool,
        /// Model-space xyz per face-local node, location applied, float-cast
        /// exactly as `tessellate_shape` does.
        positions: Vec<f32>,
        /// Face-local 0-based triples, outward-wound, with
        /// `tessellate_shape`'s degenerate triangles dropped.
        triangles: Vec<u32>,
    }

    /// One edge occurrence's polygon on one face's triangulation.
    struct EdgePolygonBlock {
        face: u32,
        /// `false` when the polygon on this face's triangulation is null.
        present: bool,
        /// `false` when the polygon has two or more nodes but no parameters,
        /// so its direction along the edge is unknown and `nodes` keeps
        /// OCCT's stored order.
        oriented: bool,
        /// Face-local 0-based nodes, ordered from the edge's first vertex to
        /// its last.
        nodes: Vec<u32>,
    }

    /// One edge, with its polygon on every face occurrence (a seam's face
    /// contributes two).
    struct TopologyEdgeRecord {
        kind: TopologyEdgeKind,
        first_vertex: u32,
        last_vertex: u32,
        polygons: Vec<EdgePolygonBlock>,
    }

    /// The face ordinals bounding one solid.
    struct SolidFaceList {
        faces: Vec<u32>,
    }

    /// Unwelded triangulations plus edge polygons, by `MapShapes` ordinal,
    /// read from one meshing of the shape.
    struct TopologyTessResult {
        faces: Vec<FaceTriangulationBlock>,
        edges: Vec<TopologyEdgeRecord>,
        vertex_count: u32,
        solids: Vec<SolidFaceList>,
    }

    /// STEP export result returned across FFI.
    ///
    /// `content` is the STEP file text. `ap242_fell_back` is `true` iff the
    /// caller requested the `AP242` schema but the linked OCCT build rejected
    /// it, so the writer degraded to AP214 (honest degradation). For the
    /// AP203 and AP214 schemas it is always `false`.
    struct ExportStepResult {
        content: String,
        ap242_fell_back: bool,
    }

    /// Which single corruption the `*_for_test` STEP fixture hooks inject into
    /// the transferred model before the INV-AD-4 plane-angle guard runs
    /// (#6344).
    ///
    /// WHY INJECTION EXISTS AT ALL — the canonical statement; everything else
    /// points here. `STEPConstruct_UnitContext::Init`, the sole builder of the
    /// write-side unit context, emits `SI_UNIT($,.RADIAN.)` as an immediate
    /// constant with no branch on any writer option (measured for #6184; the
    /// numbers live in the dated OBSERVATION LOG in `export_step_locked`). So
    /// NO input shape and NO `Interface_Static` can drive a real export into
    /// the guard's failure arms: they are unreachable from ordinary inputs,
    /// and without injection the guard would be DECORATIVE — present, compiled,
    /// and never once shown to fire. Same argument as `make_null_shape_for_test`
    /// elsewhere in this bridge, whose crash input "cannot be built from Rust".
    ///
    /// A shared cxx enum rather than a fault-name string, so every fixture call
    /// site is compile-checked and a misspelling cannot reach the C++ side at
    /// all. Each variant says WHICH defect it models and which guard arm it
    /// reaches; HOW it is injected is `apply_step_guard_fault` in
    /// `cpp/occt_wrapper.cpp`, whose branches switch over exactly these
    /// variants.
    #[derive(Debug)]
    #[repr(u8)]
    enum StepGuardFault {
        /// No injection. The only value a production export passes, which is
        /// what makes the production path provably fault-free by construction.
        None,
        /// Rename the first SI plane-angle unit to STERADIAN — one unit only,
        /// so the other contexts stay radian and the flip is PARTIAL, which a
        /// file-wide `.RADIAN.` grep cannot see. Reaches V3.
        NonRadian,
        /// Give the first SI plane-angle unit the MILLI prefix, LEAVING its
        /// name at RADIAN: `SI_UNIT(.MILLI.,.RADIAN.)`, a milliradian, which a
        /// name-only check and a `.RADIAN.` grep both accept. Reaches V3.
        Prefixed,
        /// Rebuild the first unit-assigned context's `Units()` list without any
        /// angular unit, leaving the unit ENTITY in the model: that context's
        /// declaration is MISSING while the file still carries a perfectly
        /// good `SI_UNIT($,.RADIAN.)` nothing points at. Reaches V2.
        Missing,
        /// Drop the first SI plane-angle unit from EVERY context's `Units()`
        /// list AND rename it to STERADIAN. The only fault that can reach V4:
        /// `Missing` orphans a unit that is still a correct radian (V4 skips
        /// it by design) and `NonRadian` leaves it referenced (V3 claims it).
        OrphanNonRadian,
        /// Replace, IN PLACE, the first referenced angular unit with a bare
        /// `StepBasic_PlaneAngleUnit` — the plain NAMED_UNIT/PLANE_ANGLE_UNIT
        /// pair Part 21 permits and neither `…And…` composite covers. The only
        /// fault that reaches V3's UNVERIFIABLE branch.
        UnrecognisedAngular,
        /// Replace, IN PLACE, the first referenced angular unit with a
        /// `StepBasic_ConversionBasedUnitAndPlaneAngleUnit` whose conversion
        /// factor points at the radian it displaced — the spelling a real
        /// DEGREE unit takes, and the arm closest to the defect INV-AD-4
        /// exists to prevent. Reaches V3, and NOT as unverifiable.
        ConversionBased,
        /// Add a bare `StepBasic_PlaneAngleUnit` that no context references.
        /// The V4 twin of `UnrecognisedAngular`: same unreadable unit, reached
        /// through V4's own message-formatting branch instead of V3's.
        OrphanUnrecognised,
        /// Null the `GlobalUnitAssignedContext` every complex representation
        /// context composes, so the model resolves to ZERO unit-assigned
        /// contexts. The only fault that reaches V1's non-null-model branch.
        NoContext,
        /// Add a
        /// `StepGeom_GeometricRepresentationContextAndGlobalUnitAssignedContext`
        /// — the TWO-part complex context spelling reify's own solid export
        /// does not emit — reaching a steradian. The only fault that reaches
        /// `step_unit_assigned_context`'s third downcast.
        TwoPartContext,
        /// Add a representation context of a spelling that exists nowhere in
        /// OCCT — synthesised by the fixture, because the V5 allow-list
        /// enumerates every real one. Added ALONGSIDE the genuine contexts, so
        /// the other counts stay healthy and the blindness is PARTIAL: the
        /// case V1, which measures only the total, cannot see. The only fault
        /// that reaches V5.
        UnrecognisedContext,
        /// Set the process-global `step.angleunit.mode` static to the Deg
        /// regime for ONE export, restored by RAII. Applied BEFORE Transfer
        /// (which is what consumes it) and caught by the SEPARATE mode arm —
        /// the declaration walk provably cannot see it.
        AngleModeDeg,
    }

    /// Result of `export_step_with_injected_fault_for_test` (#6344): the STEP
    /// text plus the plane-angle guard's audit counts for that same export.
    ///
    /// The counts are what let a test prove the guard actually WALKED the file
    /// rather than passing vacuously — `contexts` is cross-checked against the
    /// `GLOBAL_UNIT_ASSIGNED_CONTEXT` occurrences in `content`, and a naive
    /// direct downcast reports zero on a file that carries three. They count
    /// (context, angular unit) ASSOCIATIONS rather than model-wide entities;
    /// the canonical statement of why is on `StepPlaneAngleAuditCounts` in
    /// `cpp/occt_wrapper.cpp`, which this struct mirrors field for field.
    struct StepGuardProbeResult {
        content: String,
        /// The guard's refusal text, empty iff the export was ACCEPTED.
        ///
        /// Only `step_guard_probe_for_test` can ever set this:
        /// `export_step_with_injected_fault_for_test` throws a refusal, as
        /// production does, and so returns no result at all. When it is
        /// non-empty, `content` is empty — a reported refusal still writes
        /// nothing — and the text is byte-identical to the thrown diagnostic
        /// minus its `"export_step: "` prefix.
        refusal: String,
        contexts: u32,
        plane_angle_units: u32,
        radian_ok: u32,
        /// Angular unit ENTITIES no unit-assigned context references — V4's
        /// input. Deliberately NOT part of the three association counts above;
        /// why they are blind to an orphan by construction is on
        /// `StepPlaneAngleAuditCounts::orphan_angular_units`.
        orphan_angular_units: u32,
        /// Representation contexts whose SPELLING the guard could not resolve
        /// — V5's input, and separate from `contexts` for the same reason:
        /// a context that was skipped contributes to none of the counts above,
        /// so without this a V5-only refusal reads as a healthy file.
        unrecognised_contexts: u32,
    }

    /// Full 3×3 inertia tensor returned from `query_inertia_tensor`.
    ///
    /// Fields are named m{row}{col} in row-major order (m11 = row 1, col 1).
    /// The tensor is always symmetric (Iij = Iji); off-diagonal entries are
    /// products of inertia and vanish only when the coordinate axes coincide
    /// with the body's principal axes (true for axis-aligned primitives at
    /// their centroid).
    struct InertiaTensor3x3 {
        m11: f64,
        m12: f64,
        m13: f64,
        m21: f64,
        m22: f64,
        m23: f64,
        m31: f64,
        m32: f64,
        m33: f64,
    }

    /// A shape's volume together with which arm produced it.
    ///
    /// `volume` is bit-identical to what `query_volume` returns: both entry
    /// points delegate to the single arm-selection site `compute_volume_arm`.
    ///
    /// `tessellation_fallback` is `true` iff OCCT's exact volume integral
    /// returned bitwise 0.0 for a shape whose `ShapeType()` is <=
    /// `TopAbs_SOLID`, so the tessellation arm produced the number instead.
    /// Read that NARROWLY: on OCCT 7.8 every shape measured to reach the arm is
    /// a face-less compound, for which the tessellation arm also iterates zero
    /// faces and returns 0.0. So `true` today means "this shape has no
    /// measurable volume, and the rest of the mass-property family is returning
    /// its degenerate default" — NOT "an approximate number was substituted for
    /// an exact one". `false` is the good path, mirroring
    /// `ExportStepResult::ap242_fell_back`.
    #[derive(Debug)]
    struct VolumeMeasurement {
        volume: f64,
        tessellation_fallback: bool,
    }

    /// Topology-map cache build counts for an OcctShape.
    ///
    /// Each counter is 0 on a fresh shape and increments to 1 on the first
    /// call that needs that map. Used by integration tests to assert that
    /// repeated queries hit the cache instead of rebuilding the map.
    #[derive(Debug, PartialEq, Eq)]
    struct TopologyCacheBuildCounts {
        face_map_builds: u32,
        edge_map_builds: u32,
        edge_face_map_builds: u32,
    }

    /// Result of `revolve_synthesis_post_sort_for_test`: the deduplicated
    /// flat record buffer and the count of dropped duplicate records.
    ///
    /// Mirrors the `TopologyCacheBuildCounts` compound-return pattern.
    /// Defined here (in the cxx bridge) so cxx generates matching C++ and
    /// Rust types automatically.
    struct RevolveSynthesisPostSortResult {
        /// Deduplicated flat `(parent_index, parent_subshape_index,
        /// result_subshape_index)` triples, stable-sorted by
        /// `parent_subshape_index`, with duplicates removed.
        output: Vec<u32>,
        /// Number of records dropped because their `parent_subshape_index`
        /// equalled the preceding record's (after stable-sort).
        duplicate_count: u32,
    }

    /// Rigid-body transform: unit quaternion + translation. POD twin of
    /// `crate::Transform3` (always-compiled public type) for cxx-bridge transit.
    ///
    /// Field order matches `Transform3` exactly: `{ qw, qx, qy, qz, tx, ty, tz }`.
    /// On the C++ side the conversion to `gp_Quaternion` is explicit:
    /// `gp_Quaternion(t.qx, t.qy, t.qz, t.qw)` — OCCT takes `(x, y, z, w)`.
    struct Transform3Props {
        qw: f64,
        qx: f64,
        qy: f64,
        qz: f64,
        tx: f64,
        ty: f64,
        tz: f64,
    }

    /// Curvature properties at a parametric point on a face surface.
    ///
    /// Returned by `curvature_at`. All direction vectors are unit tangent
    /// vectors lying in the tangent plane of the surface at `(u, v)`.
    struct CurvatureProps {
        /// Gaussian curvature K = κ₁·κ₂. Invariant under normal reversal.
        gaussian: f64,
        /// Mean curvature H = (κ₁ + κ₂) / 2. Sign follows outward normal
        /// convention (negated for TopAbs_REVERSED faces).
        mean: f64,
        /// Minimum principal curvature κ_min ≤ κ_max.
        kappa_min: f64,
        /// Maximum principal curvature κ_max ≥ κ_min.
        kappa_max: f64,
        /// Principal direction for κ_min (unit tangent vector).
        dir_min: Point3,
        /// Principal direction for κ_max (unit tangent vector).
        dir_max: Point3,
    }

    /// Analytic datum projected from a face's underlying analytic surface.
    ///
    /// Returned by `face_analytic_datum` (geometric-relations ε). The `kind`
    /// byte encodes which `GeomAbs_*` surface produced the datum so the Rust
    /// dispatch can compose the correct projected `Value` (Axis for
    /// Cylinder/Cone, Plane for Plane, Point for the Sphere centre). `origin`
    /// and `direction` carry the datum's location + axis direction;
    /// `scalar1`/`scalar2` carry the analytic parameters (radius / semi-angle;
    /// apex-distance / —) retained in the bundle's trait record but not
    /// consumed by the `.axis`/`.plane`/`.point` projections in this task.
    struct AnalyticSurfaceDatum {
        origin: Point3,
        direction: Point3,
        scalar1: f64,
        scalar2: f64,
        kind: u8,
    }

    /// Analytic datum projected from an edge's underlying analytic curve.
    ///
    /// Returned by `edge_analytic_datum` (geometric-relations ε). The `kind`
    /// byte encodes which `GeomAbs_*` curve produced the datum. `origin` and
    /// `direction` carry the line position + direction or the circle/ellipse
    /// centre + axis direction; `scalar1`/`scalar2` carry radius / major-radius
    /// and minor-radius.
    struct AnalyticCurveDatum {
        origin: Point3,
        direction: Point3,
        scalar1: f64,
        scalar2: f64,
        kind: u8,
    }

    /// Outcome of `read_step_document`. Expected failures are values of this
    /// enum, never exception text, so the Rust side never parses a message to
    /// decide which error it has.
    #[derive(Debug)]
    #[repr(u8)]
    enum StepReadStatus {
        /// Read, transferred and walked: the tree records are populated.
        Read,
        /// OCCT could not parse the file (missing, unreadable, or not STEP).
        Unreadable,
        /// The file parsed but declares no product to transfer.
        NoRoots,
        /// The file parsed and has roots, but the XDE transfer failed.
        TransferFailed,
    }

    /// One product of a read STEP document, in DFS pre-order first-visit order
    /// over the free roots.
    struct StepProductRecord {
        name: String,
        is_assembly: bool,
        solid_count: u32,
        /// This product's components are `components[first_component ..
        /// first_component + component_count]`.
        first_component: u32,
        component_count: u32,
    }

    /// One occurrence of a product inside an assembly product.
    struct StepComponentRecord {
        /// Index into `StepTreeRecords::products`.
        product_index: u32,
        instance_name: String,
        /// Row-major linear part of the placement in the parent's frame, raw.
        rotation: [f64; 9],
        /// Metres, in the parent's frame.
        translation: [f64; 3],
    }

    /// The flat product-tree records of a read STEP document.
    struct StepTreeRecords {
        status: StepReadStatus,
        products: Vec<StepProductRecord>,
        components: Vec<StepComponentRecord>,
        /// Free roots, as indices into `products`.
        roots: Vec<u32>,
    }

    unsafe extern "C++" {
        include!("occt_wrapper.h");

        /// Opaque wrapper around TopoDS_Shape.
        type OcctShape;

        /// Opaque vector of shapes for passing N shapes across FFI.
        type OcctShapeVec;

        /// Opaque XCAF document read from a STEP file, plus its flattened
        /// product walk. Owns every product's shapes.
        type OcctStepDocument;

        /// Opaque container holding the BRepAlgoAPI history records
        /// (Modified/Generated/Deleted for faces and edges) plus the
        /// fused result shape. Records are materialized eagerly at
        /// construction time because the BRepAlgoAPI tracking maps are
        /// tied to the algorithm object's lifetime — once that's gone,
        /// the maps are gone too.
        type BooleanOpHistory;

        /// Opaque container holding the BRepPrimAPI sweep history records
        /// (Modified/Generated/Deleted for faces and edges) plus
        /// FirstShape/LastShape cap-face indices, plus the swept result
        /// shape. Single-parent variant of `BooleanOpHistory`. Records are
        /// materialized eagerly at construction time for the same lifetime
        /// reason as `BooleanOpHistory`.
        type SweepOpHistory;

        /// Opaque container holding the `BRepOffsetAPI_ThruSections` loft
        /// history records (Modified/Generated/Deleted for faces and edges)
        /// plus first/last-cap face indices, plus the lofted result shape.
        /// **Multi-parent** variant: `parent_index` in each record denotes
        /// the section index 0..N-1 across N profiles (not always 0 like
        /// `SweepOpHistory`). No diagnostic counters — those are
        /// revolve-synthesis-specific. Records are materialized eagerly at
        /// construction time for the same lifetime reason as the others.
        /// Task 2619 (v0.2 persistent-naming-v2 5b).
        type LoftOpHistory;

        // --- OcctShapeVec builder + reader ---
        fn new_shape_vec() -> UniquePtr<OcctShapeVec>;
        fn shape_vec_push(vec: Pin<&mut OcctShapeVec>, shape: &OcctShape);
        fn shape_vec_len(vec: &OcctShapeVec) -> usize;
        fn shape_vec_at(vec: &OcctShapeVec, idx: usize) -> Result<UniquePtr<OcctShape>>;

        // --- Foundation constants ---

        /// Return OCCT's `Precision::Confusion()` value (~1e-7).
        ///
        /// Test-fixture-style helper intentionally compiled across the cxx bridge
        /// in every build.  Cfg-gating cxx::bridge entries is awkward, so the
        /// symbol is visible to all callers of `crate::ffi::ffi` even though the
        /// only present-day call site is the crate-private test module in
        /// `lib.rs`, which pins `reify_types::DEFAULT_POINT_ON_SHAPE_TOLERANCE_M`
        /// against the authoritative OCCT value at runtime.
        /// `Precision::Confusion()` is a `constexpr` literal in OCCT — cannot
        /// throw, no `Result` wrapper needed.
        fn precision_confusion() -> f64;

        // --- Primitive construction ---
        fn make_box(width: f64, height: f64, depth: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_cylinder(radius: f64, height: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_sphere(radius: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_cone(bottom_r: f64, top_r: f64, height: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_wedge(width: f64, depth: f64, height: f64, top_width: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_torus(major_r: f64, minor_r: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_half_space(px: f64, py: f64, pz: f64, nx: f64, ny: f64, nz: f64) -> Result<UniquePtr<OcctShape>>;

        // --- Boolean operations ---

        /// Fuse / cut / intersect two shapes.
        ///
        /// The returned shape is NORMALIZED, not the raw
        /// `BRepAlgoAPI_*::Shape()`: BRepAlgoAPI always wraps its answer in a
        /// bare `TopoDS_COMPOUND`, which fails the SOLID|COMPSOLID|SHELL guard
        /// in `is_watertight`/`is_closed` and defeats
        /// `BRepExtrema_DistShapeShape`'s inner-solution test in
        /// `query_distance`/`min_clearance`. All three ops route through the
        /// shared `normalize_boolean_result`, which tightens the wrapper to the
        /// topology-preserving type the result actually is — one solid → bare
        /// SOLID, several → COMPSOLID, none → the compound untouched
        /// (task 7054).
        ///
        /// Consequence for the Rust side: stamp the stored `BRepKind` via
        /// `brep_kind_of_shape` (which reads `shape_type_name`), never a
        /// hardcoded `BRepKind::Solid` — a disjoint fuse really is a
        /// multi-body COMPSOLID.
        fn boolean_fuse(left: &OcctShape, right: &OcctShape) -> Result<UniquePtr<OcctShape>>;
        fn boolean_cut(left: &OcctShape, right: &OcctShape) -> Result<UniquePtr<OcctShape>>;
        fn boolean_common(left: &OcctShape, right: &OcctShape) -> Result<UniquePtr<OcctShape>>;

        // --- BRepAlgoAPI_* history (v0.2 persistent-naming-v2, task 2590) ---

        /// Run `BRepAlgoAPI_Fuse` on `left` and `right`, eagerly capturing
        /// the per-parent face/edge Modified/Generated/Deleted records
        /// alongside the fused result shape.
        fn boolean_fuse_with_history(
            left: &OcctShape,
            right: &OcctShape,
        ) -> Result<UniquePtr<BooleanOpHistory>>;

        /// Run `BRepAlgoAPI_Cut` on `left` and `right` (left − right), eagerly
        /// capturing the per-parent face/edge Modified/Generated/Deleted records
        /// alongside the cut result shape. Part of v0.2 persistent-naming-v2
        /// (task 2656, step-2).
        fn boolean_cut_with_history(
            left: &OcctShape,
            right: &OcctShape,
        ) -> Result<UniquePtr<BooleanOpHistory>>;

        /// Run `BRepAlgoAPI_Common` on `left` and `right` (A ∩ B), eagerly
        /// capturing the per-parent face/edge Modified/Generated/Deleted records
        /// alongside the intersection result shape. Part of v0.2
        /// persistent-naming-v2 (task 2656, step-4).
        fn boolean_common_with_history(
            left: &OcctShape,
            right: &OcctShape,
        ) -> Result<UniquePtr<BooleanOpHistory>>;

        /// Move the result shape out of the history wrapper for
        /// registration in the kernel's shape table. Subsequent
        /// `_take_result_shape` calls return an empty pointer.
        fn boolean_op_history_take_result_shape(
            history: Pin<&mut BooleanOpHistory>,
        ) -> UniquePtr<OcctShape>;

        /// Modified records for parent faces (flat groups of 3 u32:
        /// `parent_index, parent_subshape_index, result_subshape_index`).
        fn boolean_op_history_face_modified(history: &BooleanOpHistory) -> Vec<u32>;
        /// Generated records for parent faces (flat groups of 3).
        fn boolean_op_history_face_generated(history: &BooleanOpHistory) -> Vec<u32>;
        /// Deleted records for parent faces (flat groups of 2 u32:
        /// `parent_index, parent_subshape_index`).
        fn boolean_op_history_face_deleted(history: &BooleanOpHistory) -> Vec<u32>;
        /// Modified records for parent edges (flat groups of 3).
        fn boolean_op_history_edge_modified(history: &BooleanOpHistory) -> Vec<u32>;
        /// Generated records for parent edges (flat groups of 3).
        fn boolean_op_history_edge_generated(history: &BooleanOpHistory) -> Vec<u32>;
        /// Deleted records for parent edges (flat groups of 2).
        fn boolean_op_history_edge_deleted(history: &BooleanOpHistory) -> Vec<u32>;
        /// Count of Modified/Generated children that could not be found in the
        /// result map and were silently skipped. Zero for a well-formed boolean.
        fn boolean_op_history_silent_drop_count(history: &BooleanOpHistory) -> u32;

        // --- BRepPrimAPI sweep history (v0.2 persistent-naming-v2, task 2573) ---

        /// Run `BRepPrimAPI_MakePrism` on `profile` along the direction
        /// `(dx, dy, dz)`, eagerly capturing the per-parent face/edge
        /// Modified/Generated/Deleted records and the FirstShape/LastShape
        /// cap-face indices alongside the swept result shape.
        fn make_prism_with_history(
            profile: &OcctShape,
            dx: f64,
            dy: f64,
            dz: f64,
        ) -> Result<UniquePtr<SweepOpHistory>>;

        /// Run `BRepPrimAPI_MakeRevol` on `profile` about the axis at
        /// origin `(ox, oy, oz)` with direction `(ax, ay, az)` for
        /// `angle_rad` radians, eagerly capturing the per-parent face/edge
        /// Modified/Generated/Deleted records and (for partial revolutions)
        /// the FirstShape/LastShape cap-face indices alongside the swept
        /// result shape. Under full revolution (FirstShape == LastShape)
        /// both cap-index lists are empty.
        fn make_revolve_with_history(
            profile: &OcctShape,
            ox: f64,
            oy: f64,
            oz: f64,
            ax: f64,
            ay: f64,
            az: f64,
            angle_rad: f64,
        ) -> Result<UniquePtr<SweepOpHistory>>;

        /// Run `BRepOffsetAPI_MakePipe` on `profile` along `spine` (a
        /// wire), eagerly capturing the per-parent face/edge/vertex
        /// Modified/Generated/Deleted records and the FirstShape/LastShape
        /// cap-face indices alongside the swept result shape. Reuses the
        /// SweepOpHistory shape (single-parent, `parent_index` always 0)
        /// since `BRepOffsetAPI_MakePipe` inherits the same
        /// Modified/Generated/IsDeleted/FirstShape/LastShape interface as
        /// prism / revolve via `BRepBuilderAPI_MakeShape`. Task 5b (#2619).
        fn make_pipe_with_history(
            profile: &OcctShape,
            spine: &OcctShape,
        ) -> Result<UniquePtr<SweepOpHistory>>;

        /// Move the result shape out of the sweep-history wrapper for
        /// registration in the kernel's shape table. Subsequent
        /// `_take_result_shape` calls return an empty pointer.
        fn sweep_op_history_take_result_shape(
            history: Pin<&mut SweepOpHistory>,
        ) -> UniquePtr<OcctShape>;

        /// Modified records for parent faces (flat groups of 3 u32:
        /// `parent_index, parent_subshape_index, result_subshape_index`).
        /// `parent_index` is always 0 for sweep ops (single parent profile).
        fn sweep_op_history_face_modified(history: &SweepOpHistory) -> Vec<u32>;
        /// Generated records for parent faces (flat groups of 3).
        fn sweep_op_history_face_generated(history: &SweepOpHistory) -> Vec<u32>;
        /// Deleted records for parent faces (flat groups of 2).
        fn sweep_op_history_face_deleted(history: &SweepOpHistory) -> Vec<u32>;
        /// Modified records for parent edges (flat groups of 3).
        fn sweep_op_history_edge_modified(history: &SweepOpHistory) -> Vec<u32>;
        /// Generated records for parent edges (flat groups of 3).
        fn sweep_op_history_edge_generated(history: &SweepOpHistory) -> Vec<u32>;
        /// Deleted records for parent edges (flat groups of 2).
        fn sweep_op_history_edge_deleted(history: &SweepOpHistory) -> Vec<u32>;
        /// 0-based result face_map indices of the FirstShape() (start) cap
        /// faces — exactly one for a single-face profile, possibly more for
        /// a compound profile, empty for a full-2π revolve.
        fn sweep_op_history_start_cap_face_indices(history: &SweepOpHistory) -> Vec<u32>;
        /// 0-based result face_map indices of the LastShape() (end) cap faces.
        fn sweep_op_history_end_cap_face_indices(history: &SweepOpHistory) -> Vec<u32>;
        /// Count of non-degenerate, untracked profile edges that did not produce a
        /// face_generated record during the full-revolution synthesis post-pass.
        /// Always 0 for prism ops and partial revolves; non-zero indicates a gap.
        fn sweep_op_history_unsynthesized_profile_edge_count(history: &SweepOpHistory) -> u32;
        /// Count of face_generated records dropped by the post-sort dedup pass
        /// because their parent_subshape_index duplicated the preceding record.
        /// Zero for a well-formed sweep.
        fn sweep_op_history_duplicate_parent_subshape_index_count(history: &SweepOpHistory) -> u32;
        /// Count of Modified/Generated children silently dropped because they could not
        /// be found in the result face/edge map. Zero for a well-formed sweep.
        fn sweep_op_history_silent_drop_count(history: &SweepOpHistory) -> u32;

        // --- BRepOffsetAPI_ThruSections loft history (task 2619, step-6) ---

        /// Run `BRepOffsetAPI_ThruSections` on `profiles` (>= 2 wire
        /// sections), eagerly capturing the per-section
        /// (multi-parent) face/edge correspondence records and the
        /// FirstShape/LastShape cap-face indices alongside the lofted
        /// result shape. `is_solid=true` produces a closed solid with
        /// non-empty cap lists; `is_solid=false` produces an open shell
        /// with empty cap lists. Errors out if `profiles.len() < 2` or
        /// the algorithm fails (`!IsDone()`).
        fn make_loft_with_history(
            profiles: &OcctShapeVec,
            is_solid: bool,
        ) -> Result<UniquePtr<LoftOpHistory>>;

        /// Move the result shape out of the loft-history wrapper for
        /// registration in the kernel's shape table. Subsequent
        /// `_take_result_shape` calls return an empty pointer.
        fn loft_op_history_take_result_shape(
            history: Pin<&mut LoftOpHistory>,
        ) -> UniquePtr<OcctShape>;

        /// Modified records for parent (section) faces (flat groups of 3 u32:
        /// `parent_index, parent_subshape_index, result_subshape_index`).
        /// `parent_index` is the section index 0..N-1. Expected to be empty
        /// for `BRepOffsetAPI_ThruSections` (the algorithm generates a
        /// fresh shape rather than transforming a parent), kept for layout
        /// uniformity with `sweep_op_history_face_modified`.
        fn loft_op_history_face_modified(history: &LoftOpHistory) -> Vec<u32>;
        /// Generated records for parent (section) edges (flat groups of 3).
        /// Each record corresponds to one section edge → one lateral
        /// result face mapped via `BRepOffsetAPI_ThruSections::GeneratedFace(edge)`.
        fn loft_op_history_face_generated(history: &LoftOpHistory) -> Vec<u32>;
        /// Deleted records for parent (section) faces (flat groups of 2).
        /// Expected to be empty; kept for layout uniformity.
        fn loft_op_history_face_deleted(history: &LoftOpHistory) -> Vec<u32>;
        /// Modified records for parent (section) edges. Expected to be empty.
        fn loft_op_history_edge_modified(history: &LoftOpHistory) -> Vec<u32>;
        /// Generated records for parent (section) edges. Expected to be empty
        /// (loft surfaces in 5b only emit face-level Generated records via
        /// `GeneratedFace`); kept for layout uniformity.
        fn loft_op_history_edge_generated(history: &LoftOpHistory) -> Vec<u32>;
        /// Deleted records for parent (section) edges. Expected to be empty.
        fn loft_op_history_edge_deleted(history: &LoftOpHistory) -> Vec<u32>;
        /// 0-based result face_map indices of the FirstShape() (start) cap
        /// faces. Populated only when constructed with `is_solid=true`.
        fn loft_op_history_start_cap_face_indices(history: &LoftOpHistory) -> Vec<u32>;
        /// 0-based result face_map indices of the LastShape() (end) cap faces.
        /// Populated only when constructed with `is_solid=true`.
        fn loft_op_history_end_cap_face_indices(history: &LoftOpHistory) -> Vec<u32>;

        /// Test fixture: run the post-sort/dedup pass on a synthetic flat
        /// `face_generated`-layout input. Returns the deduplicated triples and the
        /// count of dropped duplicates. Used to test dedup logic without real OCCT.
        fn revolve_synthesis_post_sort_for_test(input: &[u32]) -> RevolveSynthesisPostSortResult;

        /// Probe whether `a` and `b` are intersecting (non-positive minimum distance)
        /// via BRepExtrema_DistShapeShape. Returns true iff dist.Value() <= 0.0.
        /// Face-touching pairs count as intersecting.
        fn shapes_intersect(a: &OcctShape, b: &OcctShape) -> Result<bool>;

        // --- Local-feature op history (v0.2 persistent-naming-v2, task 2655) ---

        /// Opaque container holding the BRepFilletAPI_MakeFillet /
        /// BRepFilletAPI_MakeChamfer history records (Modified/Generated/Deleted
        /// for faces and edges) plus the modified result shape. Single-parent
        /// variant of `BooleanOpHistory` with no cap-face concept. Records are
        /// materialized eagerly at construction time because the algorithm's
        /// tracking maps are tied to its lifetime.
        type LocalFeatureOpHistory;

        /// Run `BRepFilletAPI_MakeFillet` on `shape` with the given `radius`
        /// applied to every edge, eagerly capturing the per-parent face/edge
        /// Modified/Generated/Deleted records alongside the modified result shape.
        fn make_fillet_with_history(
            shape: &OcctShape,
            radius: f64,
        ) -> Result<UniquePtr<LocalFeatureOpHistory>>;

        /// Run `BRepFilletAPI_MakeFillet` on `shape` with the given `radius`
        /// applied to ONLY the selected edges. `edge_indices` are 0-based
        /// positions into the canonical `TopExp::MapShapes(shape, TopAbs_EDGE)`
        /// enumeration — the same order `extract_edges` mints edge handles in —
        /// so a `GeometryHandleId` resolved via the `extracted_edges` cache maps
        /// to the matching index. Eagerly captures the per-parent face/edge
        /// Modified/Generated/Deleted records (the curated path preserves the
        /// persistent-naming seam). Requires a non-empty `edge_indices`; the
        /// all-edges / empty-selection path keeps using `fillet_all_edges`.
        fn make_fillet_edges_with_history(
            shape: &OcctShape,
            radius: f64,
            edge_indices: &Vec<u32>,
        ) -> Result<UniquePtr<LocalFeatureOpHistory>>;

        /// Run `BRepFilletAPI_MakeChamfer` on `shape` with the given `distance`
        /// applied to every edge, eagerly capturing the per-parent face/edge
        /// Modified/Generated/Deleted records alongside the modified result shape.
        fn make_chamfer_with_history(
            shape: &OcctShape,
            distance: f64,
        ) -> Result<UniquePtr<LocalFeatureOpHistory>>;

        /// Run `BRepFilletAPI_MakeChamfer` on `shape` with the given `distance`
        /// applied to ONLY the selected edges. `edge_indices` are 0-based
        /// positions into the canonical `TopExp::MapShapes(shape, TopAbs_EDGE)`
        /// enumeration — the same order `extract_edges` mints edge handles in —
        /// so a `GeometryHandleId` resolved via the `extracted_edges` cache maps
        /// to the matching index. Eagerly captures the per-parent face/edge
        /// Modified/Generated/Deleted records (the curated path preserves the
        /// persistent-naming seam). Requires a non-empty `edge_indices`; the
        /// all-edges / empty-selection path keeps using `chamfer_all_edges`.
        fn make_chamfer_edges_with_history(
            shape: &OcctShape,
            distance: f64,
            edge_indices: &Vec<u32>,
        ) -> Result<UniquePtr<LocalFeatureOpHistory>>;

        /// Run `BRepFilletAPI_MakeChamfer` on `shape` applying ASYMMETRIC
        /// setbacks (`d1` on the reference face F, `d2` on the other adjacent
        /// face) to ONLY the selected edges via `MakeChamfer::Add(d1, d2, E, F)`,
        /// where F is the first adjacent face from the edge→face ancestor map.
        /// `edge_indices` are 0-based positions into the canonical
        /// `TopExp::MapShapes(shape, TopAbs_EDGE)` enumeration — the same order
        /// `extract_edges` mints edge handles in. Eagerly captures the per-parent
        /// Modified/Generated/Deleted records (the curated path preserves the
        /// persistent-naming seam). Both `d1` and `d2` must be finite positive;
        /// requires a non-empty `edge_indices` (the Rust wrapper enumerates all
        /// parent edges for the empty=all-edges path).
        fn make_chamfer_asymmetric_edges_with_history(
            shape: &OcctShape,
            d1: f64,
            d2: f64,
            edge_indices: &Vec<u32>,
        ) -> Result<UniquePtr<LocalFeatureOpHistory>>;

        /// Move the result shape out of the local-feature-history wrapper for
        /// registration in the kernel's shape table.
        fn local_feature_op_history_take_result_shape(
            history: Pin<&mut LocalFeatureOpHistory>,
        ) -> UniquePtr<OcctShape>;

        /// Modified records for parent faces (flat groups of 3 u32:
        /// `parent_index, parent_subshape_index, result_subshape_index`).
        /// `parent_index` is always 0 (single parent).
        fn local_feature_op_history_face_modified(history: &LocalFeatureOpHistory) -> Vec<u32>;
        /// Generated records for parent faces (flat groups of 3).
        fn local_feature_op_history_face_generated(history: &LocalFeatureOpHistory) -> Vec<u32>;
        /// Deleted records for parent faces (flat groups of 2 u32:
        /// `parent_index, parent_subshape_index`).
        fn local_feature_op_history_face_deleted(history: &LocalFeatureOpHistory) -> Vec<u32>;
        /// Modified records for parent edges (flat groups of 3).
        fn local_feature_op_history_edge_modified(history: &LocalFeatureOpHistory) -> Vec<u32>;
        /// Generated records for parent edges (flat groups of 3).
        fn local_feature_op_history_edge_generated(history: &LocalFeatureOpHistory) -> Vec<u32>;
        /// Deleted records for parent edges (flat groups of 2).
        fn local_feature_op_history_edge_deleted(history: &LocalFeatureOpHistory) -> Vec<u32>;
        /// Count of Modified/Generated children silently dropped because they could
        /// not be found in the result map. Zero for a well-formed fillet/chamfer.
        fn local_feature_op_history_silent_drop_count(history: &LocalFeatureOpHistory) -> u32;

        // --- Modifications ---
        fn fillet_all_edges(shape: &OcctShape, radius: f64) -> Result<UniquePtr<OcctShape>>;
        fn chamfer_all_edges(shape: &OcctShape, distance: f64) -> Result<UniquePtr<OcctShape>>;

        // --- Transforms ---
        fn translate_shape(
            shape: &OcctShape,
            dx: f64,
            dy: f64,
            dz: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        /// Rotate `shape` about the axis `(ax, ay, az)` through the origin.
        ///
        /// **Angular unit contract** (INV-AD-4; #6184): `angle_rad` is SI
        /// RADIANS and crosses this bridge UNSCALED — the C++ side hands it
        /// straight to `gp_Trsf::SetRotation`, which takes radians too, so no
        /// layer converts. Lengths cross unscaled here as well (model space is
        /// SI metres); the x1000 the STEP writer applies is an EXPORT-time
        /// rescale, not a bridge-time one. Same contract on
        /// `rotate_around_shape` and `make_revolve`/`make_revolve_with_history`.
        fn rotate_shape(
            shape: &OcctShape,
            ax: f64,
            ay: f64,
            az: f64,
            angle_rad: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn scale_shape(
            shape: &OcctShape,
            factor: f64,
            cx: f64,
            cy: f64,
            cz: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        /// Rotate `shape` about the axis `(ax, ay, az)` through the pivot
        /// point `(px, py, pz)`. `angle_rad` is SI radians, unscaled — see
        /// `rotate_shape` above for the contract (#6184).
        fn rotate_around_shape(
            shape: &OcctShape,
            px: f64,
            py: f64,
            pz: f64,
            ax: f64,
            ay: f64,
            az: f64,
            angle_rad: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        /// Apply the rigid transform encoded in `t` (unit-quaternion +
        /// translation) to `shape`, returning a fresh shape that shares
        /// topology pointers with the source via `TopLoc_Location` —
        /// `BRepBuilderAPI_Transform(…, Standard_False)`. Used by the
        /// sub-placement op (PRD §5, task 3901).
        ///
        /// Returns an error (Err(cxx::Exception)) when the quaternion is not a
        /// unit quaternion (|q|² outside [1−1e-6, 1+1e-6]); the message starts
        /// with "build_trsf: non-unit quaternion".
        fn apply_transform_to_shape(
            shape: &OcctShape,
            t: &Transform3Props,
        ) -> Result<UniquePtr<OcctShape>>;

        /// Test whether `a` and `b` share the same underlying `TShape`
        /// (`TopoDS_Shape::IsPartner`) — tolerance-free TShape identity,
        /// ignoring `TopLoc_Location` and orientation.
        ///
        /// `true` iff both shapes reference the same `TShape` handle.
        /// `BRepBuilderAPI_Transform(..., Standard_False)` shares the source
        /// `TShape` and encodes the isometry in `TopLoc_Location` → `IsPartner`
        /// is `true`.  `Standard_True` (geometry bake) or an independent build
        /// produces a fresh `TShape` → `IsPartner` is `false`.
        fn shapes_share_tshape(a: &OcctShape, b: &OcctShape) -> bool;

        /// Apply a general non-rigid affine transform (3×3 linear + translation)
        /// to `shape` using OCCT's `gp_GTrsf` / `BRepBuilderAPI_GTransform`.
        ///
        /// The 3×3 linear part is given in row-major order `(m00..m22)` and the
        /// translation column is `(tx, ty, tz)`.  These map to OCCT's 1-indexed
        /// row-major 3×4 `SetValues(a11, a12, a13, a14,  a21, a22, a23, a24,  a31, a32, a33, a34)`
        /// as `m00→a11, m01→a12, m02→a13, tx→a14, m10→a21, …`.
        ///
        /// The operation runs with `Copy=true`, so the source shape is never mutated;
        /// a fresh `UniquePtr<OcctShape>` is returned.
        ///
        /// The returned shape carries no polygonal representation: any triangulation on
        /// `shape` is left off the result (and `shape`'s own mesh is untouched), so the
        /// result is the same whether or not `shape` was tessellated first.
        ///
        /// Singular-input guard: rejects rank-deficient linear parts using a scale-invariant
        /// Hadamard-ratio check (`|det| / (‖row0‖·‖row1‖·‖row2‖) < 1e-12`), with an error
        /// message containing "singular". Non-uniform scale and shear are valid (e.g.
        /// `diag(1,1,2)` → ratio=1.0; `diag(1e-5,1e-5,1e-5)` → ratio=1.0 ≫ 1e-12).
        /// Per PRD `docs/prds/v0_6/affine-map-type.md` §5 task ε.
        ///
        /// # Errors
        /// Returns an error if the linear part is singular, or if
        /// `BRepBuilderAPI_GTransform` fails (`IsDone()` is false).
        fn gtransform_shape(
            shape: &OcctShape,
            m00: f64,
            m01: f64,
            m02: f64,
            m10: f64,
            m11: f64,
            m12: f64,
            m20: f64,
            m21: f64,
            m22: f64,
            tx: f64,
            ty: f64,
            tz: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Mirror / Pattern / Circular pattern ---
        fn mirror_shape(
            shape: &OcctShape,
            ox: f64,
            oy: f64,
            oz: f64,
            nx: f64,
            ny: f64,
            nz: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        fn linear_pattern(
            shape: &OcctShape,
            dx: f64,
            dy: f64,
            dz: f64,
            count: u32,
            spacing: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        fn circular_pattern(
            shape: &OcctShape,
            ox: f64,
            oy: f64,
            oz: f64,
            ax: f64,
            ay: f64,
            az: f64,
            count: u32,
            total_angle: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        fn linear_pattern_2d(
            shape: &OcctShape,
            dx1: f64,
            dy1: f64,
            dz1: f64,
            count1: u32,
            spacing1: f64,
            dx2: f64,
            dy2: f64,
            dz2: f64,
            count2: u32,
            spacing2: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        fn arbitrary_pattern(
            shape: &OcctShape,
            flat_transforms: &Vec<f64>,
            num_transforms: u32,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Draft ---
        /// Apply a draft angle to every draftable face, relative to the
        /// neutral plane taken from `plane_shape`'s first planar face.
        ///
        /// `angle_rad` is SI radians, unscaled — consumed by
        /// `BRepOffsetAPI_DraftAngle::Add`, which takes radians. See
        /// `rotate_shape` above for the contract (INV-AD-4; #6184).
        fn draft_shape(
            shape: &OcctShape,
            angle_rad: f64,
            plane_shape: &OcctShape,
        ) -> Result<UniquePtr<OcctShape>>;

        /// Apply `BRepOffsetAPI_DraftAngle` to the curated face subset
        /// identified by 0-based canonical-order face indices. Requires
        /// non-empty `face_indices`; the all-faces path uses `draft_shape`.
        ///
        /// `angle_rad` is SI radians, unscaled, exactly as in `draft_shape` —
        /// see `rotate_shape` above for the contract (INV-AD-4; #6184).
        fn draft_faces_shape(
            shape: &OcctShape,
            angle_rad: f64,
            plane_shape: &OcctShape,
            face_indices: &Vec<u32>,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Thicken / Shell / Offset Solid ---
        /// Offset a solid: every face moves |distance| along its outward
        /// normal (inward when `distance` is negative), and sharp edges stay
        /// sharp (adjacent faces are extended/trimmed to meet). Errs on a zero
        /// distance, a non-solid input, a collapse (inward offset past the
        /// inradius), or an invalid/degenerate result.
        fn offset_solid_shape(shape: &OcctShape, distance: f64) -> Result<UniquePtr<OcctShape>>;
        /// Offset a surface (open face/shell) by `distance` along its normal via
        /// `BRepOffsetAPI_MakeOffsetShape` in Skin mode (offset_surface θ).
        /// Positive `distance` offsets along the face's +normal. Errs when
        /// `distance` is ~0 or the result is degenerate/invalid.
        fn make_offset_surface(shape: &OcctShape, distance: f64) -> Result<UniquePtr<OcctShape>>;
        fn thicken_shape(shape: &OcctShape, offset: f64) -> Result<UniquePtr<OcctShape>>;
        fn zone_slab_shape(face: &OcctShape, width: f64) -> Result<UniquePtr<OcctShape>>;
        fn shell_shape(
            shape: &OcctShape,
            thickness: f64,
            face_indices: &Vec<u32>,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Offset curve (offset_curve ι) ---
        /// Planar offset of a curve (wire) by `distance` → fresh concentric
        /// wire. Positive `distance` grows the curve outward (overload 1).
        fn make_offset_curve(shape: &OcctShape, distance: f64) -> Result<UniquePtr<OcctShape>>;
        /// Offset a curve (wire) by `distance`, then carry the result along the
        /// unit `(dx,dy,dz)` direction (overload 3).
        fn make_offset_curve_directional(
            shape: &OcctShape,
            distance: f64,
            dx: f64,
            dy: f64,
            dz: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        /// Offset a curve (wire) by `distance` along a reference face's surface
        /// normal (overload 2).
        fn make_offset_curve_on_surface(
            shape: &OcctShape,
            distance: f64,
            reference: &OcctShape,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Wire helpers / Loft ---
        fn make_circle_wire(radius: f64, z_height: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_circle_face(radius: f64, z_height: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_oriented_circle_face(
            radius: f64,
            cx: f64,
            cy: f64,
            cz: f64,
            nx: f64,
            ny: f64,
            nz: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_cylindrical_face(radius: f64, height: f64) -> Result<UniquePtr<OcctShape>>;
        fn make_rectangle_face(
            width: f64,
            height: f64,
            z_height: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_polygon_face(
            coords: &[f64],
            n_points: usize,
            z_height: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_ellipse_face(
            semi_major: f64,
            semi_minor: f64,
            z_height: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_line_wire(
            x1: f64,
            y1: f64,
            z1: f64,
            x2: f64,
            y2: f64,
            z2: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Curve constructors ---
        /// Build a circular arc wire of `radius` centred at `(cx, cy, cz)` on
        /// the axis `(ax, ay, az)`.
        ///
        /// `start_angle`/`end_angle` are SI radians, unscaled: the C++ side
        /// passes them to `BRepBuilderAPI_MakeEdge(circle, U1, U2)` as the
        /// CURVE PARAMETERS of a `Geom_Circle`, and that parameter space is
        /// radians by OCCT's parameterisation (a full circle is `2*PI`). The
        /// suffix-free names deliberately spell the same as the compiler-minted
        /// cross-crate string key (`compile_curve_op` emits it positionally,
        /// `curve_arc` looks it up by name) and the published `arc(...)`
        /// signature — an agreed spelling, not an unstated convention. See
        /// `GeometryOp::Arc` in `reify-ir` for why the suffix is declined, and
        /// `rotate_shape` above for the contract (INV-AD-4; #6184).
        fn make_arc_wire(
            cx: f64,
            cy: f64,
            cz: f64,
            radius: f64,
            start_angle: f64,
            end_angle: f64,
            ax: f64,
            ay: f64,
            az: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        /// Build a helix wire. Takes NO angle: `radius`, `pitch` and `height`
        /// are all lengths and the turn count is the dimensionless
        /// `height / pitch`, so no angular value crosses this bridge
        /// (INV-AD-4). The only angle is C++-internal — the
        /// `(height/pitch) * 2*PI` u-parameter extent on the cylindrical
        /// surface, radians. See `GeometryOp::Helix` in `reify-ir` (#6521).
        fn make_helix_wire(radius: f64, pitch: f64, height: f64) -> Result<UniquePtr<OcctShape>>;
        /// Build a polyline wire from N >= 2 points (flat 3*N coord slice).
        /// Produces N-1 line edges.  Stable kernel FFI primitive: polygon-face
        /// backing wires, multi-segment sweep/pipe paths, and
        /// BRepAdaptor_CompCurve composite-wire testing.
        fn make_polyline_wire(coords: &[f64], n_points: usize) -> Result<UniquePtr<OcctShape>>;
        fn make_interp_curve(coords: &[f64], n_points: usize) -> Result<UniquePtr<OcctShape>>;
        fn make_bezier_curve(coords: &[f64], n_points: usize) -> Result<UniquePtr<OcctShape>>;
        fn make_nurbs_curve(
            pole_coords: &[f64],
            n_poles: usize,
            weights: &[f64],
            flat_knots: &[f64],
            degree: i32,
        ) -> Result<UniquePtr<OcctShape>>;

        fn make_nurbs_surface(
            pole_coords: &[f64],
            n_u: usize,
            n_v: usize,
            weights: &[f64],
            u_knots: &[f64],
            v_knots: &[f64],
            u_degree: i32,
            v_degree: i32,
        ) -> Result<UniquePtr<OcctShape>>;

        fn loft_profiles(profiles: &OcctShapeVec) -> Result<UniquePtr<OcctShape>>;

        // --- Sweep ---
        fn make_pipe(profile: &OcctShape, spine: &OcctShape) -> Result<UniquePtr<OcctShape>>;

        /// Sweep a profile along a spine path with a guide wire
        /// biasing orientation (BRepOffsetAPI_MakePipeShell +
        /// SetMode(guide, /*KeepContact=*/false)).
        fn make_pipe_shell(
            profile: &OcctShape,
            spine: &OcctShape,
            guide: &OcctShape,
        ) -> Result<UniquePtr<OcctShape>>;

        /// Loft through >= 2 section profiles using the first guide as
        /// the spine (BRepOffsetAPI_MakePipeShell). An optional second
        /// guide is applied as an auxiliary-orientation constraint via
        /// SetMode(aux, /*KeepContact=*/false).
        fn loft_guided_profiles(
            profiles: &OcctShapeVec,
            guides: &OcctShapeVec,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Sweep / Extrude / Revolve ---
        fn make_prism(
            profile: &OcctShape,
            dx: f64,
            dy: f64,
            dz: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_prism_infinite(
            profile: &OcctShape,
            dx: f64,
            dy: f64,
            dz: f64,
            both: bool,
        ) -> Result<UniquePtr<OcctShape>>;
        /// Revolve `profile` about the axis through `(ox, oy, oz)` with
        /// direction `(ax, ay, az)`. `angle_rad` is SI radians, unscaled (a
        /// full revolution is `2*PI`) — see `rotate_shape` for the contract
        /// (#6184).
        fn make_revolve(
            profile: &OcctShape,
            ox: f64,
            oy: f64,
            oz: f64,
            ax: f64,
            ay: f64,
            az: f64,
            angle_rad: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_rect_face(
            width: f64,
            height: f64,
            cx: f64,
            cy: f64,
            cz: f64,
        ) -> Result<UniquePtr<OcctShape>>;
        fn make_triangle_face(
            x1: f64,
            z1: f64,
            x2: f64,
            z2: f64,
            x3: f64,
            z3: f64,
            cy: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        // --- Wire queries ---
        fn wire_start_tangent(wire: &OcctShape) -> Result<Point3>;
        fn wire_start_point(wire: &OcctShape) -> Result<Point3>;

        // --- Queries ---
        fn query_volume(shape: &OcctShape) -> Result<f64>;
        /// `query_volume`'s number plus which arm produced it. Shares one
        /// arm-selection site with `query_volume`, so `.volume` is bit-identical
        /// to `query_volume(shape)` for the same shape.
        fn query_volume_measurement(shape: &OcctShape) -> Result<VolumeMeasurement>;
        fn query_area(shape: &OcctShape) -> Result<f64>;
        fn query_edge_length(shape: &OcctShape) -> Result<f64>;
        /// Unit tangent of `shape` (must be a TopoDS_Edge) sampled at the
        /// midpoint of the edge's parameter range. Direction is sign-arbitrary
        /// (the edge's topological orientation is not honoured): callers
        /// that care about specific orientation should compare both `±t`.
        fn query_edge_tangent(shape: &OcctShape) -> Result<Point3>;
        /// Unit outward normal of `shape` (must be a TopoDS_Face) sampled at
        /// the face's centroid. Honours topological orientation: a REVERSED
        /// face yields the topologically-outward normal.
        fn query_face_normal(shape: &OcctShape) -> Result<Point3>;
        /// Angle (radians) between the outward normals of two `TopoDS_Face` shapes,
        /// sampled at each face's surface centroid.
        ///
        /// Note: this is the angle between outward normals, not a classical
        /// dihedral angle (which requires a shared edge).
        ///
        /// Algorithm: `acos(clamp(n_a · n_b, -1, 1))` where each `n` is the
        /// face's unit outward normal at its centroid. Honours `TopAbs_REVERSED`
        /// orientation. Returns radians in `[0, π]`.
        ///
        /// Throws (surfaces as `Err`) if either shape is not a face, has no
        /// underlying surface, or yields a degenerate normal.
        fn surface_angle(face_a: &OcctShape, face_b: &OcctShape) -> Result<f64>;

        /// Unit outward normal at the parametric point `(u, v)` on `face`.
        ///
        /// The shape must be a `TopoDS_Face`. Algorithm: `BRepAdaptor_Surface::D1`
        /// → `Du × Dv` → magnitude check → `TopAbs_REVERSED` orientation flip →
        /// normalize. Returns the normalized outward unit vector.
        ///
        /// Throws (surfaces as `Err`) if the shape is not a face, has no underlying
        /// surface, or yields a degenerate (zero-magnitude) cross product at `(u, v)`.
        fn surface_normal_at(face: &OcctShape, u: f64, v: f64) -> Result<Point3>;

        /// Outward unit normal of a face at the Cartesian world-space point
        /// `(px, py, pz)` (metres).
        ///
        /// Projects the query point via `ShapeAnalysis_Surface::ValueOfUV(p, 1e-9)`
        /// then delegates to `face_outward_unit_normal_at_uv` — the same
        /// orientation-aware helper as `query_face_normal` and `surface_normal_at`.
        ///
        /// Throws (surfaces as `Err`) if the shape is not a face, has no underlying
        /// surface, or yields a degenerate (zero-magnitude) normal at the projected
        /// `(u, v)`.
        fn surface_normal_at_point(face: &OcctShape, px: f64, py: f64, pz: f64) -> Result<Point3>;

        /// Gaussian, mean, and principal curvatures at the parametric point
        /// `(u, v)` on `face`, plus unit-length principal-direction tangents.
        ///
        /// Uses `BRepAdaptor_Surface::D2` — same abstraction as `surface_normal_at`
        /// — so both APIs agree in world frame on faces with non-identity
        /// `TopoLoc_Location`. Curvature is derived from the first/second
        /// fundamental forms with an orientation-aware outward normal; sign
        /// convention for H and κ follows that normal (correct for both FORWARD
        /// and REVERSED faces without a post-hoc swap). Gaussian K is invariant.
        ///
        /// Throws (surfaces as `Err`) if the shape is not a face, has no
        /// underlying surface, or curvature is undefined at `(u, v)`.
        fn curvature_at(face: &OcctShape, u: f64, v: f64) -> Result<CurvatureProps>;

        /// Signed curvature of an edge at the closest point on the curve to the
        /// world-space query point `(px, py, pz)`.
        ///
        /// Projects the query point onto the edge's underlying `Geom_Curve` via
        /// `GeomAPI_ProjectPointOnCurve`, then evaluates curvature via
        /// `BRepLProp_CLProps`. Sign follows the Frenet frame (positive toward
        /// principal normal).
        ///
        /// Throws (surfaced as `Err`) if the shape is not an edge, the edge is
        /// degenerate (no underlying curve), projection fails, or the tangent is
        /// undefined at the projected parameter.
        fn curve_curvature_at(edge: &OcctShape, px: f64, py: f64, pz: f64) -> Result<f64>;
        fn query_centroid(shape: &OcctShape) -> Result<Point3>;
        /// Surface-properties centroid for a 2D sub-shape (TopoDS_Face).
        /// Used by the `Centroid` query path when the stored repr is
        /// `BRepKind::Face`, since `query_centroid` (volume-based) returns
        /// the origin for isolated faces with zero enclosed volume.
        fn query_face_centroid(shape: &OcctShape) -> Result<Point3>;
        fn query_bbox(shape: &OcctShape) -> Result<BBox>;

        fn query_distance(shape1: &OcctShape, shape2: &OcctShape) -> Result<f64>;

        /// Minimum BREP distance between `a` and `b` via BRepExtrema_DistShapeShape.
        /// Separate symbol from query_distance for the kinematic-constraints call
        /// site (task 2531; see PRD task 7).
        fn min_clearance(a: &OcctShape, b: &OcctShape) -> Result<f64>;

        /// Minimum BREP distance between `a` and `b` after pre-composing `t_rel`
        /// into the cheaper-by-topology side (PRD §6.2 + §9.2, task 3841).
        ///
        /// The transformed copy uses `BRepBuilderAPI_Transform(…, Standard_False)`
        /// (TopLoc_Location encoding — no geometry bake, no PNv2 concerns).
        fn distance_with_transform(
            a: &OcctShape,
            b: &OcctShape,
            t_rel: &Transform3Props,
        ) -> Result<f64>;

        /// Probe whether `a` and `b` interfere after pre-composing `t_rel` into
        /// the cheaper-by-topology side (PRD §6.2 + §9.2, task 3841).
        ///
        /// Returns true iff the minimum BREP distance after transform is ≤ 0.0.
        /// Face-touching pairs count as interfering — matches `shapes_intersect` semantics.
        fn interferes_with_transform(
            a: &OcctShape,
            b: &OcctShape,
            t_rel: &Transform3Props,
        ) -> Result<bool>;

        /// Return the closest point on `shape` to the query point (px, py, pz).
        ///
        /// Uses `BRepExtrema_DistShapeShape(shape, vertex)` where the vertex is
        /// built from the query point. Returns `PointOnShape1(1)` — the witness on
        /// the input shape. Operand ordering matches `min_clearance` / `query_distance`.
        fn closest_point_on_shape(shape: &OcctShape, px: f64, py: f64, pz: f64) -> Result<Point3>;

        /// Return the geometric position of `shape` (must be a `TopoDS_Vertex`)
        /// via `BRep_Tool::Pnt`. Mandated by PRD `mesh-morphing-phase-2.md`
        /// §3.4 `vertex_position`: snap to exact coordinates, no closest-point
        /// computation. Errors if `shape.ShapeType() != TopAbs_VERTEX`.
        fn vertex_point(shape: &OcctShape) -> Result<Point3>;

        /// Test whether the query point `(px, py, pz)` lies on the BREP boundary
        /// (face/edge/vertex) of `shape` within `tolerance`.
        ///
        /// Uses `BRepExtrema_DistShapeShape(shape, vertex)` where the vertex is built
        /// from the query point, returning `dist.Value() <= tolerance`. Operand ordering
        /// mirrors `closest_point_on_shape` and `min_clearance`.
        ///
        /// **Interior solid points return `true`:** `BRepExtrema_DistShapeShape` treats
        /// an interior query vertex as overlapping the solid and reports `dist.Value() = 0`,
        /// so `point_on_shape` returns `true` for any interior `TopoDS_Solid` point at any
        /// positive tolerance. The primitive cannot distinguish on-surface from inside-solid
        /// for solids; see the C++ header for the full contract and the
        /// `BRepClass3d_SolidClassifier` pre-filter escape hatch.
        ///
        /// Callers commonly pass `Precision::Confusion()` (~1e-7) for `tolerance`.
        ///
        /// **Tolerance precondition:** `tolerance` must be a non-negative finite `f64`.
        /// Negative or NaN values cause the C++ implementation to throw a
        /// `std::runtime_error`, which maps to `Err(QueryError::QueryFailed(_))` at the
        /// Rust call site rather than silently returning a misleading `false`.
        fn point_on_shape(
            shape: &OcctShape,
            px: f64,
            py: f64,
            pz: f64,
            tolerance: f64,
        ) -> Result<bool>;

        /// Test whether `(px, py, pz)` is inside or on the boundary of a closed solid.
        ///
        /// Wraps `BRepClass3d_SolidClassifier(shape).Perform(gp_Pnt, tolerance)`;
        /// returns `true` when `State() == TopAbs_IN || State() == TopAbs_ON`.
        ///
        /// **Tolerance precondition:** `tolerance` must be a non-negative finite `f64`.
        /// Negative or NaN values cause the C++ implementation to throw, which maps to
        /// `Err(QueryError::QueryFailed(_))` at the Rust call site.
        fn contains_solid(
            shape: &OcctShape,
            px: f64,
            py: f64,
            pz: f64,
            tolerance: f64,
        ) -> Result<bool>;

        /// Test whether two shapes are geometrically equivalent within `tolerance`
        /// by topology-count matching and sampled-vertex proximity.
        ///
        /// STRICT-VARIANT NOTE: This is the asymmetric sampled-point geo_equiv
        /// (PRD §5.1, KGQ-δ).  A future `geo_equiv_strict` using symmetric
        /// Hausdorff distance is deferred to v0.4 per PRD §5.1 + Open Question §10.
        ///
        /// **Tolerance precondition:** `tolerance` must be a non-negative finite `f64`.
        /// Negative or NaN values cause the C++ implementation to throw, which maps to
        /// `Err(QueryError::QueryFailed(_))` at the Rust call site.
        fn geo_equiv_topo_sample(
            a: &OcctShape,
            b: &OcctShape,
            tolerance: f64,
            sample_count: usize,
        ) -> Result<bool>;

        fn query_moment_of_inertia(shape: &OcctShape, ax: f64, ay: f64, az: f64) -> Result<f64>;

        /// Compute the full 3×3 inertia tensor (kg·m²) about the centroid.
        ///
        /// Uses `BRepGProp::VolumeProperties` + `GProp_GProps::MatrixOfInertia()`.
        /// Each entry of OCCT's volume-weighted matrix is multiplied by `density`
        /// so the result is the mass-weighted tensor. For a uniform-density solid
        /// with mass m = density·volume, the diagonal entries are the principal
        /// moments; off-diagonals are products of inertia (zero for axis-aligned
        /// shapes). Off-diagonal pairs are averaged so `m_ij == m_ji` is guaranteed
        /// bit-exactly in the returned struct.  A relative-tolerance check (1e-9
        /// relative + 1e-12 absolute floor) is applied before averaging to guard
        /// against gross asymmetry from a future OCCT regression or corrupted shape.
        fn query_inertia_tensor(shape: &OcctShape, density: f64) -> Result<InertiaTensor3x3>;

        /// Return cache build counts for all three topology-map slots of `shape`.
        /// Each counter is 0 on a fresh shape, 1 after first use, and never changes
        /// again (immutable post-construction guarantee on OcctShape).
        fn topology_cache_build_counts(shape: &OcctShape) -> TopologyCacheBuildCounts;

        /// Faces sharing at least one edge with `face_index` (0-based, TopExp order).
        /// Excludes the queried face; deduplicated; returned ascending.
        fn adjacent_faces(shape: &OcctShape, face_index: u32) -> Result<Vec<u32>>;

        /// Edges shared between `face_a_index` and `face_b_index` (0-based,
        /// TopExp order). Empty if the two indices are equal. Deduplicated;
        /// returned ascending. Errors if either index is out of range.
        fn shared_edges(
            shape: &OcctShape,
            face_a_index: u32,
            face_b_index: u32,
        ) -> Result<Vec<u32>>;

        /// Faces that own the edge at `edge_index` (0-based, TopExp order
        /// for both inputs and outputs). For a manifold solid every edge has
        /// exactly two ancestor faces; degenerate / non-manifold edges may
        /// surface 1 or > 2. Deduplicated; returned ascending. Errors if
        /// `edge_index` is out of range.
        fn ancestor_faces_of_edge(shape: &OcctShape, edge_index: u32) -> Result<Vec<u32>>;

        /// Classify the underlying surface of a face by its OCCT
        /// `BRepAdaptor_Surface::GetType()` (`GeomAbs_*`) result. Returns a
        /// canonical surface-kind name string (`"Plane"` / `"Cylinder"` /
        /// `"Cone"` / `"Sphere"` / `"Torus"` / `"BezierSurface"` /
        /// `"BSplineSurface"` / `"OffsetSurface"` / `"Other"`) decoded by
        /// `reify_types::FaceSurfaceKind::try_from_str` on the Rust side.
        /// Errors if `shape` is not a `TopAbs_FACE`.
        fn face_surface_kind(shape: &OcctShape) -> Result<String>;

        /// Classify the underlying curve of an edge by its OCCT
        /// `BRepAdaptor_Curve::GetType()` (`GeomAbs_*`) result. Returns a
        /// canonical curve-kind name string (`"Line"` / `"Circle"` /
        /// `"Ellipse"` / `"Hyperbola"` / `"Parabola"` / `"BezierCurve"` /
        /// `"BSplineCurve"` / `"OffsetCurve"` / `"Other"`) decoded by
        /// `reify_types::EdgeCurveKind::try_from_str` on the Rust side.
        /// Errors if `shape` is not a `TopAbs_EDGE`.
        fn edge_curve_kind(shape: &OcctShape) -> Result<String>;

        /// Project a face's underlying analytic surface to a datum
        /// (geometric-relations ε). `BRepAdaptor_Surface::GetType()` switch:
        /// Cylinder/Cone → axis datum (`Axis().Location()`/`.Direction()` +
        /// radius / semi-angle), Plane → plane datum, Sphere → centre-point
        /// datum. The `kind` byte in the returned `AnalyticSurfaceDatum`
        /// records the GeomAbs classification for Rust-side `Value` composition.
        /// Errors if `shape` is not a `TopAbs_FACE` or the surface is
        /// non-analytic (e.g. `GeomAbs_SurfaceOfRevolution`, B-spline).
        fn face_analytic_datum(shape: &OcctShape) -> Result<AnalyticSurfaceDatum>;

        /// Project an edge's underlying analytic curve to a datum
        /// (geometric-relations ε). `BRepAdaptor_Curve::GetType()` switch:
        /// Line → axis datum (`Position()`/`.Direction()`), Circle/Ellipse →
        /// centre + axis datum (`Axis()` + `.Location()` + radius). Errors if
        /// `shape` is not a `TopAbs_EDGE` or the curve is non-analytic.
        fn edge_analytic_datum(shape: &OcctShape) -> Result<AnalyticCurveDatum>;

        /// Local modelling tolerance of a sub-shape via `BRep_Tool::Tolerance`
        /// (geometric-relations ε). Returns the face/edge/vertex tolerance in
        /// kernel-native units (metres) — feeds the feature-datum dedup
        /// tolerance formula `max(confusion_floor, localTol(A), localTol(B))`.
        fn shape_local_tolerance(shape: &OcctShape) -> Result<f64>;

        /// Materialize the unique edges of `shape` into an OcctShapeVec
        /// (canonical TopExp::MapShapes order, deduplicated by IsSame).
        /// Assemble a non-empty `OcctShapeVec` into a `TopoDS_Compound`.
        /// Mirrors the `BRep_Builder::MakeCompound`+`Add` pattern used by
        /// `make_nonmanifold_compound_for_test`. Throws on empty input.
        fn make_compound(shapes: &OcctShapeVec) -> Result<UniquePtr<OcctShape>>;

        /// Fuse all shapes in `shapes` into a single result in ONE
        /// `BRepAlgoAPI_Fuse` (SetArguments/SetTools) pass — the single-pass
        /// n-ary fuse that replaces the O(N²) pairwise pattern loop (task 5213).
        /// Throws on empty input; a fully-disjoint result is a watertight
        /// COMPSOLID of the separate solids.
        fn fuse_all(shapes: &OcctShapeVec) -> Result<UniquePtr<OcctShape>>;

        /// Zero the calling thread's boolean-op-pass count (task 5213); the
        /// counter is per-thread, so other threads' counts are untouched.
        fn reset_boolean_pass_count();

        /// Read the calling thread's count of completed OCCT boolean passes —
        /// one per binary fuse/cut/common (plain or `*_with_history`) and one
        /// per fuse_shape_list, counting only the passes this thread performed
        /// itself.
        fn boolean_pass_count() -> u64;

        /// Set whether the calling thread's BOP algorithms Build() in OCCT's
        /// parallel mode (task 7439); per-thread, like the pass counter.
        fn set_boolean_run_parallel(parallel: bool);

        /// Read the calling thread's BOP parallelism mode.
        fn boolean_run_parallel() -> bool;

        /// Read the calling thread's count of completed BOP Builds that OCCT
        /// itself ran in parallel mode (the algorithm's `RunParallel()` after
        /// `Build()`).
        fn parallel_bop_build_count() -> u64;

        /// Return the canonical name of `shape`'s top-level TopAbs shape type
        /// ("Solid", "CompSolid", "Compound", "Shell", "Face", "Wire", "Edge",
        /// "Vertex", or "Shape"). Backs `brep_kind_of_shape`, the ONE classifier
        /// every boolean path uses to stamp the right `BRepKind` instead of
        /// assuming Solid:
        ///   - `OcctKernel::fuse_all` — SOLID (overlapping), COMPSOLID
        ///     (disjoint), or the sole input's kind (identity), task 5213;
        ///   - all six binary boolean arms — the three plain
        ///     `Union`/`Difference`/`Intersection` arms of `execute` and the
        ///     three `boolean_*_with_history` variants, task 7054. Since every
        ///     boolean result is normalized, a disjoint fuse really is a
        ///     multi-body COMPSOLID and the old hardcoded Solid was a lie.
        fn shape_type_name(shape: &OcctShape) -> Result<String>;

        fn get_edges(shape: &OcctShape) -> Result<UniquePtr<OcctShapeVec>>;

        /// Materialize the unique faces of `shape` into an OcctShapeVec
        /// (canonical TopExp::MapShapes order, deduplicated by IsSame).
        fn get_faces(shape: &OcctShape) -> Result<UniquePtr<OcctShapeVec>>;

        /// Materialize the unique vertices of `shape` into an OcctShapeVec
        /// (canonical `TopExp::MapShapes(.., TopAbs_VERTEX, ..)` order,
        /// deduplicated by IsSame). Built per call (no `vertex_map()` cache).
        fn get_vertices(shape: &OcctShape) -> Result<UniquePtr<OcctShapeVec>>;

        /// Split `shape` with an unbounded planar cutting tool defined by
        /// `origin` (`ox`, `oy`, `oz`) and `normal` (`nx`, `ny`, `nz`), both
        /// in metres. Returns an `OcctShapeVec` of result solids extracted from
        /// the splitter output. A non-intersecting plane yields the original
        /// solid in a length-1 vec. Throws if the splitter fails (`!IsDone()`).
        fn split_shape(
            shape: &OcctShape,
            ox: f64,
            oy: f64,
            oz: f64,
            nx: f64,
            ny: f64,
            nz: f64,
        ) -> Result<UniquePtr<OcctShapeVec>>;

        // --- Conformance queries ---

        /// Check whether `shape` is watertight (closed, no free edges).
        /// Returns false immediately for types other than SOLID/COMPSOLID/SHELL.
        /// COMPOUND is excluded: IsValid() checks topological consistency, not
        /// closure — a compound of open faces can spuriously return true.
        /// Backed by BRepCheck_Analyzer.IsValid() for SOLID/COMPSOLID/SHELL.
        fn is_watertight(shape: &OcctShape) -> Result<bool>;

        /// Check whether every edge of `shape` has at most 2 parent faces.
        /// Backed by walking the cached edge_face_map.
        fn is_manifold(shape: &OcctShape) -> Result<bool>;

        /// Check whether all shells of `shape` are consistently oriented.
        /// Backed by ShapeAnalysis_Shell::CheckOrientedShells(shape, alsofree=false).
        /// Trivially true for shapes with no shells (wires, isolated faces, vertices).
        fn is_orientable(shape: &OcctShape) -> Result<bool>;

        /// Check whether `shape` is closed (no free edges).
        /// Same SOLID|COMPSOLID|SHELL shape-type guard as `is_watertight`.
        /// `Closed` is the weaker half of `Watertight = Closed && Manifold`.
        /// Returns false for COMPOUND/FACE/WIRE/EDGE/VERTEX (shape-type guard).
        fn is_closed(shape: &OcctShape) -> Result<bool>;

        /// Check whether `shape` is a single connected component.
        /// v0: true for any non-COMPOUND/non-COMPSOLID shape; for COMPOUND/COMPSOLID,
        /// false when 2+ immediate top-level children are present.
        fn is_connected(shape: &OcctShape) -> Result<bool>;

        /// Check whether `shape` has a finite bounding box.
        /// Backed by BRepBndLib::Add + Bnd_Box finiteness:
        /// !IsVoid && !IsOpenX/Y/Z{min,max}.
        fn is_bounded(shape: &OcctShape) -> Result<bool>;

        /// True iff `shape` wraps a null (`IsNull() == true`) `TopoDS_Shape`.
        /// A trivial inline null-handle check that cannot throw, so this returns
        /// a plain `bool` (no `Result`/wrap_occt_call). Used by `get_shape` to
        /// reject a non-null wrapper around null topology before it reaches the
        /// geometry-query FFI, where dereferencing the null TShape (e.g.
        /// `query_volume`'s `ShapeType()` fallback) would SIGSEGV.
        fn shape_is_null(shape: &OcctShape) -> bool;

        // --- Test fixture helpers ---
        // Exposed (not gated on cfg(test)) so integration-test crates can call them
        // via OcctKernel::store_*_for_test helpers in lib.rs.

        /// Three faces sharing one edge → non-manifold compound.
        fn make_nonmanifold_compound_for_test() -> Result<UniquePtr<OcctShape>>;

        /// EMPTY `TopoDS_Compound` (no children) → the simplest member of
        /// the face-less-compound class that takes `compute_volume_arm`'s
        /// tessellation fallback. The class boundary, the measured values and
        /// why `make_nonmanifold_compound_for_test` cannot serve here live in
        /// ONE place: the canonical note on this fixture's definition in
        /// occt_wrapper.cpp. Production `make_compound` refuses empty input.
        fn make_empty_compound_for_test() -> Result<UniquePtr<OcctShape>>;

        /// 10×10×10 mm box missing one face → open shell inside a solid.
        fn make_malformed_solid_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Two faces sharing one edge with identical orientation → non-orientable shell.
        fn make_nonorientable_shell_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Closed shell extracted from a 10×10×10 mm box → TopAbs_SHELL, all predicates true.
        fn make_closed_shell_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Closed, non-manifold shell (two 10 mm³ box volumes sharing a partition face).
        /// All edges have ≥2 incident faces (no free edges → closed); 4 partition edges
        /// have 3 incident faces (non-manifold). Validated by a defensive structural
        /// self-check that throws if the TShape-sharing invariant is broken.
        /// Expected: is_closed=true, is_manifold=false, is_watertight=false.
        fn make_closed_nonmanifold_shell_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Straight edge (0,0,0)→(10mm,0,0) → TopAbs_EDGE; type-guard fires for watertight.
        fn make_edge_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Single vertex at origin → TopAbs_VERTEX; type-guard fires for watertight.
        fn make_vertex_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Single vertex at (x, y, z) → TopAbs_VERTEX. Parameterised companion
        /// to `make_vertex_for_test` for tests that need a pinned non-origin
        /// location (e.g. `vertex_point` round-trip verification).
        fn make_vertex_at_for_test(
            x: f64,
            y: f64,
            z: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        /// CompSolid wrapping one 10×10×10 mm box → TopAbs_COMPSOLID; type-guard passes.
        fn make_compsolid_for_test() -> Result<UniquePtr<OcctShape>>;

        /// Default-constructed `OcctShape` whose `.shape` member is a null
        /// (`IsNull() == true`) `TopoDS_Shape` — i.e. a NON-null `UniquePtr`
        /// wrapping null topology. Supplies the exact crash input for the
        /// geometry-query FFI hardening (get_shape boundary +
        /// query_volume/centroid/bbox/inertia_tensor): such a shape passes
        /// `get_shape`'s null-`UniquePtr` check yet dereferences to a null
        /// TShape. It cannot be built from Rust because `OcctShape` is opaque,
        /// and the sibling `insert_null_shape` only injects a null `UniquePtr`
        /// (already caught by `get_shape`). Default construction cannot throw,
        /// so this returns a plain `UniquePtr` (no `Result`).
        fn make_null_shape_for_test() -> UniquePtr<OcctShape>;

        /// Apply rotation+translation using `BRepBuilderAPI_Transform(..., Copy=false)`,
        /// encoding the transform into `TopLoc_Location` rather than baking it into
        /// geometry. Used by placed-face integration tests to exercise the non-identity
        /// location path through `BRepAdaptor_Surface`. See C++ header for full contract.
        fn apply_test_placement_for_test(
            shape: &OcctShape,
            ax: f64,
            ay: f64,
            az: f64,
            angle_rad: f64,
            dx: f64,
            dy: f64,
            dz: f64,
        ) -> Result<UniquePtr<OcctShape>>;

        /// Run the FULL `export_step` body — same mutex, same
        /// `wrap_occt_call("export_step")` label, same INV-AD-4 plane-angle
        /// guard — after injecting exactly one fault into the transferred STEP
        /// model, returning the audit counts alongside the file text.
        ///
        /// The `fault` vocabulary is [`StepGuardFault`], which also carries
        /// the canonical argument for why injection is the only way to reach
        /// the guard's failure arms.
        fn export_step_with_injected_fault_for_test(
            shape: &OcctShape,
            schema: &str,
            fault: StepGuardFault,
        ) -> Result<StepGuardProbeResult>;

        /// The same injected export, REPORTING the guard's finding in
        /// `StepGuardProbeResult::refusal` instead of throwing it.
        ///
        /// The two hooks differ in their `StepGuardDisposition` and in nothing
        /// else; what that word covers is on the enum itself, in
        /// `cpp/occt_wrapper.cpp`. This one exists so a test can read the
        /// audit counts as NUMBERS on the refusing path, where they are
        /// otherwise reachable only as digits embedded in an English
        /// diagnostic. A refused export still writes nothing (`content` is
        /// empty), and `refusal` is byte-identical to the thrown diagnostic
        /// minus its `"export_step: "` prefix.
        fn step_guard_probe_for_test(
            shape: &OcctShape,
            schema: &str,
            fault: StepGuardFault,
        ) -> Result<StepGuardProbeResult>;

        // --- Export ---
        /// Export `shape` to STEP using the given kernel-neutral `schema`
        /// (`"AP203"` / `"AP214"` / `"AP242"`, from `StepSchema::as_str()`).
        /// The C++ side maps it to the OCCT `write.step.schema` token and,
        /// for AP242, falls back to AP214 if the build rejects it (signalled
        /// via `ExportStepResult::ap242_fell_back`).
        fn export_step(shape: &OcctShape, schema: &str) -> Result<ExportStepResult>;

        // --- STEP import (XDE) ---
        /// Read a STEP file into an XCAF document with lengths in metres.
        /// Expected failures come back in the document's status; `Err` carries
        /// only an exception's text.
        fn read_step_document(path: &str) -> Result<UniquePtr<OcctStepDocument>>;
        fn step_document_tree(doc: &OcctStepDocument) -> StepTreeRecords;
        /// The `body_index`-th solid (0-based, TopExp SOLID order) of a
        /// product, in the product's local frame. `Err` on an out-of-range
        /// index, which callers validate against the tree beforehand.
        fn step_document_body(
            doc: &OcctStepDocument,
            product_index: u32,
            body_index: u32,
        ) -> Result<UniquePtr<OcctShape>>;
        /// The process-global `xstep.cascade.unit` static (test observability).
        fn xstep_cascade_unit_for_test() -> Result<String>;

        // --- BRep serialization ---
        fn serialize_brep(shape: &OcctShape) -> Result<String>;
        fn deserialize_brep(data: &CxxString) -> Result<UniquePtr<OcctShape>>;

        // --- Tessellation ---
        fn tessellate_shape(shape: &OcctShape, tolerance: f64) -> Result<TessResult>;

        /// Unwelded per-face triangulations plus each edge occurrence's
        /// polygon on them, from one meshing of `shape`, by `MapShapes`
        /// ordinal. The Rust side welds them (`topological_weld`).
        fn tessellate_shape_with_topology(
            shape: &OcctShape,
            tolerance: f64,
        ) -> Result<TopologyTessResult>;

        /// Sampled max facet-chord deviation (SI metres) of `mesh` from the
        /// exact BRep `shape`.
        ///
        /// Samples 4 interior points per triangle (centroid + 3 edge midpoints)
        /// and projects each onto `shape` via `BRepExtrema_DistShapeShape`,
        /// returning the global maximum `dist.Value()` (metres).
        ///
        /// Mesh vertices lie on the surface by construction (deviation 0) and
        /// are excluded; only interior samples reveal chord error.  This is a
        /// sampled lower bound on the true Hausdorff distance (PRD §8.3).
        ///
        /// Returns `Ok(0.0)` for an empty `mesh.indices`.
        /// Returns `Err` for out-of-range vertex indices or projection failure.
        ///
        /// No tolerance argument — the metric cannot echo the configured
        /// deflection (structural anti-circularity, PRD §8.3 CRITICAL).
        fn measure_mesh_deviation(shape: &OcctShape, mesh: &TessResult) -> Result<f64>;

    }
}
