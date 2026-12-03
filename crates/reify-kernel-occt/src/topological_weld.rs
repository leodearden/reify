//! The topological weld: OCCT's per-face triangulations and edge polygons
//! (`ffi::TopologyTessResult`) into one [`TessellatedBody`] whose faces share
//! nodes through their edges, never through a distance tolerance.

use reify_ir::{
    BoundaryTopology, EdgeKind, EdgePath, GeometryError, Mesh, TessellatedBody, TopologyBuildError,
};

use crate::ffi::ffi;

/// [`weld`] as the OCCT kernel reports it: a failure becomes
/// [`GeometryError::TopologyBuildFailed`] naming this kernel, keeping the
/// typed [`TopologyBuildError`] and its ordinals.
pub(crate) fn tessellated_body(
    raw: ffi::TopologyTessResult,
) -> Result<TessellatedBody, GeometryError> {
    weld(raw).map_err(|error| GeometryError::TopologyBuildFailed {
        kernel: "occt",
        error,
    })
}

/// Welds every face's triangulation to its neighbours through the edge
/// polygons they share, then checks the result with
/// [`BoundaryTopology::validate`].
///
/// Each edge gets one node path: vertex nodes at its ends, fresh nodes
/// between. Every polygon of the edge, on every face (a seam's face twice),
/// binds its face-local nodes to that path; a degenerate edge binds all of
/// them to its one vertex node. The face-local nodes no edge claims become
/// face-interior nodes, and triangles a collapse made index-degenerate are
/// dropped.
fn weld(raw: ffi::TopologyTessResult) -> Result<TessellatedBody, TopologyBuildError> {
    check_face_blocks(&raw.faces)?;
    check_polygon_nodes(&raw)?;
    let mut welder = Welder::new(&raw);
    let edges = raw
        .edges
        .iter()
        .enumerate()
        .map(|(edge, record)| welder.weld_edge(edge as u32, record))
        .collect::<Result<Vec<_>, _>>()?;
    let local_to_node = welder.bind_face_interiors();
    let (indices, face_of_triangle) = remap_triangles(&raw.faces, &local_to_node);
    let vertices = welder.vertex_nodes()?;
    let body = TessellatedBody {
        mesh: Mesh {
            vertices: welder.positions,
            indices,
            normals: None,
        },
        topology: BoundaryTopology {
            face_of_triangle,
            edges,
            vertices,
            solids: raw.solids.iter().map(|solid| solid.faces.clone()).collect(),
        },
    };
    body.topology.validate(&body.mesh)?;
    Ok(body)
}

fn local_node_count(block: &ffi::FaceTriangulationBlock) -> u32 {
    (block.positions.len() / 3) as u32
}

fn check_face_blocks(faces: &[ffi::FaceTriangulationBlock]) -> Result<(), TopologyBuildError> {
    for (face, block) in faces.iter().enumerate() {
        let face = face as u32;
        if !block.triangulated {
            return Err(TopologyBuildError::FaceNotTriangulated { face });
        }
        check_local_nodes(face, block, &block.triangles)?;
    }
    Ok(())
}

fn check_polygon_nodes(raw: &ffi::TopologyTessResult) -> Result<(), TopologyBuildError> {
    let face_count = raw.faces.len() as u32;
    for (edge, record) in raw.edges.iter().enumerate() {
        for polygon in record.polygons.iter().filter(|polygon| polygon.present) {
            let face = polygon.face;
            let block =
                raw.faces
                    .get(face as usize)
                    .ok_or(TopologyBuildError::PolygonFaceOutOfRange {
                        edge: edge as u32,
                        face,
                        face_count,
                    })?;
            check_local_nodes(face, block, &polygon.nodes)?;
        }
    }
    Ok(())
}

fn check_local_nodes(
    face: u32,
    block: &ffi::FaceTriangulationBlock,
    locals: &[u32],
) -> Result<(), TopologyBuildError> {
    let node_count = local_node_count(block);
    match locals.iter().find(|&&local| local >= node_count) {
        None => Ok(()),
        Some(&face_node) => Err(TopologyBuildError::FaceNodeOutOfRange {
            face,
            face_node,
            node_count,
        }),
    }
}

