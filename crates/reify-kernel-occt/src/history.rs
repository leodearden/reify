//! The `*_with_history` primitives, each building one shape plus its
//! attribute-history records over a [`ShapeStore`].
//!
//! Module DAG: `docs/prds/v0_6/occt-crate-internals.md` §3.

use reify_ir::{
    BRepKind, BooleanOpHistoryRecords, GeometryError, GeometryHandle, GeometryHandleId,
    LocalFeatureOpHistoryRecords, LoftOpHistoryRecords, SweepOpHistoryRecords,
};

use crate::ffi;
use crate::history_decode::{
    decode_boolean_history, decode_local_feature_history, decode_loft_history, decode_sweep_history,
};
use crate::op_args::{
    validate_extrude_distance, validate_loft_profile_count, validate_positive_finite,
    validate_revolve_params,
};
use crate::shape_store::{ReprPolicy, ShapeStore, SubShapeKind};
use crate::sweep_pose::validate_sweep_pose;

pub(crate) fn boolean_fuse_with_history(
    store: &mut ShapeStore,
    left: GeometryHandleId,
    right: GeometryHandleId,
) -> Result<(GeometryHandle, BooleanOpHistoryRecords), GeometryError> {
    // Run the FFI call inside a scope that drops the shared borrow of the
    // store before we insert into it.
    let (result_shape, records) = {
        let l = store.get(left)?;
        let r = store.get(right)?;
        let history = ffi::ffi::boolean_fuse_with_history(l, r)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_boolean_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

pub(crate) fn boolean_cut_with_history(
    store: &mut ShapeStore,
    left: GeometryHandleId,
    right: GeometryHandleId,
) -> Result<(GeometryHandle, BooleanOpHistoryRecords), GeometryError> {
    let (result_shape, records) = {
        let l = store.get(left)?;
        let r = store.get(right)?;
        let history = ffi::ffi::boolean_cut_with_history(l, r)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_boolean_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

pub(crate) fn boolean_common_with_history(
    store: &mut ShapeStore,
    left: GeometryHandleId,
    right: GeometryHandleId,
) -> Result<(GeometryHandle, BooleanOpHistoryRecords), GeometryError> {
    let (result_shape, records) = {
        let l = store.get(left)?;
        let r = store.get(right)?;
        let history = ffi::ffi::boolean_common_with_history(l, r)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_boolean_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

/// Shared body for `fillet_with_history` and `chamfer_with_history`.
///
/// Looks up `shape_id`, calls `build` to run the OCCT algorithm and obtain a
/// `LocalFeatureOpHistory`, decodes all six record buffers, then registers the
/// result shape under its classified `BRepKind`.  Error mapping (cxx exceptions →
/// `GeometryError::OperationFailed`) is handled here so public callers stay
/// concise.
///
/// `build` receives `&OcctShape` (borrowed from `store`).  The closure must
/// return the raw `Result` from the cxx bridge so that the error type's
/// `Display` impl can be used to produce a descriptive `OperationFailed`
/// message.  Because the `UniquePtr<LocalFeatureOpHistory>` returned by
/// `build` does not borrow from the `OcctShape`, the shared borrow of the
/// store ends as soon as `build` returns, allowing the subsequent insert
/// to take it mutably.
fn run_local_feature_with_history<F, E>(
    store: &mut ShapeStore,
    shape_id: GeometryHandleId,
    build: F,
) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError>
where
    F: FnOnce(
        &ffi::ffi::OcctShape,
    ) -> Result<cxx::UniquePtr<ffi::ffi::LocalFeatureOpHistory>, E>,
    E: std::fmt::Display,
{
    // DEFENSE-IN-DEPTH (task 2821 / esc-2655-26 #4): `BRepFilletAPI_MakeFillet`
    // and `BRepFilletAPI_MakeChamfer` iterate parent edges of ONE solid; a
    // Face / Edge / Wire / Shell / Compound input would either fail inside
    // OCCT or fillet a multi-body aggregate. The result is Classify-stamped.
    //
    // REACH: every fillet/chamfer entry point — `execute`'s all-edges and
    // curated arms and each `*_with_history` variant — runs through this one
    // guard. A disjoint `union(a, b)` classifies as `BRepKind::Compound`, and
    // a transform inherits its input's repr (`ReprPolicy::Inherit`), so
    // `fillet(translate(union(a, b)))` is rejected like `fillet(union(a, b))`.
    // Pinned by `repr_policy_table.rs`'s D5 block and
    // `occt_repr_policy_fixtures_e2e.rs`.
    match store.repr_of(shape_id)? {
        BRepKind::Solid => {}
        other => {
            return Err(GeometryError::OperationFailed(format!(
                "local-feature operation requires a BRepKind::Solid input shape, got {other:?}"
            )));
        }
    }
    let (result_shape, records) = {
        let shape = store.get(shape_id)?;
        let history =
            build(shape).map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_local_feature_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

pub(crate) fn fillet_with_history(
    store: &mut ShapeStore,
    shape_id: GeometryHandleId,
    radius: f64,
) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError> {
    validate_positive_finite(radius, "fillet radius")?;
    run_local_feature_with_history(store, shape_id, |shape| {
        ffi::ffi::make_fillet_with_history(shape, radius)
    })
}

pub(crate) fn fillet_edges_with_history(
    store: &mut ShapeStore,
    shape_id: GeometryHandleId,
    radius: f64,
    edges: &[GeometryHandleId],
) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError> {
    validate_positive_finite(radius, "fillet radius")?;
    if edges.is_empty() {
        return Err(GeometryError::OperationFailed(
            "fillet_edges_with_history: edge selection must be non-empty \
             (the all-edges path is fillet_with_history)"
                .into(),
        ));
    }
    let edge_indices = store.indices_of(
        shape_id,
        Some(edges),
        SubShapeKind::Edge,
        "fillet_edges_with_history",
    )?;
    run_local_feature_with_history(store, shape_id, |shape| {
        ffi::ffi::make_fillet_edges_with_history(shape, radius, &edge_indices)
    })
}

pub(crate) fn chamfer_with_history(
    store: &mut ShapeStore,
    shape_id: GeometryHandleId,
    distance: f64,
) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError> {
    validate_positive_finite(distance, "chamfer distance")?;
    run_local_feature_with_history(store, shape_id, |shape| {
        ffi::ffi::make_chamfer_with_history(shape, distance)
    })
}

pub(crate) fn chamfer_edges_with_history(
    store: &mut ShapeStore,
    shape_id: GeometryHandleId,
    distance: f64,
    edges: &[GeometryHandleId],
) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError> {
    validate_positive_finite(distance, "chamfer distance")?;
    if edges.is_empty() {
        return Err(GeometryError::OperationFailed(
            "chamfer_edges_with_history: edge selection must be non-empty \
             (the all-edges path is chamfer_with_history)"
                .into(),
        ));
    }
    let edge_indices = store.indices_of(
        shape_id,
        Some(edges),
        SubShapeKind::Edge,
        "chamfer_edges_with_history",
    )?;
    run_local_feature_with_history(store, shape_id, |shape| {
        ffi::ffi::make_chamfer_edges_with_history(shape, distance, &edge_indices)
    })
}

pub(crate) fn chamfer_asymmetric_edges_with_history(
    store: &mut ShapeStore,
    shape_id: GeometryHandleId,
    d1: f64,
    d2: f64,
    edges: &[GeometryHandleId],
) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError> {
    validate_positive_finite(d1, "chamfer d1")?;
    validate_positive_finite(d2, "chamfer d2")?;
    // Empty selection = all edges, enumerated so the back-compat holds
    // without a dedicated all-edges FFI.
    let selection = (!edges.is_empty()).then_some(edges);
    let edge_indices = store.indices_of(
        shape_id,
        selection,
        SubShapeKind::Edge,
        "chamfer_asymmetric_edges_with_history",
    )?;
    run_local_feature_with_history(store, shape_id, |shape| {
        ffi::ffi::make_chamfer_asymmetric_edges_with_history(shape, d1, d2, &edge_indices)
    })
}

pub(crate) fn extrude_with_history(
    store: &mut ShapeStore,
    profile_id: GeometryHandleId,
    distance: f64,
) -> Result<(GeometryHandle, SweepOpHistoryRecords), GeometryError> {
    validate_extrude_distance(distance, "extrude")?;
    let (result_shape, records) = {
        let profile_shape = store.get(profile_id)?;
        let history = ffi::ffi::make_prism_with_history(profile_shape, 0.0, 0.0, distance)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_sweep_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

pub(crate) fn revolve_with_history(
    store: &mut ShapeStore,
    profile_id: GeometryHandleId,
    axis_origin: [f64; 3],
    axis_dir: [f64; 3],
    angle_rad: f64,
) -> Result<(GeometryHandle, SweepOpHistoryRecords), GeometryError> {
    validate_revolve_params(axis_origin, axis_dir, angle_rad)?;
    let (result_shape, records) = {
        let profile_shape = store.get(profile_id)?;
        let history = ffi::ffi::make_revolve_with_history(
            profile_shape,
            axis_origin[0],
            axis_origin[1],
            axis_origin[2],
            axis_dir[0],
            axis_dir[1],
            axis_dir[2],
            angle_rad,
        )
        .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_sweep_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

pub(crate) fn sweep_with_history(
    store: &mut ShapeStore,
    profile_id: GeometryHandleId,
    path_id: GeometryHandleId,
) -> Result<(GeometryHandle, SweepOpHistoryRecords), GeometryError> {
    let (result_shape, records) = {
        let profile_shape = store.get(profile_id)?;
        let path_shape = store.get(path_id)?;
        validate_sweep_pose(profile_shape, path_shape)?;
        let history = ffi::ffi::make_pipe_with_history(profile_shape, path_shape)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_sweep_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}

pub(crate) fn loft_with_history(
    store: &mut ShapeStore,
    profile_ids: &[GeometryHandleId],
) -> Result<(GeometryHandle, LoftOpHistoryRecords), GeometryError> {
    validate_loft_profile_count(profile_ids.len())?;
    let (result_shape, records) = {
        // Build an OcctShapeVec from the profile handles. Reuses the
        // same `new_shape_vec` / `shape_vec_push` builder pattern as
        // the non-history `loft_profiles` arm of `execute`.
        let mut vec = ffi::ffi::new_shape_vec();
        for &pid in profile_ids {
            let shape = store.get(pid)?;
            ffi::ffi::shape_vec_push(vec.pin_mut(), shape);
        }
        // is_solid hard-coded to `true` to match `GeometryOp::Loft`'s
        // contract; the FFI exposes the flag for forward-compatibility.
        let history = ffi::ffi::make_loft_with_history(&vec, true)
            .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
        decode_loft_history(history)
    };
    let handle = store.insert(result_shape, ReprPolicy::Classify)?;
    Ok((handle, records))
}
