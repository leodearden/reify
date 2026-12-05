//! `OcctKernel` state lifecycle: the warm-start trait no-op, `reset`, the
//! resident shape count, the vertex-extraction cache, and the per-shape
//! `release`.

#![cfg(has_occt)]

use reify_ir::{
    BRepKind, ExportError, ExportFormat, GeometryError, GeometryHandleId, GeometryOp,
    GeometryQuery, OpaqueState, QueryError, TessError, Value, WarmStartable,
};
use reify_kernel_occt::OcctKernel;

/// The OCCT kernel carries no warm state: `warm_state` is `None` on a fresh
/// kernel and on one holding shapes, and `with_warm_state` — even handed a
/// foreign payload — leaves the shape table, the repr table, extraction
/// provenance, the extraction cache and id minting exactly as they were.
#[test]
fn warm_state_is_none_and_with_warm_state_leaves_the_kernel_untouched() {
    let mut kernel = OcctKernel::new();
    assert!(
        kernel.warm_state().is_none(),
        "a fresh kernel has no warm state"
    );

    let box_id = kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(10.0),
            size_y: Value::Real(20.0),
            size_z: Value::Real(30.0),
        })
        .unwrap()
        .id;
    let faces = kernel
        .extract_faces(box_id)
        .expect("extract_faces on a valid box should succeed");
    assert!(!faces.is_empty(), "a box has faces to extract");

    let count = kernel.shape_count();
    let repr = kernel.repr_of(box_id);
    let owner = kernel
        .query(&GeometryQuery::OwnerBody(faces[0]))
        .expect("the extracted face has an owner");
    assert!(count > 0, "the box and its faces are resident");
    assert_eq!(repr, Some(BRepKind::Solid), "the box is a solid");
    assert_eq!(
        owner,
        Value::Int(1),
        "the extracted face resolves to its owning box"
    );

    assert!(
        kernel.warm_state().is_none(),
        "a kernel holding shapes still has no warm state"
    );

    kernel.with_warm_state(OpaqueState::new(String::from("foreign"), 8));

    assert_eq!(
        kernel.shape_count(),
        count,
        "with_warm_state must not touch the shape table"
    );
    assert_eq!(
        kernel.repr_of(box_id),
        repr,
        "with_warm_state must not touch the repr table"
    );
    assert_eq!(
        kernel
            .query(&GeometryQuery::OwnerBody(faces[0]))
            .expect("the extracted face still has an owner"),
        owner,
        "with_warm_state must not touch extraction provenance"
    );
    assert_eq!(
        kernel
            .extract_faces(box_id)
            .expect("re-extraction should succeed"),
        faces,
        "with_warm_state must not clear the extraction cache: re-extraction \
         returns the same ids"
    );
    match kernel.query(&GeometryQuery::Volume(box_id)) {
        Ok(Value::Real(v)) => assert!((v - 6000.0).abs() < 1.0, "box volume: {v}"),
        other => panic!("expected Ok(Value::Real), got {other:?}"),
    }

    let later = kernel
        .execute(&GeometryOp::Cylinder {
            radius: Value::Real(5.0),
            height: Value::Real(20.0),
        })
        .unwrap()
        .id;
    let highest_earlier = faces
        .iter()
        .chain(std::iter::once(&box_id))
        .map(|id| id.0)
        .max()
        .unwrap();
    assert!(
        later.0 > highest_earlier,
        "id minting continues past every earlier id: minted {} after {}",
        later.0,
        highest_earlier
    );
}

