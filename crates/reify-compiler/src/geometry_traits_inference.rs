//! Per-op trait inference for geometry expressions.
//!
//! Implements `docs/prds/geometry-traits.md` task 2: derive a
//! `Bounded`/`Connected`/`Convex` set for every geometry-typed expression so
//! that the conformance walker can validate `param g : Bounded`-style call
//! sites at compile time.
//!
//! # Design
//!
//! Inference is a **pure function** over `&CompiledExpr` rather than a
//! cached field on each `CompiledGeometryOp` variant. This is a deliberate
//! departure from the PRD's wording (see plan's design decision §1):
//! caching the set would require a 7-variant constructor refactor across
//! `geometry.rs`/`geometry_boolean.rs`/.../test fixtures, and the
//! conformance walker — currently the only consumer — recomputes cheaply
//! per call site. The conformance walker has a `&CompiledExpr` in hand
//! before any `CompiledGeometryOp` array is built, so dispatching by
//! function-call name is also strictly more useful than walking the op
//! array. If a future consumer needs an op-array walk or a cached set on
//! the IR (e.g. for serialization), it can be added additively without
//! breaking this module's public surface.
//!
//! # Public surface
//!
//! - [`InferredTraits`] — three-flag value type plus named constructors
//!   (`all`, `none`, `bounded_only`, `bounded_connected`).
//! - [`GeometryTrait`] — enum used by [`InferredTraits::has`] for diagnostic
//!   checks (`Bounded` / `Connected` / `Convex`).
//! - [`infer_primitive`] — per-`PrimitiveKind` lookup.
//! - `combine_union` / `combine_difference` / `combine_intersection` /
//!   `combine_transform` / `combine_modify` / `combine_pattern` /
//!   `combine_sweep` — pure pairwise/unary propagation rules.
//! - [`try_infer_traits_for_function_call`] — returns `Some(InferredTraits)`
//!   for every explicitly-dispatched function name, or `None` for the
//!   unknown-name fallback. Consumed by the coverage test in
//!   `crates/reify-compiler/tests/harness_geometry_solver/geometry_traits_inference_tests.rs`.
//! - [`infer_traits_for_expr`] — walks a `CompiledExpr` tree by FunctionCall
//!   name. This is the **primary** consumer-facing entry point: the conformance
//!   walker calls it from `crates/reify-compiler/src/conformance/mod.rs`.
//!
//! # TODO(geometry-traits-followup) / TODO(geometry-traits-task-4-or-later) // ptodo:allow — forward-looking doc; update when new Unbounded primitives (extrude_infinite) land
//!
//! The inference table only covers the primitives, combinators, and curve
//! constructors that exist on this branch. The PRD anticipates additional
//! Unbounded sources that have not yet been introduced; when they land, the
//! changes required here are localised.
//!
//! ## Implemented Unbounded primitives
//!
//! | Construct               | Where it slots in                                   | `InferredTraits`                      |
//! |-------------------------|-----------------------------------------------------|---------------------------------------|
//! | `extrude_infinite(...)` | `SweepKind::ExtrudeInfinite` arm of [`combine_sweep`], shared by both walkers | `InferredTraits::none()` flags |
//! | `extrude_infinite_symmetric(...)` | the same `SweepKind::ExtrudeInfinite` arm | `InferredTraits::none()` flags |
//!
//! ## Unimplemented Unbounded primitives
//!
//! | Future construct        | Where it slots in                                   | Expected `InferredTraits`             |
//! |-------------------------|-----------------------------------------------------|---------------------------------------|
//! | (parametric ray curve)  | New `"ray"`-style arm in `infer_traits_for_function_call` | `InferredTraits::none()` (or tuned)   |
//!
//! `half_space(...)` has now been implemented (task #3465): it uses
//! `PrimitiveKind::HalfSpace => InferredTraits::unbounded_convex()` in
//! [`infer_primitive`] and `"half_space" => Some(unbounded_convex())` in
//! [`try_infer_traits_for_function_call_in_env`]. The end-to-end negative
//! conformance test is in
//! `crates/reify-compiler/tests/harness_geometry_solver/geometry_traits_inference_tests.rs`.
//!
//! When a new Unbounded source lands, double-check that every routing path
//! the conformance walker uses is updated. In particular, both the **direct**
//! arms (`box`, `cylinder`, `union`, `intersection`, `difference`, …) and
//! the **variadic** arms (`union_all`, `intersection_all`) share the same
//! `_ => all()` fallback, so an unknown name is silently treated as
//! Bounded — adding a new Unbounded primitive without an explicit arm
//! defeats the Bounded check.

use crate::types::{
    BooleanOp, CompiledGeometryOp, GeomRef, PrimitiveKind, ProfileKind, SurfaceKind, SweepKind,
};
use reify_core::ValueCellId;
use reify_ir::{CompiledExpr, CompiledExprKind};

/// The three compile-time-inferred geometry traits.
///
/// Names mirror the PRD; only these three are tracked because the remaining
/// stdlib geometry traits (`Closed`, `Manifold`, `Watertight`) are
/// runtime/topology properties that the compiler cannot determine from the
/// IR shape alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryTrait {
    /// Finite extent — every coordinate is bounded.
    Bounded,
    /// Single connected component (no disjoint pieces).
    Connected,
    /// Convex point-set (every line segment between two points stays inside).
    Convex,
}

/// The computed, **mutually-exclusive** dimensionality of a geometry
/// expression: a shape is exactly one of 1-D / 2-D / 3-D.
///
/// Unlike the orthogonal [`GeometryTrait`] flags (a body may be both Bounded
/// and Convex), `dimension` is a single enum value per expression. The three
/// variants are surfaced to user `.ri` sources as the marker trait names
/// `Curve` / `Surface` / `Solid` (declared in
/// `crates/reify-compiler/stdlib/geometry_traits.ri`) and consumed by the
/// profile-precondition check in `crates/reify-compiler/src/geometry.rs`.
///
/// # Producer → dimension table
///
/// | Producer family                                              | `dimension` |
/// |--------------------------------------------------------------|-------------|
/// | curves (`line_segment`/`arc`/`helix`/`interp`/`bezier`/`nurbs`) | `Curve`  |
/// | profile faces (`rectangle`/`circle`/`ellipse`/`polygon`/…), `nurbs_surface` | `Surface` |
/// | primitives (`box`/`box_centered`/`cylinder`/`cylinder_centered`/`sphere`/`tube`) | `Solid` |
/// | boolean / pattern / modify results                           | `Solid`     |
/// | sweep results (see [`combine_sweep`])                        | lifts the section by one; `pipe`/`loft` → `Solid` |
/// | transform (`translate`/`rotate`/`scale`/`rotate_around`)      | preserves operand |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeomDim {
    /// A 1-D curve (a sweep/pipe *path*).
    Curve,
    /// A 2-D surface (a sweep *profile*).
    Surface,
    /// A 3-D solid — the default dimension for every non-curve producer.
    Solid,
}

/// Compile-inferred trait set for a geometry expression.
///
/// The three flags are independent — any subset is reachable. Use the named
/// constructors below for the common subsets; bespoke combinations can use
/// struct-literal construction directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InferredTraits {
    /// Whether the geometry has finite extent.
    pub bounded: bool,
    /// Whether the geometry is a single connected component.
    pub connected: bool,
    /// Whether the geometry is convex.
    pub convex: bool,
    /// The computed, mutually-exclusive dimensionality (1-D/2-D/3-D). Defaults
    /// to [`GeomDim::Solid`] for every producer except the curve constructors
    /// (which use [`InferredTraits::curve`]). See [`GeomDim`].
    pub dimension: GeomDim,
    /// Whether the geometry lies entirely within a single plane. `false` for
    /// every task-α producer (no profile/Surface constructor exists yet); set
    /// `true` by the ζ/η Surface producers. Consumed by the profile-precondition
    /// check (`extrude`/`revolve`/`loft` require a `Planar` profile).
    pub planar: bool,
    /// Whether the geometry's boundary is closed. `false` for every task-α
    /// producer; set `true` by the ζ/η Surface producers. Part of the
    /// `Surface ∧ Closed ∧ Planar` profile conjunction.
    pub closed: bool,
}

