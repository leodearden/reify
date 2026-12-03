//! Real-kernel counts for the task-5202 edge-class selector leaves, resolved
//! through the public `topology_selectors::resolve` on OCCT-built solids.
//! The mock-kernel tests of the same resolvers live in
//! `edge_class_selectors.rs`.
//!
//! Every test skips at runtime when `reify_kernel_occt::OCCT_AVAILABLE` is
//! false (the `has_occt` cfg is invisible outside reify-kernel-occt).

use reify_core::identity::RealizationNodeId;
use reify_core::ty::SelectorKind;
use reify_eval::topology_selectors;
use reify_ir::value::{EdgeConvexity, GeometryHandleRef, LeafQuery, SelectorValue};
use reify_ir::{GeometryHandleId, GeometryOp, GeometryQuery, Value};
use reify_kernel_occt::{OCCT_AVAILABLE, OcctKernelHandle};

const ONE_DEG: f64 = std::f64::consts::PI / 180.0;
const MM: f64 = 1e-3;
/// Slack for comparing an edge's bounding box against a nominal coordinate:
/// OCCT pads a box by the shape tolerance (~1e-7 m).
const BBOX_SLACK_M: f64 = 1e-6;

fn skip_without_occt(test: &str) -> bool {
    if !OCCT_AVAILABLE {
        eprintln!("skipping {test}: OCCT not available");
    }
    !OCCT_AVAILABLE
}

fn make(kernel: &OcctKernelHandle, op: GeometryOp) -> GeometryHandleId {
    kernel.execute(&op).unwrap_or_else(|e| panic!("{op:?} must build: {e:?}")).id
}

fn box_op(x_mm: f64, y_mm: f64, z_mm: f64) -> GeometryOp {
    GeometryOp::Box {
        size_x: Value::Real(x_mm * MM),
        size_y: Value::Real(y_mm * MM),
        size_z: Value::Real(z_mm * MM),
    }
}

/// Origin-centred 50×30×10 mm box: z spans −5…+5 mm.
fn plain_box(kernel: &OcctKernelHandle) -> GeometryHandleId {
    make(kernel, box_op(50.0, 30.0, 10.0))
}

/// Open-top tray: a 100×60×30 mm box (z −15…+15 mm) minus a 90×50×30 mm box
/// raised 5 mm (z −10…+20 mm), leaving 5 mm walls and floor. Rim at z = +15 mm,
/// floor at z = −10 mm.
fn tray(kernel: &OcctKernelHandle) -> GeometryHandleId {
    let outer = make(kernel, box_op(100.0, 60.0, 30.0));
    let blank = make(kernel, box_op(90.0, 50.0, 30.0));
    let cut = make(kernel, GeometryOp::Translate { target: blank, dx: 0.0, dy: 0.0, dz: 5.0 * MM });
    make(kernel, GeometryOp::Difference { left: outer, right: cut })
}

fn resolve_edges(
    kernel: &mut OcctKernelHandle,
    parent: GeometryHandleId,
    query: LeafQuery,
) -> Vec<GeometryHandleId> {
    let target = GeometryHandleRef {
        realization_ref: RealizationNodeId::new("solid", 0),
        upstream_values_hash: [0u8; 32],
        kernel_handle: Some(parent),
    };
    let sv = SelectorValue::leaf(SelectorKind::Edge, target, query).expect("Edge leaf");
    let mut diags = Vec::new();
    topology_selectors::resolve(&sv, kernel, &mut diags).expect("resolve must succeed")
}

/// `[xmin, ymin, zmin, xmax, ymax, zmax]` of `handle`, in metres.
fn bbox(kernel: &OcctKernelHandle, handle: GeometryHandleId) -> [f64; 6] {
    let value = kernel.query(&GeometryQuery::BoundingBox(handle)).expect("BoundingBox");
    let Value::String(json) = value else {
        panic!("BoundingBox must be a JSON string, got {value:?}");
    };
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("BoundingBox JSON");
    ["xmin", "ymin", "zmin", "xmax", "ymax", "zmax"]
        .map(|k| parsed[k].as_f64().unwrap_or_else(|| panic!("BoundingBox lacks {k}: {json}")))
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= BBOX_SLACK_M
}

/// True iff the edge lies flat at height `z_mm`.
fn flat_at(b: [f64; 6], z_mm: f64) -> bool {
    near(b[2], z_mm * MM) && near(b[5], z_mm * MM)
}

fn count_flat_at(kernel: &OcctKernelHandle, edges: &[GeometryHandleId], z_mm: f64) -> usize {
    edges.iter().filter(|&&e| flat_at(bbox(kernel, e), z_mm)).count()
}

