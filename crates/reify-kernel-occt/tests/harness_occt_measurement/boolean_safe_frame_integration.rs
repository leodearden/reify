//! Booleans of semi-infinite prisms whose direction has a negative component (#9654).
//!
//! OCCT 7.8.1's `BndLib::Add(gp_Lin)` bounds a semi-infinite line as if it pointed
//! along +axis whatever its sign, so a `-Z` prism's seam edges get a bounding box on
//! the wrong side of their base and the boolean silently prunes real interferences:
//! a clip returned 0 volume and a bore removed nothing. Every expected value here is
//! analytic: a 3mm disk swept through a 40mm box encloses `pi * r^2 * depth`, with the
//! depth measured along the box's z-extent whatever the sweep's slant (Cavalieri).
//!
//! Operands whose semi-infinite edges run both ways along one axis have no such
//! correction, so every boolean entry point refuses them rather than compute one.

#![cfg(has_occt)]

use std::f64::consts::PI;

use crate::common::{self, BBox};
use reify_ir::{GeometryError, GeometryHandleId, GeometryOp, GeometryQuery, HistoryRecord, Value};
use reify_kernel_occt::OcctKernel;

const RADIUS_M: f64 = 3.0e-3;
const BOX_SIDE_M: f64 = 40.0e-3;
const HALF_SIDE_M: f64 = BOX_SIDE_M / 2.0;
const BOX_VOLUME_M3: f64 = BOX_SIDE_M * BOX_SIDE_M * BOX_SIDE_M;
/// The disk's area times the 20mm of the box a ray from the origin crosses.
const HALF_BORE_M3: f64 = PI * RADIUS_M * RADIUS_M * HALF_SIDE_M;
const BBOX_TOL_M: f64 = 1.0e-6;
const AXIS_ALIGNED_REL_TOL: f64 = 1.0e-9;
const OBLIQUE_REL_TOL: f64 = 1.0e-5;

fn disk(kernel: &mut OcctKernel) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::CircleProfile {
            radius: Value::Real(RADIUS_M),
        })
        .expect("CircleProfile")
        .id
}

fn box40(kernel: &mut OcctKernel) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(BOX_SIDE_M),
            size_y: Value::Real(BOX_SIDE_M),
            size_z: Value::Real(BOX_SIDE_M),
        })
        .expect("Box")
        .id
}

fn prism(kernel: &mut OcctKernel, profile: GeometryHandleId, axis: [f64; 3]) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::ExtrudeInfinite {
            profile,
            axis,
            both: false,
        })
        .unwrap_or_else(|e| panic!("ExtrudeInfinite along {axis:?}: {e:?}"))
        .id
}

fn rotate(
    kernel: &mut OcctKernel,
    target: GeometryHandleId,
    axis: [f64; 3],
    angle_rad: f64,
) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::Rotate {
            target,
            axis,
            angle_rad,
        })
        .expect("Rotate")
        .id
}

fn intersection(
    kernel: &mut OcctKernel,
    left: GeometryHandleId,
    right: GeometryHandleId,
) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::Intersection { left, right })
        .expect("Intersection")
        .id
}

fn difference(
    kernel: &mut OcctKernel,
    left: GeometryHandleId,
    right: GeometryHandleId,
) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::Difference { left, right })
        .expect("Difference")
        .id
}

fn volume_m3(kernel: &OcctKernel, id: GeometryHandleId) -> f64 {
    kernel
        .query(&GeometryQuery::Volume(id))
        .expect("Volume query")
        .as_f64()
        .expect("Volume is numeric")
}

fn bbox(kernel: &OcctKernel, id: GeometryHandleId) -> BBox {
    common::bbox_of(kernel.query(&GeometryQuery::BoundingBox(id)))
}

fn assert_rel(actual: f64, expected: f64, rel_tol: f64, what: &str) {
    let rel = ((actual - expected) / expected).abs();
    assert!(
        rel <= rel_tol,
        "{what}: got {actual:e}, expected {expected:e} (relative error {rel:e} > {rel_tol:e})"
    );
}

