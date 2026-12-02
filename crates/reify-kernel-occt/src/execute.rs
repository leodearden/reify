//! `GeometryOp` execution over a [`ShapeStore`]: the per-op arms, the op→history
//! dispatcher, the constructive helpers the arms share (transform, draft,
//! shell), and the other constructive entry points (split, compound, n-ary fuse).
//!
//! Module DAG: `docs/prds/v0_6/occt-crate-internals.md` §3.

use reify_ir::{
    AttributeHistory, BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE, BRepKind, GeometryError,
    GeometryHandle, GeometryHandleId, GeometryOp, SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE,
};

use crate::ffi;
use crate::history;
use crate::op_args::{
    AXIS_MAG_SQ_MIN, extract_f64, extract_length_f64, validate_all_positive_finite,
    validate_extrude_distance, validate_loft_profile_count, validate_pipe_start_tangent,
    validate_positive_finite, validate_revolve_params,
};
use crate::shape_store::{ReprPolicy, ShapeStore, SubShapeKind};
use crate::sweep_pose::validate_sweep_pose;
use crate::types::Transform3;

/// What an `execute` arm yields: a new shape to store under its policy, or a
/// handle a delegate already stored.
enum ArmOutcome {
    New(cxx::UniquePtr<ffi::ffi::OcctShape>, ReprPolicy),
    Stored(GeometryHandle),
}

pub(crate) fn execute_split(
    store: &mut ShapeStore,
    op: &reify_ir::GeometryOp,
) -> Result<Vec<GeometryHandleId>, GeometryError> {
    let (target, plane_origin, plane_normal) = match op {
        reify_ir::GeometryOp::Split {
            target,
            plane_origin,
            plane_normal,
        } => (*target, *plane_origin, *plane_normal),
        other => {
            return Err(GeometryError::OperationFailed(format!(
                "execute_split called with non-Split op: {}",
                other.kind_name()
            )));
        }
    };
    let [ox, oy, oz] = plane_origin;
    let [nx, ny, nz] = plane_normal;
    // Collect UniquePtr<OcctShape> pieces in a scope that ends the
    // shared borrow of the store before we insert into it.
    let materialized: Vec<cxx::UniquePtr<ffi::ffi::OcctShape>> = {
        let shape = store.get(target)?;
        let vec = ffi::ffi::split_shape(shape, ox, oy, oz, nx, ny, nz)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        let len = ffi::ffi::shape_vec_len(&vec);
        let mut buf = Vec::with_capacity(len);
        for i in 0..len {
            let sub = ffi::ffi::shape_vec_at(&vec, i)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            buf.push(sub);
        }
        buf
    };
    let mut ids = Vec::with_capacity(materialized.len());
    for sub in materialized {
        let h = store.insert(sub, ReprPolicy::Fixed(BRepKind::Solid))?;
        ids.push(h.id);
    }
    Ok(ids)
}

pub(crate) fn make_compound(
    store: &mut ShapeStore,
    handles: &[GeometryHandleId],
) -> Result<GeometryHandle, GeometryError> {
    if handles.is_empty() {
        return Err(GeometryError::OperationFailed(
            "make_compound: handles slice must not be empty".into(),
        ));
    }
    // Build the OcctShapeVec while holding a shared borrow of the store.
    // shape_vec_push copies each TopoDS_Shape into the vec — the copy is a
    // thin handle increment. The vec itself is a fresh allocation separate
    // from the store, so there is no aliasing conflict.
    let compound_result = {
        let mut vec = ffi::ffi::new_shape_vec();
        for &id in handles {
            let shape = store.get(id)?;
            ffi::ffi::shape_vec_push(vec.pin_mut(), shape);
        }
        // All shapes pushed; the shared borrow of the store ends here.
        ffi::ffi::make_compound(&vec)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?
    };
    store
        .insert(compound_result, ReprPolicy::Fixed(BRepKind::Compound))
}

pub(crate) fn fuse_all(
    store: &mut ShapeStore,
    handles: &[GeometryHandleId],
) -> Result<GeometryHandle, GeometryError> {
    if handles.is_empty() {
        return Err(GeometryError::OperationFailed(
            "fuse_all: handles slice must not be empty".into(),
        ));
    }
    // Gather the argument shapes into a fresh OcctShapeVec while holding a
    // shared borrow of the store; the borrow ends before we insert.
    let fused = {
        let mut vec = ffi::ffi::new_shape_vec();
        for &id in handles {
            let shape = store.get(id)?;
            ffi::ffi::shape_vec_push(vec.pin_mut(), shape);
        }
        ffi::ffi::fuse_all(&vec).map_err(|e| GeometryError::OperationFailed(e.to_string()))?
    };
    // The single-element path is an identity passthrough of the sole
    // input shape (any kind), so it keeps that input's classification.
    let policy = match handles {
        [only] => ReprPolicy::Inherit(*only),
        _ => ReprPolicy::Classify,
    };
    store.insert(fused, policy)
}

/// Apply `t` to `source` and store the result under `source`'s repr.
pub(crate) fn store_transformed(
    store: &mut ShapeStore,
    source: GeometryHandleId,
    t: &Transform3,
) -> Result<GeometryHandle, GeometryError> {
    let shape = store.get(source)?;
    let props = ffi::ffi::Transform3Props::from(t);
    let new_shape = ffi::ffi::apply_transform_to_shape(shape, &props)
        .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
    store.insert(new_shape, ReprPolicy::Inherit(source))
}

pub(crate) fn draft_faces(
    store: &mut ShapeStore,
    target: GeometryHandleId,
    angle_rad: f64,
    plane: GeometryHandleId,
    faces: &[GeometryHandleId],
) -> Result<GeometryHandle, GeometryError> {
    if faces.is_empty() {
        return Err(GeometryError::OperationFailed(
            "draft_faces: face selection must be non-empty \
             (the all-faces path uses draft_shape / empty faces vec)"
                .into(),
        ));
    }
    let face_indices =
        store.indices_of(target, Some(faces), SubShapeKind::Face, "draft_faces")?;
    let shape = store.get(target)?;
    let plane_shape = store.get(plane)?;
    let result_shape =
        ffi::ffi::draft_faces_shape(shape, angle_rad, plane_shape, &face_indices)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
    store.insert(result_shape, ReprPolicy::Classify)
}