/// `shape_count()` reports the number of resident native shapes. A fresh
/// kernel holds zero; after executing two primitives it holds exactly two.
/// It is the observable the `reset()` boundedness test below reads.
#[test]
fn shape_count_reports_resident_shape_table_size() {
    let mut kernel = OcctKernel::new();
    assert_eq!(
        kernel.shape_count(),
        0,
        "a fresh kernel holds no resident shapes"
    );

    kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(10.0),
            size_y: Value::Real(20.0),
            size_z: Value::Real(30.0),
        })
        .unwrap();
    kernel
        .execute(&GeometryOp::Cylinder {
            radius: Value::Real(5.0),
            height: Value::Real(20.0),
        })
        .unwrap();

    assert_eq!(
        kernel.shape_count(),
        2,
        "executing two primitives leaves exactly two resident shapes"
    );
}

/// `reset()` part (a): frees every resident native shape and clears every
/// table derived from them, so a reused kernel carries no build-N state into a
/// whole-file reload. Each table is observed through the public seam: the
/// shape table by `shape_count`, the repr table by `repr_of`, extraction
/// provenance by `OwnerBody`, and each extraction cache by its `extract_*`
/// call, which would return the stale cached handles if the cache survived.
#[test]
fn reset_clears_the_shape_table_and_every_derived_cache() {
    let mut kernel = OcctKernel::new();
    let box_id = kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(10.0),
            size_y: Value::Real(20.0),
            size_z: Value::Real(30.0),
        })
        .unwrap()
        .id;
    let faces = kernel
        .extract_faces(box_id)
        .expect("extract_faces on the box should succeed");
    let edges = kernel
        .extract_edges(box_id)
        .expect("extract_edges on the box should succeed");
    let vertices = kernel
        .extract_vertices(box_id)
        .expect("extract_vertices on the box should succeed");

    assert!(
        kernel.shape_count() > 0,
        "the box and its sub-shapes are resident before reset"
    );
    assert_eq!(kernel.repr_of(box_id), Some(BRepKind::Solid));
    assert_eq!(kernel.repr_of(faces[0]), Some(BRepKind::Face));
    assert_eq!(
        kernel
            .query(&GeometryQuery::OwnerBody(faces[0]))
            .expect("the extracted face has an owner before reset"),
        Value::Int(i64::try_from(box_id.0).unwrap()),
    );
    assert!(
        !faces.is_empty() && !edges.is_empty() && !vertices.is_empty(),
        "every extraction cache is populated before reset"
    );

    kernel.reset();

    assert_eq!(
        kernel.shape_count(),
        0,
        "reset must free every resident native shape"
    );
    assert_eq!(
        kernel.repr_of(box_id),
        None,
        "reset must clear the box's repr"
    );
    assert_eq!(
        kernel.repr_of(faces[0]),
        None,
        "reset must clear the extracted face's repr"
    );
    let owner = kernel.query(&GeometryQuery::OwnerBody(faces[0]));
    assert!(
        matches!(owner, Err(QueryError::QueryFailed(_))),
        "reset must clear extraction provenance; got {owner:?}"
    );
    for (kind, extracted) in [
        ("faces", kernel.extract_faces(box_id)),
        ("edges", kernel.extract_edges(box_id)),
        ("vertices", kernel.extract_vertices(box_id)),
    ] {
        assert!(
            matches!(extracted, Err(QueryError::InvalidHandle(id)) if id == box_id),
            "reset must clear the {kind} cache, so extracting from the freed box \
             reports InvalidHandle; got {extracted:?}"
        );
    }
}

/// `reset()` part (b): `next_id` stays MONOTONIC across a reset — it is
/// deliberately NOT rewound to 1. A stale handle that outlives a reload
/// (e.g. a lingering realization-cache entry) must resolve to a clean
/// InvalidReference via the `ShapeStore::get` guard, never alias a
/// freshly-minted shape. See `reset()`'s doc comment and INV-BUILD-1.
#[test]
fn reset_keeps_next_id_monotonic() {
    let mut kernel = OcctKernel::new();
    let pre = kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(10.0),
            size_y: Value::Real(20.0),
            size_z: Value::Real(30.0),
        })
        .unwrap();
    let pre_id = pre.id.0;

    kernel.reset();
    assert_eq!(
        kernel.shape_count(),
        0,
        "reset must free the resident shape"
    );

    let post = kernel
        .execute(&GeometryOp::Cylinder {
            radius: Value::Real(5.0),
            height: Value::Real(20.0),
        })
        .unwrap();
    assert!(
        post.id.0 > pre_id,
        "next_id must stay monotonic across reset: post-reset id {} must \
         strictly exceed pre-reset id {} (never rewound to 1)",
        post.id.0,
        pre_id
    );
}

