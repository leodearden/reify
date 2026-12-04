//! The records every `*_with_history` primitive returns, projected to JSON and locked
//! byte-for-byte against `tests/fixtures/history_transport_golden.json`.
//!
//! The golden was captured on the flat `Vec<u32>` history FFI, before #8676 replaced it
//! with one cxx shared struct per op-history type, so it pins that the transport reshape
//! changed no record. The projection is test-local because `reify_ir`'s record types
//! derive no `Serialize`. Each projection destructures its record type without `..`, so a
//! field added to the IR breaks this file's compile instead of escaping the golden.
//!
//! Regenerate after an intended record change with:
//! `REIFY_UPDATE_GOLDEN=1 cargo test -p reify-kernel-occt --test harness_occt_kernel history_transport_golden`

#![cfg(has_occt)]

use std::f64::consts::PI;
use std::path::PathBuf;

use reify_ir::{
    BooleanOpHistoryRecords, DeletedRecord, GeometryError, GeometryHandle, GeometryHandleId,
    GeometryOp, HistoryRecord, LocalFeatureOpHistoryRecords, LoftOpHistoryRecords,
    SweepOpHistoryRecords, Value,
};
use reify_kernel_occt::{OCCT_AVAILABLE, OcctKernel};
use serde_json::{Map, Value as Json, json};

const REGENERATE: &str = "REIFY_UPDATE_GOLDEN=1 cargo test -p reify-kernel-occt \
                          --test harness_occt_kernel history_transport_golden";

/// Side of every box fixture: a 10 mm cube, in SI metres.
const BOX_SIDE_M: f64 = 10.0e-3;
/// Fillet radius and symmetric chamfer distance.
const LOCAL_FEATURE_M: f64 = 1.0e-3;
/// Asymmetric chamfer's second setback.
const CHAMFER_D2_M: f64 = 2.0e-3;
/// Rect profile for extrude and sweep: 10 × 10 mm.
const RECT_SIDE_M: f64 = 10.0e-3;
const PRISM_DISTANCE_M: f64 = 5.0e-3;
const SPINE_LENGTH_M: f64 = 30.0e-3;
/// Revolve profile: 5 × 10 mm in the XZ plane, centred at x = 17.5 mm, clear of the Z axis.
const REVOLVE_RECT_WIDTH_M: f64 = 5.0e-3;
const REVOLVE_RECT_HEIGHT_M: f64 = 10.0e-3;
const REVOLVE_RECT_CX_M: f64 = 17.5e-3;
/// Loft sections: radius-20 mm arcs about the Z axis at z = 0 and z = 0.1 m.
const LOFT_RADIUS_M: f64 = 0.02;
const LOFT_TOP_Z_M: f64 = 0.1;

type BooleanWithHistory = fn(
    &mut OcctKernel,
    GeometryHandleId,
    GeometryHandleId,
) -> Result<(GeometryHandle, BooleanOpHistoryRecords), GeometryError>;

#[test]
fn history_transport_records_match_the_golden() {
    if !OCCT_AVAILABLE {
        return;
    }
    let corpus = corpus();
    let rendered = format!("{}\n", serde_json::to_string_pretty(&corpus).unwrap());
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/history_transport_golden.json");

    if std::env::var_os("REIFY_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &rendered).expect("write the history transport golden");
        return;
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e}; regenerate it with `{REGENERATE}`",
            path.display()
        )
    });
    if rendered != golden {
        panic!(
            "op-history records differ from {}: {}",
            path.display(),
            first_difference(&corpus, &golden)
        );
    }
}

/// Name the first fixture whose records differ from `golden`, with both values.
fn first_difference(corpus: &Map<String, Json>, golden: &str) -> String {
    let golden: Map<String, Json> = match serde_json::from_str(golden) {
        Ok(golden) => golden,
        Err(e) => return format!("the golden is not a JSON object ({e})"),
    };
    let names = corpus.keys().chain(golden.keys());
    for name in names {
        let (live, recorded) = (corpus.get(name), golden.get(name));
        if live != recorded {
            let show = |v: Option<&Json>| v.map_or("<absent>".to_owned(), |v| v.to_string());
            return format!(
                "first differing fixture `{name}`\n  live:   {}\n  golden: {}",
                show(live),
                show(recorded)
            );
        }
    }
    "every fixture matches, so only the formatting differs".to_owned()
}