fn edge_kind(edge: u32, kind: ffi::TopologyEdgeKind) -> Result<EdgeKind, TopologyBuildError> {
    match kind {
        ffi::TopologyEdgeKind::Regular => Ok(EdgeKind::Regular),
        ffi::TopologyEdgeKind::Seam => Ok(EdgeKind::Seam),
        ffi::TopologyEdgeKind::Degenerate => Ok(EdgeKind::Degenerate),
        other => Err(TopologyBuildError::UnknownEdgeKind {
            edge,
            code: other.repr,
        }),
    }
}

/// A degenerate edge collapses to one node whatever its polygons' direction;
/// any other edge's polygons must each know theirs.
fn check_polygons_oriented(
    edge: u32,
    kind: EdgeKind,
    polygons: &[ffi::EdgePolygonBlock],
) -> Result<(), TopologyBuildError> {
    if kind == EdgeKind::Degenerate {
        return Ok(());
    }
    match polygons.iter().find(|polygon| !polygon.oriented) {
        None => Ok(()),
        Some(polygon) => Err(TopologyBuildError::EdgePolygonUnoriented {
            edge,
            face: polygon.face,
        }),
    }
}

/// Every polygon of a degenerate edge has a node; every polygon of any other
/// edge has the same number of nodes as the first, and at least two.
fn check_polygon_node_counts(
    edge: u32,
    kind: EdgeKind,
    polygons: &[ffi::EdgePolygonBlock],
) -> Result<(), TopologyBuildError> {
    let mismatch = |polygon: &ffi::EdgePolygonBlock, expected_nodes: usize| {
        TopologyBuildError::EdgePolygonNodeCount {
            edge,
            face: polygon.face,
            expected_nodes: expected_nodes as u32,
            found_nodes: polygon.nodes.len() as u32,
        }
    };
    if kind == EdgeKind::Degenerate {
        return match polygons.iter().find(|polygon| polygon.nodes.is_empty()) {
            None => Ok(()),
            Some(polygon) => Err(mismatch(polygon, 1)),
        };
    }
    let expected_nodes = polygons[0].nodes.len();
    if expected_nodes < 2 {
        return Err(mismatch(&polygons[0], 2));
    }
    match polygons
        .iter()
        .find(|polygon| polygon.nodes.len() != expected_nodes)
    {
        None => Ok(()),
        Some(polygon) => Err(mismatch(polygon, expected_nodes)),
    }
}

/// The weld's working state for one call: which global node each face-local
/// node is bound to, each vertex's node, and the global positions so far.
struct Welder<'a> {
    faces: &'a [ffi::FaceTriangulationBlock],
    bound: Vec<Vec<Option<u32>>>,
    vertex_node: Vec<Option<u32>>,
    positions: Vec<f32>,
}

impl<'a> Welder<'a> {
    fn new(raw: &'a ffi::TopologyTessResult) -> Self {
        Self {
            faces: &raw.faces,
            bound: raw
                .faces
                .iter()
                .map(|block| vec![None; local_node_count(block) as usize])
                .collect(),
            vertex_node: vec![None; raw.vertex_count as usize],
            positions: Vec::new(),
        }
    }

    /// A new global node at face-local node `local`'s position.
    fn allocate(&mut self, face: u32, local: u32) -> u32 {
        let node = (self.positions.len() / 3) as u32;
        let start = local as usize * 3;
        let position = &self.faces[face as usize].positions[start..start + 3];
        self.positions.extend_from_slice(position);
        node
    }

    /// Many face-local nodes may share a global node; one face-local node may
    /// not be bound to two.
    fn bind(&mut self, face: u32, local: u32, node: u32) -> Result<(), TopologyBuildError> {
        let slot = &mut self.bound[face as usize][local as usize];
        match *slot {
            Some(first) if first != node => Err(TopologyBuildError::NodeClaimedTwice {
                face,
                face_node: local,
                first,
                second: node,
            }),
            _ => {
                *slot = Some(node);
                Ok(())
            }
        }
    }

    /// The vertex's node, allocated at `local`'s position on first sight.
    fn vertex_node(&mut self, vertex: u32, face: u32, local: u32) -> u32 {
        match self.vertex_node[vertex as usize] {
            Some(node) => node,
            None => {
                let node = self.allocate(face, local);
                self.vertex_node[vertex as usize] = Some(node);
                node
            }
        }
    }

