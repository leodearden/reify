//! Each shell-extract phase error → the one coded [`Diagnostic`] the
//! `"shell-extract::extract"` trampoline fails with.

use std::fmt::Display;

use reify_core::{Diagnostic, DiagnosticCode};
use reify_shell_extract::{
    GridValidationError, MedialError, MesherError, MidSurfaceError, PruneError, SegmentationError,
    ShellExtractionResultError,
};

pub(super) fn no_body_sdf() -> Diagnostic {
    error(
        DiagnosticCode::ShellNoBodySdf,
        "shell-extract::extract: no body SDF available — neither \
         realization_inputs[0].sdf() nor value_inputs[1] \
         (Value::SampledField) is present. Provide the body geometry \
         SDF via one of these two sources \
         (realization-read-api.md §9 ε / D3, task #4511)."
            .to_string(),
    )
}

pub(super) fn no_medial_axis(body: &str) -> Diagnostic {
    error(
        DiagnosticCode::ShellNoMedial,
        format!(
            "shell-extract::extract: medial-mask phase: no medial axis found \
             — body '{body}' may be too degenerate for shell extraction \
             (geometry fully solid or voxel resolution too coarse)"
        ),
    )
}

pub(super) fn medial(e: MedialError) -> Diagnostic {
    match &e {
        MedialError::GridValidation(GridValidationError::EmptyAxisGrid { axis }) => {
            empty_axis_grid(*axis, "compute medial mask")
        }
        _ => phase_error(DiagnosticCode::ShellMalformedVoxelGrid, "medial-mask", &e),
    }
}

pub(super) fn mid_surface(e: MidSurfaceError) -> Diagnostic {
    match &e {
        MidSurfaceError::GridValidation(GridValidationError::EmptyAxisGrid { axis }) => {
            empty_axis_grid(*axis, "extract mid-surface")
        }
        MidSurfaceError::GridValidation(_) => {
            phase_error(DiagnosticCode::ShellMalformedVoxelGrid, "mid-surface", &e)
        }
        MidSurfaceError::MaskVoxelOutOfBounds { voxel, grid_extent } => error(
            DiagnosticCode::ShellMedialMaskOob,
            format!(
                "shell-extract::extract: medial-mask voxel [{}, {}, {}] is \
                 outside the SDF grid extent [{}, {}, {}].",
                voxel[0], voxel[1], voxel[2], grid_extent[0], grid_extent[1], grid_extent[2],
            ),
        ),
        _ => phase_error(
            DiagnosticCode::ShellPipelineInvariantViolated,
            "mid-surface",
            &e,
        ),
    }
}

pub(super) fn prune(e: PruneError) -> Diagnostic {
    error(
        DiagnosticCode::ShellPruneFailed,
        format!("shell-extract::extract: branch-pruning failed: {e}"),
    )
}

pub(super) fn mesh(e: MesherError) -> Diagnostic {
    match &e {
        MesherError::QualityBelowThreshold { metrics, .. } => error(
            DiagnosticCode::ShellMeshQuality,
            format!(
                "shell-extract::extract: mid-surface mesh quality is below threshold \
                 (worst aspect ratio: {:.4}, worst min angle: {:.2}°). \
                 The shell geometry may be too complex or degenerate for meshing.",
                metrics.min_aspect_ratio, metrics.min_angle_degrees,
            ),
        ),
        MesherError::InvalidMergeTolerance { .. }
        | MesherError::InvalidMinAspectRatio { .. }
        | MesherError::InvalidMinAngleDegrees { .. }
        | MesherError::InconsistentInputMesh { .. }
        | MesherError::NonFiniteVertex { .. }
        | MesherError::NonFiniteThickness { .. }
        | MesherError::OutOfRangeTriangleIndex { .. } => {
            phase_error(DiagnosticCode::ShellPipelineInvariantViolated, "mesh", &e)
        }
    }
}

pub(super) fn segmentation(e: SegmentationError) -> Diagnostic {
    match &e {
        SegmentationError::InvalidThreshold { value } => error(
            DiagnosticCode::ShellBadThreshold,
            format!("shell_threshold = {value} must be in (0.0, 1.0)."),
        ),
        SegmentationError::MeshLengthMismatch { .. } => phase_error(
            DiagnosticCode::ShellPipelineInvariantViolated,
            "segmentation",
            &e,
        ),
    }
}

pub(super) fn result_assembly(e: ShellExtractionResultError) -> Diagnostic {
    error(
        DiagnosticCode::ShellPipelineInvariantViolated,
        format!("shell-extract::extract: length invariant violated: {e}"),
    )
}

fn empty_axis_grid(axis: usize, cannot: &str) -> Diagnostic {
    error(
        DiagnosticCode::ShellNoVoxelGrid,
        format!(
            "shell-extract::extract: voxel grid is empty on axis {axis}; \
             cannot {cannot}. Verify the body geometry produces \
             a valid voxel grid."
        ),
    )
}

fn phase_error(code: DiagnosticCode, phase: &str, e: &dyn Display) -> Diagnostic {
    error(code, format!("shell-extract::extract: {phase} phase: {e}"))
}

fn error(code: DiagnosticCode, message: String) -> Diagnostic {
    Diagnostic::error(message).with_code(code)
}

#[cfg(test)]
mod tests {
    use reify_core::Severity;
    use reify_ir::SampledGridKind;
    use reify_shell_extract::{MidSurfaceMesh, QualityMetrics};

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
            (
                "no medial axis",
                no_medial_axis("plate_7"),
                C::ShellNoMedial,
            ),
            (
                "medial empty axis",
                medial(MedialError::GridValidation(
                    GridValidationError::EmptyAxisGrid { axis: 0 },
                )),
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