/// `reset()` part (c): the reload native-memory bound. Across N
/// execute-batch→reset cycles the resident shape count stays CONSTANT
/// (bounded, not monotonic) while `next_id` strictly increases — proving
/// reset frees native memory every cycle without ever reusing a handle
/// id.
#[test]
fn reset_bounds_shape_count_across_execute_reset_cycles() {
    let mut kernel = OcctKernel::new();
    let mut counts = Vec::new();
    let mut first_ids = Vec::new();
    const CYCLES: usize = 5;
    for _ in 0..CYCLES {
        let box_h = kernel
            .execute(&GeometryOp::Box {
                size_x: Value::Real(10.0),
                size_y: Value::Real(20.0),
                size_z: Value::Real(30.0),
            })
            .unwrap();
        first_ids.push(box_h.id.0);
        let cyl_h = kernel
            .execute(&GeometryOp::Cylinder {
                radius: Value::Real(5.0),
                height: Value::Real(20.0),
            })
            .unwrap();
        kernel
            .execute(&GeometryOp::Union {
                left: box_h.id,
                right: cyl_h.id,
            })
            .unwrap();
        counts.push(kernel.shape_count());
        kernel.reset();
    }

    // The core bound: every batch leaves the same resident count. Without
    // reset this would climb monotonically (3, 6, 9, ...).
    assert!(
        counts.iter().all(|&c| c == counts[0]),
        "resident shape count must stay bounded (constant) across \
         execute→reset cycles: {counts:?}"
    );
    assert!(
        counts[0] > 0,
        "each batch must leave resident shapes so the bound is \
         non-vacuous: {counts:?}"
    );
    // next_id is monotonic: each cycle's first (box) id strictly exceeds
    // the previous cycle's, so reset never rewinds the counter.
    assert!(
        first_ids.windows(2).all(|w| w[1] > w[0]),
        "next_id must strictly increase across reset cycles (handle ids \
         never reused): {first_ids:?}"
    );
}

#[test]
fn extract_vertices_box_returns_eight_handles_with_brepkind_vertex() {
    let mut kernel = OcctKernel::new();
    let box_h = kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(0.010),
            size_y: Value::Real(0.010),
            size_z: Value::Real(0.010),
        })
        .expect("Box should succeed");
    let box_id = box_h.id;
    let vertices = kernel
        .extract_vertices(box_id)
        .expect("extract_vertices on a valid box should succeed");
    assert_eq!(
        vertices.len(),
        8,
        "a box should have 8 vertices, got {}",
        vertices.len()
    );
    for v in &vertices {
        assert_eq!(
            kernel.repr_of(*v),
            Some(BRepKind::Vertex),
            "each extracted vertex should have BRepKind::Vertex, got {:?} for {:?}",
            kernel.repr_of(*v),
            v
        );
    }
}

#[test]
fn extract_vertices_idempotency_returns_same_handles() {
    let mut kernel = OcctKernel::new();
    let box_h = kernel
        .execute(&GeometryOp::Box {
            size_x: Value::Real(0.010),
            size_y: Value::Real(0.010),
            size_z: Value::Real(0.010),
        })
        .expect("Box should succeed");
    let box_id = box_h.id;
    let v1 = kernel
        .extract_vertices(box_id)
        .expect("first extract_vertices should succeed");
    let v2 = kernel
        .extract_vertices(box_id)
        .expect("second extract_vertices should succeed");
    assert_eq!(
        v1, v2,
        "extract_vertices must be idempotent: second call must return same ids in same order"
    );
}

