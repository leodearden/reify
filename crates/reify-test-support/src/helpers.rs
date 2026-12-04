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

#[cfg(test)]
mod tests {
    use crate::panic_capture::panic_message_of;

    /// mesh_aabb: computes the correct (min, max) AABB over a known flat
    /// vertex buffer.
    #[test]
    fn test_mesh_aabb_known_bounds() {
        let mesh = reify_ir::Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, -1.0, -2.0, -3.0],
            indices: vec![],
            normals: None,
        };
        let (min, max) = super::mesh_aabb(&mesh);
        assert_eq!(min, [-1.0, -2.0, -3.0], "unexpected min; got {min:?}");
        assert_eq!(max, [1.0, 2.0, 3.0], "unexpected max; got {max:?}");
    }

    /// mesh_aabb: panics on a mesh with an empty vertex buffer.
    #[test]
    #[should_panic(expected = "vertex buffer is empty")]
    fn test_mesh_aabb_empty_vertices_panics() {
        let mesh = reify_ir::Mesh {
            vertices: vec![],
            indices: vec![],
            normals: None,
        };
        let _ = super::mesh_aabb(&mesh);
    }

    /// mesh_aabb: a vertex buffer whose length is not a multiple of 3 is
    /// tolerated by silently ignoring the trailing partial vertex, since the
    /// scan uses `chunks_exact(3)`. Pins down this documented tolerance so a
    /// future change to the scan strategy doesn't shift it unnoticed.
    #[test]
    fn test_mesh_aabb_ignores_trailing_partial_vertex() {
        let mesh = reify_ir::Mesh {
            // Trailing lone `99.0` is a malformed partial vertex; it must not
            // affect min/max (e.g. by leaking into axis 0 of a phantom vertex).
            vertices: vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 99.0],
            indices: vec![],
            normals: None,
        };
        let (min, max) = super::mesh_aabb(&mesh);
        assert_eq!(min, [0.0, 0.0, 0.0], "unexpected min; got {min:?}");
        assert_eq!(max, [1.0, 2.0, 3.0], "unexpected max; got {max:?}");
    }

    // ── scalar_si ─────────────────────────────────────────────────────────
    //
    // Task #6524. `scalar_si` projects the SI magnitude out of a
    // `Value::Scalar` and panics on anything else. The cases below pin its
    // three properties: the exact magnitude comes back, the panic is
    // diagnosable, and the dimension is deliberately not inspected.

    /// `scalar_si` returns the `si_value` field verbatim.
    ///
    /// `assert_eq!` on the f64 is deliberate: the helper only projects a
    /// field out and does no arithmetic, so there is no rounding to tolerate
    /// and an approximate comparison would weaken the pin.
    #[test]
    fn scalar_si_returns_si_magnitude_of_scalar() {
        let value = reify_ir::Value::Scalar {
            si_value: 0.007,
            dimension: reify_core::DimensionVector::LENGTH,
        };
        assert_eq!(
            super::scalar_si(&value, "gain"),
            0.007,
            "scalar_si must return si_value unchanged",
        );
    }

    /// A non-`Scalar` value panics with a message naming BOTH the caller's
    /// `what` label and the value that was actually there — the two facts
    /// that make the failure diagnosable without a rerun. Asserting both is
    /// why `panic_message_of` is used here instead of
    /// `#[should_panic(expected = ..)]`.
    #[test]
    fn scalar_si_panics_naming_label_and_observed_value() {
        let message = panic_message_of(|| {
            let _ = super::scalar_si(&reify_ir::Value::Undef, "E.__connector_0.gain");
        });
        assert!(message.contains("E.__connector_0.gain"), "{message}");
        assert!(message.contains("Undef"), "{message}");
    }

    /// The helper projects the magnitude and does NOT validate the dimension:
    /// a non-LENGTH `Scalar` returns its `si_value` just the same. A caller
    /// needing a dimension check must assert it separately.
    #[test]
    fn scalar_si_ignores_dimension() {
        let value = reify_ir::Value::Scalar {
            si_value: 2.5e6,
            dimension: reify_core::DimensionVector::PRESSURE,
        };
        assert_eq!(
            super::scalar_si(&value, "material.e1"),
            2.5e6,
            "dimension must not affect the projected magnitude",
        );
    }
}
