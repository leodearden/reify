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

use std::collections::{HashMap, HashSet};
use std::fmt;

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
    /// One or two incident face ordinals, strictly ascending.
    pub faces: Vec<u32>,
    pub kind: EdgeKind,
}

impl EdgePath {
    /// Stores `faces` sorted and distinct, so a seam's one face, met twice,
    /// is listed once.
    pub fn new(nodes: Vec<u32>, faces: impl IntoIterator<Item = u32>, kind: EdgeKind) -> Self {
        Self {
            nodes,
            faces: sorted_distinct(faces),
            kind,
        }
    }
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

/// A [`BoundaryTopology`] value invariant that [`BoundaryTopology::validate`]
/// found violated, naming the offending ordinals and counts.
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
    EdgeFaceWithoutTriangles {
        edge: u32,
        face: u32,
    },
    SolidFaceWithoutTriangles {
        solid: u32,
        face: u32,
    },
    EdgeFacesNotSortedDistinct {
        edge: u32,
        faces: Vec<u32>,
    },
    EdgeFaceCountOutOfRange {
        edge: u32,
        faces: Vec<u32>,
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
}

/// Why a producer could not build a valid [`TessellatedBody`] from per-face
/// triangulations and each edge's polygons on them, naming the offending
/// ordinals. `Invalid` is a built value that failed
/// [`BoundaryTopology::validate`]; every other variant is an input the
/// producer could not weld at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopologyBuildError {
    Invalid(TopologyInvariant),
    FaceNotTriangulated {
        face: u32,
    },
    FaceNodeOutOfRange {
        face: u32,
        face_node: u32,
        node_count: u32,
    },
    PolygonFaceOutOfRange {
        edge: u32,
        face: u32,
        face_count: u32,
    },
    EdgeOnNoFace {
        edge: u32,
    },
    EdgePolygonMissing {
        edge: u32,
        face: u32,
    },
    EdgePolygonUnoriented {
        edge: u32,
        face: u32,
    },
    UnknownEdgeKind {
        edge: u32,
        code: u8,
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

impl From<TopologyInvariant> for TopologyBuildError {
    fn from(invariant: TopologyInvariant) -> Self {
        Self::Invalid(invariant)
    }
}

impl BoundaryTopology {
    /// One more than the largest face ordinal any edge or solid names,
    /// saturating at `u32::MAX`.
    ///
    /// `face_of_triangle` is left out so that an out-of-range triangle
    /// ordinal is detectable rather than silently enlarging the count.
    pub fn face_count(&self) -> u32 {
        self.edges
            .iter()
            .flat_map(|edge| &edge.faces)
            .chain(self.solids.iter().flatten())
            .max()
            .map_or(0, |&largest| largest.saturating_add(1))
    }

    /// The faces of the triangles touching each node of `mesh`. Out-of-range
    /// mesh indices are `Mesh::validate`'s concern and are skipped.
    pub(crate) fn faces_touching_each_node(&self, mesh: &Mesh) -> NodeFaceIncidence {
        let nodes = node_count(mesh) as usize;
        let incidences = mesh
            .indices
            .chunks_exact(3)
            .zip(&self.face_of_triangle)
            .flat_map(|(corners, &face)| corners.iter().map(move |&node| (node as usize, face)))
            .filter(|&(node, _)| node < nodes);
        NodeFaceIncidence::from_incidences(nodes, incidences)
    }

    /// Checks every value invariant against `mesh`, returning the first
    /// violation found (checks in a fixed order, ordinals ascending).
    pub fn validate(&self, mesh: &Mesh) -> Result<(), TopologyInvariant> {
        let face_count = self.face_count();
        self.check_triangle_count(mesh)?;
        self.check_face_ordinals(face_count)?;
        self.check_node_ranges(node_count(mesh))?;
        self.check_edge_face_lists()?;
        let owning = self.faces_owning_triangles();
        self.check_listed_faces_own_triangles(&owning)?;
        check_faces_own_triangles(face_count, &owning)?;
        self.check_edge_paths()?;
        self.check_regular_edges_shared(mesh)?;
        self.check_solids_have_faces()
    }

    /// Hashes one ordinal per run of equal ones: producers emit each face's
    /// triangles together.
    fn faces_owning_triangles(&self) -> HashSet<u32> {
        self.face_of_triangle
            .chunk_by(|a, b| a == b)
            .map(|run| run[0])
            .collect()
    }

    fn check_triangle_count(&self, mesh: &Mesh) -> Result<(), TopologyInvariant> {
        let triangles = mesh.indices.len() / 3;
        if self.face_of_triangle.len() == triangles {
            return Ok(());
        }
        Err(TopologyInvariant::TriangleCountMismatch {
            face_of_triangle: self.face_of_triangle.len(),
            triangles,
        })
    }

    fn check_face_ordinals(&self, face_count: u32) -> Result<(), TopologyInvariant> {
        let out_of_range = self
            .face_of_triangle
            .iter()
            .enumerate()
            .find(|&(_, &ordinal)| ordinal >= face_count);
        match out_of_range {
            None => Ok(()),
            Some((triangle, &ordinal)) => Err(TopologyInvariant::FaceOrdinalOutOfRange {
                triangle,
                ordinal,
                face_count,
            }),
        }
    }

    fn check_node_ranges(&self, node_count: u32) -> Result<(), TopologyInvariant> {
        for (edge, path) in self.edges.iter().enumerate() {
            if let Some(&node) = path.nodes.iter().find(|&&node| node >= node_count) {
                return Err(TopologyInvariant::EdgeNodeOutOfRange {
                    edge: edge as u32,
                    node,
                    node_count,
                });
            }
        }
        let out_of_range = self
            .vertices
            .iter()
            .enumerate()
            .find(|&(_, &node)| node >= node_count);
        match out_of_range {
            None => Ok(()),
            Some((vertex, &node)) => Err(TopologyInvariant::VertexNodeOutOfRange {
                vertex: vertex as u32,
                node,
                node_count,
            }),
        }
    }

    fn check_edge_face_lists(&self) -> Result<(), TopologyInvariant> {
        for (edge, path) in self.edges.iter().enumerate() {
            let edge = edge as u32;
            if !path.faces.is_sorted_by(|a, b| a < b) {
                return Err(TopologyInvariant::EdgeFacesNotSortedDistinct {
                    edge,
                    faces: path.faces.clone(),
                });
            }
            if !(1..=2).contains(&path.faces.len()) {
                return Err(TopologyInvariant::EdgeFaceCountOutOfRange {
                    edge,
                    faces: path.faces.clone(),
                });
            }
        }
        Ok(())
    }

    /// Names the edge or solid behind a face count its stray ordinal inflated.
    fn check_listed_faces_own_triangles(
        &self,
        owning: &HashSet<u32>,
    ) -> Result<(), TopologyInvariant> {
        let unowned = |faces: &[u32]| faces.iter().copied().find(|face| !owning.contains(face));
        for (edge, path) in self.edges.iter().enumerate() {
            if let Some(face) = unowned(&path.faces) {
                return Err(TopologyInvariant::EdgeFaceWithoutTriangles {
                    edge: edge as u32,
                    face,
                });
            }
        }
        for (solid, faces) in self.solids.iter().enumerate() {
            if let Some(face) = unowned(faces) {
                return Err(TopologyInvariant::SolidFaceWithoutTriangles {
                    solid: solid as u32,
                    face,
                });
            }
        }
        Ok(())
    }

    fn check_edge_paths(&self) -> Result<(), TopologyInvariant> {
        let mut vertex_of_node = HashMap::new();
        for (vertex, &node) in self.vertices.iter().enumerate() {
            vertex_of_node.entry(node).or_insert(vertex as u32);
        }
        for (edge, path) in self.edges.iter().enumerate() {
            let edge = edge as u32;
            let (Some(&first), Some(&last)) = (path.nodes.first(), path.nodes.last()) else {
                return Err(TopologyInvariant::EdgePathEmpty { edge });
            };
            let interior = path
                .nodes
                .iter()
                .enumerate()
                .skip(1)
                .take(path.nodes.len().saturating_sub(2));
            for (position, node) in interior {
                if let Some(&vertex) = vertex_of_node.get(node) {
                    return Err(TopologyInvariant::VertexNodeInsidePath {
                        vertex,
                        edge,
                        position: position as u32,
                    });
                }
            }
            if let Some(node) = [first, last]
                .into_iter()
                .find(|end| !vertex_of_node.contains_key(end))
            {
                return Err(TopologyInvariant::PathEndNotAVertex { edge, node });
            }
        }
        Ok(())
    }

    fn check_regular_edges_shared(&self, mesh: &Mesh) -> Result<(), TopologyInvariant> {
        let touching = self.faces_touching_each_node(mesh);
        let regular_edges = self
            .edges
            .iter()
            .enumerate()
            .filter(|(_, path)| path.kind == EdgeKind::Regular);
        for (edge, path) in regular_edges {
            let Some(last) = path.nodes.len().checked_sub(1) else {
                continue;
            };
            for (position, &node) in path.nodes.iter().enumerate() {
                let touching_faces = touching.faces_of(node);
                let shared = if position == 0 || position == last {
                    path.faces
                        .iter()
                        .all(|face| touching_faces.binary_search(face).is_ok())
                } else {
                    touching_faces == path.faces.as_slice()
                };
                if !shared {
                    return Err(TopologyInvariant::RegularEdgeNotShared {
                        edge: edge as u32,
                        node,
                        listed_faces: path.faces.clone(),
                        touching_faces: touching_faces.to_vec(),
                    });
                }
            }
        }
        Ok(())
    }

    fn check_solids_have_faces(&self) -> Result<(), TopologyInvariant> {
        match self.solids.iter().position(Vec::is_empty) {
            None => Ok(()),
            Some(solid) => Err(TopologyInvariant::SolidWithoutFaces {
                solid: solid as u32,
            }),
        }
    }
}

/// Takes at most `owning.len() + 1` steps whatever `face_count` is, since no
/// more ordinals than that can be owned.
fn check_faces_own_triangles(
    face_count: u32,
    owning: &HashSet<u32>,
) -> Result<(), TopologyInvariant> {
    match (0..face_count).find(|face| !owning.contains(face)) {
        None => Ok(()),
        Some(face) => Err(TopologyInvariant::FaceWithoutTriangles { face }),
    }
}

/// Sorted distinct face ordinals of the triangles touching each mesh node,
/// as one buffer with per-node offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeFaceIncidence {
    /// Node `n`'s faces are `faces[offsets[n]..offsets[n + 1]]`.
    offsets: Vec<usize>,
    faces: Vec<u32>,
}

impl NodeFaceIncidence {
    /// Sorted distinct face ordinals of the triangles touching `node`; empty
    /// for a node the mesh this was built from does not have.
    pub(crate) fn faces_of(&self, node: u32) -> &[u32] {
        let node = node as usize;
        match (self.offsets.get(node), self.offsets.get(node + 1)) {
            (Some(&start), Some(&end)) => &self.faces[start..end],
            _ => &[],
        }
    }