fn mint_box(kernel: &mut OcctKernel, side: f64) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::Box {
            size_x: Value::length(side),
            size_y: Value::length(side),
            size_z: Value::length(side),
        })
        .expect("Box should succeed")
        .id
}

fn mint_cylinder(kernel: &mut OcctKernel, radius: f64, height: f64) -> GeometryHandleId {
    kernel
        .execute(&GeometryOp::Cylinder {
            radius: Value::length(radius),
            height: Value::length(height),
        })
        .expect("Cylinder should succeed")
        .id
}

fn real_answer(kernel: &OcctKernel, query: GeometryQuery) -> f64 {
    match kernel.query(&query) {
        Ok(Value::Real(v)) => v,
        other => panic!("expected Ok(Value::Real) from {query:?}, got {other:?}"),
    }
}

fn assert_relatively_equal(after: f64, before: f64, what: &str) {
    assert!(
        ((after - before) / before).abs() <= 1e-9,
        "{what} must be unchanged by the release: {before} before, {after} after"
    );
}

/// `release` frees exactly one resident native shape per call, whatever the
/// shape is (primitive or boolean result), until nothing is resident.
#[test]
fn release_frees_each_shape_until_the_resident_count_is_zero() {
    let mut kernel = OcctKernel::new();
    let a = mint_box(&mut kernel, 0.01);
    let c = mint_cylinder(&mut kernel, 0.004, 0.02);
    let s = kernel
        .execute(&GeometryOp::Sphere {
            radius: Value::length(0.005),
        })
        .expect("Sphere should succeed")
        .id;
    let u = kernel
        .execute(&GeometryOp::Union { left: a, right: c })
        .expect("Union should succeed")
        .id;
    let ids = [a, c, s, u];
    assert_eq!(kernel.shape_count(), ids.len(), "every shape is resident");

    for id in ids {
        let before = kernel.shape_count();
        let released = kernel.release(id);
        assert!(released.is_ok(), "releasing resident {id:?}: {released:?}");
        assert_eq!(
            kernel.shape_count(),
            before - 1,
            "releasing {id:?} frees exactly one resident shape"
        );
    }
    assert_eq!(kernel.shape_count(), 0, "every shape has been released");
}

/// A released handle is refused by every call that names it, a second
/// release included, and never dereferenced; its sibling stays live and id
/// minting never reuses the released id.
#[test]
fn a_released_handle_is_refused_everywhere_and_a_second_release_is_an_error() {
    let mut kernel = OcctKernel::new();
    let b = mint_box(&mut kernel, 0.01);
    let s = mint_box(&mut kernel, 0.02);

    let released = kernel.release(b);
    assert!(released.is_ok(), "releasing resident {b:?}: {released:?}");

    let volume = kernel.query(&GeometryQuery::Volume(b));
    assert!(
        matches!(volume, Err(QueryError::InvalidHandle(id)) if id == b),
        "a query of a released handle is refused; got {volume:?}"
    );
    let mesh = kernel.tessellate(b, 1e-4);
    assert!(
        matches!(mesh, Err(TessError::InvalidHandle(id)) if id == b),
        "tessellating a released handle is refused; got {mesh:?}"
    );
    let mut written = Vec::new();
    let exported = kernel.export(b, ExportFormat::Step, &mut written);
    assert!(
        matches!(exported, Err(ExportError::InvalidHandle(id)) if id == b),
        "exporting a released handle is refused; got {exported:?}"
    );
    let union = kernel.execute(&GeometryOp::Union { left: b, right: s });
    assert!(
        matches!(union, Err(GeometryError::InvalidReference(id)) if id == b),
        "an op reading a released handle is refused; got {union:?}"
    );
    assert_eq!(kernel.repr_of(b), None, "a released handle has no repr");

    let again = kernel.release(b);
    assert!(
        matches!(again, Err(GeometryError::InvalidReference(id)) if id == b),
        "a second release is an error, not a no-op; got {again:?}"
    );
    let never_minted = GeometryHandleId(u64::MAX);
    let unknown = kernel.release(never_minted);
    assert!(
        matches!(unknown, Err(GeometryError::InvalidReference(id)) if id == never_minted),
        "releasing a never-minted id is an error; got {unknown:?}"
    );

    assert_relatively_equal(
        real_answer(&kernel, GeometryQuery::Volume(s)),
        0.02_f64.powi(3),
        "the live sibling's volume",
    );
    let later = mint_box(&mut kernel, 0.01);
    assert!(
        later.0 > b.0.max(s.0),
        "id minting continues past every earlier id: minted {later:?} after {b:?} and {s:?}"
    );
}