pub(crate) fn shell_solid_faces(
    store: &mut ShapeStore,
    target: GeometryHandleId,
    thickness: f64,
    faces: &[GeometryHandleId],
) -> Result<GeometryHandle, GeometryError> {
    if faces.is_empty() {
        return Err(GeometryError::OperationFailed(
            "shell_solid_faces: face selection must be non-empty \
             (the all-faces path uses shell_shape / numeric faces_to_remove)"
                .into(),
        ));
    }
    let face_indices = store.indices_of(
        target,
        Some(faces),
        SubShapeKind::Face,
        "shell_solid_faces",
    )?;
    let shape = store.get(target)?;
    let result_shape = ffi::ffi::shell_shape(shape, thickness, &face_indices)
        .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
    store.insert(result_shape, ReprPolicy::Classify)
}

pub(crate) fn execute(
    store: &mut ShapeStore,
    op: &GeometryOp,
) -> Result<GeometryHandle, GeometryError> {
    let outcome = match op {
        GeometryOp::Box {
            size_x,
            size_y,
            size_z,
        } => {
            let x = extract_length_f64(size_x, op, "size_x")?;
            let y = extract_length_f64(size_y, op, "size_y")?;
            let z = extract_length_f64(size_z, op, "size_z")?;
            validate_all_positive_finite(&[x, y, z], BOX_DIMENSIONS_MUST_BE_FINITE_POSITIVE)?;
            let built = ffi::ffi::make_box(x, y, z)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Cylinder { radius, height } => {
            let r = extract_length_f64(radius, op, "radius")?;
            let h = extract_length_f64(height, op, "height")?;
            validate_positive_finite(r, "cylinder radius")?;
            validate_positive_finite(h, "cylinder height")?;
            let built = ffi::ffi::make_cylinder(r, h)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Sphere { radius } => {
            let r = extract_length_f64(radius, op, "radius")?;
            validate_all_positive_finite(&[r], SPHERE_RADIUS_MUST_BE_FINITE_POSITIVE)?;
            let built = ffi::ffi::make_sphere(r)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Tube {
            outer_r,
            inner_r,
            height,
        } => {
            let outer = extract_length_f64(outer_r, op, "outer_r")?;
            let inner = extract_length_f64(inner_r, op, "inner_r")?;
            let h = extract_length_f64(height, op, "height")?;
            validate_positive_finite(outer, "tube outer radius")?;
            validate_positive_finite(inner, "tube inner radius")?;
            validate_positive_finite(h, "tube height")?;
            // Both values are already validated finite+positive above,
            // so `>=` is unambiguous here (no NaN possible).
            if inner >= outer {
                return Err(GeometryError::OperationFailed(
                    "tube inner radius must be strictly less than outer radius".into(),
                ));
            }
            // Compose: outer cylinder - inner cylinder via boolean_cut.
            // Reuses validated FFI primitives rather than adding a
            // bespoke C++ wrapper (mirrors ExtrudeSymmetric pattern).
            let outer_shape = ffi::ffi::make_cylinder(outer, h)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            let inner_shape = ffi::ffi::make_cylinder(inner, h)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            let built = ffi::ffi::boolean_cut(&outer_shape, &inner_shape)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Cone {
            bottom_radius,
            top_radius,
            height,
        } => {
            let bottom_r = extract_length_f64(bottom_radius, op, "bottom_radius")?;
            let top_r = extract_length_f64(top_radius, op, "top_radius")?;
            let h = extract_length_f64(height, op, "height")?;
            if !(bottom_r.is_finite() && bottom_r >= 0.0) {
                return Err(GeometryError::OperationFailed(
                    "cone bottom_radius must be finite and non-negative".into(),
                ));
            }
            if !(top_r.is_finite() && top_r >= 0.0) {
                return Err(GeometryError::OperationFailed(
                    "cone top_radius must be finite and non-negative".into(),
                ));
            }
            if bottom_r == 0.0 && top_r == 0.0 {
                return Err(GeometryError::OperationFailed(
                    "cone both radii are zero — degenerate line, at least one radius must be positive".into(),
                ));
            }
            validate_positive_finite(h, "cone height")?;
            let built = ffi::ffi::make_cone(bottom_r, top_r, h)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Wedge {
            width,
            depth,
            height,
            top_width,
        } => {
            let w = extract_length_f64(width, op, "width")?;
            let d = extract_length_f64(depth, op, "depth")?;
            let h = extract_length_f64(height, op, "height")?;
            let ltx = extract_length_f64(top_width, op, "top_width")?;
            validate_positive_finite(w, "wedge width")?;
            validate_positive_finite(d, "wedge depth")?;
            validate_positive_finite(h, "wedge height")?;
            if !(ltx.is_finite() && ltx >= 0.0) {
                return Err(GeometryError::OperationFailed(
                    "wedge top_width must be finite and non-negative".into(),
                ));
            }
            let built = ffi::ffi::make_wedge(w, d, h, ltx)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Torus {
            major_radius,
            minor_radius,
        } => {
            let major = extract_length_f64(major_radius, op, "major_radius")?;
            let minor = extract_length_f64(minor_radius, op, "minor_radius")?;
            validate_positive_finite(major, "torus major radius")?;
            validate_positive_finite(minor, "torus minor radius")?;
            // Both values are already validated finite+positive above,
            // so `>=` is unambiguous here (no NaN possible). A minor radius
            // at or beyond the major radius is a self-intersecting torus.
            if minor >= major {
                return Err(GeometryError::OperationFailed(
                    "torus minor radius must be strictly less than major radius".into(),
                ));
            }
            let built = ffi::ffi::make_torus(major, minor)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::HalfSpace {
            px,
            py,
            pz,
            nx,
            ny,
            nz,
        } => {
            let px = extract_length_f64(px, op, "px")?;
            let py = extract_length_f64(py, op, "py")?;
            let pz = extract_length_f64(pz, op, "pz")?;
            // not length-semantic: dimensionless unit-normal component, not a length.
            let nx = extract_f64(nx)?;
            // not length-semantic: dimensionless unit-normal component, not a length.
            let ny = extract_f64(ny)?;
            // not length-semantic: dimensionless unit-normal component, not a length.
            let nz = extract_f64(nz)?;
            // Validate that the normal is non-zero (gp_Dir requires it).
            let norm_sq = nx * nx + ny * ny + nz * nz;
            if !norm_sq.is_finite() || norm_sq == 0.0 {
                return Err(GeometryError::OperationFailed(
                    "half_space normal must be a non-zero finite vector".into(),
                ));
            }
            let built = ffi::ffi::make_half_space(px, py, pz, nx, ny, nz)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Fixed(BRepKind::Solid))
        }
        GeometryOp::Union { left, right } => {
            let l = store.get(*left)?;
            let r = store.get(*right)?;
            let fused = ffi::ffi::boolean_fuse(l, r)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(fused, ReprPolicy::Classify)
        }
        GeometryOp::Difference { left, right } => {
            let l = store.get(*left)?;
            let r = store.get(*right)?;
            let cut = ffi::ffi::boolean_cut(l, r)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(cut, ReprPolicy::Classify)
        }
        GeometryOp::Intersection { left, right } => {
            let l = store.get(*left)?;
            let r = store.get(*right)?;
            let common = ffi::ffi::boolean_common(l, r)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(common, ReprPolicy::Classify)
        }
        GeometryOp::Fillet {
            target,
            edges,
            radius,
        } => {
            let r = extract_length_f64(radius, op, "radius")?;
            // Empty `edges` = all edges (2-arg back-compat). Neither
            // primitive's history is surfaced through execute().
            let handle = if edges.is_empty() {
                history::fillet_with_history(store, *target, r)?.0
            } else {
                history::fillet_edges_with_history(store, *target, r, edges)?.0
            };
            ArmOutcome::Stored(handle)
        }
        GeometryOp::Chamfer {
            target,
            edges,
            distance,
        } => {
            let d = extract_length_f64(distance, op, "distance")?;
            // Empty `edges` = all edges (2-arg back-compat). Neither
            // primitive's history is surfaced through execute().
            let handle = if edges.is_empty() {
                history::chamfer_with_history(store, *target, d)?.0
            } else {
                history::chamfer_edges_with_history(store, *target, d, edges)?.0
            };
            ArmOutcome::Stored(handle)
        }
        GeometryOp::ChamferAsymmetric {
            target,
            edges,
            d1,
            d2,
        } => {
            let d1 = extract_length_f64(d1, op, "d1")?;
            let d2 = extract_length_f64(d2, op, "d2")?;
            // Asymmetric chamfer always routes to the per-edge primitive
            // (empty `edges` = all-edges, enumerated inside the kernel
            // wrapper). The history is captured for the persistent-naming
            // seam but not surfaced through execute().
            let (handle, _history) =
                history::chamfer_asymmetric_edges_with_history(store, *target, d1, d2, edges)?;
            ArmOutcome::Stored(handle)
        }
        GeometryOp::Translate { target, dx, dy, dz } => {
            let shape = store.get(*target)?;
            if !dx.is_finite() || !dy.is_finite() || !dz.is_finite() {
                return Err(GeometryError::OperationFailed(format!(
                    "translate components must be finite values: dx={dx}, dy={dy}, dz={dz}"
                )));
            }
            let built = ffi::ffi::translate_shape(shape, *dx, *dy, *dz)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::Rotate {
            target,
            axis,
            angle_rad,
        } => {
            let shape = store.get(*target)?;
            if !axis[0].is_finite()
                || !axis[1].is_finite()
                || !axis[2].is_finite()
                || !angle_rad.is_finite()
            {
                return Err(GeometryError::OperationFailed(format!(
                    "rotate parameters must be finite values: axis=[{}, {}, {}], angle_rad={}",
                    axis[0], axis[1], axis[2], angle_rad
                )));
            }
            let mag_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            if mag_sq < AXIS_MAG_SQ_MIN {
                return Err(GeometryError::OperationFailed(
                    "rotation axis must not be zero-length".into(),
                ));
            }
            let built = ffi::ffi::rotate_shape(shape, axis[0], axis[1], axis[2], *angle_rad)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::LinearPattern {
            target,
            direction,
            count,
            spacing,
        } => {
            let shape = store.get(*target)?;
            let sp = extract_length_f64(spacing, op, "spacing")?;
            if *count == 0 {
                return Err(GeometryError::OperationFailed(
                    "linear pattern count must be >= 1".into(),
                ));
            }
            let built = ffi::ffi::linear_pattern(
                shape,
                direction[0],
                direction[1],
                direction[2],
                *count as u32,
                sp,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::CircularPattern {
            target,
            axis_origin,
            axis_dir,
            count,
            angle,
        } => {
            let shape = store.get(*target)?;
            // not length-semantic: ANGLE, not LENGTH — PRD 3's surface, not this one.
            let total_angle = extract_f64(angle)?;
            if *count == 0 {
                return Err(GeometryError::OperationFailed(
                    "circular pattern count must be >= 1".into(),
                ));
            }
            let built = ffi::ffi::circular_pattern(
                shape,
                axis_origin[0],
                axis_origin[1],
                axis_origin[2],
                axis_dir[0],
                axis_dir[1],
                axis_dir[2],
                *count as u32,
                total_angle,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::Mirror {
            target,
            plane_origin,
            plane_normal,
        } => {
            let shape = store.get(*target)?;
            // Validate plane normal is non-zero
            let mag_sq = plane_normal[0] * plane_normal[0]
                + plane_normal[1] * plane_normal[1]
                + plane_normal[2] * plane_normal[2];
            if !plane_normal[0].is_finite()
                || !plane_normal[1].is_finite()
                || !plane_normal[2].is_finite()
            {
                return Err(GeometryError::OperationFailed(
                    "mirror plane normal must be a finite non-zero vector".into(),
                ));
            }
            if mag_sq < AXIS_MAG_SQ_MIN {
                return Err(GeometryError::OperationFailed(
                    "mirror plane normal must not be zero-length".into(),
                ));
            }
            let built = ffi::ffi::mirror_shape(
                shape,
                plane_origin[0],
                plane_origin[1],
                plane_origin[2],
                plane_normal[0],
                plane_normal[1],
                plane_normal[2],
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::Loft { profiles } => {
            validate_loft_profile_count(profiles.len())?;
            let mut vec = ffi::ffi::new_shape_vec();
            for &pid in profiles {
                let shape = store.get(pid)?;
                ffi::ffi::shape_vec_push(vec.pin_mut(), shape);
            }
            let built = ffi::ffi::loft_profiles(&vec)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::Draft {
            target,
            faces,
            angle,
            plane,
        } => {
            // not length-semantic: ANGLE, not LENGTH — PRD 3's surface, not this one.
            // The magnitude taken is SI RADIANS and crosses to the FFI
            // unconverted; this line is where the dimension tag is
            // discarded. Contract: `GeometryOp::Draft.angle` (INV-AD-4).
            let angle_rad = extract_f64(angle)?;
            if faces.is_empty() {
                // 3-arg / empty-selection back-compat: draft ALL draftable
                // faces (unchanged path). Shape stored after the match.
                let shape = store.get(*target)?;
                let plane_shape = store.get(*plane)?;
                let built = ffi::ffi::draft_shape(shape, angle_rad, plane_shape)
                    .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
                ArmOutcome::New(built, ReprPolicy::Classify)
            } else {
                // Curated per-face selection: draft only the chosen faces,
                // stored history-free by `draft_faces`.
                ArmOutcome::Stored(draft_faces(store, *target, angle_rad, *plane, faces)?)
            }
        }
        GeometryOp::Thicken { target, offset } => {
            let shape = store.get(*target)?;
            let off = extract_length_f64(offset, op, "offset")?;
            let built = ffi::ffi::thicken_shape(shape, off)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::OffsetCurve {
            target,
            distance,
            reference,
            direction,
        } => {
            let dist = extract_length_f64(distance, op, "distance")?;
            // Dispatch the three overloads on
            // (reference, direction): a reference surface (overload 2) wins
            // over a direction (overload 3); neither → planar offset
            // (overload 1).
            let result = {
                let shape = store.get(*target)?;
                match (reference, direction) {
                    (Some(ref_id), _) => {
                        let ref_shape = store.get(*ref_id)?;
                        ffi::ffi::make_offset_curve_on_surface(shape, dist, ref_shape)
                    }
                    (None, Some(dir)) => ffi::ffi::make_offset_curve_directional(
                        shape, dist, dir[0], dir[1], dir[2],
                    ),
                    (None, None) => ffi::ffi::make_offset_curve(shape, dist),
                }
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?
            };
            ArmOutcome::New(result, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::ZoneSlab { target, width } => {
            let shape = store.get(*target)?;
            let w = extract_length_f64(width, op, "width")?;
            let built = ffi::ffi::zone_slab_shape(shape, w)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::OffsetSolid { target, distance } => {
            let shape = store.get(*target)?;
            let d = extract_length_f64(distance, op, "distance")?;
            let built = ffi::ffi::offset_solid_shape(shape, d)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::OffsetSurface { target, distance } => {
            let shape = store.get(*target)?;
            let d = extract_length_f64(distance, op, "distance")?;
            let out = ffi::ffi::make_offset_surface(shape, d)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            // `BRepKind::Face` assumes a single-face input/result, true
            // for every current DSL surface producer. See
            // `make_offset_surface`'s header doc comment (occt_wrapper.h)
            // for the shell-input caveat this would need if that ever
            // changes.
            ArmOutcome::New(out, ReprPolicy::Fixed(BRepKind::Face))
        }
        GeometryOp::Shell {
            target,
            thickness,
            faces_to_remove,
            open_face_handles,
        } => {
            let th = extract_length_f64(thickness, op, "thickness")?;
            // Curated-handle path (shell_open): open_face_handles is
            // non-empty → delegate to shell_solid_faces, mirroring the
            // Draft execute arm's curated dispatch.
            if !open_face_handles.is_empty() {
                ArmOutcome::Stored(shell_solid_faces(store, *target, th, open_face_handles)?)
            } else {
                // Legacy numeric path: faces_to_remove 0-based indices → FFI.
                let shape = store.get(*target)?;
                let face_indices: Vec<u32> =
                    faces_to_remove.iter().map(|&i| i as u32).collect();
                let built = ffi::ffi::shell_shape(shape, th, &face_indices)
                    .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
                ArmOutcome::New(built, ReprPolicy::Classify)
            }
        }
        GeometryOp::Scale { target, factor } => {
            let shape = store.get(*target)?;
            if !factor.is_finite() || *factor == 0.0 {
                return Err(GeometryError::OperationFailed(format!(
                    "scale factor must be finite and non-zero, got {factor}"
                )));
            }
            let built = ffi::ffi::scale_shape(shape, *factor, 0.0, 0.0, 0.0)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::RotateAround {
            target,
            point,
            axis,
            angle_rad,
        } => {
            let shape = store.get(*target)?;
            if !point[0].is_finite()
                || !point[1].is_finite()
                || !point[2].is_finite()
                || !axis[0].is_finite()
                || !axis[1].is_finite()
                || !axis[2].is_finite()
                || !angle_rad.is_finite()
            {
                return Err(GeometryError::OperationFailed(format!(
                    "rotate_around parameters must be finite: point={:?}, axis={:?}, angle={}",
                    point, axis, angle_rad
                )));
            }
            let mag_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            if mag_sq < AXIS_MAG_SQ_MIN {
                return Err(GeometryError::OperationFailed(
                    "rotate_around axis must not be zero-length".into(),
                ));
            }
            let built = ffi::ffi::rotate_around_shape(
                shape, point[0], point[1], point[2], axis[0], axis[1], axis[2], *angle_rad,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::ApplyTransform {
            target,
            rotation,
            translation,
        } => {
            // Validate the 4 quaternion components and 3 translation
            // components are finite. Unit-quaternion enforcement lives in
            // the C++ helper `build_trsf` (called via FFI) — surfacing it
            // here would just duplicate the check; the kernel error path
            // already returns a "quaternion"-tagged message for |q|≠1.
            if !rotation[0].is_finite()
                || !rotation[1].is_finite()
                || !rotation[2].is_finite()
                || !rotation[3].is_finite()
                || !translation[0].is_finite()
                || !translation[1].is_finite()
                || !translation[2].is_finite()
            {
                return Err(GeometryError::OperationFailed(format!(
                    "apply_transform parameters must be finite: rotation={:?}, translation={:?}",
                    rotation, translation
                )));
            }
            let t = Transform3 {
                qw: rotation[0],
                qx: rotation[1],
                qy: rotation[2],
                qz: rotation[3],
                tx: translation[0],
                ty: translation[1],
                tz: translation[2],
            };
            ArmOutcome::Stored(store_transformed(store, *target, &t)?)
        }
        GeometryOp::AffineApply {
            target,
            linear,
            translation,
        } => {
            let shape = store.get(*target)?;
            let all_finite = linear.iter().all(|row| row.iter().all(|c| c.is_finite()))
                && translation.iter().all(|c| c.is_finite());
            if !all_finite {
                return Err(GeometryError::OperationFailed(format!(
                    "affine_apply parameters must be finite: linear={:?}, translation={:?}",
                    linear, translation
                )));
            }
            let built = ffi::ffi::gtransform_shape(
                shape,
                linear[0][0],
                linear[0][1],
                linear[0][2],
                linear[1][0],
                linear[1][1],
                linear[1][2],
                linear[2][0],
                linear[2][1],
                linear[2][2],
                translation[0],
                translation[1],
                translation[2],
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::ScaleNonUniform { target, sx, sy, sz } => {
            let shape = store.get(*target)?;
            if !sx.is_finite()
                || !sy.is_finite()
                || !sz.is_finite()
                || *sx == 0.0
                || *sy == 0.0
                || *sz == 0.0
            {
                return Err(GeometryError::OperationFailed(format!(
                    "scale factors must be finite and non-zero, got sx={sx}, sy={sy}, sz={sz}"
                )));
            }
            let built = ffi::ffi::gtransform_shape(
                shape, *sx, 0.0, 0.0, 0.0, *sy, 0.0, 0.0, 0.0, *sz, 0.0, 0.0, 0.0,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Inherit(*target))
        }
        GeometryOp::Extrude { profile, distance } => {
            let dist = extract_length_f64(distance, op, "distance")?;
            validate_extrude_distance(dist, "extrude")?;
            let profile_shape = store.get(*profile)?;
            let built = ffi::ffi::make_prism(profile_shape, 0.0, 0.0, dist)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::Revolve {
            profile,
            axis_origin,
            axis_dir,
            angle_rad,
        } => {
            validate_revolve_params(*axis_origin, *axis_dir, *angle_rad)?;
            let profile_shape = store.get(*profile)?;
            let built = ffi::ffi::make_revolve(
                profile_shape,
                axis_origin[0],
                axis_origin[1],
                axis_origin[2],
                axis_dir[0],
                axis_dir[1],
                axis_dir[2],
                *angle_rad,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::Sweep { profile, path } => {
            let profile_shape = store.get(*profile)?;
            let path_shape = store.get(*path)?;
            validate_sweep_pose(profile_shape, path_shape)?;
            let shape = ffi::ffi::make_pipe(profile_shape, path_shape)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Classify)
        }
        GeometryOp::Pipe { path, radius } => {
            let r = extract_length_f64(radius, op, "radius")?;
            validate_positive_finite(r, "pipe radius")?;
            let path_shape = store.get(*path)?;
            // Orient the circular profile onto the path's start frame: build
            // the circle at the wire's start point with its plane normal
            // aligned to the start-tangent, then sweep. This supports paths
            // with ANY finite start-tangent (not just +Z).
            let t = ffi::ffi::wire_start_tangent(path_shape)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            // Copy the tangent components before the by-value validate guard
            // consumes `t` (Point3 is not Copy).
            let (tx, ty, tz) = (t.x, t.y, t.z);
            validate_pipe_start_tangent(t)?;
            let p = ffi::ffi::wire_start_point(path_shape)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            let circle_shape =
                ffi::ffi::make_oriented_circle_face(r, p.x, p.y, p.z, tx, ty, tz)
                    .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            let built = ffi::ffi::make_pipe(&circle_shape, path_shape)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::ExtrudeSymmetric { profile, distance } => {
            let dist = extract_length_f64(distance, op, "distance")?;
            validate_extrude_distance(dist, "extrude_symmetric")?;
            // Compose: prism the profile by the full distance, then
            // translate by -distance/2 along the extrusion axis so the
            // resulting solid's centroid (in z) aligns with the
            // profile's centroid. This reuses the validated make_prism
            // + translate_shape FFI calls rather than adding a bespoke
            // C++ wrapper.
            let profile_shape = store.get(*profile)?;
            let prism = ffi::ffi::make_prism(profile_shape, 0.0, 0.0, dist)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            let built = ffi::ffi::translate_shape(&prism, 0.0, 0.0, -dist / 2.0)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::ExtrudeInfinite { profile, axis, both } => {
            let [dx, dy, dz] = *axis;
            // DEFENSE-IN-DEPTH: the eval producer already validates these; this
            // catches any direct-FFI or test-bypassed paths.
            if !(dx.is_finite() && dy.is_finite() && dz.is_finite()) {
                return Err(GeometryError::OperationFailed(format!(
                    "extrude_infinite axis components must be finite: [{dx}, {dy}, {dz}]"
                )));
            }
            let mag_sq = dx * dx + dy * dy + dz * dz;
            if mag_sq < AXIS_MAG_SQ_MIN {
                return Err(GeometryError::OperationFailed(format!(
                    "extrude_infinite axis has zero/degenerate magnitude \
                     (mag_sq={mag_sq}); axis must be non-zero"
                )));
            }
            let profile_shape = store.get(*profile)?;
            let built = ffi::ffi::make_prism_infinite(profile_shape, dx, dy, dz, *both)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        // No Rust-side argument validation, unlike the LoftGuided / Pipe /
        // ExtrudeInfinite neighbours: `make_pipe_shell` in
        // cpp/occt_wrapper.{h,cpp} owns all three contracts — the section
        // profile's, and the path's and guide's wire-ness — and raises a
        // ContractViolation naming the offending argument and type.
        GeometryOp::SweepGuided {
            profile,
            path,
            guide,
        } => {
            let profile_shape = store.get(*profile)?;
            let path_shape = store.get(*path)?;
            let guide_shape = store.get(*guide)?;
            let shape = ffi::ffi::make_pipe_shell(profile_shape, path_shape, guide_shape)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Classify)
        }
        GeometryOp::LoftGuided { profiles, guides } => {
            if profiles.len() < 2 {
                return Err(GeometryError::OperationFailed(
                    "loft_guided requires at least 2 profiles".into(),
                ));
            }
            if guides.is_empty() {
                return Err(GeometryError::OperationFailed(
                    "loft_guided requires at least 1 guide".into(),
                ));
            }
            let mut profile_vec = ffi::ffi::new_shape_vec();
            for &pid in profiles {
                let shape = store.get(pid)?;
                ffi::ffi::shape_vec_push(profile_vec.pin_mut(), shape);
            }
            let mut guide_vec = ffi::ffi::new_shape_vec();
            for &gid in guides {
                let shape = store.get(gid)?;
                ffi::ffi::shape_vec_push(guide_vec.pin_mut(), shape);
            }
            let shape = ffi::ffi::loft_guided_profiles(&profile_vec, &guide_vec)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Classify)
        }
        GeometryOp::LineSegment {
            x1,
            y1,
            z1,
            x2,
            y2,
            z2,
        } => {
            crate::floor_constants::line_segment_rust_guard(x2 - x1, y2 - y1, z2 - z1)
                .map_err(GeometryError::OperationFailed)?;
            let shape = ffi::ffi::make_line_wire(*x1, *y1, *z1, *x2, *y2, *z2)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::Arc {
            center,
            radius,
            start_angle,
            end_angle,
            axis,
        } => {
            validate_positive_finite(*radius, "arc radius")?;
            let mag_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            if mag_sq < AXIS_MAG_SQ_MIN {
                return Err(GeometryError::OperationFailed(
                    "arc axis must not be zero-length".into(),
                ));
            }
            let shape = ffi::ffi::make_arc_wire(
                center[0],
                center[1],
                center[2],
                *radius,
                *start_angle,
                *end_angle,
                axis[0],
                axis[1],
                axis[2],
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::Helix {
            radius,
            pitch,
            height,
        } => {
            validate_positive_finite(*radius, "helix radius")?;
            validate_positive_finite(*pitch, "helix pitch")?;
            validate_positive_finite(*height, "helix height")?;
            let shape = ffi::ffi::make_helix_wire(*radius, *pitch, *height)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::InterpCurve { points } => {
            if points.len() < 2 {
                return Err(GeometryError::OperationFailed(
                    "interp_curve requires at least 2 points".into(),
                ));
            }
            let coords: Vec<f64> = points.iter().flat_map(|p| p.iter().copied()).collect();
            let shape = ffi::ffi::make_interp_curve(&coords, points.len())
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::BezierCurve { control_points } => {
            if control_points.len() < 2 {
                return Err(GeometryError::OperationFailed(
                    "bezier_curve requires at least 2 control points".into(),
                ));
            }
            let coords: Vec<f64> = control_points
                .iter()
                .flat_map(|p| p.iter().copied())
                .collect();
            let shape = ffi::ffi::make_bezier_curve(&coords, control_points.len())
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::NurbsCurve {
            control_points,
            weights,
            knots,
            degree,
        } => {
            if control_points.len() < 2 {
                return Err(GeometryError::OperationFailed(
                    "nurbs_curve requires at least 2 control points".into(),
                ));
            }
            if *degree < 1 {
                return Err(GeometryError::OperationFailed(
                    "nurbs_curve degree must be >= 1".into(),
                ));
            }
            if weights.len() != control_points.len() {
                return Err(GeometryError::OperationFailed(
                    "nurbs_curve: weights count must equal control points count".into(),
                ));
            }
            if knots.is_empty() {
                return Err(GeometryError::OperationFailed(
                    "nurbs_curve: knots vector must not be empty".into(),
                ));
            }
            let expected_knots = control_points.len() + degree + 1;
            if knots.len() != expected_knots {
                return Err(GeometryError::OperationFailed(format!(
                    "nurbs_curve: expected {} knots (n_points + degree + 1), got {}",
                    expected_knots,
                    knots.len(),
                )));
            }
            let coords: Vec<f64> = control_points
                .iter()
                .flat_map(|p| p.iter().copied())
                .collect();
            let shape = ffi::ffi::make_nurbs_curve(
                &coords,
                control_points.len(),
                weights,
                knots,
                *degree as i32,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Wire))
        }
        GeometryOp::LinearPattern2D {
            target,
            direction1,
            count1,
            spacing1,
            direction2,
            count2,
            spacing2,
        } => {
            let shape = store.get(*target)?;
            let sp1 = extract_length_f64(spacing1, op, "spacing1")?;
            let sp2 = extract_length_f64(spacing2, op, "spacing2")?;
            // Validate direction vectors are finite (NaN/Inf would cause
            // undefined OCCT behavior).  Consistent with Mirror arm.
            if !direction1[0].is_finite()
                || !direction1[1].is_finite()
                || !direction1[2].is_finite()
            {
                return Err(GeometryError::OperationFailed(
                    "linear_pattern_2d direction1 must contain finite values".into(),
                ));
            }
            if !direction2[0].is_finite()
                || !direction2[1].is_finite()
                || !direction2[2].is_finite()
            {
                return Err(GeometryError::OperationFailed(
                    "linear_pattern_2d direction2 must contain finite values".into(),
                ));
            }
            if *count1 == 0 {
                return Err(GeometryError::OperationFailed(
                    "linear_pattern_2d count1 must be >= 1".into(),
                ));
            }
            if *count2 == 0 {
                return Err(GeometryError::OperationFailed(
                    "linear_pattern_2d count2 must be >= 1".into(),
                ));
            }
            let built = ffi::ffi::linear_pattern_2d(
                shape,
                direction1[0],
                direction1[1],
                direction1[2],
                *count1 as u32,
                sp1,
                direction2[0],
                direction2[1],
                direction2[2],
                *count2 as u32,
                sp2,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::ArbitraryPattern { target, transforms } => {
            let shape = store.get(*target)?;
            if transforms.is_empty() {
                return Err(GeometryError::OperationFailed(
                    "arbitrary_pattern requires at least one transform".into(),
                ));
            }
            // Stride-7 per-instance rigid transform: [qw,qx,qy,qz,tx,ty,tz].
            // An identity quaternion ([1,0,0,0]) reproduces the pre-4168
            // pure-translation behavior exactly (see `build_trsf` on the
            // C++ side).
            let flat_transforms: Vec<f64> = transforms
                .iter()
                .flat_map(|(rotation, translation)| {
                    [
                        rotation[0],
                        rotation[1],
                        rotation[2],
                        rotation[3],
                        translation[0],
                        translation[1],
                        translation[2],
                    ]
                })
                .collect();
            let num_transforms = transforms.len() as u32;
            let built = ffi::ffi::arbitrary_pattern(shape, &flat_transforms, num_transforms)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(built, ReprPolicy::Classify)
        }
        GeometryOp::RectangleProfile { width, height } => {
            let w = extract_length_f64(width, op, "width")?;
            let h = extract_length_f64(height, op, "height")?;
            validate_positive_finite(w, "rectangle_profile width")?;
            validate_positive_finite(h, "rectangle_profile height")?;
            let shape = ffi::ffi::make_rectangle_face(w, h, 0.0)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Face))
        }
        GeometryOp::CircleProfile { radius } => {
            let r = extract_length_f64(radius, op, "radius")?;
            validate_positive_finite(r, "circle_profile radius")?;
            let shape = ffi::ffi::make_circle_face(r, 0.0)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Face))
        }
        GeometryOp::PolygonProfile { points } => {
            if points.len() < 3 {
                return Err(GeometryError::OperationFailed(
                    "polygon_profile requires at least 3 vertices".into(),
                ));
            }
            // Flatten Vec<[f64; 2]> → Vec<f64> for the FFI (mirrors the InterpCurve arm).
            let coords: Vec<f64> = points.iter().flat_map(|p| p.iter().copied()).collect();
            let shape = ffi::ffi::make_polygon_face(&coords, points.len(), 0.0)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Face))
        }
        GeometryOp::EllipseProfile { semi_major, semi_minor } => {
            let a = extract_length_f64(semi_major, op, "semi_major")?;
            let b = extract_length_f64(semi_minor, op, "semi_minor")?;
            validate_positive_finite(a, "ellipse_profile semi_major")?;
            validate_positive_finite(b, "ellipse_profile semi_minor")?;
            let shape = ffi::ffi::make_ellipse_face(a, b, 0.0)
                .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Face))
        }
        GeometryOp::NurbsSurface {
            control_points,
            weights,
            u_knots,
            v_knots,
            u_degree,
            v_degree,
        } => {
            let n_u = control_points.len();
            if n_u < 2 {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: control_points grid must have at least 2 rows, got {n_u}",
                    crate::floor_constants::RUST_GUARD_MARKER
                )));
            }
            let n_v = control_points[0].len();
            if n_v < 2 {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: control_points grid must have at least 2 columns, got {n_v}",
                    crate::floor_constants::RUST_GUARD_MARKER
                )));
            }
            for (i, row) in control_points.iter().enumerate() {
                if row.len() != n_v {
                    return Err(GeometryError::OperationFailed(format!(
                        "{} nurbs_surface: control_points row {i} has {} columns, expected {n_v}",
                        crate::floor_constants::RUST_GUARD_MARKER,
                        row.len()
                    )));
                }
            }
            if weights.len() != n_u {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: weights has {} rows, expected {n_u}",
                    crate::floor_constants::RUST_GUARD_MARKER,
                    weights.len()
                )));
            }
            for (i, wrow) in weights.iter().enumerate() {
                if wrow.len() != n_v {
                    return Err(GeometryError::OperationFailed(format!(
                        "{} nurbs_surface: weights row {i} has {} columns, expected {n_v}",
                        crate::floor_constants::RUST_GUARD_MARKER,
                        wrow.len()
                    )));
                }
            }
            if *u_degree < 1 {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: u_degree must be >= 1, got {u_degree}",
                    crate::floor_constants::RUST_GUARD_MARKER
                )));
            }
            if *v_degree < 1 {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: v_degree must be >= 1, got {v_degree}",
                    crate::floor_constants::RUST_GUARD_MARKER
                )));
            }
            let expected_u_knots = n_u + u_degree + 1;
            if u_knots.len() != expected_u_knots {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: expected {expected_u_knots} u_knots \
                     (n_u={n_u} + u_degree={u_degree} + 1), got {}",
                    crate::floor_constants::RUST_GUARD_MARKER,
                    u_knots.len()
                )));
            }
            let expected_v_knots = n_v + v_degree + 1;
            if v_knots.len() != expected_v_knots {
                return Err(GeometryError::OperationFailed(format!(
                    "{} nurbs_surface: expected {expected_v_knots} v_knots \
                     (n_v={n_v} + v_degree={v_degree} + 1), got {}",
                    crate::floor_constants::RUST_GUARD_MARKER,
                    v_knots.len()
                )));
            }
            for (i, row) in control_points.iter().enumerate() {
                for (j, pt) in row.iter().enumerate() {
                    if !pt[0].is_finite() || !pt[1].is_finite() || !pt[2].is_finite() {
                        return Err(GeometryError::OperationFailed(format!(
                            "{} nurbs_surface: control_points[{i}][{j}] contains non-finite value",
                            crate::floor_constants::RUST_GUARD_MARKER
                        )));
                    }
                }
            }
            let pole_coords: Vec<f64> = control_points
                .iter()
                .flat_map(|row| row.iter().flat_map(|p| p.iter().copied()))
                .collect();
            let flat_weights: Vec<f64> = weights
                .iter()
                .flat_map(|row| row.iter().copied())
                .collect();
            let shape = ffi::ffi::make_nurbs_surface(
                &pole_coords,
                n_u,
                n_v,
                &flat_weights,
                u_knots,
                v_knots,
                *u_degree as i32,
                *v_degree as i32,
            )
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
            ArmOutcome::New(shape, ReprPolicy::Fixed(BRepKind::Face))
        }
        // Split is a multi-output topology selector; it cannot return a
        // single GeometryHandle. Callers must use execute_split() instead.
        GeometryOp::Split { .. } => {
            return Err(GeometryError::OperationFailed(
                "GeometryOp::Split is multi-output; use execute_split() instead of execute()"
                    .into(),
            ));
        }
        // Surface is a Mesh-repr terminal anchor fed by a Voxel→Mesh
        // conversion edge (PRD docs/prds/v0_3/voxel-to-mesh-surfacing.md
        // C-1); it must never reach OcctKernel::execute(). A permanent
        // defensive Err, not a todo!() — reaching this arm is a
        // dispatcher bug, not unfinished work.
        GeometryOp::Surface { .. } => {
            return Err(GeometryError::OperationFailed(
                "GeometryOp::Surface is a Mesh-repr terminal anchor fed by a Voxel→Mesh \
                 conversion edge; it must not reach OcctKernel::execute() — see PRD C-1"
                    .into(),
            ));
        }
    };
    match outcome {
        ArmOutcome::New(shape, policy) => store.insert(shape, policy),
        ArmOutcome::Stored(handle) => Ok(handle),
    }
}

pub(crate) fn execute_with_history(
    store: &mut ShapeStore,
    op: &GeometryOp,
) -> Result<(GeometryHandle, AttributeHistory), GeometryError> {
    match op {
        GeometryOp::Extrude { profile, distance } => {
            let d = extract_length_f64(distance, op, "distance")?;
            history::extrude_with_history(store, *profile, d)
                .map(|(h, recs)| (h, AttributeHistory::Extrude(recs)))
        }
        GeometryOp::Revolve {
            profile,
            axis_origin,
            axis_dir,
            angle_rad,
        } => history::revolve_with_history(store, *profile, *axis_origin, *axis_dir, *angle_rad)
            .map(|(h, recs)| (h, AttributeHistory::Revolve(recs))),
        GeometryOp::Sweep { profile, path } => history::sweep_with_history(store, *profile, *path)
            .map(|(h, recs)| (h, AttributeHistory::Sweep(recs))),
        GeometryOp::Loft { profiles } => history::loft_with_history(store, profiles)
            .map(|(h, recs)| (h, AttributeHistory::Loft(recs))),
        GeometryOp::Union { left, right } => {
            history::boolean_fuse_with_history(store, *left, *right)
                .map(|(h, recs)| (h, AttributeHistory::Boolean(recs)))
        }
        GeometryOp::Difference { left, right } => {
            history::boolean_cut_with_history(store, *left, *right)
                .map(|(h, recs)| (h, AttributeHistory::Boolean(recs)))
        }
        GeometryOp::Intersection { left, right } => {
            history::boolean_common_with_history(store, *left, *right)
                .map(|(h, recs)| (h, AttributeHistory::Boolean(recs)))
        }
        GeometryOp::Fillet {
            target,
            edges,
            radius,
        } => {
            let r = extract_length_f64(radius, op, "radius")?;
            let lowered = if edges.is_empty() {
                history::fillet_with_history(store, *target, r)
            } else {
                history::fillet_edges_with_history(store, *target, r, edges)
            };
            lowered.map(|(h, recs)| (h, AttributeHistory::LocalFeature(recs)))
        }
        GeometryOp::Chamfer {
            target,
            edges,
            distance,
        } => {
            let d = extract_length_f64(distance, op, "distance")?;
            let lowered = if edges.is_empty() {
                history::chamfer_with_history(store, *target, d)
            } else {
                history::chamfer_edges_with_history(store, *target, d, edges)
            };
            lowered.map(|(h, recs)| (h, AttributeHistory::LocalFeature(recs)))
        }
        GeometryOp::ChamferAsymmetric {
            target,
            edges,
            d1,
            d2,
        } => {
            let d1 = extract_length_f64(d1, op, "d1")?;
            let d2 = extract_length_f64(d2, op, "d2")?;
            history::chamfer_asymmetric_edges_with_history(store, *target, d1, d2, edges)
                .map(|(h, recs)| (h, AttributeHistory::LocalFeature(recs)))
        }
        _ => execute(store, op).map(|h| (h, AttributeHistory::None)),
    }
}
