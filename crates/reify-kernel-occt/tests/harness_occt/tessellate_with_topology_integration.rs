//! BT1/BT2 of `docs/prds/v0_6/meshing-service.md` §6 against real OCCT: the
//! topology side channel's counts match `extract_*`, every regular edge's
//! nodes are shared by exactly its faces, seams and poles are typed, and the
//! welded mesh has no two nodes at one position and is closed wherever the
//! body is.

#![cfg(has_occt)]

use std::collections::BTreeSet;

use reify_ir::{
    EdgeKind, GeometryError, GeometryHandleId, GeometryKernel, GeometryOp, Mesh, TessellatedBody,
    TopologyInvariant, Value,
};
use reify_kernel_occt::{OcctKernel, OcctKernelHandle, Transform3};

const TOLERANCE: f64 = 1e-4;

/// A quarter turn about x, then a shift along x clear of every fixture.
const QUARTER_TURN_AND_SHIFT: Transform3 = Transform3 {
    qw: std::f64::consts::FRAC_1_SQRT_2,
    qx: std::f64::consts::FRAC_1_SQRT_2,
    qy: 0.0,
    qz: 0.0,
    tx: 0.05,
    ty: 0.0,
    tz: 0.0,
};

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

/// One planar face, no solid: every edge is a free edge.
fn rectangle_face(execute: &mut Execute) -> GeometryHandleId {
    execute(&GeometryOp::RectangleProfile {
        width: Value::Real(0.02),
        height: Value::Real(0.01),
    })
}

fn execute_on(kernel: &mut OcctKernel) -> impl FnMut(&GeometryOp) -> GeometryHandleId + '_ {
    move |op: &GeometryOp| kernel.execute(op).expect("fixture op").id
}

/// `source` again, differing from it only by a non-identity location.
fn located_copy(kernel: &mut OcctKernel, source: GeometryHandleId) -> GeometryHandleId {
    let located = kernel
        .apply_transform_to_handle(source, &QUARTER_TURN_AND_SHIFT)
        .expect("apply_transform_to_handle");
    assert!(
        kernel
            .shapes_share_tshape(source, located)
            .expect("shapes_share_tshape"),
        "the located copy shares its source's TShape"
    );
    located
}

/// A seam polygon read through a located face's triangulation.
fn located_cylinder(kernel: &mut OcctKernel) -> GeometryHandleId {
    let source = cylinder(&mut execute_on(kernel));
    located_copy(kernel, source)
}

/// Two disjoint solids in one compound, the second at a non-identity
/// location.
fn block_and_located_copy(kernel: &mut OcctKernel) -> GeometryHandleId {
    let block = filleted_block(&mut execute_on(kernel));
    let copy = located_copy(kernel, block);
    kernel
        .make_compound(&[block, copy])
        .expect("make_compound")
        .id
}

/// What the kernel reports about a shape through its other entry points.
struct Extracted {
    faces: usize,
    edges: usize,
    vertices: usize,
    tessellated_triangles: usize,
}

/// One body for `OcctKernel`'s inherent methods and the trait's, which
/// share names but no trait.
macro_rules! extracted {
    ($kernel:ident, $h:expr) => {
        Extracted {
            faces: $kernel.extract_faces($h).expect("extract_faces").len(),
            edges: $kernel.extract_edges($h).expect("extract_edges").len(),
            vertices: $kernel
                .extract_vertices($h)
                .expect("extract_vertices")
                .len(),
            tessellated_triangles: $kernel
                .tessellate($h, TOLERANCE)
                .expect("tessellate")
                .indices
                .len()
                / 3,
        }
    };
}

fn body_direct(build: Fixture) -> (TessellatedBody, Extracted) {
    body_built_by(|kernel| build(&mut execute_on(kernel)))
}

/// For fixtures that need `OcctKernel`'s inherent methods as well as ops.
fn body_built_by(
    build: impl FnOnce(&mut OcctKernel) -> GeometryHandleId,
) -> (TessellatedBody, Extracted) {
    let (mut kernel, h, body) = built(build);
    (body, extracted!(kernel, h))
}