/// A handle freed by `reset` is no longer resident, so releasing it
/// afterwards is an error like any other non-resident release.
#[test]
fn releasing_a_handle_freed_by_reset_is_an_error() {
    let mut kernel = OcctKernel::new();
    let b = mint_box(&mut kernel, 0.01);
    kernel.reset();

    let released = kernel.release(b);
    assert!(
        matches!(released, Err(GeometryError::InvalidReference(id)) if id == b),
        "releasing a handle reset already freed is an error; got {released:?}"
    );
}

/// Releasing operands leaves the boolean results built from them intact,
/// although the results share sub-shapes with them; releasing a result leaves
/// its operands intact.
#[test]
fn releasing_operands_leaves_results_that_share_their_sub_shapes_intact() {
    let mut kernel = OcctKernel::new();
    let a = mint_box(&mut kernel, 0.01);
    let c = mint_cylinder(&mut kernel, 0.004, 0.02);
    let u = kernel
        .execute(&GeometryOp::Union { left: a, right: c })
        .expect("Union should succeed")
        .id;
    let d = kernel
        .execute(&GeometryOp::Difference { left: a, right: c })
        .expect("Difference should succeed")
        .id;
    let union_volume = real_answer(&kernel, GeometryQuery::Volume(u));
    let difference_volume = real_answer(&kernel, GeometryQuery::Volume(d));

    for operand in [a, c] {
        let released = kernel.release(operand);
        assert!(
            released.is_ok(),
            "releasing operand {operand:?}: {released:?}"
        );
    }

    assert_relatively_equal(
        real_answer(&kernel, GeometryQuery::Volume(u)),
        union_volume,
        "the union's volume",
    );
    assert_relatively_equal(
        real_answer(&kernel, GeometryQuery::Volume(d)),
        difference_volume,
        "the difference's volume",
    );
    let mesh = kernel
        .tessellate(u, 1e-4)
        .expect("the union still tessellates after its operands are released");
    if let Err(violation) = mesh.validate(0.0) {
        panic!("the union's mesh must satisfy the mesh contract: {violation:?}");
    }
    let faces = kernel
        .extract_faces(u)
        .expect("the union's faces still extract after its operands are released");
    assert!(!faces.is_empty(), "the union has faces");

    let a2 = mint_box(&mut kernel, 0.01);
    let c2 = mint_cylinder(&mut kernel, 0.004, 0.02);
    let u2 = kernel
        .execute(&GeometryOp::Union {
            left: a2,
            right: c2,
        })
        .expect("Union should succeed")
        .id;
    let box_volume = real_answer(&kernel, GeometryQuery::Volume(a2));
    let cylinder_volume = real_answer(&kernel, GeometryQuery::Volume(c2));

    let released = kernel.release(u2);
    assert!(released.is_ok(), "releasing the union {u2:?}: {released:?}");

    assert_relatively_equal(
        real_answer(&kernel, GeometryQuery::Volume(a2)),
        box_volume,
        "the box operand's volume",
    );
    assert_relatively_equal(
        real_answer(&kernel, GeometryQuery::Volume(c2)),
        cylinder_volume,
        "the cylinder operand's volume",
    );
}