impl InferredTraits {
    /// All three flags set — the safe-default for primitives whose semantics
    /// satisfy every compile-inferred trait (`box`, `cylinder`, `sphere`,
    /// `tube`).
    pub const fn all() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: true,
            dimension: GeomDim::Solid,
            planar: false,
            closed: false,
        }
    }

    /// All three flags cleared — used for sources that fail every check
    /// (e.g. `extrude_infinite`, see [`combine_sweep`]).
    pub const fn none() -> Self {
        Self {
            bounded: false,
            connected: false,
            convex: false,
            dimension: GeomDim::Solid,
            planar: false,
            closed: false,
        }
    }

    /// Unbounded but convex and connected — the trait set for `half_space`.
    ///
    /// A half-space is the set of all points on one side of an infinite
    /// boundary plane. It is:
    /// - **not bounded** (extends to infinity),
    /// - **connected** (a single contiguous region),
    /// - **convex** (every line segment between two points in the half-space
    ///   stays in the half-space).
    ///
    /// The `bounded=false` flag is what triggers `E_GEOMETRY_UNBOUNDED` when
    /// the conformance walker sees `half_space(...)` at a slot requiring the
    /// `Bounded` trait.
    pub const fn unbounded_convex() -> Self {
        Self {
            bounded: false,
            connected: true,
            convex: true,
            dimension: GeomDim::Solid,
            planar: false,
            closed: false,
        }
    }

    /// Only `bounded` set — typical Boolean-result shape (Union/Intersection
    /// of bounded inputs preserves Bounded but cannot guarantee Connected or
    /// Convex from the IR alone).
    pub const fn bounded_only() -> Self {
        Self {
            bounded: true,
            connected: false,
            convex: false,
            dimension: GeomDim::Solid,
            planar: false,
            closed: false,
        }
    }

    /// `bounded` and `connected` set — typical Modify-result shape (Fillet,
    /// Chamfer, Shell, Draft, Thicken preserve Bounded+Connected but not
    /// Convex).
    pub const fn bounded_connected() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: false,
            dimension: GeomDim::Solid,
            planar: false,
            closed: false,
        }
    }

    /// A 1-D curve primitive (`line_segment`/`arc`/`helix`/`interp`/`bezier`/
    /// `nurbs`). Preserves the prior `all()`-equivalent flags
    /// (bounded/connected/convex all true — a curve is finite, single-component,
    /// and trivially convex as a point-set) but carries `dimension ==
    /// GeomDim::Curve` so the profile-precondition check accepts it as a
    /// sweep/pipe *path* and rejects it as an extrude/revolve/loft *profile*.
    /// `planar`/`closed` are `false` (not part of the curve contract).
    pub const fn curve() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: true,
            dimension: GeomDim::Curve,
            planar: false,
            closed: false,
        }
    }

    /// A 2-D profile face (`rectangle`/`circle`/`ellipse`). Bounded/connected/convex are
    /// all true (a rectangle, circle, or ellipse face is finite, single-component, and
    /// convex). `dimension == GeomDim::Surface`, `planar == true`,
    /// `closed == true` — satisfying `violates_profile_requirement`'s
    /// Surface+closed+planar contract so extrude/revolve/loft accept them, and
    /// `violates_path_requirement`'s Curve contract rejects them as sweep paths.
    pub const fn surface() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: true,
            dimension: GeomDim::Surface,
            planar: true,
            closed: true,
        }
    }

    /// A 2-D profile face that may be non-convex (`polygon`). Identical to
    /// [`surface()`] except `convex == false`. A general polygon may be
    /// concave, so this variant is returned when the caller cannot guarantee
    /// convexity. The profile precondition (Surface + closed + planar) is still
    /// satisfied, so extrude/revolve/loft still accept a polygon face.
    pub const fn surface_nonconvex() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: false,
            dimension: GeomDim::Surface,
            planar: true,
            closed: true,
        }
    }

    /// A free-form, non-planar, non-closed surface (e.g. `nurbs_surface`).
    ///
    /// `dimension == GeomDim::Surface` so the shape is a 2-D face, but
    /// `planar == false` and `closed == false` — this intentionally FAILS the
    /// `Surface ∧ Closed ∧ Planar` profile-precondition so extrude/revolve/loft
    /// reject it (emit `GeometryProfileRequired`). Use this for free-form
    /// surfaces that are valid geometry targets (bounding_box, STEP export, etc.)
    /// but cannot serve as sweep profiles.
    pub const fn surface_freeform() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: false,
            dimension: GeomDim::Surface,
            planar: false,
            closed: false,
        }
    }

    /// A solid produced by marching-cubes isosurface extraction from a voxel
    /// grid (`isosurface` / `GeometryOp::Surface`).
    ///
    /// `dimension == GeomDim::Solid`: the zero level-set of a filled voxel
    /// grid is a watertight, bounded, single-component body — `bounded` and
    /// `connected` are `true`. `convex == false` — an isosurface can trace
    /// arbitrarily concave geometry (e.g. a lattice or organic voxel field),
    /// so convexity is never guaranteed from the IR shape alone (same flags
    /// as [`bounded_connected`](Self::bounded_connected), named separately
    /// here because the isosurface producer is conceptually distinct from a
    /// Modify result). `planar`/`closed` are `false` (not a Surface-dimension
    /// producer).
    pub const fn solid() -> Self {
        Self {
            bounded: true,
            connected: true,
            convex: false,
            dimension: GeomDim::Solid,
            planar: false,
            closed: false,
        }
    }

    /// Look up the flag for a [`GeometryTrait`] kind. Used by the
    /// conformance walker's diagnostic emit path so the same enum kind drives
    /// both the inference table and the call-site check.
    pub const fn has(&self, kind: GeometryTrait) -> bool {
        match kind {
            GeometryTrait::Bounded => self.bounded,
            GeometryTrait::Connected => self.connected,
            GeometryTrait::Convex => self.convex,
        }
    }
}

/// Look up the inferred traits for a primitive geometry kind.
///
/// `Box`, `Cylinder`, `Sphere`, `Tube`, `Cone`, and `Wedge` are fully
/// Bounded+Connected+Convex (`InferredTraits::all()`). `Torus` is
/// Bounded+Connected but **non-convex** (`InferredTraits::bounded_connected()`)
/// — the first primitive that breaks the convex group. `HalfSpace` is
/// Connected+Convex but **not bounded** (`InferredTraits::unbounded_convex()`)
/// — the first `Bounded=false` producer.
///
/// The match is exhaustive, so a new `PrimitiveKind` must state its traits
/// here. (`extrude_infinite` is a `SweepKind`, handled by [`combine_sweep`].)
pub const fn infer_primitive(kind: PrimitiveKind) -> InferredTraits {
    match kind {
        PrimitiveKind::Box
        | PrimitiveKind::Cylinder
        | PrimitiveKind::Sphere
        | PrimitiveKind::Tube
        | PrimitiveKind::Cone
        | PrimitiveKind::Wedge => InferredTraits::all(),
        // Torus is bounded + connected but NOT convex (a ring has a hole).
        PrimitiveKind::Torus => InferredTraits::bounded_connected(),
        // HalfSpace is connected + convex but NOT bounded (infinite region).
        PrimitiveKind::HalfSpace => InferredTraits::unbounded_convex(),
    }
}

/// Boolean union propagation rule.
///
/// `bounded` is preserved iff **both** operands are bounded — an unbounded
/// operand contributes its unboundedness to the union. `connected` and
/// `convex` are always dropped: the union of two disjoint connected
/// pieces is disconnected, and the union of two convex sets is generally
/// not convex (and the IR cannot tell whether they overlap).
pub const fn combine_union(a: InferredTraits, b: InferredTraits) -> InferredTraits {
    InferredTraits {
        bounded: a.bounded && b.bounded,
        connected: false,
        convex: false,
        // A boolean result is a 3-D solid.
        dimension: GeomDim::Solid,
        planar: false,
        closed: false,
    }
}