// ─────────────────────────────────────────────────────────────────────────────
// BoundaryOfFacesByNormal (top_edges / bottom_edges)
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn boundary_of_up_and_down_faces_on_a_box_is_its_top_and_bottom_rings() {
    if skip_without_occt("boundary_of_up_and_down_faces_on_a_box_is_its_top_and_bottom_rings") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let b = plain_box(&kernel);

    let top = resolve_edges(
        &mut kernel,
        b,
        LeafQuery::BoundaryOfFacesByNormal { dir: [0.0, 0.0, 1.0], tol_rad: ONE_DEG },
    );
    assert_eq!(top.len(), 4, "a box has 4 edges round its +Z face");
    assert_eq!(count_flat_at(&kernel, &top, 5.0), 4, "every top edge lies at z = +5 mm");

    let bottom = resolve_edges(
        &mut kernel,
        b,
        LeafQuery::BoundaryOfFacesByNormal { dir: [0.0, 0.0, -1.0], tol_rad: ONE_DEG },
    );
    assert_eq!(bottom.len(), 4, "a box has 4 edges round its −Z face");
    assert_eq!(count_flat_at(&kernel, &bottom, -5.0), 4, "every bottom edge lies at z = −5 mm");
}

#[test]
fn boundary_of_up_faces_on_a_tray_is_both_rim_loops_and_the_floor_ring() {
    if skip_without_occt("boundary_of_up_faces_on_a_tray_is_both_rim_loops_and_the_floor_ring") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let t = tray(&kernel);

    let up = resolve_edges(
        &mut kernel,
        t,
        LeafQuery::BoundaryOfFacesByNormal { dir: [0.0, 0.0, 1.0], tol_rad: ONE_DEG },
    );
    assert_eq!(up.len(), 12, "rim ring (outer + inner loop) and pocket floor: 8 + 4 edges");
    assert_eq!(count_flat_at(&kernel, &up, 15.0), 8, "outer and inner rim loops at z = +15 mm");
    assert_eq!(count_flat_at(&kernel, &up, -10.0), 4, "the pocket floor ring at z = −10 mm");
}

// ─────────────────────────────────────────────────────────────────────────────
// ByConvexity (convex_edges / concave_edges)
// ─────────────────────────────────────────────────────────────────────────────

fn by_convexity(convexity: EdgeConvexity) -> LeafQuery {
    LeafQuery::ByConvexity { convexity, tol_rad: ONE_DEG }
}

#[test]
fn every_box_edge_is_convex() {
    if skip_without_occt("every_box_edge_is_convex") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let b = plain_box(&kernel);
    assert_eq!(resolve_edges(&mut kernel, b, by_convexity(EdgeConvexity::Convex)).len(), 12);
    assert!(resolve_edges(&mut kernel, b, by_convexity(EdgeConvexity::Concave)).is_empty());
}

/// The tray's rim face is a ring whose centroid floats over the pocket, the
/// case a face-centroid sign test misreads: its inner rim edges must be convex.
#[test]
fn tray_pocket_edges_are_concave_and_its_inner_rim_is_convex() {
    if skip_without_occt("tray_pocket_edges_are_concave_and_its_inner_rim_is_convex") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let t = tray(&kernel);

    let concave = resolve_edges(&mut kernel, t, by_convexity(EdgeConvexity::Concave));
    assert_eq!(concave.len(), 8, "4 floor-wall edges + 4 inner wall-wall corners");
    assert_eq!(count_flat_at(&kernel, &concave, -10.0), 4, "the floor-wall edges");
    let inner_corners = concave
        .iter()
        .map(|&e| bbox(&kernel, e))
        .filter(|b| {
            near(b[2], -10.0 * MM)
                && near(b[5], 15.0 * MM)
                && b[3].abs() < 50.0 * MM
                && b[4].abs() < 30.0 * MM
        })
        .count();
    assert_eq!(inner_corners, 4, "the inner vertical corners run floor to rim inside the walls");

    let convex = resolve_edges(&mut kernel, t, by_convexity(EdgeConvexity::Convex));
    assert_eq!(convex.len(), 16, "the outer box's 12 edges + the 4 inner rim edges");
    let inner_rim = convex
        .iter()
        .map(|&e| bbox(&kernel, e))
        .filter(|&b| flat_at(b, 15.0) && b[3] <= 45.0 * MM + BBOX_SLACK_M && b[0] >= -45.0 * MM - BBOX_SLACK_M)
        .count();
    assert_eq!(inner_rim, 4, "the inner rim loop at z = +15 mm is convex");
}

