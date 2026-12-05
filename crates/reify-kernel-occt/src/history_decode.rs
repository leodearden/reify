//! One decoder per op-history type: [`decode_boolean_history`],
//! [`decode_local_feature_history`], [`decode_sweep_history`] and
//! [`decode_loft_history`]. Each decoder reads its type's one FFI records
//! struct and moves its fields into the `reify_ir` records. The six record
//! lists every type carries are converted by one [`RecordLists`] conversion,
//! and the read order is held once, by [`read_then_take`].
//!
//! ## Read order (defensive convention)
//!
//! All record buffers are read before the result shape is taken. The C++
//! wrapper stores the result shape and record buffers as separate members, so
//! reading buffers after the take is technically safe with the current wrapper.
//! The decoders preserve the original inline order as a defensive convention:
//! it guards against future C++ wrapper changes that might move a buffer into
//! the result shape and make pre-take reads essential.

use reify_ir::{
    BooleanOpHistoryRecords, DeletedRecord, HistoryRecord, LocalFeatureOpHistoryRecords,
    LoftOpHistoryRecords, SweepOpHistoryRecords,
};

use crate::ffi::ffi;

/// Decode a `BRepAlgoAPI` boolean's history and take its result shape.
pub(crate) fn decode_boolean_history(
    history: cxx::UniquePtr<ffi::BooleanOpHistory>,
) -> (cxx::UniquePtr<ffi::OcctShape>, BooleanOpHistoryRecords) {
    read_then_take(history, ffi::boolean_op_history_take_result_shape, |h| {
        let ffi::FfiBooleanOpHistoryRecords {
            lists,
            silent_drop_count,
        } = ffi::boolean_op_history_records(h);
        let RecordLists {
            face_modified,
            face_generated,
            face_deleted,
            edge_modified,
            edge_generated,
            edge_deleted,
        } = lists.into();
        BooleanOpHistoryRecords {
            face_modified,
            face_generated,
            face_deleted,
            edge_modified,
            edge_generated,
            edge_deleted,
            silent_drop_count,
        }
    })
}

/// Decode a fillet/chamfer history and take its result shape.
pub(crate) fn decode_local_feature_history(
    history: cxx::UniquePtr<ffi::LocalFeatureOpHistory>,
) -> (cxx::UniquePtr<ffi::OcctShape>, LocalFeatureOpHistoryRecords) {
    read_then_take(
        history,
        ffi::local_feature_op_history_take_result_shape,
        |h| {
            let ffi::FfiLocalFeatureOpHistoryRecords {
                lists,
                silent_drop_count,
            } = ffi::local_feature_op_history_records(h);
            let RecordLists {
                face_modified,
                face_generated,
                face_deleted,
                edge_modified,
                edge_generated,
                edge_deleted,
            } = lists.into();
            LocalFeatureOpHistoryRecords {
                face_modified,
                face_generated,
                face_deleted,
                edge_modified,
                edge_generated,
                edge_deleted,
                silent_drop_count,
            }
        },
    )
}

/// Decode an extrude/revolve/sweep history — the six record lists, both
/// cap-face lists and the three diagnostic counters — and take its result
/// shape.
pub(crate) fn decode_sweep_history(
    history: cxx::UniquePtr<ffi::SweepOpHistory>,
) -> (cxx::UniquePtr<ffi::OcctShape>, SweepOpHistoryRecords) {
    read_then_take(history, ffi::sweep_op_history_take_result_shape, |h| {
        let ffi::FfiSweepOpHistoryRecords {
            lists,
            start_cap_face_indices,
            end_cap_face_indices,
            unsynthesized_profile_edge_count,
            duplicate_parent_subshape_index_count,
            silent_drop_count,
        } = ffi::sweep_op_history_records(h);
        let RecordLists {
            face_modified,
            face_generated,
            face_deleted,
            edge_modified,
            edge_generated,
            edge_deleted,
        } = lists.into();
        SweepOpHistoryRecords {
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
            silent_drop_count,
        }
    })
}

/// Decode a loft history — the six record lists and both cap-face lists;
/// loft has no diagnostic counters — and take its result shape.
pub(crate) fn decode_loft_history(
    history: cxx::UniquePtr<ffi::LoftOpHistory>,
) -> (cxx::UniquePtr<ffi::OcctShape>, LoftOpHistoryRecords) {
    read_then_take(history, ffi::loft_op_history_take_result_shape, |h| {
        let ffi::FfiLoftOpHistoryRecords {
            lists,
            start_cap_face_indices,
            end_cap_face_indices,
        } = ffi::loft_op_history_records(h);
        let RecordLists {
            face_modified,
            face_generated,
            face_deleted,
            edge_modified,
            edge_generated,
            edge_deleted,
        } = lists.into();
        LoftOpHistoryRecords {
            face_modified,
            face_generated,
            face_deleted,
            edge_modified,
            edge_generated,
            edge_deleted,
            start_cap_face_indices,
            end_cap_face_indices,
        }
    })
}

/// Build `history`'s records with `read`, which reads every buffer and counter,
/// and only then take its result shape (the module doc's read order).
fn read_then_take<H, R>(
    mut history: cxx::UniquePtr<H>,
    take_result_shape: fn(std::pin::Pin<&mut H>) -> cxx::UniquePtr<ffi::OcctShape>,
    read: impl FnOnce(&H) -> R,
) -> (cxx::UniquePtr<ffi::OcctShape>, R)
where
    H: cxx::memory::UniquePtrTarget,
{
    let records = read(&history);
    let result_shape = take_result_shape(history.pin_mut());
    (result_shape, records)
}

/// The six record lists every op-history type carries, as `reify_ir` records.
struct RecordLists {
    face_modified: Vec<HistoryRecord>,
    face_generated: Vec<HistoryRecord>,
    face_deleted: Vec<DeletedRecord>,
    edge_modified: Vec<HistoryRecord>,
    edge_generated: Vec<HistoryRecord>,
    edge_deleted: Vec<DeletedRecord>,
}

impl From<ffi::FfiRecordLists> for RecordLists {
    fn from(lists: ffi::FfiRecordLists) -> Self {
        let ffi::FfiRecordLists {
            face_modified,
            face_generated,
            face_deleted,
            edge_modified,
            edge_generated,
            edge_deleted,
        } = lists;
        RecordLists {
            face_modified: ir_records(face_modified),
            face_generated: ir_records(face_generated),
            face_deleted: ir_records(face_deleted),
            edge_modified: ir_records(edge_modified),
            edge_generated: ir_records(edge_generated),
            edge_deleted: ir_records(edge_deleted),
        }
    }
}

fn ir_records<F, R: From<F>>(records: Vec<F>) -> Vec<R> {
    records.into_iter().map(R::from).collect()
}

impl From<ffi::FfiHistoryRecord> for HistoryRecord {
    fn from(record: ffi::FfiHistoryRecord) -> Self {
        let ffi::FfiHistoryRecord {
            parent_index,
            parent_subshape_index,
            result_subshape_index,
        } = record;
        HistoryRecord {
            parent_index,
            parent_subshape_index,
            result_subshape_index,
        }
    }
}

impl From<ffi::FfiDeletedRecord> for DeletedRecord {
    fn from(record: ffi::FfiDeletedRecord) -> Self {
        let ffi::FfiDeletedRecord {
            parent_index,
            parent_subshape_index,
        } = record;
        DeletedRecord {
            parent_index,
            parent_subshape_index,
        }
    }
}
