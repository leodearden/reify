//! The hex/wedge swept mesh of a recognised extrude occupies the same box as
//! the body the kernel realized (task #9226).
//!
//! Each case executes `[RectangleProfile, <extrude op>]` on a real
//! `OcctKernel`, then feeds that same op slice through the classifier, the
//! `SweepParams` converter and `sweep_2d_mesh_to_3d`, sweeping the classifier's
//! own cross-section ring as a single quad. The swept mesh's vertex AABB must
//! equal the realized body's `BoundingBox` on all six bounds. The body is the
//! reference, so a change to either the kernel lowering or the mesher's
//! placement convention reds this test. `ExtrudeSymmetric`, whose body spans
//! `[-d/2, d/2]`, is the case that pins the swept mesh's start offset.

use reify_ir::{GeometryHandleId, GeometryOp, GeometryQuery, Value};
use reify_kernel_occt::OcctKernel;
use reify_solver_elastic::{Mesh2d, sweep_2d_mesh_to_3d};

/// Extrude distance shared by both cases, in metres.
const DISTANCE_M: f64 = 0.02;

/// `extrude_symmetric_centroid_at_z_zero` (reify-kernel-occt
/// `harness_occt_measurement/extrude_symmetric_integration.rs`) holds OCCT's
/// BRepBndLib pad on this op at this distance inside 1e-6; the swept mesh's
/// f32 vertex cast adds about 1e-9 at this scale.
const BBOX_TOL: f64 = 1e-6;

struct Aabb {
    min: [f64; 3],
    max: [f64; 3],
}

impl Aabb {
    fn from_kernel_json(json: &str) -> Self {
        let parsed: serde_json::Value = serde_json::from_str(json)
            .unwrap_or_else(|e| panic!("BoundingBox JSON {json:?} must parse: {e}"));
        let coord = |key: &str| {
            parsed
                .get(key)
                .and_then(serde_json::Value::as_f64)
                .unwrap_or_else(|| panic!("BoundingBox JSON {json:?} lacks a numeric {key:?}"))
        };
        Self {
            min: [coord("xmin"), coord("ymin"), coord("zmin")],
            max: [coord("xmax"), coord("ymax"), coord("zmax")],
        }
    }

    fn of_vertices(vertices: &[f32]) -> Self {
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for vertex in vertices.chunks_exact(3) {
            for axis in 0..3 {
                let c = f64::from(vertex[axis]);
                min[axis] = min[axis].min(c);
                max[axis] = max[axis].max(c);
            }
        }
        Self { min, max }
    }
}

fn body_bbox(kernel: &OcctKernel, id: GeometryHandleId) -> Aabb {
    match kernel
        .query(&GeometryQuery::BoundingBox(id))
        .expect("BoundingBox query should succeed")
    {
        Value::String(json) => Aabb::from_kernel_json(&json),
        other => panic!("expected BoundingBox JSON string, got {other:?}"),
    }
}

fn quad_from_ring(ring: &[[f64; 2]]) -> Mesh2d {
    assert_eq!(
        ring.len(),
        4,
        "a RectangleProfile ring has four corners, got {ring:?}"
    );
    Mesh2d::Quad {
        vertices: ring
            .iter()
            .flat_map(|&[x, y]| [x as f32, y as f32])
            .collect(),
        indices: vec![0, 1, 2, 3],
    }
}

#[test]
fn swept_mesh_fills_realized_extrude_body() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping swept_mesh_fills_realized_extrude_body: OCCT not available");
        return;
    }

    struct Case {
        name: &'static str,
        extrude_of: fn(GeometryHandleId) -> GeometryOp,
    }
    let cases = [
        Case {
            name: "Extrude",
            extrude_of: |profile| GeometryOp::Extrude {
                profile,
                distance: Value::length(DISTANCE_M),
            },
        },
        Case {
            name: "ExtrudeSymmetric",
            extrude_of: |profile| GeometryOp::ExtrudeSymmetric {
                profile,
                distance: Value::length(DISTANCE_M),
            },
        },
    ];

    for Case {
        name: case,
        extrude_of,
    } in cases
    {
        let mut kernel = OcctKernel::new();
        let rect_op = GeometryOp::RectangleProfile {
            width: Value::length(0.04),
            height: Value::length(0.02),
        };
        let rect = kernel
            .execute(&rect_op)
            .unwrap_or_else(|e| panic!("{case}: RectangleProfile should execute: {e:?}"));
        let extrude_op = extrude_of(rect.id);
        let body = kernel
            .execute(&extrude_op)
            .unwrap_or_else(|e| panic!("{case}: extrude should execute: {e:?}"));
        let ops = [rect_op, extrude_op];
        let handles = [rect.id, body.id];
        let body_box = body_bbox(&kernel, body.id);

        let kind = reify_eval::classify_swept_body(&ops, &handles)
            .unwrap_or_else(|| panic!("{case}: must classify as a swept body"));
        let params =
            reify_eval::sweep_classifier::swept_kind_to_sweep_params(&kind, &ops, &handles)
                .unwrap_or_else(|| panic!("{case}: {kind:?} must convert to SweepParams"));
        let boundary =
            reify_eval::sweep_classifier::swept_kind_to_profile_boundary(&kind, &ops, &handles)
                .unwrap_or_else(|e| panic!("{case}: profile boundary must resolve: {e}"));
        let mesh = sweep_2d_mesh_to_3d(&quad_from_ring(&boundary.outer), &params, 4)
            .unwrap_or_else(|e| panic!("{case}: sweep must succeed: {e:?}"));
        let mesh_box = Aabb::of_vertices(&mesh.vertices);

        let body_height = body_box.max[2] - body_box.min[2];
        assert!(
            (body_height - DISTANCE_M).abs() < BBOX_TOL,
            "{case}: body z-extent must be the extrude distance {DISTANCE_M}, got {body_height}"
        );

        for (axis, label) in ["x", "y", "z"].into_iter().enumerate() {
            let (mesh_min, body_min) = (mesh_box.min[axis], body_box.min[axis]);
            assert!(
                (mesh_min - body_min).abs() < BBOX_TOL,
                "{case}: swept mesh {label}min {mesh_min} must equal body {label}min {body_min}"
            );
            let (mesh_max, body_max) = (mesh_box.max[axis], body_box.max[axis]);
            assert!(
                (mesh_max - body_max).abs() < BBOX_TOL,
                "{case}: swept mesh {label}max {mesh_max} must equal body {label}max {body_max}"
            );
        }
    }
}