    fn weld_edge(
        &mut self,
        edge: u32,
        record: &ffi::TopologyEdgeRecord,
    ) -> Result<EdgePath, TopologyBuildError> {
        let Some(first) = record.polygons.first() else {
            return Err(TopologyBuildError::EdgeOnNoFace { edge });
        };
        if let Some(missing) = record.polygons.iter().find(|polygon| !polygon.present) {
            return Err(TopologyBuildError::EdgePolygonMissing {
                edge,
                face: missing.face,
            });
        }
        let vertex_count = self.vertex_node.len() as u32;
        let out_of_range = [record.first_vertex, record.last_vertex]
            .into_iter()
            .find(|&vertex| vertex >= vertex_count);
        if let Some(vertex) = out_of_range {
            return Err(TopologyBuildError::VertexOrdinalOutOfRange {
                edge,
                vertex,
                vertex_count,
            });
        }
        let kind = edge_kind(edge, record.kind)?;
        check_polygons_oriented(edge, kind, &record.polygons)?;
        check_polygon_node_counts(edge, kind, &record.polygons)?;
        let nodes = match kind {
            EdgeKind::Degenerate => {
                vec![self.vertex_node(record.first_vertex, first.face, first.nodes[0])]
            }
            _ => self.path_nodes(record, first),
        };
        for polygon in &record.polygons {
            for (position, &local) in polygon.nodes.iter().enumerate() {
                let node = match kind {
                    EdgeKind::Degenerate => nodes[0],
                    _ => nodes[position],
                };
                self.bind(polygon.face, local, node)?;
            }
        }
        let faces = record.polygons.iter().map(|polygon| polygon.face);
        Ok(EdgePath::new(nodes, faces, kind))
    }

    /// The path of a non-degenerate edge, in path order: its first vertex's
    /// node, fresh nodes at the first polygon's interior positions, its last
    /// vertex's node.
    fn path_nodes(
        &mut self,
        record: &ffi::TopologyEdgeRecord,
        first: &ffi::EdgePolygonBlock,
    ) -> Vec<u32> {
        let (&start, rest) = first
            .nodes
            .split_first()
            .expect("checked: two or more nodes");
        let (&end, interior) = rest.split_last().expect("checked: two or more nodes");
        let mut nodes = vec![self.vertex_node(record.first_vertex, first.face, start)];
        for &local in interior {
            nodes.push(self.allocate(first.face, local));
        }
        nodes.push(self.vertex_node(record.last_vertex, first.face, end));
        nodes
    }

    /// Binds every face-local node no edge claimed to a fresh face-interior
    /// node (face order, then local order) and returns the complete binding.
    fn bind_face_interiors(&mut self) -> Vec<Vec<u32>> {
        let mut local_to_node = Vec::with_capacity(self.bound.len());
        for face in 0..self.bound.len() {
            let mut nodes = Vec::with_capacity(self.bound[face].len());
            for local in 0..self.bound[face].len() {
                let node = match self.bound[face][local] {
                    Some(node) => node,
                    None => self.allocate(face as u32, local as u32),
                };
                nodes.push(node);
            }
            local_to_node.push(nodes);
        }
        local_to_node
    }

    fn vertex_nodes(&self) -> Result<Vec<u32>, TopologyBuildError> {
        self.vertex_node
            .iter()
            .enumerate()
            .map(|(vertex, node)| {
                node.ok_or(TopologyBuildError::VertexWithoutNode {
                    vertex: vertex as u32,
                })
            })
            .collect()
    }
}