    /// Buckets `(node, face)` pairs by node, every node below `node_count`.
    fn from_incidences(
        node_count: usize,
        incidences: impl Iterator<Item = (usize, u32)> + Clone,
    ) -> Self {
        let mut offsets = vec![0; node_count + 1];
        for (node, _) in incidences.clone() {
            offsets[node + 1] += 1;
        }
        for node in 0..node_count {
            offsets[node + 1] += offsets[node];
        }
        let mut next = offsets.clone();
        let mut faces = vec![0; offsets[node_count]];
        for (node, face) in incidences {
            faces[next[node]] = face;
            next[node] += 1;
        }
        Self { offsets, faces }.sorted_distinct_per_node()
    }

    /// Sorts each node's faces and closes up the gaps its repeats leave.
    fn sorted_distinct_per_node(mut self) -> Self {
        let node_count = self.offsets.len() - 1;
        let mut kept = 0;
        for node in 0..node_count {
            let (start, end) = (self.offsets[node], self.offsets[node + 1]);
            self.offsets[node] = kept;
            self.faces[start..end].sort_unstable();
            let mut previous = None;
            for read in start..end {
                let face = self.faces[read];
                if previous != Some(face) {
                    self.faces[kept] = face;
                    kept += 1;
                    previous = Some(face);
                }
            }
        }
        self.offsets[node_count] = kept;
        self.faces.truncate(kept);
        self
    }
}

fn node_count(mesh: &Mesh) -> u32 {
    u32::try_from(mesh.vertices.len() / 3).unwrap_or(u32::MAX)
}

fn sorted_distinct(ordinals: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut sorted: Vec<u32> = ordinals.into_iter().collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

impl fmt::Display for TopologyInvariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TriangleCountMismatch {
                face_of_triangle,
                triangles,
            } => write!(
                f,
                "one face ordinal per triangle: face_of_triangle has {face_of_triangle} \
                 entries but the mesh has {triangles} triangles"
            ),
            Self::FaceOrdinalOutOfRange {
                triangle,
                ordinal,
                face_count,
            } => write!(
                f,
                "face ordinal in range: triangle {triangle} names face {ordinal} but the \
                 topology has {face_count} faces"
            ),
            Self::EdgeNodeOutOfRange {
                edge,
                node,
                node_count,
            } => write!(
                f,
                "edge node in range: edge {edge} names node {node} but the mesh has \
                 {node_count} nodes"
            ),
            Self::VertexNodeOutOfRange {
                vertex,
                node,
                node_count,
            } => write!(
                f,
                "vertex node in range: vertex {vertex} names node {node} but the mesh has \
                 {node_count} nodes"
            ),
            Self::FaceWithoutTriangles { face } => {
                write!(f, "every face owns a triangle: face {face} owns none")
            }
            Self::EdgeFaceWithoutTriangles { edge, face } => write!(
                f,
                "every listed face owns a triangle: edge {edge} lists face {face}, which \
                 owns none"
            ),
            Self::SolidFaceWithoutTriangles { solid, face } => write!(
                f,
                "every listed face owns a triangle: solid {solid} lists face {face}, which \
                 owns none"
            ),
            Self::EdgeFacesNotSortedDistinct { edge, faces } => write!(
                f,
                "edge faces strictly ascending: edge {edge} lists faces {faces:?}"
            ),
            Self::EdgeFaceCountOutOfRange { edge, faces } => write!(
                f,
                "edge lies on one or two faces: edge {edge} lists faces {faces:?}"
            ),
            Self::EdgePathEmpty { edge } => {
                write!(f, "edge path non-empty: edge {edge} has no nodes")
            }
            Self::PathEndNotAVertex { edge, node } => write!(
                f,
                "edge path ends at vertex nodes: edge {edge} ends at node {node}, which no \
                 vertex names"
            ),
            Self::VertexNodeInsidePath {
                vertex,
                edge,
                position,
            } => write!(
                f,
                "vertex nodes only end edge paths: vertex {vertex}'s node is at position \
                 {position} inside edge {edge}"
            ),
            Self::RegularEdgeNotShared {
                edge,
                node,
                listed_faces,
                touching_faces,
            } => write!(
                f,
                "regular edge shared by exactly its faces: edge {edge} lists faces \
                 {listed_faces:?} but its node {node} is touched by faces {touching_faces:?}"
            ),
            Self::SolidWithoutFaces { solid } => {
                write!(f, "every solid lists a face: solid {solid} lists none")
            }
        }
    }
}