/// One entry per fixture, each run on its own fresh kernel.
fn corpus() -> Map<String, Json> {
    let entries = [
        (
            "boolean_fuse",
            boolean(OcctKernel::boolean_fuse_with_history),
        ),
        ("boolean_cut", boolean(OcctKernel::boolean_cut_with_history)),
        (
            "boolean_common",
            boolean(OcctKernel::boolean_common_with_history),
        ),
        (
            "fillet_all",
            local_feature(|k, s| k.fillet_with_history(s, LOCAL_FEATURE_M)),
        ),
        (
            "fillet_curated",
            local_feature(|k, s| {
                let edges = first_two_edges(k, s);
                k.fillet_edges_with_history(s, LOCAL_FEATURE_M, &edges)
            }),
        ),
        (
            "chamfer_all",
            local_feature(|k, s| k.chamfer_with_history(s, LOCAL_FEATURE_M)),
        ),
        (
            "chamfer_curated",
            local_feature(|k, s| {
                let edges = first_two_edges(k, s);
                k.chamfer_edges_with_history(s, LOCAL_FEATURE_M, &edges)
            }),
        ),
        (
            "chamfer_asymmetric",
            local_feature(|k, s| {
                let edges = first_two_edges(k, s);
                k.chamfer_asymmetric_edges_with_history(s, LOCAL_FEATURE_M, CHAMFER_D2_M, &edges)
            }),
        ),
        ("extrude", extrude()),
        ("revolve_partial", revolve(PI / 2.0)),
        ("revolve_full", revolve(2.0 * PI)),
        ("sweep", sweep()),
        ("loft_closed", loft(2.0 * PI)),
        ("loft_open", loft(PI)),
    ];
    entries
        .into_iter()
        .map(|(name, records)| (name.to_owned(), records))
        .collect()
}

fn ten_mm_box(kernel: &mut OcctKernel) -> GeometryHandleId {
    let side = Value::Real(BOX_SIDE_M);
    let op = GeometryOp::Box {
        size_x: side.clone(),
        size_y: side.clone(),
        size_z: side,
    };
    kernel.execute(&op).expect("10 mm box should build").id
}

fn first_two_edges(kernel: &mut OcctKernel, solid: GeometryHandleId) -> Vec<GeometryHandleId> {
    let edges = kernel
        .extract_edges(solid)
        .expect("box edges should extract");
    edges[..2].to_vec()
}

/// Box A at the origin and box B translated +5 mm in X, so the two overlap.
fn boolean(op: BooleanWithHistory) -> Json {
    let mut kernel = OcctKernel::new();
    let left = ten_mm_box(&mut kernel);
    let right_origin = ten_mm_box(&mut kernel);
    let translate = GeometryOp::Translate {
        target: right_origin,
        dx: 5.0e-3,
        dy: 0.0,
        dz: 0.0,
    };
    let right = kernel.execute(&translate).expect("right box translate").id;
    let (_, records) = op(&mut kernel, left, right).expect("boolean with history");
    boolean_json(records)
}

fn local_feature(
    op: impl FnOnce(
        &mut OcctKernel,
        GeometryHandleId,
    ) -> Result<(GeometryHandle, LocalFeatureOpHistoryRecords), GeometryError>,
) -> Json {
    let mut kernel = OcctKernel::new();
    let solid = ten_mm_box(&mut kernel);
    let (_, records) = op(&mut kernel, solid).expect("local feature with history");
    local_feature_json(records)
}

fn extrude() -> Json {
    let mut kernel = OcctKernel::new();
    let profile = kernel.store_rect_face_for_test(RECT_SIDE_M, RECT_SIDE_M);
    let (_, records) = kernel
        .extrude_with_history(profile, PRISM_DISTANCE_M)
        .expect("extrude with history");
    sweep_json(records)
}

fn revolve(angle_rad: f64) -> Json {
    let mut kernel = OcctKernel::new();
    let profile = kernel.store_rect_face_at_for_test(
        REVOLVE_RECT_WIDTH_M,
        REVOLVE_RECT_HEIGHT_M,
        REVOLVE_RECT_CX_M,
        0.0,
        0.0,
    );
    let (_, records) = kernel
        .revolve_with_history(profile, [0.0; 3], [0.0, 0.0, 1.0], angle_rad)
        .expect("revolve with history");
    sweep_json(records)
}

fn sweep() -> Json {
    let mut kernel = OcctKernel::new();
    let profile = kernel.store_rect_face_for_test(RECT_SIDE_M, RECT_SIDE_M);
    let spine = GeometryOp::LineSegment {
        x1: 0.0,
        y1: 0.0,
        z1: 0.0,
        x2: 0.0,
        y2: 0.0,
        z2: SPINE_LENGTH_M,
    };
    let spine = kernel.execute(&spine).expect("straight +Z spine").id;
    let (_, records) = kernel
        .sweep_with_history(profile, spine)
        .expect("sweep with history");
    sweep_json(records)
}