/// Boolean difference propagation rule.
///
/// `bounded` is inherited from the **left** (cuttee) operand: subtracting
/// any cutter from a bounded body stays bounded. `connected` and `convex`
/// are dropped: cutting can produce disjoint or non-convex remainders.
pub const fn combine_difference(left: InferredTraits, _right: InferredTraits) -> InferredTraits {
    InferredTraits {
        bounded: left.bounded,
        connected: false,
        convex: false,
        // A boolean result is a 3-D solid.
        dimension: GeomDim::Solid,
        planar: false,
        closed: false,
    }
}

/// Boolean intersection propagation rule.
///
/// `bounded` is preserved if **either** operand is bounded (the bounded
/// one bounds the intersection from the outside). `convex` is preserved
/// iff **both** operands are convex (the intersection of two convex sets
/// is convex). `connected` is dropped: intersection can produce disjoint
/// pieces.
pub const fn combine_intersection(a: InferredTraits, b: InferredTraits) -> InferredTraits {
    InferredTraits {
        bounded: a.bounded || b.bounded,
        connected: false,
        convex: a.convex && b.convex,
        // A boolean result is a 3-D solid.
        dimension: GeomDim::Solid,
        planar: false,
        closed: false,
    }
}

/// Transform propagation rule (translate/rotate/scale/rotate_around).
///
/// All three traits are preserved: rigid motions and uniform scaling are
/// bijective continuous maps (and convexity-preserving). The IR-level
/// inference does not distinguish between transform variants — the rule
/// is a single all-preserving identity.
pub const fn combine_transform(input: InferredTraits) -> InferredTraits {
    input
}

/// Modify propagation rule (fillet/chamfer/shell/draft/thicken).
///
/// `bounded` and `connected` are preserved (modify ops are local
/// single-body operations on a single solid). `convex` is dropped:
/// shelling, drafting, and even filleting can produce non-convex
/// remainders.
pub const fn combine_modify(input: InferredTraits) -> InferredTraits {
    InferredTraits {
        bounded: input.bounded,
        connected: input.connected,
        convex: false,
        // A modify result is a 3-D solid.
        dimension: GeomDim::Solid,
        planar: false,
        closed: false,
    }
}

/// Pattern propagation rule (linear/circular/mirror/linear_2d/arbitrary).
///
/// `bounded` is preserved (a finite pattern of bounded inputs stays
/// bounded). `connected` is always dropped (multiple disjoint copies).
/// `convex` is dropped (multiple convex pieces ≠ one convex set).
pub const fn combine_pattern(input: InferredTraits) -> InferredTraits {
    InferredTraits {
        bounded: input.bounded,
        connected: false,
        convex: false,
        // A pattern result is a 3-D solid.
        dimension: GeomDim::Solid,
        planar: false,
        closed: false,
    }
}

/// Sweep propagation rule, shared by both inference walkers.
///
/// `first_operand` is the op's first geometry operand: the (first) section
/// profile for every kind except `Pipe`, whose first operand is its PATH.
///
/// A sweep raises its section's dimension by one: a swept curve is an
/// un-capped, non-planar surface (OCCT builds a shell), a swept face a solid.
/// `Pipe` sweeps a kernel-synthesised circle face, and `Loft` reduces every
/// section to its wire and caps the result (ThruSections, isSolid=true), so
/// both are solids whatever their operand; an open-wire loft is the residual
/// this over-claims.
///
/// `ExtrudeInfinite` is unbounded whatever its profile, so it yields the
/// [`InferredTraits::none`] flags. Every other kind inherits `bounded` and
/// `connected` from the operand (a bounded, connected section swept along a
/// finite path stays so). `convex` is always dropped: even a convex section
/// swept along a curved path is non-convex in general.
pub const fn combine_sweep(kind: SweepKind, first_operand: InferredTraits) -> InferredTraits {
    let dimension = swept_dimension(kind, first_operand.dimension);
    match kind {
        SweepKind::ExtrudeInfinite => InferredTraits {
            dimension,
            ..InferredTraits::none()
        },
        _ => InferredTraits {
            bounded: first_operand.bounded,
            connected: first_operand.connected,
            convex: false,
            dimension,
            planar: false,
            closed: false,
        },
    }
}

/// The dimension of a `kind` sweep whose first operand has dimension `operand`.
/// See [`combine_sweep`].
const fn swept_dimension(kind: SweepKind, operand: GeomDim) -> GeomDim {
    match kind {
        SweepKind::Pipe | SweepKind::Loft => GeomDim::Solid,
        SweepKind::Extrude
        | SweepKind::ExtrudeSymmetric
        | SweepKind::ExtrudeInfinite
        | SweepKind::Revolve
        | SweepKind::Sweep
        | SweepKind::SweepGuided
        | SweepKind::LoftGuided => match operand {
            GeomDim::Curve => GeomDim::Surface,
            GeomDim::Surface | GeomDim::Solid => GeomDim::Solid,
        },
    }
}

/// An environment that maps `ValueCellId`s to pre-resolved `InferredTraits`.
///
/// Implemented by the conformance walker to resolve geometry-typed `let`
/// bindings through the realization op-array. Returns `None` when the id is
/// not a geometry-typed let (or when the env has no information about the id),
/// in which case the caller falls back to `InferredTraits::all()` (safe-default).
pub trait LetBindingEnv {
    /// Look up the inferred traits for a value cell.
    ///
    /// Returns `Some(traits)` if the id is a known geometry-typed let binding
    /// whose traits can be resolved, or `None` to signal "unknown / use the
    /// safe default".
    fn lookup(&self, id: &ValueCellId) -> Option<InferredTraits>;
}

/// An empty `LetBindingEnv` that always returns `None`.
///
/// Used by the legacy `infer_traits_for_expr` wrapper and by any call site that
/// does not need let-binding resolution (e.g. the coverage unit tests).
pub struct EmptyLetEnv;

impl LetBindingEnv for EmptyLetEnv {
    fn lookup(&self, _id: &ValueCellId) -> Option<InferredTraits> {
        None
    }
}

/// An environment that resolves a `GeomRef::Sub(name)` operand to the inferred
/// traits of its referent.
///
/// The op-array walker does not own name→ops resolution: a `Sub` ref names a
/// sibling realization on the enclosing template, which only the conformance
/// walker can look up. This trait is the seam it reaches through, mirroring
/// [`LetBindingEnv`] for the expression walker.
///
/// Returns `None` for any name the implementor declines to resolve (unknown,
/// deliberately out of scope, or already in flight on the current call stack),
/// in which case the caller falls back to `InferredTraits::all()` — the same
/// safe-default convention [`LetBindingEnv`] uses.
pub trait SubRefEnv {
    /// Look up the inferred traits for the geometry named by a `GeomRef::Sub`.
    ///
    /// Returns `Some(traits)` if `name` resolves, or `None` for "unknown / use
    /// the safe default". Implementors MUST terminate cycles themselves —
    /// nothing in this module tracks which names are already being resolved.
    fn lookup_sub(&self, name: &str) -> Option<InferredTraits>;
}

/// An empty `SubRefEnv` that always returns `None`.
///
/// Used by the env-less [`infer_traits_for_op`] wrapper and by any call site
/// that has no sibling-realization context to offer.
pub struct EmptySubRefEnv;

impl SubRefEnv for EmptySubRefEnv {
    fn lookup_sub(&self, _name: &str) -> Option<InferredTraits> {
        None
    }
}