fn assert_near_m(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= BBOX_TOL_M,
        "{what}: got {actual}, expected {expected} within {BBOX_TOL_M} m"
    );
}

fn assert_within_disk_footprint(lo: f64, hi: f64, axis_name: &str) {
    assert!(
        lo >= -RADIUS_M - BBOX_TOL_M && hi <= RADIUS_M + BBOX_TOL_M,
        "{axis_name} extent [{lo}, {hi}] must stay within the disk's +-{RADIUS_M} m"
    );
}

#[test]
fn downward_prism_clipped_by_a_centred_box_keeps_area_times_depth() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let down = prism(&mut kernel, profile, [0.0, 0.0, -1.0]);
    let cube = box40(&mut kernel);
    let clipped = intersection(&mut kernel, down, cube);

    assert_rel(
        volume_m3(&kernel, clipped),
        HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "-Z prism clipped by the centred box",
    );
    let b = bbox(&kernel, clipped);
    assert_near_m(b.zmin, -HALF_SIDE_M, "zmin (box bottom)");
    assert_near_m(b.zmax, 0.0, "zmax (prism base)");
    assert_within_disk_footprint(b.xmin, b.xmax, "x");
    assert_within_disk_footprint(b.ymin, b.ymax, "y");
}

#[test]
fn downward_prism_clipped_by_a_box_wholly_below_its_base() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let down = prism(&mut kernel, profile, [0.0, 0.0, -1.0]);
    let cube = box40(&mut kernel);
    let below = kernel
        .execute(&GeometryOp::Translate {
            target: cube,
            dx: 0.0,
            dy: 0.0,
            dz: -30.0e-3,
        })
        .expect("Translate")
        .id;
    let clipped = intersection(&mut kernel, down, below);

    assert_rel(
        volume_m3(&kernel, clipped),
        2.0 * HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "-Z prism clipped by the box spanning z in [-50, -10] mm",
    );
}

#[test]
fn box_minus_downward_prism_removes_the_bore() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let down = prism(&mut kernel, profile, [0.0, 0.0, -1.0]);
    let cube = box40(&mut kernel);
    let bored = difference(&mut kernel, cube, down);

    assert_rel(
        BOX_VOLUME_M3 - volume_m3(&kernel, bored),
        HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "volume the -Z prism removes from the box",
    );
}

#[test]
fn minus_x_prism_of_a_rotated_profile_clips() {
    let mut kernel = OcctKernel::new();
    let flat = disk(&mut kernel);
    let profile = rotate(&mut kernel, flat, [0.0, 1.0, 0.0], PI / 2.0);
    let left = prism(&mut kernel, profile, [-1.0, 0.0, 0.0]);
    let cube = box40(&mut kernel);
    let clipped = intersection(&mut kernel, left, cube);

    assert_rel(
        volume_m3(&kernel, clipped),
        HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "-X prism clipped by the centred box",
    );
    let b = bbox(&kernel, clipped);
    assert_near_m(b.xmin, -HALF_SIDE_M, "xmin (box side)");
    assert_near_m(b.xmax, 0.0, "xmax (prism base)");
}

#[test]
fn upward_prism_rotated_to_point_down_clips() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let up = prism(&mut kernel, profile, [0.0, 0.0, 1.0]);
    let turned_down = rotate(&mut kernel, up, [1.0, 0.0, 0.0], PI);
    let cube = box40(&mut kernel);
    let clipped = intersection(&mut kernel, turned_down, cube);

    assert_rel(
        volume_m3(&kernel, clipped),
        HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "+Z prism rotated by pi about X, clipped by the centred box",
    );
    let b = bbox(&kernel, clipped);
    assert_near_m(b.zmin, -HALF_SIDE_M, "zmin (box bottom)");
    assert_near_m(b.zmax, 0.0, "zmax (prism base)");
}

