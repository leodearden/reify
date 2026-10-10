//! Face, edge, vertex and solid identity for a tessellated B-rep body.
//!
//! A [`TessellatedBody`] pairs a topologically welded [`Mesh`] with the
//! [`BoundaryTopology`] that names which B-rep entity each part of it came
//! from. The mesh itself gains no field: identity lives beside it.
//!
//! Ordinals are `TopExp::MapShapes` positions (0-based) for faces, edges,
//! vertices and solids — the order `extract_faces/edges/vertices` follow.
//! Handles are not stored here. Contract: `docs/prds/v0_6/meshing-service.md`
//! §5 C1–C2.

use crate::geometry::Mesh;

/// A topologically welded mesh together with the B-rep identity of its parts.
#[derive(Debug, Clone)]
pub struct TessellatedBody {
    pub mesh: Mesh,
    pub topology: BoundaryTopology,
}

/// B-rep identity of a [`TessellatedBody`]'s mesh, by ordinal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundaryTopology {
    /// Face ordinal per triangle of the mesh.
    pub face_of_triangle: Vec<u32>,
    /// One path per edge ordinal.
    pub edges: Vec<EdgePath>,
    /// Mesh node index per vertex ordinal.
    pub vertices: Vec<u32>,
    /// Face ordinals bounding each solid ordinal.
    pub solids: Vec<Vec<u32>>,
}

/// The mesh nodes along one B-rep edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgePath {
    /// Ordered from the first vertex to the last; one node if degenerate.
    pub nodes: Vec<u32>,
    /// Incident face ordinals (one or two).
    pub faces: Vec<u32>,
    pub kind: EdgeKind,
}

/// How a B-rep edge sits on its faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    /// An edge between two faces, or a free boundary edge of one face.
    Regular,
    /// A closed edge of a periodic face, met twice by that one face.
    Seam,
    /// A zero-length edge, such as a sphere pole.
    Degenerate,
}

/// A violated [`BoundaryTopology`] invariant, naming the offending ordinals.
///
/// The first group is the value invariants [`BoundaryTopology::validate`]
/// checks. The second group is obligations a producer reports when it cannot
/// build a value at all; `validate` never returns them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopologyInvariant {
    TriangleCountMismatch {
        face_of_triangle: usize,
        triangles: usize,
    },
    FaceOrdinalOutOfRange {
        triangle: usize,
        ordinal: u32,
        face_count: u32,
    },
    EdgeNodeOutOfRange {
        edge: u32,
        node: u32,
        node_count: u32,
    },
    VertexNodeOutOfRange {
        vertex: u32,
        node: u32,
        node_count: u32,
    },
    FaceWithoutTriangles {
        face: u32,
    },
    EdgePathEmpty {
        edge: u32,
    },
    PathEndNotAVertex {
        edge: u32,
        node: u32,
    },
    VertexNodeInsidePath {
        vertex: u32,
        edge: u32,
        position: u32,
    },
    RegularEdgeNotShared {
        edge: u32,
        node: u32,
        listed_faces: Vec<u32>,
        touching_faces: Vec<u32>,
    },
    SolidWithoutFaces {
        solid: u32,
    },

    FaceNotTriangulated {
        face: u32,
    },
    FaceNodeOutOfRange {
        face: u32,
        face_node: u32,
        node_count: u32,
    },
    EdgeOnNoFace {
        edge: u32,
    },
    EdgePolygonMissing {
        edge: u32,
        face: u32,
    },
    EdgePolygonNodeCount {
        edge: u32,
        face: u32,
        expected_nodes: u32,
        found_nodes: u32,
    },
    NodeClaimedTwice {
        face: u32,
        face_node: u32,
        first: u32,
        second: u32,
    },
    VertexOrdinalOutOfRange {
        edge: u32,
        vertex: u32,
        vertex_count: u32,
    },
    VertexWithoutNode {
        vertex: u32,
    },
}

impl BoundaryTopology {
    pub fn face_count(&self) -> u32 {
        0
    }

    pub fn validate(&self, _mesh: &Mesh) -> Result<(), TopologyInvariant> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regular(nodes: &[u32], faces: &[u32]) -> EdgePath {
        EdgePath {
            nodes: nodes.to_vec(),
            faces: faces.to_vec(),
            kind: EdgeKind::Regular,
        }
    }

    /// The rectangle [0,2]x[0,1] in z=0, split at x=1 into two faces that
    /// share the edge 1-6-4.
    fn sheet() -> (Mesh, BoundaryTopology) {
        let points: [[f32; 2]; 7] = [
            [0.0, 0.0],
            [1.0, 0.0],
            [2.0, 0.0],
            [0.0, 1.0],
            [1.0, 1.0],
            [2.0, 1.0],
            [1.0, 0.5],
        ];
        let mesh = Mesh {
            vertices: points.iter().flat_map(|[x, y]| [*x, *y, 0.0]).collect(),
            indices: vec![0, 1, 6, 0, 6, 3, 3, 6, 4, 1, 2, 6, 6, 2, 5, 6, 5, 4],
            normals: None,
        };
        let topology = BoundaryTopology {
            face_of_triangle: vec![0, 0, 0, 1, 1, 1],
            edges: vec![
                regular(&[1, 6, 4], &[0, 1]),
                regular(&[0, 1], &[0]),
                regular(&[1, 2], &[1]),
                regular(&[2, 5], &[1]),
                regular(&[5, 4], &[1]),
                regular(&[4, 3], &[0]),
                regular(&[3, 0], &[0]),
            ],
            vertices: vec![0, 1, 2, 3, 4, 5],
            solids: vec![vec![0, 1]],
        };
        (mesh, topology)
    }