/// Walk the inference table over a `CompiledExpr`.
///
/// This is the call-site form used by the conformance walker, which has a
/// `&CompiledExpr` argument in hand. The dispatch is **by function name**:
/// each stdlib geometry constructor (`box`, `cylinder`, ...) and each
/// combinator (`union`, `intersection`, `difference`, `union_all`,
/// `intersection_all`, `translate`, `rotate`, `scale`, `rotate_around`,
/// `fillet`, `chamfer`, `shell`, `draft`, `thicken`, `linear_pattern`,
/// `circular_pattern`, `mirror`, `linear_pattern_2d`, `arbitrary_pattern`,
/// `extrude`, `extrude_symmetric`, `revolve`, `revolve_full`, `sweep`,
/// `sweep_guided`, `loft`, `loft_guided`, `pipe`, plus curve constructors
/// `line_segment`, `arc`, `helix`, `interp`, `bezier`, `nurbs`) maps to
/// the matching primitive or `combine_*` helper.
///
/// # Geometry-arg recursion
///
/// For combinators, recurse on the geometry operands per
/// [`is_geometry_operand`]: boolean ops take the first two, variadic booleans
/// fold all of them, and transforms/modify/pattern/sweeps take the first.
/// Non-geometry args are skipped — their inferred traits don't participate in
/// the combine.
///
/// # Default-Bounded fallback
///
/// Any expression kind we don't recognise (`ValueRef`, `Literal` of a
/// geometry handle, `UserFunctionCall`, `MethodCall` returning geometry,
/// `Conditional`, `Match`, etc.) defaults to [`InferredTraits::all()`].
/// This is a deliberate **safe-default-Bounded** fallback: the conformance
/// walker only emits `E_GEOMETRY_UNBOUNDED` when the inferred set
/// **lacks** Bounded, so an opaque expression at a Bounded slot is
/// assumed to satisfy the bound. The alternative — defaulting to `none()`
/// — would produce spurious diagnostics on every `let g = box(...)`
/// indirected through a value-ref. Future work that reasons about
/// non-FunctionCall expressions (e.g. inferring traits through a
/// `let g : Solid = ...` binding) can extend the match arms additively.
pub fn infer_traits_for_expr(expr: &CompiledExpr) -> InferredTraits {
    infer_traits_for_expr_in_env(expr, &EmptyLetEnv)
}

/// Walk the inference table over a `CompiledExpr`, consulting `env` to resolve
/// `ValueRef` ids to pre-resolved trait sets.
///
/// The `ValueRef(id)` arm calls `env.lookup(id)` and falls back to
/// `InferredTraits::all()` when the env returns `None` — preserving the
/// existing safe-default behaviour for unbound refs.
///
/// All other arms behave identically to [`infer_traits_for_expr`]: the
/// dispatch table lives here and the env-less wrapper is a thin alias over
/// `EmptyLetEnv`.
pub fn infer_traits_for_expr_in_env(
    expr: &CompiledExpr,
    env: &dyn LetBindingEnv,
) -> InferredTraits {
    match &expr.kind {
        CompiledExprKind::FunctionCall { function, args } => {
            infer_traits_for_function_call_in_env(function.name.as_str(), args, env)
        }
        CompiledExprKind::ValueRef(id) => env.lookup(id).unwrap_or(InferredTraits::all()),
        // Default-Bounded for every other expression kind. See the doc-comment
        // on `infer_traits_for_expr` for the rationale.
        _ => InferredTraits::all(),
    }
}

/// Walk the inference table over a compiled geometry op-array that has NO
/// sibling scope.
///
/// This wrapper never resolves `GeomRef::Sub`: every such operand infers
/// `all()`, so an unbounded sibling-let operand would satisfy `Bounded`. Use it
/// only for an op-array with no enclosing template (e.g. a hand-built one); a
/// caller that can name the template must use [`infer_traits_for_op_in_env`].
///
/// This is the **inverse** of the `infer_traits_for_expr` FunctionCall arm —
/// same dispatch table (same `combine_*` helpers and `infer_primitive` lookup)
/// but keyed by `CompiledGeometryOp` variant instead of function-call name.
///
/// # Root convention
///
/// The op-array represents a geometry construction tree where `ops.last()` is
/// the **root** (the final result). Recursion follows `GeomRef::Step(idx)` back
/// into earlier ops in the array.
///
/// # Safe defaults
///
/// - Empty array → `InferredTraits::all()` (defensive; compiler never emits an
///   empty realization).
/// - `GeomRef::Sub(_)` → `InferredTraits::all()` (see above).
/// - `GeomRef::InstanceMember(_)` → `InferredTraits::all()` (safe-default:
///   instance geometry is not chased through the call stack).
/// - Out-of-range `GeomRef::Step(idx)` → `InferredTraits::all()` (defensive;
///   well-formed IR never produces an out-of-range index).
/// - Self-referential or forward-chain `GeomRef::Step(idx)` (`idx >=
///   current_position`) → `InferredTraits::all()` (defensive; well-formed
///   SSA-style construction guarantees `idx < current_position`, so any
///   violation is malformed IR that would otherwise infinite-recurse).
pub fn infer_traits_for_op(ops: &[CompiledGeometryOp]) -> InferredTraits {
    infer_traits_for_op_in_env(ops, &EmptySubRefEnv)
}

/// Walk the inference table over a compiled geometry op-array, consulting
/// `env` to resolve `GeomRef::Sub(name)` operands to their referent's traits.
///
/// Every arm behaves identically to [`infer_traits_for_op`] except
/// `GeomRef::Sub`, which delegates to `env.lookup_sub(name)` and safe-defaults
/// to `InferredTraits::all()` only when the env declines. The dispatch table
/// lives here and the env-less wrapper is a thin alias over `EmptySubRefEnv`.
///
/// The env is responsible for its own cycle termination — a sibling
/// realization can name a sibling that names it back, and this walker's
/// `idx < current_position` guard only covers `GeomRef::Step` within one array.
pub fn infer_traits_for_op_in_env(
    ops: &[CompiledGeometryOp],
    env: &dyn SubRefEnv,
) -> InferredTraits {
    match ops.last() {
        None => InferredTraits::all(),
        Some(op) => infer_op(op, ops, ops.len() - 1, env),
    }
}

/// Dispatch on a single `CompiledGeometryOp`, recursing back into `ops` for
/// `GeomRef::Step` references. Doc: see [`infer_traits_for_op`].
///
/// `current_position` is the index of `op` within `ops`. It is threaded
/// through all recursive calls so that `infer_geom_ref` can enforce the
/// `idx < current_position` SSA-style invariant. `env` is threaded the same
/// way, so every `GeomRef::Sub` reachable from the root sees the same
/// resolution environment.
fn infer_op(
    op: &CompiledGeometryOp,
    ops: &[CompiledGeometryOp],
    current_position: usize,
    env: &dyn SubRefEnv,
) -> InferredTraits {
    match op {
        CompiledGeometryOp::Primitive { kind, .. } => infer_primitive(*kind),

        CompiledGeometryOp::Boolean {
            op: bool_op,
            left,
            right,
        } => {
            let a = infer_geom_ref(left, ops, current_position, env);
            let b = infer_geom_ref(right, ops, current_position, env);
            match bool_op {
                BooleanOp::Union => combine_union(a, b),
                BooleanOp::Difference => combine_difference(a, b),
                BooleanOp::Intersection => combine_intersection(a, b),
            }
        }

        CompiledGeometryOp::Modify { target, .. } => {
            combine_modify(infer_geom_ref(target, ops, current_position, env))
        }

        CompiledGeometryOp::Transform { target, .. } => {
            combine_transform(infer_geom_ref(target, ops, current_position, env))
        }

        CompiledGeometryOp::Pattern { target, .. } => {
            combine_pattern(infer_geom_ref(target, ops, current_position, env))
        }

        CompiledGeometryOp::Sweep { kind, profiles, .. } => {
            // `profiles[0]` is the first geometry operand `combine_sweep` reads.
            let first_operand = profiles
                .first()
                .map(|r| infer_geom_ref(r, ops, current_position, env))
                .unwrap_or(InferredTraits::all());
            combine_sweep(*kind, first_operand)
        }

        // Curve constructors are 1-D primitives → GeomDim::Curve (preserving
        // the all()-equivalent bounded/connected/convex flags).
        CompiledGeometryOp::Curve { .. } => InferredTraits::curve(),

        // 2-D profile face constructors → GeomDim::Surface (planar, closed).
        // Polygon may be concave → surface_nonconvex(); all others are convex.
        CompiledGeometryOp::Profile { kind, .. } => match kind {
            ProfileKind::Polygon => InferredTraits::surface_nonconvex(),
            _ => InferredTraits::surface(),
        },

        // Free-form surface constructors → GeomDim::Surface (non-planar, non-closed).
        // These FAIL the profile-precondition so extrude/loft/revolve reject them.
        CompiledGeometryOp::Surface { kind, .. } => match kind {
            SurfaceKind::Nurbs => InferredTraits::surface_freeform(),
        },

        // Marching-cubes isosurface extraction from a voxel grid → a
        // watertight bounded/connected Solid body (GeomDim::Solid), but NOT
        // provably convex. The `grid` operand is Voxel-repr, not chased via
        // `infer_geom_ref` (which resolves BRep-shaped `GeomRef::Step`
        // producers) — see `CompiledGeometryOp::Isosurface`'s doc-comment.
        CompiledGeometryOp::Isosurface { .. } => InferredTraits::solid(),
    }
}