impl std::error::Error for TopologyInvariant {}

impl fmt::Display for TopologyBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(invariant) => write!(f, "{invariant}"),
            Self::FaceNotTriangulated { face } => {
                write!(
                    f,
                    "every face triangulated: face {face} has no triangulation"
                )
            }
            Self::FaceNodeOutOfRange {
                face,
                face_node,
                node_count,
            } => write!(
                f,
                "face-local node in range: face {face} names local node {face_node} but its \
                 triangulation has {node_count} nodes"
            ),
            Self::PolygonFaceOutOfRange {
                edge,
                face,
                face_count,
            } => write!(
                f,
                "edge polygon face in range: edge {edge} has a polygon on face {face} but the \
                 body has {face_count} faces"
            ),
            Self::EdgeOnNoFace { edge } => {
                write!(
                    f,
                    "every edge lies on a face: edge {edge} has no polygon on any face"
                )
            }
            Self::EdgePolygonMissing { edge, face } => write!(
                f,
                "edge polygon present: edge {edge} has no polygon on face {face}"
            ),
            Self::EdgePolygonUnoriented { edge, face } => write!(
                f,
                "edge polygon oriented: edge {edge}'s polygon on face {face} carries no \
                 parameters, so its direction along the edge is unknown"
            ),
            Self::UnknownEdgeKind { edge, code } => write!(
                f,
                "edge kind known: edge {edge} has kind code {code}, which no edge kind names"
            ),
            Self::EdgePolygonNodeCount {
                edge,
                face,
                expected_nodes,
                found_nodes,
            } => write!(
                f,
                "edge polygons agree on node count: edge {edge} has {found_nodes} nodes on \
                 face {face}, expected {expected_nodes}"
            ),
            Self::NodeClaimedTwice {
                face,
                face_node,
                first,
                second,
            } => write!(
                f,
                "face-local node welds to one node: face {face} local node {face_node} is \
                 claimed by node {first} and node {second}"
            ),
            Self::VertexOrdinalOutOfRange {
                edge,
                vertex,
                vertex_count,
            } => write!(
                f,
                "vertex ordinal in range: edge {edge} names vertex {vertex} but the body has \
                 {vertex_count} vertices"
            ),
            Self::VertexWithoutNode { vertex } => {
                write!(f, "every vertex has a node: vertex {vertex} ends no edge")
            }
        }
    }
}