/// Releasing a body leaves the sub-shapes extracted from it resident and
/// answering, and drops the body's extraction caches: extracting from the
/// released body is refused rather than served from the cache.
#[test]
fn releasing_a_body_keeps_its_extracted_sub_shapes_and_drops_its_extraction_cache() {
    let mut kernel = OcctKernel::new();
    let b = mint_box(&mut kernel, 0.01);
    let faces = kernel.extract_faces(b).expect("extract_faces on the box");
    let edges = kernel.extract_edges(b).expect("extract_edges on the box");
    let vertices = kernel
        .extract_vertices(b)
        .expect("extract_vertices on the box");
    let areas: Vec<f64> = faces
        .iter()
        .map(|face| real_answer(&kernel, GeometryQuery::SurfaceArea(*face)))
        .collect();

    let released = kernel.release(b);
    assert!(released.is_ok(), "releasing the body {b:?}: {released:?}");

    for (face, area) in faces.iter().zip(&areas) {
        assert_relatively_equal(
            real_answer(&kernel, GeometryQuery::SurfaceArea(*face)),
            *area,
            "an extracted face's area",
        );
    }
    assert_eq!(
        kernel.shape_count(),
        faces.len() + edges.len() + vertices.len(),
        "only the body was freed; every extracted sub-shape stays resident"
    );
    for (kind, extracted) in [
        ("faces", kernel.extract_faces(b)),
        ("edges", kernel.extract_edges(b)),
        ("vertices", kernel.extract_vertices(b)),
    ] {
        assert!(
            matches!(extracted, Err(QueryError::InvalidHandle(id)) if id == b),
            "release must drop the body's {kind} cache, so extracting from it \
             reports InvalidHandle; got {extracted:?}"
        );
    }
}

/// A released extracted face stays listed in its body's extraction cache, so
/// re-extraction returns the same ids, but it is refused everywhere it is
/// named, a sub-shape selection included. The selection refusal is the one a
/// cache-membership lookup alone would miss.
#[test]
fn a_released_sub_shape_is_refused_in_selections_and_re_extraction_stays_stable() {
    let mut kernel = OcctKernel::new();
    let b = mint_box(&mut kernel, 0.01);
    let faces = kernel.extract_faces(b).expect("extract_faces on the box");
    let released = kernel.release(faces[0]);
    assert!(
        released.is_ok(),
        "releasing the face {:?}: {released:?}",
        faces[0]
    );

    assert_eq!(
        kernel
            .extract_faces(b)
            .expect("re-extraction on the live box"),
        faces,
        "re-extraction returns the same ids after a child is released"
    );
    let area = kernel.query(&GeometryQuery::SurfaceArea(faces[0]));
    assert!(
        matches!(area, Err(QueryError::InvalidHandle(id)) if id == faces[0]),
        "a query of the released face is refused; got {area:?}"
    );
    let owner = kernel.query(&GeometryQuery::OwnerBody(faces[0]));
    assert!(
        matches!(owner, Err(QueryError::QueryFailed(_))),
        "the released face has no recorded owner; got {owner:?}"
    );
    let shell_open_at = |face: GeometryHandleId| GeometryOp::Shell {
        target: b,
        thickness: Value::length(0.001),
        faces_to_remove: vec![],
        open_face_handles: vec![face],
    };
    let shelled = kernel.execute(&shell_open_at(faces[0]));
    assert!(
        matches!(shelled, Err(GeometryError::InvalidReference(id)) if id == faces[0]),
        "naming the released face in a selection is refused; got {shelled:?}"
    );

    let control = kernel.execute(&shell_open_at(faces[1]));
    assert!(
        control.is_ok(),
        "the same Shell naming a live face succeeds; got {control:?}"
    );
}