/// Resolve a `GeomRef` within an op-array, returning the inferred traits for
/// the referenced op. `GeomRef::Sub(name)` delegates to `env.lookup_sub(name)`
/// and falls back to the safe all() default only when the env declines.
/// `GeomRef::InstanceMember(_)` returns the safe all() default.
///
/// # Cycle guard — `idx < current_position` invariant
///
/// Well-formed SSA-style op-arrays are constructed bottom-up: every
/// `GeomRef::Step(idx)` in a valid array refers to a strictly earlier op
/// (`idx < current_position`). A violation (`idx >= current_position`) means
/// the IR is malformed — either a self-reference (`idx == current_position`)
/// or a forward-chain that loops back. Both cases would infinite-recurse
/// without this guard, so we short-circuit to `InferredTraits::all()` to
/// match the safe-default convention used by every other defensive arm in
/// this module.
///
/// When recursing into a well-formed reference, `idx` becomes the new
/// `current_position`, tightening the invariant monotonically.
fn infer_geom_ref(
    geom_ref: &GeomRef,
    ops: &[CompiledGeometryOp],
    current_position: usize,
    env: &dyn SubRefEnv,
) -> InferredTraits {
    match geom_ref {
        GeomRef::Step(idx) => {
            // Cycle guard: reject self-referential or forward-chain Step.
            // Well-formed IR guarantees idx < current_position (SSA-style
            // bottom-up construction). Violation → safe default all().
            if *idx >= current_position {
                return InferredTraits::all();
            }
            // After the cycle guard, idx < current_position ≤ ops.len() - 1,
            // so ops.get(*idx) is always Some(_) here. The unwrap_or is a
            // redundant safety net — it can no longer be reached through
            // well-typed call paths but is kept as defense-in-depth.
            debug_assert!(
                *idx < ops.len(),
                "cycle guard should have caught idx >= current_position"
            );
            ops.get(*idx)
                .map(|op| infer_op(op, ops, *idx, env))
                .unwrap_or(InferredTraits::all())
        }
        // Sub-component geometry is resolved by the env, which owns
        // name→realization lookup and its own cycle termination. `None` means
        // the env declined (unknown name, out of scope, or already in flight),
        // which collapses to the module-wide safe default.
        GeomRef::Sub(name) => env.lookup_sub(name).unwrap_or(InferredTraits::all()),
        // Instance geometry is not chased through the call stack.
        GeomRef::InstanceMember(_) => InferredTraits::all(),
    }
}

/// Dispatch on the function-call name. Returns `Some(InferredTraits)` for
/// every explicitly-dispatched name, or `None` for the unknown-name fallback.
///
/// Each known arm either returns a constant trait set for a primitive, or
/// recurses on the geometry-typed arguments and folds the matching
/// `combine_*` rule.
///
/// # Coverage contract
///
/// This function is consumed by the coverage test
/// `every_geometry_function_name_has_explicit_dispatch_arm` in
/// `crates/reify-compiler/tests/harness_geometry_solver/geometry_traits_inference_tests.rs`.
/// That test iterates `crate::GEOMETRY_FUNCTION_NAMES` and asserts `Some(_)`
/// for each name. Adding a name to `GEOMETRY_FUNCTION_NAMES` without a
/// corresponding arm here causes the test to fail loudly.
///
/// # `None` arm
///
/// `None` is the return value of the `_ =>` arm — the single, audited place
/// where an unknown name would fall back to Bounded. The private wrapper
/// [`infer_traits_for_function_call_in_env`] maps `None` to `InferredTraits::all()`.
pub fn try_infer_traits_for_function_call(
    name: &str,
    args: &[CompiledExpr],
) -> Option<InferredTraits> {
    try_infer_traits_for_function_call_in_env(name, args, &EmptyLetEnv)
}