/// The kernel holding the fixture `build` makes, the fixture's handle, and
/// its body.
fn built(
    build: impl FnOnce(&mut OcctKernel) -> GeometryHandleId,
) -> (OcctKernel, GeometryHandleId, TessellatedBody) {
    let mut kernel = OcctKernel::new();
    let h = build(&mut kernel);
    let body = kernel
        .tessellate_with_topology(h, TOLERANCE)
        .expect("tessellate_with_topology");
    (kernel, h, body)
}

/// What BT1 expects of a fixture beyond the counts `extract_*` give.
#[derive(Clone, Copy)]
struct Expected {
    solids: usize,
    /// Every regular edge bounds two faces and the mesh is closed. An open
    /// body's free edges bound one face, and its mesh has a boundary.
    closed: bool,
}

const ONE_SOLID: Expected = Expected {
    solids: 1,
    closed: true,
};

/// BT1's checks for one fixture.
fn assert_bt1(name: &str, body: &TessellatedBody, extracted: &Extracted, expected: Expected) {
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
    assert_eq!(
        topology.solids.len(),
        expected.solids,
        "{name}: solid count"
    );
    if expected.solids > 0 {
        let mut listings: Vec<u32> = topology
            .solids
            .iter()
            .flat_map(|faces| faces.iter().copied().collect::<BTreeSet<u32>>())
            .collect();
        listings.sort_unstable();
        assert_eq!(
            listings,
            (0..face_count).collect::<Vec<u32>>(),
            "{name}: each face lies on exactly one solid"
        );
    }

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

    let touching = topology.faces_touching_each_node(mesh);
    let vertex_nodes: BTreeSet<u32> = topology.vertices.iter().copied().collect();
    for (edge, path) in topology.edges.iter().enumerate() {
        if path.kind != EdgeKind::Regular {
            continue;
        }
        let bounded = path.faces.len();
        assert!(
            bounded == 2 || (!expected.closed && bounded == 1),
            "{name}: regular edge {edge} bounds {bounded} faces"
        );
        let mut listed = path.faces.clone();
        listed.sort_unstable();
        for &node in path
            .nodes
            .iter()
            .filter(|node| !vertex_nodes.contains(node))
        {
            assert_eq!(
                touching.faces_of(node),
                listed,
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
    if expected.closed
        && let Err(violation) = mesh.validate(0.0)
    {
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

/// Far below the gap between any two distinct vertices or edges of a
/// fixture, far above the float cast of a node's position.
const ON_VERTEX_OR_EDGE: f64 = 1e-6;

/// A curved face's triangle sits at most the linear deflection off its
/// surface; any other face is a sizeable fraction of a fixture's smallest
/// feature away.
const ON_FACE: f64 = TOLERANCE;

fn node_position(mesh: &Mesh, node: u32) -> [f64; 3] {
    let start = node as usize * 3;
    std::array::from_fn(|axis| f64::from(mesh.vertices[start + axis]))
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(p, q)| (p - q).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn distance_to_shape(kernel: &OcctKernel, shape: GeometryHandleId, point: [f64; 3]) -> f64 {
    let [x, y, z] = point;
    let closest = kernel
        .closest_point_on_shape(shape, x, y, z)
        .expect("closest_point_on_shape");
    distance(point, closest)
}

/// Each point of `a` is within `tolerance` of a point of `b`, and back.
fn same_points(a: &[[f64; 3]], b: &[[f64; 3]], tolerance: f64) -> bool {
    let covered = |from: &[[f64; 3]], to: &[[f64; 3]]| {
        from.iter()
            .all(|&p| to.iter().any(|&q| distance(p, q) < tolerance))
    };
    covered(a, b) && covered(b, a)
}

/// Ordinal `i` names `extract_*()[i]`, not merely an entity of the same
/// kind: each vertex's node sits at that vertex, each edge's path runs along
/// that edge and ends at its vertices, and each face's triangles lie on that
/// face.
fn assert_ordinals_name_extracted_entities(
    name: &str,
    kernel: &mut OcctKernel,
    h: GeometryHandleId,
    body: &TessellatedBody,
) {
    let TessellatedBody { mesh, topology } = body;

    let vertices = kernel.extract_vertices(h).expect("extract_vertices");
    for (vertex, (&node, &handle)) in topology.vertices.iter().zip(&vertices).enumerate() {
        let point = kernel.vertex_point(handle).expect("vertex_point");
        let off = distance(node_position(mesh, node), point);
        assert!(
            off < ON_VERTEX_OR_EDGE,
            "{name}: vertex {vertex}'s node is {off} m from extract_vertices()[{vertex}]"
        );
    }

    let edges = kernel.extract_edges(h).expect("extract_edges");
    for (edge, (path, &handle)) in topology.edges.iter().zip(&edges).enumerate() {
        let edge_vertices: Vec<[f64; 3]> = kernel
            .extract_vertices(handle)
            .expect("extract_vertices of an edge")
            .into_iter()
            .map(|vertex| kernel.vertex_point(vertex).expect("vertex_point"))
            .collect();
        let path_ends = [path.nodes[0], path.nodes[path.nodes.len() - 1]]
            .map(|node| node_position(mesh, node));
        assert!(
            same_points(&path_ends, &edge_vertices, ON_VERTEX_OR_EDGE),
            "{name}: edge {edge}'s path ends {path_ends:?} are not the vertices \
             {edge_vertices:?} of extract_edges()[{edge}]"
        );
        for &node in &path.nodes {
            let off = distance_to_shape(kernel, handle, node_position(mesh, node));
            assert!(
                off < ON_VERTEX_OR_EDGE,
                "{name}: edge {edge}'s node {node} is {off} m from extract_edges()[{edge}]"
            );
        }
    }

    let faces = kernel.extract_faces(h).expect("extract_faces");
    let triangles = mesh.indices.chunks_exact(3).zip(&topology.face_of_triangle);
    for (triangle, (corners, &face)) in triangles.enumerate() {
        let [a, b, c] = [0, 1, 2].map(|corner| node_position(mesh, corners[corner]));
        let centroid = std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);
        let off = distance_to_shape(kernel, faces[face as usize], centroid);
        assert!(
            off < ON_FACE,
            "{name}: triangle {triangle} is {off} m from extract_faces()[{face}]"
        );
    }
}

fn edges_of_kind(body: &TessellatedBody, kind: EdgeKind) -> Vec<usize> {
    (0..body.topology.edges.len())
        .filter(|&edge| body.topology.edges[edge].kind == kind)
        .collect()
}

#[test]
fn filleted_block_side_channel_matches_extract() {
    let (body, extracted) = body_direct(filleted_block);
    assert_bt1("filleted block", &body, &extracted, ONE_SOLID);
}

#[test]
fn plate_with_hole_side_channel_matches_extract() {
    let (body, extracted) = body_direct(plate_with_hole);
    assert_bt1("plate with a hole", &body, &extracted, ONE_SOLID);
    assert_eq!(
        edges_of_kind(&body, EdgeKind::Seam).len(),
        1,
        "the hole wall's seam"
    );
}

#[test]
fn cylinder_side_channel_types_its_seam() {
    let (body, extracted) = body_direct(cylinder);
    assert_bt1("cylinder", &body, &extracted, ONE_SOLID);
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
    assert_bt1("sphere", &body, &extracted, ONE_SOLID);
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
fn located_cylinder_side_channel_matches_extract() {
    let (body, extracted) = body_built_by(located_cylinder);
    assert_bt1("located cylinder", &body, &extracted, ONE_SOLID);
    assert_eq!(edges_of_kind(&body, EdgeKind::Seam).len(), 1);
}

#[test]
fn two_solid_side_channel_lists_each_face_on_one_solid() {
    let (body, extracted) = body_built_by(block_and_located_copy);
    let two_solids = Expected {
        solids: 2,
        closed: true,
    };
    assert_bt1("block and its located copy", &body, &extracted, two_solids);
}

#[test]
fn ordinals_name_the_extracted_entities() {
    let fixtures: [(&str, Fixture); 2] = [
        ("filleted block", filleted_block),
        ("cylinder", cylinder),
    ];
    for (name, build) in fixtures {
        let (mut kernel, h, body) = built(|kernel| build(&mut execute_on(kernel)));
        assert_ordinals_name_extracted_entities(name, &mut kernel, h, &body);
        // TEMP measurement
        {
            let TessellatedBody { mesh, topology } = &body;
            let vs = kernel.extract_vertices(h).unwrap();
            let mv = topology.vertices.iter().zip(&vs).map(|(&n, &v)| distance(node_position(mesh, n), kernel.vertex_point(v).unwrap())).fold(0.0, f64::max);
            let es = kernel.extract_edges(h).unwrap();
            let me = topology.edges.iter().zip(&es).flat_map(|(p, &e)| p.nodes.iter().map(move |&n| (n, e))).map(|(n, e)| distance_to_shape(&kernel, e, node_position(mesh, n))).fold(0.0, f64::max);
            let fs = kernel.extract_faces(h).unwrap();
            let mf = mesh.indices.chunks_exact(3).zip(&topology.face_of_triangle).map(|(c, &f)| { let [a,b,cc] = [0,1,2].map(|k| node_position(mesh, c[k])); let cen = std::array::from_fn(|ax| (a[ax]+b[ax]+cc[ax])/3.0); distance_to_shape(&kernel, fs[f as usize], cen)}).fold(0.0, f64::max);
            eprintln!("MEASURE {name}: vertex {mv:e} edge {me:e} face {mf:e} tris {} edges {} verts {} faces {}", topology.face_of_triangle.len(), topology.edges.len(), topology.vertices.len(), fs.len());
        }
        for mutation in 0..3 {
            let mut m = body.clone();
            match mutation {
                0 => m.topology.vertices.rotate_left(1),
                1 => m.topology.edges.rotate_left(1),
                _ => { let n = m.topology.face_count(); for f in &mut m.topology.face_of_triangle { *f = (*f + 1) % n; } }
            }
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| assert_ordinals_name_extracted_entities(name, &mut kernel, h, &m)));
            eprintln!("MUTATION {name} {mutation}: caught={}", r.is_err());
        }
    }
}

/// Two boxes sharing a partition face, whose four edges each lie on three
/// faces: the weld succeeds and `validate` refuses the value, typed.
#[cfg(feature = "test-fixtures")]
#[test]
fn edge_on_three_faces_fails_typed() {
    use reify_ir::TopologyBuildError;

    let mut kernel = OcctKernel::new();
    let h = kernel.store_closed_nonmanifold_shell_for_test();
    match kernel.tessellate_with_topology(h, TOLERANCE) {
        Err(GeometryError::TopologyBuildFailed {
            kernel: "occt",
            error: TopologyBuildError::Invalid(TopologyInvariant::EdgeFaceCountOutOfRange {
                faces,
                ..
            }),
        }) => assert_eq!(faces.len(), 3, "the offending edge's faces: {faces:?}"),
        other => panic!(
            "expected TopologyBuildFailed(Invalid(EdgeFaceCountOutOfRange)), got {:?}",
            other.map(|body| body.topology.face_count())
        ),
    }
}

#[test]
fn bare_face_side_channel_has_free_edges_and_no_solid() {
    let (body, extracted) = body_direct(rectangle_face);
    let open_face = Expected {
        solids: 0,
        closed: false,
    };
    assert_bt1("rectangle face", &body, &extracted, open_face);
    assert_eq!(body.topology.edges.len(), 4);
    for (edge, path) in body.topology.edges.iter().enumerate() {
        assert_eq!(path.faces, [0], "free edge {edge} bounds the one face");
    }
}

#[test]
fn out_of_range_face_ordinal_on_a_real_body_is_named() {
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
        assert_bt1(name, &body, &extracted!(kernel, h), ONE_SOLID);
    }

    let unknown = kernel.tessellate_with_topology(GeometryHandleId(999_999), TOLERANCE);
    assert!(
        matches!(unknown, Err(GeometryError::InvalidReference(_))),
        "an unknown handle is an invalid reference, got {:?}",
        unknown.map(|body| body.topology.face_count())
    );
}