/// The 50×30×10 mm box with a 5° draft cut across the +X half of its top: a
/// cutter whose underside runs through the top's centre line, tilted 5° about Y.
/// The result is convex, so all of its 15 edges are, the crease at x = 0 between
/// the flat and drafted halves of the top only 5° from tangent.
fn box_with_drafted_top(kernel: &OcctKernelHandle) -> GeometryHandleId {
    let b = plain_box(kernel);
    let cutter = make(kernel, box_op(100.0, 100.0, 20.0));
    let raised = make(kernel, GeometryOp::Translate { target: cutter, dx: 0.0, dy: 0.0, dz: 15.0 * MM });
    let tilted = make(
        kernel,
        GeometryOp::RotateAround {
            target: raised,
            point: [0.0, 0.0, 5.0 * MM],
            axis: [0.0, 1.0, 0.0],
            angle_rad: 5.0 * ONE_DEG,
        },
    );
    make(kernel, GeometryOp::Difference { left: b, right: tilted })
}

/// A shallow convex edge leaves the probe least room off the faces, and a probe
/// read as on the boundary counts as inside: the crease must still read convex.
#[test]
fn a_five_degree_crease_on_a_boolean_result_is_convex() {
    if skip_without_occt("a_five_degree_crease_on_a_boolean_result_is_convex") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let drafted = box_with_drafted_top(&kernel);

    assert!(resolve_edges(&mut kernel, drafted, by_convexity(EdgeConvexity::Concave)).is_empty());
    let convex = resolve_edges(&mut kernel, drafted, by_convexity(EdgeConvexity::Convex));
    assert_eq!(convex.len(), 15, "every edge of the convex drafted box");
    let crease = convex
        .iter()
        .map(|&e| bbox(&kernel, e))
        .filter(|&b| flat_at(b, 5.0) && near(b[0], 0.0) && near(b[3], 0.0))
        .count();
    assert_eq!(crease, 1, "the 5° crease at x = 0, z = +5 mm is convex");
}

#[test]
fn cylinder_rims_are_convex_and_its_seam_is_neither() {
    if skip_without_occt("cylinder_rims_are_convex_and_its_seam_is_neither") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let c = make(
        &kernel,
        GeometryOp::Cylinder { radius: Value::Real(5.0 * MM), height: Value::Real(10.0 * MM) },
    );
    assert_eq!(resolve_edges(&mut kernel, c, by_convexity(EdgeConvexity::Convex)).len(), 2);
    assert!(resolve_edges(&mut kernel, c, by_convexity(EdgeConvexity::Concave)).is_empty());
}

#[test]
fn a_fully_filleted_box_has_no_convex_or_concave_edges() {
    if skip_without_occt("a_fully_filleted_box_has_no_convex_or_concave_edges") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let b = plain_box(&kernel);
    let edges = kernel.extract_edges(b).expect("box edges");
    let rounded = make(&kernel, GeometryOp::Fillet { target: b, edges, radius: Value::Real(1.0 * MM) });
    assert!(resolve_edges(&mut kernel, rounded, by_convexity(EdgeConvexity::Convex)).is_empty());
    assert!(resolve_edges(&mut kernel, rounded, by_convexity(EdgeConvexity::Concave)).is_empty());
}

/// Filleting a box's 4 vertical edges leaves top and bottom loops of 4 lines
/// and 4 arcs, all convex, and the tangent seams of the round faces in neither
/// class: the probe still classifies a fillet result.
#[test]
fn a_box_with_rounded_corners_keeps_its_two_loops_convex() {
    if skip_without_occt("a_box_with_rounded_corners_keeps_its_two_loops_convex") {
        return;
    }
    let mut kernel = OcctKernelHandle::spawn();
    let b = plain_box(&kernel);
    let vertical = resolve_edges(
        &mut kernel,
        b,
        LeafQuery::ByParallel { axis: [0.0, 0.0, 1.0], tol_rad: ONE_DEG },
    );
    assert_eq!(vertical.len(), 4, "a box has 4 vertical edges");
    let rounded = make(
        &kernel,
        GeometryOp::Fillet { target: b, edges: vertical, radius: Value::Real(2.0 * MM) },
    );
    assert!(resolve_edges(&mut kernel, rounded, by_convexity(EdgeConvexity::Concave)).is_empty());
    let convex = resolve_edges(&mut kernel, rounded, by_convexity(EdgeConvexity::Convex));
    assert_eq!(convex.len(), 16, "8 edges round the top face and 8 round the bottom");
    assert_eq!(count_flat_at(&kernel, &convex, 5.0), 8, "the top loop at z = +5 mm");
    assert_eq!(count_flat_at(&kernel, &convex, -5.0), 8, "the bottom loop at z = −5 mm");
}