/// Env-aware dispatch on the function-call name. Returns `Some(InferredTraits)`
/// for every explicitly-dispatched name, or `None` for the unknown-name fallback.
///
/// The dispatch table lives here; the env-less
/// [`try_infer_traits_for_function_call`] is a thin alias over `EmptyLetEnv`.
/// The `env` is threaded into every geometry-arg recursive call so that
/// `ValueRef` ids inside arg positions resolve via the env.
pub fn try_infer_traits_for_function_call_in_env(
    name: &str,
    args: &[CompiledExpr],
    env: &dyn LetBindingEnv,
) -> Option<InferredTraits> {
    match name {
        // ─── Primitive constructors → all() ─────────────────────────────
        "box" | "box_centered" | "cylinder" | "cylinder_centered" | "sphere" | "tube" | "cone"
        | "wedge" | "rounded_box" => Some(InferredTraits::all()),

        // ─── Torus → bounded + connected, NON-convex ────────────────────
        // The first non-convex primitive: a ring has a hole, so it cannot
        // join the `all()` group above. Mirrors the dedicated
        // `PrimitiveKind::Torus => bounded_connected()` arm in `infer_primitive`.
        "torus" => Some(InferredTraits::bounded_connected()),

        // ─── HalfSpace → unbounded + convex + connected ─────────────────
        // The first Bounded=false producer: an infinite half-space is convex
        // and single-component, but unbounded. The `bounded=false` flag
        // triggers `E_GEOMETRY_UNBOUNDED` at any `Bounded` conformance slot.
        // Mirrors `PrimitiveKind::HalfSpace => unbounded_convex()` in
        // `infer_primitive`.
        "half_space" => Some(InferredTraits::unbounded_convex()),

        // ─── Boolean combinators → recurse + combine_* ──────────────────
        "union" => {
            let (a, b) = first_two_geometry_args_in_env(args, env);
            Some(combine_union(a, b))
        }
        "difference" => {
            let (a, b) = first_two_geometry_args_in_env(args, env);
            Some(combine_difference(a, b))
        }
        "intersection" => {
            let (a, b) = first_two_geometry_args_in_env(args, env);
            Some(combine_intersection(a, b))
        }

        // ─── Variadic Boolean combinators → fold combine_* across args ──
        //
        // `union_all` / `intersection_all` are recognised by
        // [`crate::units::is_geometry_function`] and routed here from the
        // conformance walker. Without explicit arms they would silently take
        // the unknown-name `_ => None` fallback below, which is harmless
        // today (every primitive is Bounded) but defeats the Bounded check
        // the moment `half_space` / `extrude_infinite` lands and is fed
        // through `union_all`. We fold the matching pairwise rule across
        // every geometry-typed argument; an empty geometry-arg list defaults
        // to `all()` (defensive — well-formed source always supplies at
        // least one argument).
        "union_all" => Some(fold_geometry_args_in_env(args, combine_union, env)),
        "intersection_all" => Some(fold_geometry_args_in_env(args, combine_intersection, env)),

        // ─── Transform combinators → recurse + combine_transform ────────
        "translate" | "rotate" | "scale" | "rotate_around" | "apply_transform" | "affine_apply" => {
            let t = first_geometry_arg_in_env(args, env);
            Some(combine_transform(t))
        }

        // ─── Modify combinators → recurse + combine_modify ──────────────
        // zone_profile lowers to [OffsetSolid(+w/2), OffsetSolid(-w/2), Boolean{Difference}] on
        // a solid target — a boolean-of-modifies result, not a sweep — so it belongs here
        // rather than in the sweep arm. combine_modify and combine_sweep happen to produce
        // identical InferredTraits for any solid input, but grouping by lowering semantics
        // keeps the arm comments accurate.
        "fillet" | "fillet_all" | "chamfer" | "chamfer_asymmetric" | "shell" | "shell_open"
        | "draft" | "thicken" | "offset_solid" | "zone_slab" | "zone_profile" => {
            let t = first_geometry_arg_in_env(args, env);
            Some(combine_modify(t))
        }

        // ─── Pattern combinators → recurse + combine_pattern ────────────
        "linear_pattern" | "circular_pattern" | "mirror" | "linear_pattern_2d"
        | "arbitrary_pattern" => {
            let t = first_geometry_arg_in_env(args, env);
            Some(combine_pattern(t))
        }

        // ─── Sweep combinators → recurse + combine_sweep ────────────────
        // Each name maps to the SweepKind its geometry.rs lowering arm emits.
        // zone_annulus is the exception: it lowers to a Difference of two Pipe
        // sweeps, whose op-array inference drops `connected`, while this arm
        // keeps it. zone_profile is in the modify arm above.
        "extrude" => Some(sweep_in_env(SweepKind::Extrude, args, env)),
        "extrude_symmetric" => Some(sweep_in_env(SweepKind::ExtrudeSymmetric, args, env)),
        "extrude_infinite" | "extrude_infinite_symmetric" => {
            Some(sweep_in_env(SweepKind::ExtrudeInfinite, args, env))
        }
        "revolve" | "revolve_full" => Some(sweep_in_env(SweepKind::Revolve, args, env)),
        "sweep" => Some(sweep_in_env(SweepKind::Sweep, args, env)),
        "sweep_guided" => Some(sweep_in_env(SweepKind::SweepGuided, args, env)),
        "loft" => Some(sweep_in_env(SweepKind::Loft, args, env)),
        "loft_guided" => Some(sweep_in_env(SweepKind::LoftGuided, args, env)),
        "pipe" | "zone_cylinder" | "zone_annulus" => Some(sweep_in_env(SweepKind::Pipe, args, env)),

        // ─── Curve constructors → curve() (1-D primitives) ──────────────
        "line_segment" | "arc" | "helix" | "interp" | "bezier" | "nurbs" => {
            Some(InferredTraits::curve())
        }

        // ─── Surface-offset modify → surface_freeform() (2-D, non-planar) ────
        // offset_surface (θ, task 4192) takes a surface target and produces a
        // fresh Surface, so it infers `GeomDim::Surface` — deliberately a
        // DEDICATED arm, NOT the `combine_modify` arm above, whose
        // `combine_modify()` hardcodes `GeomDim::Solid` (correct for
        // `offset_solid`, wrong here). `surface_freeform()` (not `surface()`)
        // because the input surface is not necessarily planar/closed (e.g. a
        // nurbs_surface target), so offset_surface can't claim planar=true.
        "offset_surface" => Some(InferredTraits::surface_freeform()),

        // ─── Curve-offset modify → curve() (1-D result) ─────────────────
        // offset_curve (ι, task 4193) takes a curve target and produces a fresh
        // 1-D curve, so it infers `GeomDim::Curve` — deliberately a DEDICATED arm,
        // NOT the `combine_modify` arm above, whose `combine_modify()` hardcodes
        // `GeomDim::Solid` and would mis-infer the offset result as a Solid.
        "offset_curve" => Some(InferredTraits::curve()),

        // ─── Profile face constructors → surface() (2-D faces) ──────────
        "rectangle" | "circle" | "ellipse" | "rounded_rect" => Some(InferredTraits::surface()),
        "polygon" => Some(InferredTraits::surface_nonconvex()),

        // ─── Free-form surface constructors → surface_freeform() ────────
        // nurbs_surface (η, task 4191): non-planar, non-closed Surface.
        // Intentionally DISTINCT from surface() — closed=false/planar=false
        // makes it fail the Surface∧Closed∧Planar profile precondition.
        "nurbs_surface" => Some(InferredTraits::surface_freeform()),

        // ─── Isosurface extraction → solid() (Voxel→Mesh anchor) ────────
        // isosurface (task 4999 / 5033): marching-cubes extraction from a
        // Voxel-repr grid produces a watertight bounded/connected Solid,
        // not provably convex. Mirrors the already-correct op-array arm
        // `CompiledGeometryOp::Isosurface { .. } => InferredTraits::solid()`
        // above — the name-based and op-array inference entry-points must
        // agree so a typed slot doesn't misclassify the result.
        "isosurface" => Some(InferredTraits::solid()),

        // Unknown function name → None. The private wrapper maps this to
        // `InferredTraits::all()` (default-Bounded). This is the single
        // audited place where an unrecognised name falls back to Bounded —
        // see the "Default-Bounded fallback" section in the `infer_traits_for_expr`
        // doc-comment above.
        _ => None,
    }
}

/// Thin private wrapper: dispatch via [`try_infer_traits_for_function_call_in_env`]
/// and collapse `None` to `InferredTraits::all()`.
///
/// This is the single, audited place where unknown geometry function names
/// fall back to fully-Bounded. The `try_*` companion returns `None` precisely
/// for the `_ =>` arm, so the coverage test can detect the gap without any
/// `#[cfg(test)]` branches in production code.
fn infer_traits_for_function_call_in_env(
    name: &str,
    args: &[CompiledExpr],
    env: &dyn LetBindingEnv,
) -> InferredTraits {
    try_infer_traits_for_function_call_in_env(name, args, env).unwrap_or(InferredTraits::all())
}

/// Find the first geometry operand (per [`is_geometry_operand`]) and recurse
/// with the env, defaulting to `InferredTraits::all()` if none is present
/// (defensive — a well-formed call site always has one).
fn first_geometry_arg_in_env(args: &[CompiledExpr], env: &dyn LetBindingEnv) -> InferredTraits {
    args.iter()
        .find(|a| is_geometry_operand(a))
        .map(|a| infer_traits_for_expr_in_env(a, env))
        .unwrap_or(InferredTraits::all())
}

/// [`combine_sweep`] of `kind` over the call's first geometry operand.
fn sweep_in_env(kind: SweepKind, args: &[CompiledExpr], env: &dyn LetBindingEnv) -> InferredTraits {
    combine_sweep(kind, first_geometry_arg_in_env(args, env))
}

/// Fold `combine` across every geometry-typed argument with env threading
/// (used by the variadic `union_all` / `intersection_all` dispatch arms).
/// Returns `InferredTraits::all()` when no geometry arg is present, matching
/// the defensive default used by the unary/binary helpers above.
fn fold_geometry_args_in_env(
    args: &[CompiledExpr],
    combine: fn(InferredTraits, InferredTraits) -> InferredTraits,
    env: &dyn LetBindingEnv,
) -> InferredTraits {
    args.iter()
        .flat_map(|a| geometry_operand_traits_in_env(a, env))
        .reduce(combine)
        .unwrap_or(InferredTraits::all())
}