/// A loft through two arc wires of sweep `end_angle`: closed at 2π, open below it.
fn loft(end_angle: f64) -> Json {
    let mut kernel = OcctKernel::new();
    let mut arc_at = |z: f64| {
        let arc = GeometryOp::Arc {
            center: [0.0, 0.0, z],
            radius: LOFT_RADIUS_M,
            start_angle: 0.0,
            end_angle,
            axis: [0.0, 0.0, 1.0],
        };
        kernel.execute(&arc).expect("loft section arc").id
    };
    let sections = [arc_at(0.0), arc_at(LOFT_TOP_Z_M)];
    let (_, records) = kernel
        .loft_with_history(&sections)
        .expect("loft with history");
    loft_json(records)
}

fn boolean_json(records: BooleanOpHistoryRecords) -> Json {
    let BooleanOpHistoryRecords {
        silent_drop_count,
        face_modified,
        face_generated,
        face_deleted,
        edge_modified,
        edge_generated,
        edge_deleted,
    } = records;
    json!({
        "silent_drop_count": silent_drop_count,
        "face_modified": history_json(face_modified),
        "face_generated": history_json(face_generated),
        "face_deleted": deleted_json(face_deleted),
        "edge_modified": history_json(edge_modified),
        "edge_generated": history_json(edge_generated),
        "edge_deleted": deleted_json(edge_deleted),
    })
}

fn local_feature_json(records: LocalFeatureOpHistoryRecords) -> Json {
    let LocalFeatureOpHistoryRecords {
        silent_drop_count,
        face_modified,
        face_generated,
        face_deleted,
        edge_modified,
        edge_generated,
        edge_deleted,
    } = records;
    json!({
        "silent_drop_count": silent_drop_count,
        "face_modified": history_json(face_modified),
        "face_generated": history_json(face_generated),
        "face_deleted": deleted_json(face_deleted),
        "edge_modified": history_json(edge_modified),
        "edge_generated": history_json(edge_generated),
        "edge_deleted": deleted_json(edge_deleted),
    })
}

fn sweep_json(records: SweepOpHistoryRecords) -> Json {
    let SweepOpHistoryRecords {
        silent_drop_count,
        face_modified,
        face_generated,
        face_deleted,
        edge_modified,
        edge_generated,
        edge_deleted,
        start_cap_face_indices,
        end_cap_face_indices,
        unsynthesized_profile_edge_count,
        duplicate_parent_subshape_index_count,
    } = records;
    json!({
        "silent_drop_count": silent_drop_count,
        "face_modified": history_json(face_modified),
        "face_generated": history_json(face_generated),
        "face_deleted": deleted_json(face_deleted),
        "edge_modified": history_json(edge_modified),
        "edge_generated": history_json(edge_generated),
        "edge_deleted": deleted_json(edge_deleted),
        "start_cap_face_indices": start_cap_face_indices,
        "end_cap_face_indices": end_cap_face_indices,
        "unsynthesized_profile_edge_count": unsynthesized_profile_edge_count,
        "duplicate_parent_subshape_index_count": duplicate_parent_subshape_index_count,
    })
}

fn loft_json(records: LoftOpHistoryRecords) -> Json {
    let LoftOpHistoryRecords {
        face_modified,
        face_generated,
        face_deleted,
        edge_modified,
        edge_generated,
        edge_deleted,
        start_cap_face_indices,
        end_cap_face_indices,
    } = records;
    json!({
        "face_modified": history_json(face_modified),
        "face_generated": history_json(face_generated),
        "face_deleted": deleted_json(face_deleted),
        "edge_modified": history_json(edge_modified),
        "edge_generated": history_json(edge_generated),
        "edge_deleted": deleted_json(edge_deleted),
        "start_cap_face_indices": start_cap_face_indices,
        "end_cap_face_indices": end_cap_face_indices,
    })
}

fn history_json(records: Vec<HistoryRecord>) -> Json {
    let project = |r: HistoryRecord| {
        let HistoryRecord {
            parent_index,
            parent_subshape_index,
            result_subshape_index,
        } = r;
        json!({
            "parent_index": parent_index,
            "parent_subshape_index": parent_subshape_index,
            "result_subshape_index": result_subshape_index,
        })
    };
    records.into_iter().map(project).collect()
}

fn deleted_json(records: Vec<DeletedRecord>) -> Json {
    let project = |r: DeletedRecord| {
        let DeletedRecord {
            parent_index,
            parent_subshape_index,
        } = r;
        json!({ "parent_index": parent_index, "parent_subshape_index": parent_subshape_index })
    };
    records.into_iter().map(project).collect()
}