#[test]
fn sign_mixed_oblique_prisms_clip_and_bore_by_area_times_depth() {
    for axis in [[0.6, 0.0, -0.8], [-0.6, 0.0, -0.8]] {
        let mut kernel = OcctKernel::new();
        let profile = disk(&mut kernel);
        let slanted = prism(&mut kernel, profile, axis);
        let cube = box40(&mut kernel);

        let clipped = intersection(&mut kernel, slanted, cube);
        assert_rel(
            volume_m3(&kernel, clipped),
            HALF_BORE_M3,
            OBLIQUE_REL_TOL,
            &format!("prism along {axis:?} clipped by the centred box"),
        );

        let bored = difference(&mut kernel, cube, slanted);
        assert_rel(
            volume_m3(&kernel, bored),
            BOX_VOLUME_M3 - HALF_BORE_M3,
            OBLIQUE_REL_TOL,
            &format!("the box bored by the prism along {axis:?}"),
        );
    }
}

fn is_at_box_bottom(b: &BBox) -> bool {
    (b.zmin + HALF_SIDE_M).abs() <= BBOX_TOL_M && (b.zmax + HALF_SIDE_M).abs() <= BBOX_TOL_M
}

#[test]
fn framed_boolean_history_is_indexed_in_world_coordinates() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let down = prism(&mut kernel, profile, [0.0, 0.0, -1.0]);
    let cube = box40(&mut kernel);

    let (common, history) = kernel
        .boolean_common_with_history(cube, down)
        .expect("boolean_common_with_history");
    assert_rel(
        volume_m3(&kernel, common.id),
        HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "history-tracked common of the box and the -Z prism",
    );

    let box_faces = kernel.extract_faces(cube).expect("extract_faces(box)");
    let bottom_index = box_faces
        .iter()
        .position(|face| is_at_box_bottom(&bbox(&kernel, *face)))
        .expect("the box has a face at z = -20mm") as u32;
    let bottom_records: Vec<&HistoryRecord> = history
        .face_modified
        .iter()
        .chain(history.face_generated.iter())
        .filter(|r| r.parent_index == 0 && r.parent_subshape_index == bottom_index)
        .collect();
    assert!(
        !bottom_records.is_empty(),
        "the box's bottom face (index {bottom_index}) must have a modified/generated record; \
         history: {history:?}"
    );

    let result_faces = kernel
        .extract_faces(common.id)
        .expect("extract_faces(result)");
    for record in bottom_records {
        let face = result_faces[record.result_subshape_index as usize];
        let b = bbox(&kernel, face);
        assert!(
            is_at_box_bottom(&b),
            "record {record:?} must name a result face at z = -20mm in world coordinates, \
             got {b:?}"
        );
    }

    let (cut, _) = kernel
        .boolean_cut_with_history(cube, down)
        .expect("boolean_cut_with_history");
    assert_rel(
        BOX_VOLUME_M3 - volume_m3(&kernel, cut.id),
        HALF_BORE_M3,
        AXIS_ALIGNED_REL_TOL,
        "volume the history-tracked cut removes from the box",
    );
}

fn assert_refused_as_opposed<T: std::fmt::Debug>(
    entry_point: &str,
    outcome: Result<T, GeometryError>,
) {
    match outcome {
        Err(GeometryError::OperationFailed(msg)) => {
            for needle in ["semi-infinite", "(0, 0, 1)", "(0, 0, -1)"] {
                assert!(
                    msg.contains(needle),
                    "{entry_point}: refusal must mention {needle:?}, got: {msg}"
                );
            }
        }
        other => panic!(
            "{entry_point} must refuse opposed semi-infinite operands with \
             OperationFailed, got {other:?}"
        ),
    }
}