/// The traits of each geometry OPERAND contributed by a single argument.
///
/// A single geometry argument contributes itself — either a `Type::Geometry`
/// value-ref, as the plain `result_type == Type::Geometry` filter always did,
/// or a direct geometry builtin CALL, which the expression compiler types as a
/// `Type::dimensionless_scalar()` placeholder (see [`is_geometry_operand`]).
/// Accepting the placeholder here is what makes the multi-argument form
/// `union_all(box(…), half_space(…))` fold over real operands instead of
/// filtering them all out and taking the `all()` default.
///
/// Task #5385 made a single `List<Geometry>` argument legal for
/// `union_all`/`intersection_all`, so such an argument contributes each of its
/// ELEMENTS. Without this the arg is filtered out entirely, the fold sees
/// nothing, and its defensive `InferredTraits::all()` default silently claims
/// `bounded` for a list containing an unbounded `half_space` — the exact
/// failure the `union_all` dispatch arms were added to prevent.
///
/// DO NOT gate the list arm on `result_type == List<Geometry>` (review
/// esc-5385-4): that shape is one the expression compiler never emits for a
/// list LITERAL of geometry calls, so the arm would be dead and the safety
/// check inert. `expr.rs`'s `is_geometry_function` arm types every geometry
/// builtin call as a `Type::dimensionless_scalar()` PLACEHOLDER, and the
/// `ListLiteral` arm derives its element type from the FIRST compiled element,
/// so `[box(…), half_space(…)]` compiles to `List<Real>`. The arm therefore
/// keys on the KIND (`ListLiteral`) plus a per-element geometry-operand test
/// that accepts that placeholder — the same `extract_function_call_name(..)
/// .map(is_geometry_function)` fallback `conformance/mod.rs` already applies to
/// a scalar-placeholder arg.
///
/// The INLINE `generate` fold form is handled by its own arm (review
/// esc-5385-7). `resolve_geometry_list_arg` accepts `generate(<literal>, |i|
/// <geom>)` as a single fold argument, but such an arg compiles to a
/// `FunctionCall` whose callee is `generate` — not a geometry builtin, so
/// [`is_geometry_operand`] rejects it — and it is not a `ListLiteral` either.
/// It therefore contributed ZERO operands and the fold's
/// `.unwrap_or(InferredTraits::all())` default silently claimed `bounded` for
/// `union_all(generate(2, |i| half_space(…)))`. Unlike the named-let residual
/// below, the lambda body is syntactically visible right here, so no new env is
/// needed: the arm contributes the BODY's traits ONCE. The element count is
/// irrelevant to the fold because `combine` (both the `union_all` and the
/// `intersection_all` variant) is idempotent over identical operands, so `n`
/// copies of one operand fold to the same result as one.
///
/// KNOWN RESIDUAL (task #5385): only a syntactically-visible `ListLiteral` or
/// inline `generate` exposes its elements here. `union_all(holes)` naming a
/// geometry-list LET compiles to a `ValueRef`, and `LetBindingEnv` maps a cell
/// to one `InferredTraits` rather than to a list of them, so that form still
/// takes the `all()` default. Narrowing it needs a list-aware `LetBindingEnv`
/// (a new per-element accessor plus the conformance-walker env that implements
/// it), which is why it is a follow-up rather than a widening of this task —
/// filed as task #6418 (review esc-5385-3, suggestion 5).
///
/// That residual is PINNED, not merely described, by
/// `union_all_over_a_named_geometry_list_let_is_a_known_soundness_gap` in this
/// module's tests (review esc-5385-6): it asserts both the mechanism (a named
/// list arg contributes zero operands) and the consequence (the fold claims
/// `bounded`), so the follow-up cannot land without deliberately flipping it.
///
/// Failing CLOSED here instead is NOT an acceptable stopgap: claiming
/// not-`bounded` for the common all-bounded case would emit spurious errors for
/// the very idiom this task exists to make legal.
fn geometry_operand_traits_in_env(
    arg: &CompiledExpr,
    env: &dyn LetBindingEnv,
) -> Vec<InferredTraits> {
    if is_geometry_operand(arg) {
        return vec![infer_traits_for_expr_in_env(arg, env)];
    }
    // A list LITERAL every element of which is a geometry operand contributes
    // each element. Non-empty is required: an empty literal is not evidence of
    // a geometry list, and `all()` over zero elements is vacuously true.
    if let CompiledExprKind::ListLiteral(elements) = &arg.kind
        && !elements.is_empty()
        && elements.iter().all(is_geometry_operand)
    {
        return elements
            .iter()
            .map(|e| infer_traits_for_expr_in_env(e, env))
            .collect();
    }
    // An inline `generate(<count>, |i| <geom>)` fold arg contributes its lambda
    // BODY's traits once (see the doc-comment: `combine` is idempotent, so the
    // count cannot change the fold's result).
    //
    // Matching `CompiledExprKind::FunctionCall` by name is builtin-only by
    // construction: a user-defined `fn generate` lowers to `UserFunctionCall`
    // (expr.rs), never to this variant, so a user override cannot be mistaken
    // for the builtin combinator here.
    if let CompiledExprKind::FunctionCall { function, args } = &arg.kind
        && function.name == "generate"
        && let [_count, lambda] = args.as_slice()
        && let CompiledExprKind::Lambda { body, .. } = &lambda.kind
        && is_geometry_operand(body)
    {
        return vec![infer_traits_for_expr_in_env(body, env)];
    }
    Vec::new()
}

/// Is this compiled expression a geometry OPERAND?
///
/// Two accepted shapes, mirroring `conformance/mod.rs`'s `is_geometry_arg`:
///   1. `result_type == Type::Geometry` — a `ValueRef` to a `let g = box(…)`,
///      which `entity.rs` registers with the real geometry type; and
///   2. a `FunctionCall` whose callee is in [`crate::units::is_geometry_function`]
///      — `box(…)`/`half_space(…)` etc., which `expr.rs` types as a
///      `Type::dimensionless_scalar()` placeholder, NOT `Type::Geometry`.
///
/// Shape 2 is the one that actually occurs inside a geometry list literal;
/// omitting it is what made the previous `List<Geometry>` gate dead code.
fn is_geometry_operand(expr: &CompiledExpr) -> bool {
    expr.result_type == reify_core::Type::Geometry
        || matches!(
            &expr.kind,
            CompiledExprKind::FunctionCall { function, .. }
                if crate::units::is_geometry_function(function.name.as_str())
        )
}

