//! Always-on tests for the task-5202 edge-class selectors (`top_edges`,
//! `bottom_edges`, `vertical_edges`, `concave_edges`, `convex_edges`): the
//! mock-kernel tests of their resolver fns in
//! `reify_eval::selector_vocabulary_v2`. No OCCT runtime is needed; the
//! real-kernel counts live in `edge_class_selectors_e2e.rs`.
//!
//! Handle convention (as in
//! `harness_topology_selector/topology_filtered_selectors_mock.rs`): id 1 is the
//! parent solid, then the faces, then the edges.

use reify_eval::selector_vocabulary_v2::{edges_bounding_faces_by_normal, edges_by_convexity};
use reify_ir::value::EdgeConvexity;
use reify_ir::{GeometryHandleId, QueryError, Value};
use reify_test_support::MockGeometryKernel;

const PARENT: GeometryHandleId = GeometryHandleId(1);
const ONE_DEG: f64 = std::f64::consts::PI / 180.0;
const UP: [f64; 3] = [0.0, 0.0, 1.0];

fn normal_json(n: [f64; 3]) -> Value {
    Value::String(format!(r#"{{"x":{},"y":{},"z":{}}}"#, n[0], n[1], n[2]))
}

/// A mock solid whose faces carry `face_normals` (ids 2, 3, …) and whose edges
/// (ids following the faces) have the ancestor face indices in `edge_ancestors`.
fn solid_with_topology(
    face_normals: &[[f64; 3]],
    edge_ancestors: &[&[usize]],
) -> (MockGeometryKernel, Vec<GeometryHandleId>) {
    let faces: Vec<GeometryHandleId> =
        (0..face_normals.len()).map(|i| GeometryHandleId(2 + i as u64)).collect();
    let first_edge = 2 + face_normals.len() as u64;
    let edges: Vec<GeometryHandleId> =
        (0..edge_ancestors.len()).map(|i| GeometryHandleId(first_edge + i as u64)).collect();
    let mut kernel = MockGeometryKernel::new()
        .with_extracted_faces(PARENT, faces.clone())
        .with_extracted_edges(PARENT, edges.clone());
    for (face, normal) in faces.iter().zip(face_normals) {
        kernel = kernel.with_face_normal_result(*face, normal_json(*normal));
    }
    for (edge_index, ancestors) in edge_ancestors.iter().enumerate() {
        let list = ancestors.iter().map(|&f| Value::Int(f as i64)).collect();
        kernel = kernel.with_ancestor_faces_result(PARENT, edge_index, Value::List(list));
    }
    (kernel, edges)
}

/// Box faces, in this order: −X, +X, −Y, +Y, −Z, +Z.
const BOX_FACE_NORMALS: [[f64; 3]; 6] = [
    [-1.0, 0.0, 0.0],
    [1.0, 0.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, -1.0],
    [0.0, 0.0, 1.0],
];

/// The 12 box edges as their two ancestor face indices, interleaving top,
/// bottom and vertical edges so canonical order is observable.
const BOX_EDGE_ANCESTORS: [&[usize]; 12] = [
    &[0, 2],
    &[0, 5],
    &[0, 3],
    &[0, 4],
    &[1, 2],
    &[1, 5],
    &[1, 3],
    &[1, 4],
    &[2, 5],
    &[2, 4],
    &[3, 5],
    &[3, 4],
];

// ─────────────────────────────────────────────────────────────────────────────
// edges_bounding_faces_by_normal (top_edges / bottom_edges)
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn boundary_of_up_faces_on_a_box_is_the_four_top_edges_in_canonical_order() {
    let (mut kernel, edges) = solid_with_topology(&BOX_FACE_NORMALS, &BOX_EDGE_ANCESTORS);
    let got = edges_bounding_faces_by_normal(&mut kernel, PARENT, UP, ONE_DEG)
        .expect("resolution over a fully staged box must succeed");
    assert_eq!(got, vec![edges[1], edges[5], edges[8], edges[10]]);
}

#[test]
fn boundary_of_down_faces_on_a_box_is_the_four_bottom_edges() {
    let (mut kernel, edges) = solid_with_topology(&BOX_FACE_NORMALS, &BOX_EDGE_ANCESTORS);
    let got = edges_bounding_faces_by_normal(&mut kernel, PARENT, [0.0, 0.0, -1.0], ONE_DEG)
        .expect("resolution over a fully staged box must succeed");
    assert_eq!(got, vec![edges[3], edges[7], edges[9], edges[11]]);
}

#[test]
fn an_edge_between_two_up_faces_is_interior_to_the_region_and_excluded() {
    // Faces: two coplanar +Z faces A, B and a +X wall C.
    let normals = [UP, UP, [1.0, 0.0, 0.0]];
    let (mut kernel, edges) = solid_with_topology(&normals, &[&[0, 1], &[0, 2], &[1, 2]]);
    let got = edges_bounding_faces_by_normal(&mut kernel, PARENT, UP, ONE_DEG)
        .expect("resolution must succeed");
    assert_eq!(got, vec![edges[1], edges[2]], "the flat A|B edge must be excluded");
}

#[test]
fn a_free_edge_whose_single_ancestor_faces_up_is_included() {
    // A +Z face A beside a +X wall C; edge 0 bounds only A (a sheet's free
    // boundary), edge 1 bounds only C, edge 2 is the A|C crease.
    let normals = [UP, [1.0, 0.0, 0.0]];
    let (mut kernel, edges) = solid_with_topology(&normals, &[&[0], &[1], &[0, 1]]);
    let got = edges_bounding_faces_by_normal(&mut kernel, PARENT, UP, ONE_DEG)
        .expect("resolution must succeed");
    assert_eq!(got, vec![edges[0], edges[2]]);
}

#[test]
fn an_out_of_range_tolerance_names_the_selector_the_user_wrote() {
    let (mut kernel, _) = solid_with_topology(&BOX_FACE_NORMALS, &BOX_EDGE_ANCESTORS);
    for (dir, name) in [(UP, "top_edges"), ([0.0, 0.0, -1.0], "bottom_edges")] {
        let got = edges_bounding_faces_by_normal(&mut kernel, PARENT, dir, 4.0);
        assert!(
            matches!(&got, Err(QueryError::QueryFailed(msg)) if msg.starts_with(name)),
            "{name}: got {got:?}"
        );
    }
}

#[test]
fn an_extract_edges_error_propagates() {
    let (kernel, _) = solid_with_topology(&BOX_FACE_NORMALS, &[]);
    let mut kernel = kernel.with_extract_edges_error(PARENT, QueryError::InvalidHandle(PARENT));
    let got = edges_bounding_faces_by_normal(&mut kernel, PARENT, UP, ONE_DEG);
    assert!(
        matches!(got, Err(QueryError::InvalidHandle(h)) if h == PARENT),
        "the extract_edges error must propagate unchanged, got {got:?}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// edges_by_convexity (concave_edges / convex_edges)
//
// The sign test itself is pinned on real OCCT solids in
// `edge_class_selectors_e2e.rs`: mocking it would need point-keyed replies that
// pin the probe offset.
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn convexity_rejects_a_tolerance_outside_zero_to_pi() {
    let mut kernel = MockGeometryKernel::new().with_extracted_edges(PARENT, vec![]);
    for tol in [-0.1, 3.5, f64::NAN] {
        let got = edges_by_convexity(&mut kernel, PARENT, EdgeConvexity::Convex, tol);
        assert!(matches!(got, Err(QueryError::QueryFailed(_))), "tol {tol}: got {got:?}");
    }
}

#[test]
fn convexity_skips_an_edge_without_exactly_two_ancestors_before_probing_it() {
    // Only extraction and ancestor replies are staged, so any probe query
    // (BoundingBox, ClosestPointOnShape, FaceNormalAt, Contains) would fail.
    let normals = [UP, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let (mut kernel, _) = solid_with_topology(&normals, &[&[0], &[0, 1, 2]]);
    for class in [EdgeConvexity::Convex, EdgeConvexity::Concave] {
        let got = edges_by_convexity(&mut kernel, PARENT, class, ONE_DEG)
            .expect("edges without exactly two ancestor faces are skipped, not probed");
        assert!(got.is_empty(), "{class:?}: got {got:?}");
    }
}

#[test]
fn convexity_of_a_solid_without_edges_is_empty() {
    let (mut kernel, _) = solid_with_topology(&BOX_FACE_NORMALS, &[]);
    let got = edges_by_convexity(&mut kernel, PARENT, EdgeConvexity::Concave, ONE_DEG)
        .expect("an edgeless solid resolves");
    assert!(got.is_empty());
}