/// Remapped triangles in face order, with the face ordinal of each one
/// emitted; triangles whose corners collapsed onto a repeated node are
/// dropped.
fn remap_triangles(
    faces: &[ffi::FaceTriangulationBlock],
    local_to_node: &[Vec<u32>],
) -> (Vec<u32>, Vec<u32>) {
    let mut indices = Vec::new();
    let mut face_of_triangle = Vec::new();
    for (face, (block, nodes)) in faces.iter().zip(local_to_node).enumerate() {
        for corners in block.triangles.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|corner| nodes[corners[corner] as usize]);
            if a == b || b == c || a == c {
                continue;
            }
            indices.extend_from_slice(&[a, b, c]);
            face_of_triangle.push(face as u32);
        }
    }
    (indices, face_of_triangle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reify_ir::TopologyInvariant;

    fn block(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> ffi::FaceTriangulationBlock {
        ffi::FaceTriangulationBlock {
            triangulated: true,
            positions: positions.iter().flatten().copied().collect(),
            triangles: triangles.iter().flatten().copied().collect(),
        }
    }

    fn polygon(face: u32, nodes: &[u32]) -> ffi::EdgePolygonBlock {
        ffi::EdgePolygonBlock {
            face,
            present: true,
            oriented: true,
            nodes: nodes.to_vec(),
        }
    }

    fn edge(
        kind: ffi::TopologyEdgeKind,
        first_vertex: u32,
        last_vertex: u32,
        polygons: Vec<ffi::EdgePolygonBlock>,
    ) -> ffi::TopologyEdgeRecord {
        ffi::TopologyEdgeRecord {
            kind,
            first_vertex,
            last_vertex,
            polygons,
        }
    }

    fn regular(
        first_vertex: u32,
        last_vertex: u32,
        face: u32,
        nodes: &[u32],
    ) -> ffi::TopologyEdgeRecord {
        edge(
            ffi::TopologyEdgeKind::Regular,
            first_vertex,
            last_vertex,
            vec![polygon(face, nodes)],
        )
    }

    fn one_solid(faces: &[u32]) -> Vec<ffi::SolidFaceList> {
        vec![ffi::SolidFaceList {
            faces: faces.to_vec(),
        }]
    }

    /// The rectangle [0,2]x[0,1] split at x=1 into two faces sharing edge 0
    /// (vertex 1 to vertex 4). Vertices: 0 (0,0), 1 (1,0), 2 (2,0), 3 (0,1),
    /// 4 (1,1), 5 (2,1).
    fn sheet() -> ffi::TopologyTessResult {
        ffi::TopologyTessResult {
            faces: vec![
                block(
                    &[
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [1.0, 0.5, 0.0],
                        [1.0, 1.0, 0.0],
                        [0.0, 1.0, 0.0],
                    ],
                    &[[0, 1, 2], [0, 2, 4], [4, 2, 3]],
                ),
                block(
                    &[
                        [1.0, 0.0, 0.0],
                        [2.0, 0.0, 0.0],
                        [2.0, 1.0, 0.0],
                        [1.0, 1.0, 0.0],
                        [1.0, 0.5, 0.0],
                    ],
                    &[[0, 1, 4], [4, 1, 2], [4, 2, 3]],
                ),
            ],
            edges: vec![
                edge(
                    ffi::TopologyEdgeKind::Regular,
                    1,
                    4,
                    vec![polygon(0, &[1, 2, 3]), polygon(1, &[0, 4, 3])],
                ),
                regular(0, 1, 0, &[0, 1]),
                regular(1, 2, 1, &[0, 1]),
                regular(2, 5, 1, &[1, 2]),
                regular(5, 4, 1, &[2, 3]),
                regular(4, 3, 0, &[3, 4]),
                regular(3, 0, 0, &[4, 0]),
            ],
            vertex_count: 6,
            solids: one_solid(&[0, 1]),
        }
    }

    /// An open tube: one periodic face, u in three steps around the unit
    /// circle, v from z=0 to z=1. Locals 0..=3 run round the bottom (3 is
    /// u=2π, the seam's far side of 0), 4..=7 round the top. Edge 0 is the
    /// seam (vertex 0 at the bottom to vertex 1 at the top), met on both
    /// sides; edges 1 and 2 are the closed bottom and top circles.
    fn tube() -> ffi::TopologyTessResult {
        let ring = |z: f32| {
            [0.0f32, 1.0, 2.0, 0.0].map(|step| {
                let u = step * std::f32::consts::TAU / 3.0;
                [u.cos(), u.sin(), z]
            })
        };
        let positions: Vec<[f32; 3]> = ring(0.0).into_iter().chain(ring(1.0)).collect();
        let triangles: Vec<[u32; 3]> = (0..3)
            .flat_map(|k| [[k, k + 1, k + 5], [k, k + 5, k + 4]])
            .collect();
        ffi::TopologyTessResult {
            faces: vec![block(&positions, &triangles)],
            edges: vec![
                edge(
                    ffi::TopologyEdgeKind::Seam,
                    0,
                    1,
                    vec![polygon(0, &[0, 4]), polygon(0, &[3, 7])],
                ),
                regular(0, 0, 0, &[0, 1, 2, 3]),
                regular(1, 1, 0, &[4, 5, 6, 7]),
            ],
            vertex_count: 2,
            solids: one_solid(&[0]),
        }
    }

    /// A quad patch whose top side collapses to a pole: locals 0..=2 along the
    /// rim (vertex 0 to vertex 1), locals 3..=5 three copies of the pole
    /// (vertex 2) on the degenerate edge 2. Two of the four triangles have
    /// two pole-copy corners.
    fn pole_patch() -> ffi::TopologyTessResult {
        ffi::TopologyTessResult {
            faces: vec![block(
                &[
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 1.0, 0.0],
                ],
                &[[0, 1, 4], [0, 4, 3], [1, 2, 5], [1, 5, 4]],
            )],
            edges: vec![
                regular(0, 1, 0, &[0, 1, 2]),
                regular(1, 2, 0, &[2, 5]),
                edge(
                    ffi::TopologyEdgeKind::Degenerate,
                    2,
                    2,
                    vec![polygon(0, &[3, 4, 5])],
                ),
                regular(2, 0, 0, &[3, 0]),
            ],
            vertex_count: 3,
            solids: one_solid(&[0]),
        }
    }

    #[test]
    fn shared_edge_welds_two_faces() {
        let body = weld(sheet()).expect("sheet welds");

        assert_eq!(body.mesh.vertices.len() / 3, 7);
        assert_eq!(body.mesh.indices.len() / 3, 6);
        assert!(body.mesh.normals.is_none());
        assert_eq!(body.topology.face_of_triangle, vec![0, 0, 0, 1, 1, 1]);
        assert_eq!(body.topology.solids, vec![vec![0, 1]]);

        let shared = &body.topology.edges[0];
        assert_eq!(shared.kind, EdgeKind::Regular);
        assert_eq!(shared.faces, vec![0, 1]);
        assert_eq!(shared.nodes.len(), 3);
        let middle = shared.nodes[1];
        let mut faces_at_middle: Vec<u32> = body
            .mesh
            .indices
            .chunks_exact(3)
            .zip(&body.topology.face_of_triangle)
            .filter(|(corners, _)| corners.contains(&middle))
            .map(|(_, &face)| face)
            .collect();
        faces_at_middle.sort_unstable();
        faces_at_middle.dedup();
        assert_eq!(faces_at_middle, [0, 1]);

        let mut vertex_nodes = body.topology.vertices.clone();
        vertex_nodes.sort_unstable();
        vertex_nodes.dedup();
        assert_eq!(vertex_nodes.len(), 6);
        assert_eq!(body.topology.validate(&body.mesh), Ok(()));
    }

    #[test]
    fn both_sides_of_a_seam_bind_to_one_path() {
        let body = weld(tube()).expect("tube welds");

        let seam = &body.topology.edges[0];
        assert_eq!(seam.kind, EdgeKind::Seam);
        assert_eq!(seam.faces, vec![0]);
        assert_eq!(
            seam.nodes,
            vec![body.topology.vertices[0], body.topology.vertices[1]]
        );
        assert_eq!(body.mesh.vertices.len() / 3, 6);
        assert_eq!(body.mesh.indices.len() / 3, 6);

        let bottom = &body.topology.edges[1].nodes;
        assert_eq!(bottom.len(), 4);
        assert_eq!(bottom[0], bottom[3]);
        assert_eq!(body.topology.validate(&body.mesh), Ok(()));
    }

    #[test]
    fn degenerate_edge_collapses_to_its_vertex_and_drops_collapsed_triangles() {
        let body = weld(pole_patch()).expect("pole patch welds");

        let pole = &body.topology.edges[2];
        assert_eq!(pole.kind, EdgeKind::Degenerate);
        assert_eq!(pole.nodes, vec![body.topology.vertices[2]]);
        assert_eq!(body.mesh.vertices.len() / 3, 4);
        assert_eq!(body.mesh.indices.len() / 3, 2);
        assert_eq!(body.topology.face_of_triangle, vec![0, 0]);
        assert_eq!(body.topology.validate(&body.mesh), Ok(()));
    }

    fn weld_error(raw: ffi::TopologyTessResult) -> TopologyBuildError {
        match weld(raw) {
            Ok(body) => panic!("expected a producer error, got {:?}", body.topology),
            Err(invariant) => invariant,
        }
    }

    fn untriangulated() -> ffi::FaceTriangulationBlock {
        ffi::FaceTriangulationBlock {
            triangulated: false,
            positions: vec![],
            triangles: vec![],
        }
    }

    #[test]
    fn untriangulated_face_is_named() {
        let mut raw = sheet();
        raw.faces[1] = untriangulated();
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::FaceNotTriangulated { face: 1 }
        );
    }

    #[test]
    fn kernel_reports_a_weld_failure_typed_and_naming_occt() {
        let mut raw = sheet();
        raw.faces[1] = untriangulated();
        let error = tessellated_body(raw).expect_err("face 1 has no triangulation");
        assert!(
            matches!(
                &error,
                GeometryError::TopologyBuildFailed {
                    kernel: "occt",
                    error: TopologyBuildError::FaceNotTriangulated { face: 1 },
                }
            ),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(
            message.contains("'occt'") && message.contains("face 1"),
            "{message}"
        );
    }

    #[test]
    fn welded_value_failing_validate_is_wrapped() {
        let mut raw = sheet();
        raw.solids.push(ffi::SolidFaceList { faces: vec![] });
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::Invalid(TopologyInvariant::SolidWithoutFaces { solid: 1 })
        );
    }

    #[test]
    fn polygon_on_a_face_past_the_face_blocks_is_named() {
        let mut raw = sheet();
        raw.edges[2].polygons[0].face = 2;
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::PolygonFaceOutOfRange {
                edge: 2,
                face: 2,
                face_count: 2,
            }
        );
    }

    #[test]
    fn undeclared_edge_kind_is_named() {
        let mut raw = sheet();
        raw.edges[3].kind = ffi::TopologyEdgeKind { repr: 7 };
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::UnknownEdgeKind { edge: 3, code: 7 }
        );
    }

    #[test]
    fn unoriented_polygon_is_named() {
        let mut raw = sheet();
        raw.edges[0].polygons[1].oriented = false;
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::EdgePolygonUnoriented { edge: 0, face: 1 }
        );
    }

    #[test]
    fn degenerate_edge_needs_no_orientation() {
        let mut raw = pole_patch();
        raw.edges[2].polygons[0].oriented = false;
        assert!(weld(raw).is_ok());
    }

    #[test]
    fn edge_without_polygons_is_named() {
        let mut raw = sheet();
        raw.edges[1].polygons.clear();
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::EdgeOnNoFace { edge: 1 }
        );
    }

    #[test]
    fn missing_polygon_names_edge_and_face() {
        let mut raw = sheet();
        raw.edges[0].polygons[1].present = false;
        raw.edges[0].polygons[1].nodes.clear();
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::EdgePolygonMissing { edge: 0, face: 1 }
        );
    }

    #[test]
    fn polygons_of_one_edge_must_agree_on_node_count() {
        let mut raw = sheet();
        raw.edges[0].polygons[1].nodes = vec![0, 3];
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::EdgePolygonNodeCount {
                edge: 0,
                face: 1,
                expected_nodes: 3,
                found_nodes: 2,
            }
        );

        let mut raw = sheet();
        raw.edges[1].polygons[0].nodes = vec![0];
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::EdgePolygonNodeCount {
                edge: 1,
                face: 0,
                expected_nodes: 2,
                found_nodes: 1,
            }
        );
    }

    #[test]
    fn face_local_node_out_of_range_is_named() {
        let mut raw = sheet();
        raw.edges[1].polygons[0].nodes = vec![0, 9];
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::FaceNodeOutOfRange {
                face: 0,
                face_node: 9,
                node_count: 5,
            }
        );

        let mut raw = sheet();
        raw.faces[0].triangles[0] = 7;
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::FaceNodeOutOfRange {
                face: 0,
                face_node: 7,
                node_count: 5,
            }
        );
    }

    /// Edge 0's path is allocated in path order (vertex 1's node 0, interior
    /// node 1, vertex 4's node 2), so face 0's local 2 is bound to node 1
    /// when edge 1 then tries to end there at vertex 1's node 0.
    #[test]
    fn local_node_bound_to_two_nodes_is_named() {
        let mut raw = sheet();
        raw.edges[1].polygons[0].nodes = vec![0, 2];
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::NodeClaimedTwice {
                face: 0,
                face_node: 2,
                first: 1,
                second: 0,
            }
        );
    }

    #[test]
    fn vertex_ordinal_out_of_range_is_named() {
        let mut raw = sheet();
        raw.edges[1].last_vertex = 6;
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::VertexOrdinalOutOfRange {
                edge: 1,
                vertex: 6,
                vertex_count: 6,
            }
        );
    }

    #[test]
    fn vertex_no_edge_reaches_is_named() {
        let mut raw = sheet();
        raw.vertex_count = 7;
        assert_eq!(
            weld_error(raw),
            TopologyBuildError::VertexWithoutNode { vertex: 6 }
        );
    }
}