/// Find the first two geometry operands (per [`is_geometry_operand`]) and
/// recurse on each with the env, defaulting to `InferredTraits::all()` if
/// either is missing.
fn first_two_geometry_args_in_env(
    args: &[CompiledExpr],
    env: &dyn LetBindingEnv,
) -> (InferredTraits, InferredTraits) {
    let mut iter = args.iter().filter(|a| is_geometry_operand(a));
    let a = iter
        .next()
        .map(|a| infer_traits_for_expr_in_env(a, env))
        .unwrap_or(InferredTraits::all());
    let b = iter
        .next()
        .map(|a| infer_traits_for_expr_in_env(a, env))
        .unwrap_or(InferredTraits::all());
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- task #5385: union_all over a single List<Geometry> argument ---

    /// Build a `CompiledExpr` for the geometry call `name()` in **the shape the
    /// expression compiler actually emits**: `expr.rs`'s `is_geometry_function`
    /// arm types every geometry builtin call as a `Type::dimensionless_scalar()`
    /// PLACEHOLDER, never `Type::Geometry`.
    ///
    /// Hand-building these with `result_type: Type::Geometry` (as this helper
    /// did before review esc-5385-4) makes the test pass against an input shape
    /// the compiler never produces, which is exactly how the dead
    /// `List<Geometry>` gate went unnoticed.
    fn geom_call(name: &str) -> CompiledExpr {
        assert!(
            crate::units::is_geometry_function(name),
            "geom_call({name}) must name a real geometry builtin, or this test \
             pins a shape the compiler never emits",
        );
        CompiledExpr {
            kind: CompiledExprKind::FunctionCall {
                function: reify_ir::ResolvedFunction {
                    name: name.to_string(),
                    qualified_name: name.to_string(),
                },
                args: vec![],
            },
            result_type: reify_core::Type::dimensionless_scalar(),
            content_hash: reify_core::ContentHash(0),
        }
    }

    /// `union_all` given ONE `List<Geometry>` argument must fold over the
    /// list's ELEMENTS, exactly as the multi-argument form folds over its args.
    ///
    /// Task #5385 made `union_all(<list>)` legal. Without this, the
    /// `result_type == Type::Geometry` filter in `fold_geometry_args_in_env`
    /// drops the single List-typed arg, the fold sees nothing, and the
    /// defensive `InferredTraits::all()` default silently claims `bounded`
    /// for a union containing an unbounded `half_space`.
    #[test]
    fn union_all_over_a_geometry_list_folds_over_its_elements() {
        // `List<Real>`, NOT `List<Geometry>` — `expr.rs`'s ListLiteral arm takes
        // the element type from the FIRST compiled element, and that element is
        // a geometry call carrying the `dimensionless_scalar` placeholder. This
        // is the shape real compilation produces (review esc-5385-4).
        let list_arg = CompiledExpr {
            kind: CompiledExprKind::ListLiteral(vec![geom_call("half_space"), geom_call("box")]),
            result_type: reify_core::Type::List(Box::new(
                reify_core::Type::dimensionless_scalar(),
            )),
            content_hash: reify_core::ContentHash(0),
        };

        let via_list = try_infer_traits_for_function_call("union_all", &[list_arg])
            .expect("union_all must be dispatched");
        let via_args =
            try_infer_traits_for_function_call("union_all", &[geom_call("half_space"), geom_call("box")])
                .expect("union_all must be dispatched");

        assert_eq!(
            via_list, via_args,
            "union_all over a List<Geometry> must infer exactly what the \
             equivalent multi-arg call infers",
        );
        assert!(
            !via_list.bounded,
            "a union containing half_space is NOT bounded; got {via_list:?}",
        );
    }

    /// GAP PIN (review esc-5385-6) — a geometry-list LET passed by NAME does
    /// NOT fold over its elements, so `union_all(holes)` at a `Bounded` slot is
    /// accepted even when an element is unbounded.
    ///
    /// This asserts the CURRENT, UNSOUND disposition on purpose: the KNOWN
    /// RESIDUAL on [`geometry_operand_traits_in_env`] describes the gap in
    /// prose, and prose alone is silently satisfied if the follow-up is dropped.
    /// Pinning the mechanism directly — a `ValueRef` typed `List<Geometry>`
    /// contributes ZERO operands — means the follow-up that threads per-element
    /// traits through `LetBindingEnv` MUST come here and flip this test rather
    /// than leave a stale claim behind.
    ///
    /// Both halves matter: the empty-operand assertion is the mechanism, and the
    /// `bounded` assertion is its user-visible consequence, contrasted against
    /// the syntactically-adjacent LITERAL form which does fold (pinned by
    /// `union_all_over_a_geometry_list_folds_over_its_elements` above).
    #[test]
    fn union_all_over_a_named_geometry_list_let_is_a_known_soundness_gap() {
        // `entity.rs` pass 1 registers a geometry-list let at exactly this type,
        // and `expr.rs` compiles a bare reference to it as a `ValueRef` — the
        // shape `union_all(holes)` really produces.
        let named_list = CompiledExpr {
            kind: CompiledExprKind::ValueRef(ValueCellId::new("S", "holes")),
            result_type: reify_core::Type::List(Box::new(reify_core::Type::Geometry)),
            content_hash: reify_core::ContentHash(0),
        };

        assert!(
            geometry_operand_traits_in_env(&named_list, &EmptyLetEnv).is_empty(),
            "MECHANISM: a named geometry-list arg contributes no operands today.              If this now yields per-element traits, the gap is CLOSED — delete              this test and the KNOWN RESIDUAL rustdoc, and re-point the              consequence assertion below.",
        );

        let via_name = try_infer_traits_for_function_call("union_all", &[named_list])
            .expect("union_all must be dispatched");
        assert!(
            via_name.bounded,
            "CONSEQUENCE: with no operands the fold takes its              `InferredTraits::all()` default, which claims `bounded`. This is              the gap, not the contract.",
        );

        // Contrast: the same geometry, written as a LITERAL, is correctly
        // unbounded. One syntactic step apart, two different verdicts — which is
        // exactly what makes the gap worth pinning.
        let via_literal = try_infer_traits_for_function_call(
            "union_all",
            &[CompiledExpr {
                kind: CompiledExprKind::ListLiteral(vec![
                    geom_call("half_space"),
                    geom_call("box"),
                ]),
                result_type: reify_core::Type::List(Box::new(
                    reify_core::Type::dimensionless_scalar(),
                )),
                content_hash: reify_core::ContentHash(0),
            }],
        )
        .expect("union_all must be dispatched");
        assert!(
            !via_literal.bounded,
            "control: the literal form must still fold over its elements — if              this regresses, the gap pin above is measuring nothing",
        );
    }

    // --- wedge inference (task-4158, step-7 RED) ---

    /// `infer_primitive(PrimitiveKind::Wedge)` must return `InferredTraits::all()` —
    /// dimension=Solid, bounded, connected, convex (PRD δ spec).
    ///
    /// Already implemented in step-4; this test pins the behaviour.
    #[test]
    fn infer_primitive_wedge_returns_all() {
        assert_eq!(
            infer_primitive(PrimitiveKind::Wedge),
            InferredTraits::all(),
            "wedge must have all traits (bounded, connected, convex)"
        );
    }

    /// `try_infer_traits_for_function_call("wedge", &[])` must return
    /// `Some(InferredTraits::all())`.
    ///
    /// RED until step-8 adds "wedge" to the name arm in
    /// `try_infer_traits_for_function_call_in_env`.
    #[test]
    fn try_infer_traits_for_function_call_wedge_returns_some_all() {
        let result = try_infer_traits_for_function_call("wedge", &[]);
        assert_eq!(
            result,
            Some(InferredTraits::all()),
            "try_infer_traits_for_function_call(\"wedge\", ..) must return Some(all())"
        );
    }

    /// `apply_transform` is dispatched as a `combine_transform` passthrough (same arm as
    /// `translate`/`rotate`/`scale`/`rotate_around`), so its inferred traits must equal
    /// what those combinators return for the same args.
    ///
    /// With no geometry-typed arg, `first_geometry_arg_in_env` returns the defensive default
    /// `InferredTraits::all()`, and `combine_transform(all()) == all()`, so both
    /// `apply_transform` and `translate` should return `Some(InferredTraits::all())`.
    ///
    /// This pins three invariants:
    /// 1. The name IS dispatched (returns `Some`, not `None` = unknown).
    /// 2. It falls into the `combine_transform` arm (same result as `translate`).
    /// 3. `combine_transform` is an all-preserving identity — consistent with task 4164 §DD.
    #[test]
    fn apply_transform_is_dispatched_as_combine_transform_passthrough() {
        let apply = try_infer_traits_for_function_call("apply_transform", &[]);
        let translate = try_infer_traits_for_function_call("translate", &[]);

        assert!(
            apply.is_some(),
            "apply_transform must be a dispatched name (Some), not unknown (None)"
        );
        assert_eq!(
            apply,
            Some(InferredTraits::all()),
            "apply_transform with no geometry arg must return Some(all()) \
             (combine_transform identity passthrough, defensive default)"
        );
        assert_eq!(
            apply, translate,
            "apply_transform dispatch result must equal translate dispatch result \
             (both are combine_transform passthroughs in the same match arm)"
        );
    }

    /// `offset_curve` (ι, task 4193) produces a fresh 1-D curve, so its inferred
    /// dimension must be `GeomDim::Curve` — NOT `Solid`. It must therefore be
    /// dispatched via a curve arm (`InferredTraits::curve()`), NOT the
    /// `combine_modify` arm whose `combine_modify()` hardcodes `GeomDim::Solid`.
    ///
    /// RED until step-10 adds a dedicated `"offset_curve" => Some(curve())` arm to
    /// `try_infer_traits_for_function_call_in_env`.
    #[test]
    fn try_infer_traits_for_function_call_offset_curve_returns_curve() {
        let result = try_infer_traits_for_function_call("offset_curve", &[]);
        assert_eq!(
            result,
            Some(InferredTraits::curve()),
            "offset_curve must infer Some(curve()) (a fresh 1-D curve producer)"
        );
        assert_eq!(
            result.map(|t| t.dimension),
            Some(GeomDim::Curve),
            "offset_curve's inferred dimension must be Curve, not Solid"
        );
    }
}