    /// Gives face 1 its own copy (node 7) of the shared edge's middle node.
    fn unweld_shared_edge(mesh: &mut Mesh) {
        mesh.vertices.extend_from_slice(&[1.0, 0.5, 0.0]);
        for index in &mut mesh.indices[9..] {
            if *index == 6 {
                *index = 7;
            }
        }
    }

    #[test]
    fn sheet_validates_with_two_faces() {
        let (mesh, topology) = sheet();
        assert_eq!(topology.validate(&mesh), Ok(()));
        assert_eq!(topology.face_count(), 2);
    }

    #[test]
    fn face_count_is_derived_from_edges_and_solids() {
        let (_, mut topology) = sheet();
        topology.solids.clear();
        assert_eq!(topology.face_count(), 2);

        let empty = BoundaryTopology {
            face_of_triangle: vec![],
            edges: vec![],
            vertices: vec![],
            solids: vec![],
        };
        let no_mesh = Mesh {
            vertices: vec![],
            indices: vec![],
            normals: None,
        };
        assert_eq!(empty.face_count(), 0);
        assert_eq!(empty.validate(&no_mesh), Ok(()));
    }

    #[test]
    fn out_of_range_face_ordinal_names_triangle_ordinal_and_face_count() {
        let (mesh, mut topology) = sheet();
        topology.face_of_triangle[2] = 2;
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::FaceOrdinalOutOfRange {
                triangle: 2,
                ordinal: 2,
                face_count: 2,
            })
        );
    }

    #[test]
    fn face_of_triangle_must_cover_every_triangle() {
        let (mesh, mut topology) = sheet();
        topology.face_of_triangle.truncate(5);
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::TriangleCountMismatch {
                face_of_triangle: 5,
                triangles: 6,
            })
        );
    }

    #[test]
    fn every_face_owns_a_triangle() {
        let (mesh, mut topology) = sheet();
        topology.face_of_triangle = vec![0; 6];
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::FaceWithoutTriangles { face: 1 })
        );
    }

    #[test]
    fn regular_edge_nodes_are_shared_by_its_faces() {
        let (mut mesh, topology) = sheet();
        unweld_shared_edge(&mut mesh);
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::RegularEdgeNotShared {
                edge: 0,
                node: 6,
                listed_faces: vec![0, 1],
                touching_faces: vec![0],
            })
        );
    }

    #[test]
    fn seam_and_degenerate_edges_are_exempt_from_sharing() {
        for kind in [EdgeKind::Seam, EdgeKind::Degenerate] {
            let (mut mesh, mut topology) = sheet();
            unweld_shared_edge(&mut mesh);
            topology.edges[0].kind = kind;
            assert_eq!(topology.validate(&mesh), Ok(()), "{kind:?}");
        }
    }

    #[test]
    fn vertex_node_may_not_sit_inside_an_edge_path() {
        let (mesh, mut topology) = sheet();
        topology.vertices[1] = 6;
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::VertexNodeInsidePath {
                vertex: 1,
                edge: 0,
                position: 1,
            })
        );
    }

    #[test]
    fn edge_path_ends_at_vertex_nodes() {
        let (mesh, mut topology) = sheet();
        topology.edges[1].nodes = vec![0, 6];
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::PathEndNotAVertex { edge: 1, node: 6 })
        );

        topology.edges[1].nodes.clear();
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::EdgePathEmpty { edge: 1 })
        );
    }

    #[test]
    fn edge_and_vertex_nodes_are_mesh_nodes() {
        let (mesh, mut topology) = sheet();
        topology.edges[1].nodes = vec![0, 99];
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::EdgeNodeOutOfRange {
                edge: 1,
                node: 99,
                node_count: 7,
            })
        );

        let (mesh, mut topology) = sheet();
        topology.vertices[0] = 99;
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::VertexNodeOutOfRange {
                vertex: 0,
                node: 99,
                node_count: 7,
            })
        );
    }

    #[test]
    fn every_solid_lists_a_face() {
        let (mesh, mut topology) = sheet();
        topology.solids.push(vec![]);
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::SolidWithoutFaces { solid: 1 })
        );
    }

    #[test]
    fn degenerate_edge_may_be_a_single_vertex_node() {
        let (mesh, mut topology) = sheet();
        topology.edges.push(EdgePath {
            nodes: vec![0],
            faces: vec![0],
            kind: EdgeKind::Degenerate,
        });
        assert_eq!(topology.validate(&mesh), Ok(()));
    }
}
