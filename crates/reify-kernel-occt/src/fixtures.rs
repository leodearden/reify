//! The test-fixture shape constructors behind `OcctKernel`'s `*_for_test`
//! facades, over the [`ShapeStore`] API.

use reify_ir::{BRepKind, ExportError, GeometryError, GeometryHandleId};

use crate::ffi;
use crate::ffi::ffi::{StepGuardFault, StepGuardProbeResult};
use crate::shape_store::{ReprPolicy, ShapeStore};

/// Store a fixture shape under a stated kind. A `Fixed` policy always names
/// its kind, so the insert cannot fail.
fn insert_fixture(
    store: &mut ShapeStore,
    shape: cxx::UniquePtr<ffi::ffi::OcctShape>,
    kind: BRepKind,
) -> GeometryHandleId {
    store
        .insert(shape, ReprPolicy::Fixed(kind))
        .expect("a Fixed policy names its kind")
        .id
}

pub(crate) fn export_step_with_injected_fault(
    store: &ShapeStore,
    handle: GeometryHandleId,
    schema: &str,
    fault: StepGuardFault,
) -> Result<StepGuardProbeResult, ExportError> {
    let shape = store.get(handle)?;
    ffi::ffi::export_step_with_injected_fault_for_test(shape, schema, fault)
        .map_err(|e| ExportError::FormatError(e.to_string()))
}

pub(crate) fn step_guard_probe(
    store: &ShapeStore,
    handle: GeometryHandleId,
    schema: &str,
    fault: StepGuardFault,
) -> Result<StepGuardProbeResult, ExportError> {
    let shape = store.get(handle)?;
    ffi::ffi::step_guard_probe_for_test(shape, schema, fault)
        .map_err(|e| ExportError::FormatError(e.to_string()))
}

pub(crate) fn circle_face(store: &mut ShapeStore, radius: f64, z: f64) -> GeometryHandleId {
    let shape = ffi::ffi::make_circle_face(radius, z)
        .expect("make_circle_face should succeed in test fixture");
    insert_fixture(store, shape, BRepKind::Face)
}

pub(crate) fn circle_wire(store: &mut ShapeStore, radius: f64, z: f64) -> GeometryHandleId {
    let shape = ffi::ffi::make_circle_wire(radius, z)
        .expect("make_circle_wire should succeed in test fixture");
    insert_fixture(store, shape, BRepKind::Wire)
}

pub(crate) fn cylindrical_face(
    store: &mut ShapeStore,
    radius: f64,
    height: f64,
) -> GeometryHandleId {
    let shape = ffi::ffi::make_cylindrical_face(radius, height)
        .expect("make_cylindrical_face should succeed in test fixture");
    insert_fixture(store, shape, BRepKind::Face)
}

pub(crate) fn empty_compound(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_empty_compound_for_test()
        .expect("make_empty_compound_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Compound)
}

pub(crate) fn null_topology(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_null_shape_for_test();
    insert_fixture(store, shape, BRepKind::Solid)
}

pub(crate) fn rect_face(store: &mut ShapeStore, width: f64, height: f64) -> GeometryHandleId {
    let shape = ffi::ffi::make_rect_face(width, height, 0.0, 0.0, 0.0)
        .expect("make_rect_face should succeed in test fixture");
    insert_fixture(store, shape, BRepKind::Face)
}

pub(crate) fn rect_face_at(
    store: &mut ShapeStore,
    width: f64,
    height: f64,
    cx: f64,
    cy: f64,
    cz: f64,
) -> GeometryHandleId {
    let face = ffi::ffi::make_rect_face(width, height, 0.0, 0.0, 0.0)
        .expect("make_rect_face should succeed in test fixture");
    let rotated = ffi::ffi::rotate_shape(&face, 1.0, 0.0, 0.0, std::f64::consts::FRAC_PI_2)
        .expect("rotate_shape should succeed in test fixture");
    let translated = ffi::ffi::translate_shape(&rotated, cx, cy, cz)
        .expect("translate_shape should succeed in test fixture");
    insert_fixture(store, translated, BRepKind::Face)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn triangle_face_at(
    store: &mut ShapeStore,
    x1: f64,
    z1: f64,
    x2: f64,
    z2: f64,
    x3: f64,
    z3: f64,
    cy: f64,
) -> GeometryHandleId {
    let shape = ffi::ffi::make_triangle_face(x1, z1, x2, z2, x3, z3, cy)
        .expect("make_triangle_face should succeed in test fixture");
    insert_fixture(store, shape, BRepKind::Face)
}

pub(crate) fn nonmanifold_compound(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_nonmanifold_compound_for_test()
        .expect("make_nonmanifold_compound_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Compound)
}

pub(crate) fn malformed_solid(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_malformed_solid_for_test()
        .expect("make_malformed_solid_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Solid)
}

pub(crate) fn nonorientable_shell(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_nonorientable_shell_for_test()
        .expect("make_nonorientable_shell_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Shell)
}

pub(crate) fn closed_shell(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_closed_shell_for_test()
        .expect("make_closed_shell_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Shell)
}

pub(crate) fn closed_nonmanifold_shell(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_closed_nonmanifold_shell_for_test()
        .expect("make_closed_nonmanifold_shell_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Shell)
}

pub(crate) fn edge(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_edge_for_test().expect("make_edge_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Edge)
}

pub(crate) fn vertex(store: &mut ShapeStore) -> GeometryHandleId {
    let shape = ffi::ffi::make_vertex_for_test().expect("make_vertex_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Vertex)
}

pub(crate) fn vertex_at(store: &mut ShapeStore, x: f64, y: f64, z: f64) -> GeometryHandleId {
    let shape = ffi::ffi::make_vertex_at_for_test(x, y, z)
        .expect("make_vertex_at_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Vertex)
}

pub(crate) fn compsolid(store: &mut ShapeStore) -> GeometryHandleId {
    let shape =
        ffi::ffi::make_compsolid_for_test().expect("make_compsolid_for_test should succeed");
    insert_fixture(store, shape, BRepKind::Compound)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn placed(
    store: &mut ShapeStore,
    src_handle: GeometryHandleId,
    ax: f64,
    ay: f64,
    az: f64,
    angle_rad: f64,
    dx: f64,
    dy: f64,
    dz: f64,
) -> GeometryHandleId {
    let src = store
        .get(src_handle)
        .expect("store_placed_for_test: src_handle must be valid");
    let placed =
        ffi::ffi::apply_test_placement_for_test(src, ax, ay, az, angle_rad, dx, dy, dz)
            .expect("apply_test_placement_for_test should succeed");
    store.insert(placed, ReprPolicy::Inherit(src_handle))
        .expect("store_placed_for_test: src_handle's repr is recorded with its shape")
        .id
}

pub(crate) fn half_space(
    store: &mut ShapeStore,
    px: f64,
    py: f64,
    pz: f64,
    nx: f64,
    ny: f64,
    nz: f64,
) -> Result<GeometryHandleId, GeometryError> {
    let shape = ffi::ffi::make_half_space(px, py, pz, nx, ny, nz)
        .map_err(|e| GeometryError::OperationFailed(e.to_string()))?;
    Ok(store.insert(shape, ReprPolicy::Fixed(BRepKind::Solid))?.id)
}