impl std::error::Error for TopologyBuildError {}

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
        let touching = topology.faces_touching_each_node(&mesh);
        assert_eq!(touching.faces_of(6), [0, 1]);
        assert_eq!(touching.faces_of(0), [0]);
        assert_eq!(touching.faces_of(2), [1]);
    }

    #[test]
    fn a_node_the_mesh_lacks_touches_no_face() {
        let (mesh, topology) = sheet();
        let touching = topology.faces_touching_each_node(&mesh);
        assert!(touching.faces_of(7).is_empty());
        assert!(touching.faces_of(u32::MAX).is_empty());
    }

    #[test]
    fn edge_lists_its_faces_strictly_ascending() {
        for faces in [vec![1, 0], vec![0, 0]] {
            let (mesh, mut topology) = sheet();
            topology.edges[0].faces = faces.clone();
            assert_eq!(
                topology.validate(&mesh),
                Err(TopologyInvariant::EdgeFacesNotSortedDistinct { edge: 0, faces })
            );
        }
    }

    #[test]
    fn edge_lies_on_one_or_two_faces() {
        for (edge, faces) in [(1, vec![]), (0, vec![0, 1, 2])] {
            let (mesh, mut topology) = sheet();
            topology.edges[edge].faces = faces.clone();
            assert_eq!(
                topology.validate(&mesh),
                Err(TopologyInvariant::EdgeFaceCountOutOfRange {
                    edge: edge as u32,
                    faces,
                })
            );
        }
    }

    #[test]
    fn stray_face_ordinal_saturates_the_count_and_names_its_edge() {
        let (mesh, mut topology) = sheet();
        topology.edges[1].faces = vec![u32::MAX];
        assert_eq!(topology.face_count(), u32::MAX);
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::EdgeFaceWithoutTriangles {
                edge: 1,
                face: u32::MAX,
            })
        );
    }

    #[test]
    fn stray_face_ordinal_on_a_solid_names_the_solid() {
        let (mesh, mut topology) = sheet();
        topology.solids.push(vec![2]);
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::SolidFaceWithoutTriangles { solid: 1, face: 2 })
        );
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
    fn every_face_an_edge_lists_owns_a_triangle() {
        let (mesh, mut topology) = sheet();
        topology.face_of_triangle = vec![0; 6];
        assert_eq!(
            topology.validate(&mesh),
            Err(TopologyInvariant::EdgeFaceWithoutTriangles { edge: 0, face: 1 })
        );
    }

    /// Face 1 is renumbered 2 everywhere, leaving ordinal 1 a gap no edge or
    /// solid lists.
    #[test]
    fn every_face_owns_a_triangle() {
        let (mesh, mut topology) = sheet();
        topology.face_of_triangle = vec![0, 0, 0, 2, 2, 2];
        for face in topology.edges.iter_mut().flat_map(|path| &mut path.faces) {
            if *face == 1 {
                *face = 2;
            }
        }
        topology.solids = vec![vec![0, 2]];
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
    fn edge_path_lists_its_faces_once_each_in_order() {
        let seam = EdgePath::new(vec![0, 3], [4, 4], EdgeKind::Seam);
        assert_eq!(seam.faces, vec![4]);
        let shared = EdgePath::new(vec![1, 6, 4], [1, 0], EdgeKind::Regular);
        assert_eq!(shared.faces, vec![0, 1]);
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
