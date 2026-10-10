//! BT1/BT2 of `docs/prds/v0_6/meshing-service.md` §6 against real OCCT: the
//! topology side channel's counts match `extract_*`, every regular edge's
//! nodes are shared by exactly its faces, seams and poles are typed, and the
//! welded mesh is closed with no two nodes at one position.

#![cfg(has_occt)]

use std::collections::BTreeSet;

use reify_ir::{
    EdgeKind, GeometryError, GeometryHandleId, GeometryKernel, GeometryOp, TessellatedBody,
    TopologyInvariant, Value,
};
use reify_kernel_occt::{OcctKernel, OcctKernelHandle};

const TOLERANCE: f64 = 1e-4;

type Execute<'a> = dyn FnMut(&GeometryOp) -> GeometryHandleId + 'a;

/// Builds one fixture shape through whatever kernel `Execute` drives.
type Fixture = fn(&mut Execute) -> GeometryHandleId;

fn filleted_block(execute: &mut Execute) -> GeometryHandleId {
    let block = execute(&GeometryOp::Box {
        width: Value::Real(0.02),
        height: Value::Real(0.01),
        depth: Value::Real(0.008),
    });
    execute(&GeometryOp::Fillet {
        target: block,
        edges: vec![],
        radius: Value::Real(0.002),
    })
}

/// The plate overshoots the hole's cylinder on both faces, so the hole goes
/// through with no coplanar end faces.
fn plate_with_hole(execute: &mut Execute) -> GeometryHandleId {
    let plate = execute(&GeometryOp::Box {
        width: Value::Real(0.2),
        height: Value::Real(0.05),
        depth: Value::Real(0.005),
    });
    let cylinder = execute(&GeometryOp::Cylinder {
        radius: Value::Real(0.005),
        height: Value::Real(0.01),
    });
    let hole = execute(&GeometryOp::Translate {
        target: cylinder,
        dx: 0.0,
        dy: 0.0,
        dz: -0.005,
    });
    execute(&GeometryOp::Difference {
        left: plate,
        right: hole,
    })
}

fn cylinder(execute: &mut Execute) -> GeometryHandleId {
    execute(&GeometryOp::Cylinder {
        radius: Value::Real(0.005),
        height: Value::Real(0.01),
    })
}

fn sphere(execute: &mut Execute) -> GeometryHandleId {
    execute(&GeometryOp::Sphere {
        radius: Value::Real(0.008),
    })
}

/// What the kernel reports about a shape through its other entry points.
struct Extracted {
    faces: usize,
    edges: usize,
    vertices: usize,
    tessellated_triangles: usize,
}

fn extracted_direct(kernel: &mut OcctKernel, h: GeometryHandleId) -> Extracted {
    Extracted {
        faces: kernel.extract_faces(h).expect("extract_faces").len(),
        edges: kernel.extract_edges(h).expect("extract_edges").len(),
        vertices: kernel.extract_vertices(h).expect("extract_vertices").len(),
        tessellated_triangles: kernel
            .tessellate(h, TOLERANCE)
            .expect("tessellate")
            .indices
            .len()
            / 3,
    }
}

fn body_direct(build: Fixture) -> (TessellatedBody, Extracted) {
    let mut kernel = OcctKernel::new();
    let h = build(&mut |op: &GeometryOp| kernel.execute(op).expect("fixture op").id);
    let body = kernel
        .tessellate_with_topology(h, TOLERANCE)
        .expect("tessellate_with_topology");
    let extracted = extracted_direct(&mut kernel, h);
    (body, extracted)
}

fn extracted_through_trait(kernel: &mut dyn GeometryKernel, h: GeometryHandleId) -> Extracted {
    Extracted {
        faces: kernel.extract_faces(h).expect("extract_faces").len(),
        edges: kernel.extract_edges(h).expect("extract_edges").len(),
        vertices: kernel.extract_vertices(h).expect("extract_vertices").len(),
        tessellated_triangles: kernel
            .tessellate(h, TOLERANCE)
            .expect("tessellate")
            .indices
            .len()
            / 3,
    }
}

fn faces_touching_each_node(body: &TessellatedBody) -> Vec<BTreeSet<u32>> {
    let mut touching = vec![BTreeSet::new(); body.mesh.vertices.len() / 3];
    for (corners, &face) in body
        .mesh
        .indices
        .chunks_exact(3)
        .zip(&body.topology.face_of_triangle)
    {
        for &corner in corners {
            touching[corner as usize].insert(face);
        }
    }
    touching
}

