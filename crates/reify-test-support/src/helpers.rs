//! Shared test helpers.
//!
//! Helpers that need an evaluation engine are gated behind the
//! `eval-helpers` feature. The rest are un-gated: compiling source, filtering
//! and asserting on diagnostics, and inspecting compiled output.

/// Compute the axis-aligned bounding box of a tessellated [`reify_ir::Mesh`]
/// by scanning its flat `[x0,y0,z0,x1,y1,z1,...]` vertex buffer.
///
/// Shared replacement for the private `mesh_aabb` copies duplicated across
/// `reify-eval`'s e2e tests (task 4959; surfaced by task 3963 code review).
///
/// Uses `chunks_exact(3)` to walk the buffer, so if `mesh.vertices.len()` is
/// not a multiple of 3 the trailing partial vertex is silently ignored (see
/// `test_mesh_aabb_ignores_trailing_partial_vertex`).
///
/// # Panics
/// Panics if `mesh.vertices` is empty.
pub fn mesh_aabb(mesh: &reify_ir::Mesh) -> ([f32; 3], [f32; 3]) {
    assert!(!mesh.vertices.is_empty(), "mesh_aabb: vertex buffer is empty");
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in mesh.vertices.chunks_exact(3) {
        for axis in 0..3 {
            min[axis] = min[axis].min(v[axis]);
            max[axis] = max[axis].max(v[axis]);
        }
    }
    (min, max)
}

/// The SI magnitude of a resolved [`reify_ir::Value::Scalar`].
///
/// `what` is a caller-supplied label naming the cell under test; it is the
/// only fixture-specific context the panic carries, so each call site keeps
/// the diagnostic wording its own assertion needs. The `dimension` is
/// deliberately NOT validated — this projects the magnitude and nothing more.
/// A caller that needs a dimension check must assert it separately.
///
/// `#[track_caller]` keeps the panic's reported location at the test line
/// rather than inside this file; without it the promotion would be a
/// diagnostic regression against the inline matches it replaces, which
/// naturally report at the call site (task #6524).
///
/// # Panics
/// Panics if `value` is not a `Value::Scalar`; the message names both `what`
/// and the value actually observed. An unresolved `auto` surfaces here as
/// `Value::Undef`.
#[track_caller]
pub fn scalar_si(value: &reify_ir::Value, what: &str) -> f64 {
    match value {
        reify_ir::Value::Scalar { si_value, .. } => *si_value,
        other => panic!("{what}: expected a resolved Value::Scalar, got {other:?}"),
    }
}
