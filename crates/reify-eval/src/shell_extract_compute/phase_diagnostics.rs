//! Each shell-extract phase error → the one coded [`Diagnostic`] the
//! `"shell-extract::extract"` trampoline fails with.

#[cfg(test)]
mod tests {
    use reify_core::{Diagnostic, DiagnosticCode, Severity};
    use reify_ir::SampledGridKind;
    use reify_shell_extract::{
        GridValidationError, MedialError, MesherError, MidSurfaceError, MidSurfaceMesh,
        PruneError, QualityMetrics, SegmentationError, ShellExtractionResultError,
    };

    use super::*;

    fn empty_mesh() -> MidSurfaceMesh {
        MidSurfaceMesh {
            vertices: vec![],
            triangles: vec![],
            thickness: vec![],
        }
    }

    fn unsupported_kind() -> GridValidationError {
        GridValidationError::UnsupportedGridKind {
            found: SampledGridKind::Regular2D,
        }
    }

    #[test]
    fn every_phase_error_maps_to_one_coded_error() {
        use DiagnosticCode as C;
        let cases: Vec<(&str, Diagnostic, DiagnosticCode)> = vec![
            ("no body sdf", no_body_sdf(), C::ShellNoBodySdf),
            ("no medial axis", no_medial_axis("plate_7"), C::ShellNoMedial),
            (
                "medial empty axis",
                medial(MedialError::GridValidation(GridValidationError::EmptyAxisGrid {
                    axis: 0,
                })),
                C::ShellNoVoxelGrid,
            ),
            (
                "medial unsupported grid kind",
                medial(MedialError::GridValidation(unsupported_kind())),
                C::ShellMalformedVoxelGrid,
            ),
            (
                "medial axis length mismatch",
                medial(MedialError::GridValidation(
                    GridValidationError::AxisLengthMismatch {
                        bounds_min_len: 3,
                        bounds_max_len: 3,
                        spacing_len: 2,
                        axis_grids_len: 3,
                    },
                )),
                C::ShellMalformedVoxelGrid,
            ),
            (
                "medial invalid axis geometry",
                medial(MedialError::InvalidAxisGeometry {
                    axis: 0,
                    spacing: 0.0,
                    bounds_min: 0.0,
                    bounds_max: 1.0,
                }),
                C::ShellMalformedVoxelGrid,
            ),
            (
                "medial data length mismatch",
                medial(MedialError::DataLengthMismatch {
                    expected: 8,
                    found: 7,
                }),
                C::ShellMalformedVoxelGrid,
            ),
            (
                "medial axis extents overflow",
                medial(MedialError::AxisExtentsOverflow {
                    nx: usize::MAX,
                    ny: 2,
                    nz: 2,
                }),
                C::ShellMalformedVoxelGrid,
            ),
            (
                "mid-surface empty axis",
                mid_surface(MidSurfaceError::GridValidation(
                    GridValidationError::EmptyAxisGrid { axis: 2 },
                )),
                C::ShellNoVoxelGrid,
            ),
            (
                "mid-surface unsupported grid kind",
                mid_surface(MidSurfaceError::GridValidation(unsupported_kind())),
                C::ShellMalformedVoxelGrid,
            ),
            (
                "mid-surface mask voxel out of bounds",
                mid_surface(MidSurfaceError::MaskVoxelOutOfBounds {
                    voxel: [4, 0, 0],
                    grid_extent: [4, 4, 4],
                }),
                C::ShellMedialMaskOob,
            ),
            (
                "mid-surface mask grid mismatch",
                mid_surface(MidSurfaceError::MaskGridMismatch {
                    sdf_spacing: [0.25; 3],
                    mask_spacing: [0.5; 3],
                    sdf_origin: [0.0; 3],
                    mask_origin: [0.0; 3],
                    tolerance: 1e-9,
                }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "prune invalid ratio",
                prune(PruneError::InvalidRatio { value: 0.0 }),
                C::ShellPruneFailed,
            ),
            (
                "prune invalid max iterations",
                prune(PruneError::InvalidMaxIterations { value: 0 }),
                C::ShellPruneFailed,
            ),
            (
                "prune invalid grid alignment tolerance",
                prune(PruneError::InvalidGridAlignmentTolerance { value: 0.0 }),
                C::ShellPruneFailed,
            ),
            (
                "prune inconsistent input mesh",
                prune(PruneError::InconsistentInputMesh {
                    vertices_len: 3,
                    thickness_len: 2,
                }),
                C::ShellPruneFailed,
            ),
            (
                "prune out-of-range triangle index",
                prune(PruneError::OutOfRangeTriangleIndex {
                    triangle_index: 0,
                    vertex_index: 9,
                    vertices_len: 3,
                }),
                C::ShellPruneFailed,
            ),
            (
                "mesh quality below threshold",
                mesh(MesherError::QualityBelowThreshold {
                    metrics: QualityMetrics {
                        triangle_count: 1,
                        vertex_count: 3,
                        min_aspect_ratio: 0.01,
                        min_angle_degrees: 0.5,
                        failed_triangle_count: 1,
                    },
                    mesh: empty_mesh(),
                    remesh_iterations: 3,
                }),
                C::ShellMeshQuality,
            ),
            (
                "mesh invalid merge tolerance",
                mesh(MesherError::InvalidMergeTolerance { value: 0.0 }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "mesh invalid min aspect ratio",
                mesh(MesherError::InvalidMinAspectRatio { value: 0.0 }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "mesh invalid min angle degrees",
                mesh(MesherError::InvalidMinAngleDegrees { value: 90.0 }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "mesh inconsistent input mesh",
                mesh(MesherError::InconsistentInputMesh {
                    vertices_len: 3,
                    thickness_len: 2,
                }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "mesh non-finite vertex",
                mesh(MesherError::NonFiniteVertex {
                    vertex_index: 0,
                    coord: f64::NAN,
                }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "mesh non-finite thickness",
                mesh(MesherError::NonFiniteThickness {
                    vertex_index: 0,
                    value: f64::INFINITY,
                }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "mesh out-of-range triangle index",
                mesh(MesherError::OutOfRangeTriangleIndex {
                    triangle_index: 0,
                    vertex_index: 9,
                    vertices_len: 3,
                }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "segmentation invalid threshold",
                segmentation(SegmentationError::InvalidThreshold { value: 0.0 }),
                C::ShellBadThreshold,
            ),
            (
                "segmentation mesh length mismatch",
                segmentation(SegmentationError::MeshLengthMismatch {
                    vertices_len: 3,
                    thickness_len: 2,
                }),
                C::ShellPipelineInvariantViolated,
            ),
            (
                "result assembly length invariant",
                result_assembly(ShellExtractionResultError::LengthInvariantViolation {
                    vertices_len: 3,
                    thickness_len: 2,
                }),
                C::ShellPipelineInvariantViolated,
            ),
        ];

        for (label, diagnostic, expected) in cases {
            assert_eq!(diagnostic.severity, Severity::Error, "{label}: severity");
            assert_eq!(diagnostic.code, Some(expected), "{label}: code");
        }
    }

    #[test]
    fn no_medial_axis_names_the_body() {
        let diagnostic = no_medial_axis("plate_7");
        assert!(
            diagnostic.message.contains("plate_7"),
            "message does not name the body: {}",
            diagnostic.message
        );
    }
}