#[test]
fn opposed_semi_infinite_operands_are_refused_at_every_boolean_entry_point() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let up = prism(&mut kernel, profile, [0.0, 0.0, 1.0]);
    let down = prism(&mut kernel, profile, [0.0, 0.0, -1.0]);

    let union = kernel.execute(&GeometryOp::Union {
        left: up,
        right: down,
    });
    assert_refused_as_opposed("execute(Union)", union);
    let difference = kernel.execute(&GeometryOp::Difference {
        left: up,
        right: down,
    });
    assert_refused_as_opposed("execute(Difference)", difference);
    let intersection = kernel.execute(&GeometryOp::Intersection {
        left: up,
        right: down,
    });
    assert_refused_as_opposed("execute(Intersection)", intersection);
    let fused = kernel.boolean_fuse_with_history(up, down);
    assert_refused_as_opposed("boolean_fuse_with_history", fused);
    let cut = kernel.boolean_cut_with_history(up, down);
    assert_refused_as_opposed("boolean_cut_with_history", cut);
    let common = kernel.boolean_common_with_history(up, down);
    assert_refused_as_opposed("boolean_common_with_history", common);
    let fused_all = kernel.fuse_all(&[up, down]);
    assert_refused_as_opposed("fuse_all", fused_all);
}

const SHIFT_X_M: f64 = 50.0e-3;

/// The face of `body` lying in the plane `x = plane_x`, if any.
fn face_in_plane_x(kernel: &mut OcctKernel, body: GeometryHandleId, plane_x: f64) -> Option<BBox> {
    let in_plane =
        |b: &BBox| (b.xmin - plane_x).abs() <= BBOX_TOL_M && (b.xmax - plane_x).abs() <= BBOX_TOL_M;
    let faces = kernel.extract_faces(body).expect("extract_faces");
    faces
        .into_iter()
        .map(|face| bbox(kernel, face))
        .find(in_plane)
}

/// The -Z prism puts every fuse in a frame that swaps x and y. A box 50mm along +x
/// and disjoint from the prism must come back with its +x face at x = 70mm, spanning
/// the box's 40mm in y and z. A box left in the frame, or never entered, lands at
/// y in [30, 70]mm instead. Only the box's faces are asserted: what a fuse keeps of
/// the unbounded prism is #9658's defect.
#[test]
fn framed_fuse_returns_a_disjoint_box_to_its_world_placement() {
    let mut kernel = OcctKernel::new();
    let profile = disk(&mut kernel);
    let down = prism(&mut kernel, profile, [0.0, 0.0, -1.0]);
    let cube = box40(&mut kernel);
    let shifted = kernel
        .execute(&GeometryOp::Translate {
            target: cube,
            dx: SHIFT_X_M,
            dy: 0.0,
            dz: 0.0,
        })
        .expect("Translate")
        .id;

    let fused_all = kernel.fuse_all(&[down, shifted]).expect("fuse_all").id;
    let union = kernel
        .execute(&GeometryOp::Union {
            left: down,
            right: shifted,
        })
        .expect("execute(Union)")
        .id;
    let (fused_with_history, _) = kernel
        .boolean_fuse_with_history(down, shifted)
        .expect("boolean_fuse_with_history");

    let far_side_x = SHIFT_X_M + HALF_SIDE_M;
    for (entry_point, fused) in [
        ("fuse_all", fused_all),
        ("execute(Union)", union),
        ("boolean_fuse_with_history", fused_with_history.id),
    ] {
        let face = face_in_plane_x(&mut kernel, fused, far_side_x).unwrap_or_else(|| {
            panic!("{entry_point}: the result must have the box's face at x = {far_side_x} m")
        });
        for (extent, actual, expected) in [
            ("ymin", face.ymin, -HALF_SIDE_M),
            ("ymax", face.ymax, HALF_SIDE_M),
            ("zmin", face.zmin, -HALF_SIDE_M),
            ("zmax", face.zmax, HALF_SIDE_M),
        ] {
            assert_near_m(
                actual,
                expected,
                &format!("{entry_point}: that face's {extent}"),
            );
        }
    }
}