/// BT1's checks for one fixture.
fn assert_bt1(name: &str, body: &TessellatedBody, extracted: &Extracted) {
    let topology = &body.topology;
    let mesh = &body.mesh;
    let face_count = topology.face_count();

    assert_eq!(face_count as usize, extracted.faces, "{name}: face count");
    assert_eq!(topology.edges.len(), extracted.edges, "{name}: edge count");
    assert_eq!(
        topology.vertices.len(),
        extracted.vertices,
        "{name}: vertex count"
    );
    assert_eq!(topology.solids.len(), 1, "{name}: one solid");
    let solid_faces: BTreeSet<u32> = topology.solids[0].iter().copied().collect();
    assert_eq!(
        solid_faces,
        (0..face_count).collect(),
        "{name}: the solid lists every face"
    );

    assert_eq!(
        topology.face_of_triangle.len(),
        mesh.indices.len() / 3,
        "{name}: one face ordinal per triangle"
    );
    let owning_faces: BTreeSet<u32> = topology.face_of_triangle.iter().copied().collect();
    assert_eq!(
        owning_faces,
        (0..face_count).collect(),
        "{name}: every face ordinal is in range and owns a triangle"
    );

    let touching = faces_touching_each_node(body);
    let vertex_nodes: BTreeSet<u32> = topology.vertices.iter().copied().collect();
    for (edge, path) in topology.edges.iter().enumerate() {
        if path.kind != EdgeKind::Regular {
            continue;
        }
        assert_eq!(
            path.faces.len(),
            2,
            "{name}: regular edge {edge} has two faces"
        );
        let listed: BTreeSet<u32> = path.faces.iter().copied().collect();
        for &node in path
            .nodes
            .iter()
            .filter(|node| !vertex_nodes.contains(node))
        {
            assert_eq!(
                touching[node as usize], listed,
                "{name}: regular edge {edge} node {node} is shared by exactly its faces"
            );
        }
    }

    assert!(mesh.normals.is_none(), "{name}: no normals");
    assert_eq!(
        topology.validate(mesh),
        Ok(()),
        "{name}: topology validates"
    );
    if let Err(violation) = mesh.validate(0.0) {
        panic!("{name}: the welded mesh satisfies the mesh contract: {violation:?}");
    }
    assert!(
        mesh.weldedness(0.0).raw_welded,
        "{name}: no two nodes share a position"
    );
    assert_eq!(
        mesh.indices.len() / 3,
        extracted.tessellated_triangles,
        "{name}: the same triangles as tessellate"
    );
}

fn edges_of_kind(body: &TessellatedBody, kind: EdgeKind) -> Vec<usize> {
    (0..body.topology.edges.len())
        .filter(|&edge| body.topology.edges[edge].kind == kind)
        .collect()
}

#[test]
fn filleted_block_side_channel_matches_extract() {
    let (body, extracted) = body_direct(filleted_block);
    assert_bt1("filleted block", &body, &extracted);
}

#[test]
fn plate_with_hole_side_channel_matches_extract() {
    let (body, extracted) = body_direct(plate_with_hole);
    assert_bt1("plate with a hole", &body, &extracted);
    assert_eq!(
        edges_of_kind(&body, EdgeKind::Seam).len(),
        1,
        "the hole wall's seam"
    );
}

#[test]
fn cylinder_side_channel_types_its_seam() {
    let (body, extracted) = body_direct(cylinder);
    assert_bt1("cylinder", &body, &extracted);
    assert_eq!(
        (extracted.faces, extracted.edges, extracted.vertices),
        (3, 3, 2)
    );
    let seams = edges_of_kind(&body, EdgeKind::Seam);
    assert_eq!(seams.len(), 1);
    assert_eq!(body.topology.edges[seams[0]].faces.len(), 1);
}

#[test]
fn sphere_side_channel_types_its_seam_and_poles() {
    let (body, extracted) = body_direct(sphere);
    assert_bt1("sphere", &body, &extracted);
    assert_eq!(edges_of_kind(&body, EdgeKind::Seam).len(), 1);
    let poles = edges_of_kind(&body, EdgeKind::Degenerate);
    assert_eq!(poles.len(), 2);
    for pole in poles {
        let nodes = &body.topology.edges[pole].nodes;
        assert_eq!(nodes.len(), 1, "pole edge {pole} is one node");
        assert!(
            body.topology.vertices.contains(&nodes[0]),
            "pole edge {pole}'s node is a vertex node"
        );
    }
}

#[test]
fn out_of_range_face_ordinal_is_named() {
    let (mut body, _) = body_direct(filleted_block);
    let face_count = body.topology.face_count();
    body.topology.face_of_triangle[0] = face_count;
    assert_eq!(
        body.topology.validate(&body.mesh),
        Err(TopologyInvariant::FaceOrdinalOutOfRange {
            triangle: 0,
            ordinal: face_count,
            face_count,
        })
    );
}

/// The path δ and ε consume: the actor handle behind the trait.
#[test]
fn handle_trait_path_matches_direct_kernel() {
    let mut handle = OcctKernelHandle::spawn();
    let kernel: &mut dyn GeometryKernel = &mut handle;
    let fixtures: [(&str, Fixture); 2] = [
        ("plate with a hole", plate_with_hole),
        ("cylinder", cylinder),
    ];
    for (name, build) in fixtures {
        let h = build(&mut |op: &GeometryOp| kernel.execute(op).expect("fixture op").id);
        let body = kernel
            .tessellate_with_topology(h, TOLERANCE)
            .unwrap_or_else(|e| panic!("{name}: tessellate_with_topology through the handle: {e}"));
        let extracted = extracted_through_trait(kernel, h);
        assert_bt1(name, &body, &extracted);
    }

    let unknown = kernel.tessellate_with_topology(GeometryHandleId(999_999), TOLERANCE);
    assert!(
        matches!(unknown, Err(GeometryError::InvalidReference(_))),
        "an unknown handle is an invalid reference, got {:?}",
        unknown.map(|body| body.topology.face_count())
    );
}
