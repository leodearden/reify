// Tauri command handlers — thin wrappers around EngineSession methods.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use reify_eval::CancellationHandle;
use reify_ir::ExportFormat;
use reify_mcp::{SelectionInfo, SourceLocationInfo};

use crate::claude_bridge::SidecarHandle;
use crate::engine::EngineSession;
use crate::eval_queue::{
    EditIdentity, EditOrder, EvalOutcome, EvalQueue, EvalRequest, EvalTicket, PublishedState,
};
use crate::types::{
    DefInfo, EntityIdentity, EntityTreeNode, FileData, GuiState, MechanismDescriptor,
    PersistentViewState,
};
use crate::watcher::FileWatcher;

/// Application state shared across all Tauri commands.
pub struct AppState {
    pub engine: Arc<Mutex<EngineSession>>,
    /// File watcher for the currently loaded .ri file (re-targeted on open_file_engine).
    pub watcher: Mutex<Option<FileWatcher>>,
    /// Claude Code SDK sidecar handle (lazily spawned on first claude_send_message).
    /// Uses tokio::sync::Mutex because sidecar operations span await points.
    pub sidecar: tokio::sync::Mutex<Option<SidecarHandle>>,
    /// Shared selection state updated by the frontend, read by MCP tools.
    pub selection: Arc<RwLock<SelectionInfo>>,
    /// Initial file passed on the CLI at startup (used for workspace resolution).
    pub initial_file: Mutex<Option<std::path::PathBuf>>,
    /// In-flight FEA solve cancellation handle.
    ///
    /// Written by [`PendingSolveCancelSink`], which the GUI's Tauri setup hook
    /// installs on the engine session: `EngineSession::with_solve_slot`
    /// publishes a fresh handle before every engine check it wraps (every
    /// mutating entry point) and clears the slot when that check finishes.
    /// The `cancel_solve` Tauri command reads this slot, calls `.cancel()` if
    /// present, and clears the slot.  A `None` value means no solve is
    /// currently running.
    ///
    /// Design: the engine mutex is held for the duration of a solve, so we
    /// cannot reach the `CancellationHandle` through `AppState::engine` without
    /// deadlocking.  Publishing a clone here (which is what
    /// `EngineSession::with_solve_slot` does through
    /// `PendingSolveCancelSink::solve_started`) sidesteps the lock order
    /// issue.  PRD §11 Q2 / compute-node-contract §2 SLA.
    ///
    /// # Stale-handle invariant
    ///
    /// The slot must be `None` before the engine-side producer publishes a new
    /// handle.  If the producer fails to clear the slot on solve completion
    /// (early-return, panic, or oversight), a stale handle lingers: the next
    /// `cancel_solve` call will fire `.cancel()` on a completed run (no
    /// effect).  The next solve is unaffected: `with_solve_slot` mints a fresh
    /// handle for every check, and `PendingSolveCancelSink::solve_started`
    /// overwrites a stale entry (logging a warning).
    ///
    /// The engine-side publisher **must** `debug_assert!(slot.lock().unwrap().is_none())`
    /// before inserting a new handle.  `cancel_solve_impl` always clears the
    /// slot via `.take()`, so a successful cancel also cleans up.  No run-id
    /// matching is performed; the assumption is that at most one FEA solve runs
    /// at a time (enforced by the engine mutex).
    pub pending_solve_cancel: Arc<Mutex<Option<CancellationHandle>>>,
}

// --- Helper functions for testability ---
// These take &Mutex<EngineSession> directly, avoiding the need for a Tauri runtime in tests.

/// Get the current GUI state.
pub fn get_initial_state_impl(engine: &Mutex<EngineSession>) -> Result<GuiState, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.build_gui_state())
        .and_then(std::convert::identity)
}

/// [`get_initial_state_impl`] as a queued snapshot.
pub fn initial_state_evaluation(engine: Arc<Mutex<EngineSession>>) -> EvalRequest<PublishedState> {
    EvalRequest::snapshot(move || get_initial_state_impl(&engine))
}

/// Publish the state a request produced; its reply reports only success.
fn publish_only(produced: Result<GuiState, String>) -> EvalOutcome<()> {
    produced.map_or_else(EvalOutcome::failed, |state| {
        EvalOutcome::succeeded(Some(state), ())
    })
}

/// A REFUSED durable parameter write, and the state the frontend must render
/// now that the refusal has happened.
///
/// The second field is the whole reason this is a struct rather than the
/// `String` a Tauri command error ultimately becomes.
/// [`EngineSession::commit_parameter`] does not merely decline on the error
/// path — it DISCARDS any live [`preview_parameter_impl`] override by
/// recompiling the canonical source, so a refusal is itself a state mutation.
/// Returning only a message would leave the frontend rendering the preview's
/// geometry and values while the engine and the disk both hold the source
/// value: esc-7281-4's divergence relocated from the engine to the frontend,
/// and with no later event to correct it. Carrying the restored state in the
/// error makes the emit the caller's obligation rather than its option — the
/// compiler will not let [`commit_parameter_edit`] destructure this and forget.
#[derive(Debug, Clone)]
pub struct RefusedParameterWrite {
    /// The refusal, verbatim from [`EngineSession::commit_parameter`] — this is
    /// what reaches the user as a toast.
    pub message: String,
    /// State AFTER the discard: what the engine and the canonical `.ri` now
    /// agree on. `None` only when no state could be read back at all (a
    /// panicking or poisoned engine), where there is nothing truthful to emit.
    ///
    /// Boxed to keep this struct — and therefore the `Err` variant of every
    /// `Result<_, RefusedParameterWrite>` below — under the
    /// `clippy::result_large_err` threshold. A `GuiState` is ~360 bytes
    /// inline, which every `Ok` return would otherwise pay for on the far
    /// commoner success path. The indirection is storage only: carrying the
    /// state remains the caller's compiler-enforced obligation.
    pub restored: Option<Box<GuiState>>,
}

/// Set a parameter value DURABLY — write it back into the canonical `.ri` — and
/// return updated state.
///
/// This is the INV-GUI-3 user-path command (task 5099 η): the property panel's
/// edit box on Enter/blur, and the mechanism slider on release. It is the same
/// mechanism the reify-debug MCP write tool uses, so what a user does and what
/// the AI does mean the same thing. See [`EngineSession::commit_parameter`].
///
/// Pair it with [`preview_parameter_impl`], which is what the frames of a drag
/// call.
pub fn set_parameter_impl(
    engine: &Mutex<EngineSession>,
    cell_id: &str,
    value: &str,
) -> Result<GuiState, RefusedParameterWrite> {
    // The rebuild happens INSIDE the same lock the commit ran under, so no
    // other command can interleave between the discard and the snapshot the
    // frontend will be told to render.
    //
    // It is NOT the discard's own `GuiState` reused, and the difference is not
    // cosmetic. `commit_parameter`'s discard runs through `update_source`,
    // whose `commit_state` clears `compile_failure` and `last_reload_error`
    // unconditionally — including banners that PREDATE this call — and builds
    // its state in that cleared window. `commit_parameter` restores the two
    // surfaces afterwards, so that state is already out of date about them by
    // the time the refusal surfaces here: it carries no `hot-reload-error`
    // diagnostic, because `build_compile_diagnostics` synthesizes that entry
    // FROM `last_reload_error`.
    //
    // Handing it to the frontend to save this rebuild would therefore clear a
    // staleness banner the engine still holds — the defect the engine-level
    // restore closes, moved one layer out and made invisible, since the
    // frontend has no later event to correct it. Pinned by
    // `set_parameter_impl_refusal_restores_a_state_that_still_shows_the_banner`.
    match crate::engine_lock::with_engine_lock(engine, |s| {
        s.commit_parameter(cell_id, value)
            .map_err(|message| RefusedParameterWrite {
                message,
                restored: s.build_gui_state().ok().map(Box::new),
            })
    }) {
        Ok(committed_or_refused) => committed_or_refused,
        // A poisoned lock or a panic inside the engine: nothing is known to
        // have been discarded, and there is no trustworthy state to hand back.
        Err(lock_failure) => Err(RefusedParameterWrite {
            message: lock_failure,
            restored: None,
        }),
    }
}

/// [`set_parameter_impl`] as a queued durable edit.
///
/// A refusal is itself a state mutation — it discards any live preview — so
/// both arms publish: otherwise the viewport would stay on geometry neither
/// the engine nor the disk holds, with no later event to correct it.
pub fn commit_parameter_edit(
    engine: Arc<Mutex<EngineSession>>,
    cell_id: String,
    value: String,
    order: EditOrder,
) -> EvalRequest<()> {
    EvalRequest::edit(EditIdentity::commit(cell_id.as_str(), order), move || {
        match set_parameter_impl(&engine, &cell_id, &value) {
            Ok(state) => EvalOutcome::succeeded(Some(state), ()),
            Err(RefusedParameterWrite { message, restored }) => EvalOutcome {
                publish: restored.map(|state| *state),
                reply: Err(message),
            },
        }
    })
}

/// Show a parameter value TRANSIENTLY and return updated state, without making
/// it durable.
///
/// The per-frame cadence of a slider drag: it keeps the viewport tracking the
/// pointer at RAF rate, where running `set_parameter_impl`'s full recompile and
/// disk write per frame would be the task-1861 regression. The value it shows
/// is an engine-state override and expires — [`set_parameter_impl`] is what
/// makes it durable, or discards it. See [`EngineSession::preview_parameter`].
pub fn preview_parameter_impl(
    engine: &Mutex<EngineSession>,
    cell_id: &str,
    value: &str,
) -> Result<GuiState, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.preview_parameter(cell_id, value))
        .and_then(std::convert::identity)
}

/// [`preview_parameter_impl`] as a queued transient edit.
pub fn preview_parameter_edit(
    engine: Arc<Mutex<EngineSession>>,
    cell_id: String,
    value: String,
    order: EditOrder,
) -> EvalRequest<()> {
    EvalRequest::edit(EditIdentity::preview(cell_id.as_str(), order), move || {
        publish_only(preview_parameter_impl(&engine, &cell_id, &value))
    })
}

/// Synchronize the engine's PASSIVE observed-demand registry from the GUI's
/// current display state (selective-demand precondition, task 4532).
///
/// Thin command wrapper delegating to [`EngineSession::sync_observed_demand`]
/// through the standard session lock. The three args are the spec §3.2
/// observed-demand sources: viewport-visible realization mesh keys, displayed
/// property-panel cell ids, and constraint-panel ids.
///
/// OBSERVATIONAL ONLY — this never touches the production `demand` registry and
/// cannot perturb evaluation. There is no meaningful state to return: the
/// passive would-prune [`crate::types::DemandPruneMeasurementDto`] is recorded
/// by the NEXT edit onto the state it builds, as
/// [`crate::types::GuiState::demand_prune_measurement`], so this command returns
/// `Ok(())` on success.
pub fn sync_observed_demand_impl(
    engine: &Mutex<EngineSession>,
    visible_realizations: &[String],
    displayed_cells: &[String],
    panel_constraints: &[String],
) -> Result<(), String> {
    crate::engine_lock::with_engine_lock(engine, |s| {
        s.sync_observed_demand(visible_realizations, displayed_cells, panel_constraints)
    })
}

/// Register the GUI's viewport-visible realizations as the PRODUCTION selective
/// demand (ENFORCEMENT, task 4737 α).
///
/// Thin command wrapper delegating to [`EngineSession::sync_demand`] through the
/// standard session lock. The single arg is the set of viewport-visible
/// realization mesh keys (`show` + `ghost`, excluding `hidden`).
///
/// Unlike [`sync_observed_demand_impl`] — the task-4532 PASSIVE measurement
/// channel — this drives the registry `compute_eval_set` reads, so the next warm
/// `edit_param` prunes hidden bodies' exclusive cells. The pruning effect
/// reaches the frontend with that edit's published state, so this command
/// returns `Ok(())` on success.
pub fn sync_demand_impl(
    engine: &Mutex<EngineSession>,
    visible_realizations: &[String],
) -> Result<(), String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.sync_demand(visible_realizations))
}

/// Test seam over the two halves of [`reload_for_watch_impl`]: the entry-file
/// guard, then [`reload_recording_failure`] with its `Err` for a failed reload
/// left visible rather than replaced by the last-good state.
///
/// Production edits never come through here. They enter at
/// [`editor_source_edit`] and [`disk_reload_edit`], both of which reach
/// [`reload_for_watch_impl`].
#[cfg(test)]
pub(crate) fn update_source_impl(
    engine: &Mutex<EngineSession>,
    path: &str,
    content: &str,
) -> Result<GuiState, String> {
    refuse_unless_entry_file(engine, path)?;
    reload_recording_failure(engine, path, content)
}

/// Does the caller's `requested` path name the session's `active` file?
///
/// Pure (bar the `canonicalize` probe): the same headless-testability
/// contract as `debug_server::filter_diagnostics_for_file`, so the
/// discrimination is pinned directly over path literals.
///
/// Accepts three spellings of the SAME file and nothing else:
///  * the active path verbatim;
///  * the stem-only `"<stem>.ri"` module key — the spelling
///    `EngineSession::get_diagnostics` stamps and therefore the one an AI
///    client is most likely to echo back — via
///    [`crate::engine::source_key_matches_path`], which lives beside the
///    `module_key` that MINTS it so the two can never drift. That predicate is
///    ASYMMETRIC and is called here `(requested, active)`: the caller's
///    spelling is its LOOSE side (a real path or the stem-only key), the
///    session's entry path its STRICT side (the one whose stem is taken). That
///    is the same argument order `filter_diagnostics_for_file` uses, and both
///    directions are pinned by `source_key_matches_path_is_directional`;
///  * any other on-disk spelling (relative, `..`, symlink) that
///    `canonicalize`s to the active file.
///
/// `active == None` means no prior `load_file`, i.e. the `load_from_source`
/// single-file flow where `update_source` DOES honour the caller's path.
/// There is nothing to redirect, so anything is accepted.
///
/// **Call this with NO engine lock held.** The `canonicalize` fallback is
/// filesystem I/O, and #5193 forbids holding the engine mutex across it.
/// Both callers, the debug door
/// (`debug_server::reify_update_source_on_engine_and_refresh_baseline`) and
/// [`refuse_unless_entry_file`], read `canonical_file_path()` in a short lock
/// of their own and then evaluate this outside it.
pub(crate) fn update_source_target_matches_active(
    active: Option<&std::path::Path>,
    requested: &str,
) -> bool {
    let Some(active) = active else {
        return true;
    };
    let active_str = active.to_string_lossy();
    if crate::engine::source_key_matches_path(requested, &active_str) {
        return true;
    }
    // Fall back to the filesystem only for the spellings the string
    // comparison cannot see through. Both sides must resolve, or this is a
    // `false` — never an accidental accept.
    match (
        std::fs::canonicalize(requested),
        std::fs::canonicalize(active),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Refuse an edit whose `path` does not name the session's entry file.
///
/// [`EngineSession::update_source`] compiles the text it is handed as the
/// session's entry whatever `path` says, so an edit for an imported module
/// would otherwise replace the entry with the import's text. The entry path is
/// read under a short lock and the predicate is evaluated with no lock held,
/// as [`update_source_target_matches_active`] requires.
fn refuse_unless_entry_file(engine: &Mutex<EngineSession>, path: &str) -> Result<(), String> {
    let active = crate::engine_lock::with_engine_lock(engine, |s| {
        s.canonical_file_path().map(Path::to_path_buf)
    })?;
    if update_source_target_matches_active(active.as_deref(), path) {
        return Ok(());
    }
    let active = active.map_or_else(String::new, |p| p.display().to_string());
    Err(format!(
        "{path} is not the entry file of the open design ({active}); only edits to the entry file are evaluated"
    ))
}

/// Reload `content` as the session's source and return the updated state.
///
/// On success: returns `Ok(GuiState)` and the session is not stale (commit_state
/// cleared `last_reload_error`).
///
/// On failure: returns `Err(message)` (covering both compile-error and check()-panic
/// paths) **and** records the error as the session's staleness signal — inside the
/// failing reload's own lock, so no concurrent writer's success can land between the
/// failure and its recording and be masked by it. Only a panicking reload records in
/// a second acquisition, after `with_engine_lock` has converted the panic to `Err`.
///
/// Every GUI writer is serialized by the `EvalQueue`'s single drainer; the
/// REIFY_DEBUG debug server is still a concurrent writer, which the in-lock
/// recording covers too; routing it through the `EvalQueue` is owned by #8954.
fn reload_recording_failure(
    engine: &Mutex<EngineSession>,
    path: &str,
    content: &str,
) -> Result<GuiState, String> {
    let reloaded = crate::engine_lock::with_engine_lock(engine, |s| {
        let reloaded = s.update_source(path, content);
        if let Err(message) = &reloaded {
            s.record_reload_error(message.clone());
        }
        reloaded
    });
    match reloaded {
        Ok(reloaded) => reloaded,
        Err(panic) => {
            // The reload panicked before anything was recorded. A failure to
            // record is ignored: it could only be a second panic, and the reload
            // error is reported either way.
            let _ = crate::engine_lock::with_engine_lock(engine, |s| {
                s.record_reload_error(panic.clone());
            });
            Err(panic)
        }
    }
}

/// Build a debug-API JSON snapshot of the engine state.
///
/// Extracted from `debug_server::handle_engine_state` so tests can call it
/// directly without requiring the `gui` feature gate or a Tauri runtime.
///
/// Returns a `serde_json::Value` containing:
/// * Existing keys: `meshes` (entity path + vertex/face counts +
///   `default_visible`), `values`, `constraints`, `files`.
/// * New staleness keys: `compile_diagnostics`, `tessellation_diagnostics`,
///   `stale` (bool), `reload_error` (string or null).
///
/// # Full realized scene (task 5348)
///
/// The `meshes` projection reflects the FULL realized scene — every realization
/// that produces geometry — via [`EngineSession::build_gui_state_full_scene`], NOT
/// the frontend's selective-demand incremental delta. Once the frontend has flipped
/// production demand selective (`sync_demand`), the plain `build_gui_state` returns
/// only the delta subset (the DELTA CONTRACT); this tool forces a full-scope
/// snapshot so `engine_state` (and the `mesh_stats` tool, which shares the same
/// builder) stays consistent with `viewport_state.meshCount` — the complete scene
/// the frontend accumulates — regardless of the live selective-demand scope.
///
/// Each mesh entry's `default_visible` is the ENGINE's hidden-by-default verdict
/// for its realization (see [`realization_default_visibility`]), shared with
/// [`mesh_stats_json`]. It is not what is drawn: user toggles, views and
/// DisplayOutput routing live in the frontend, and `viewport_state` reports them.
///
/// # One-snapshot invariant (task 4258)
///
/// `files[].content` and `compile_diagnostics` are computed from the **same**
/// source snapshot, with one precision:
///
/// - **On a failed edit** (`stale == true`, `compile_diagnostics` non-empty):
///   `files[file_key].content` equals `CompileFailure.source` — the exact
///   buffer the failing compile was run against.  **Error** diagnostics from
///   the failing compile have `line`/`col` positions that correctly index into
///   that content.  **Warning/Info** diagnostics that were carried over from
///   the _last-good_ compile retain their last-good positions — those may not
///   correctly index into the (overridden) `files[].content` if the edit
///   shifted lines.  Consumers should key on `severity == "Error"` to get
///   positions that are guaranteed consistent with the current content.
/// - **On success** (`stale == false`): `files[].content` reflects the
///   last-good committed source (`source_map`), and `compile_diagnostics`
///   carries only warnings/info from that same committed compile — all
///   positions correctly index into their respective `files[]` entry.
///
/// **Deliberate split**: `meshes` and `values` intentionally remain last-good
/// on a failed edit — they describe the last successfully compiled module so
/// the viewport stays populated.  Only `files[].content` is retargeted to the
/// failing buffer so the diagnostic source is consistent.
///
/// **`get_source_location` spans**: the MCP `get_source_location` tool returns
/// spans resolved against the last-good compiled source (`source_map`).  During
/// a stale (failed-edit) snapshot, `files[].content` is the _failing_ buffer —
/// applying last-good `get_source_location` spans as indices into
/// `files[].content` will produce incorrect positions.  Use `get_source_location`
/// spans only when `stale == false`.
pub fn engine_state_json(session: &mut EngineSession) -> Result<serde_json::Value, String> {
    // Full-scene snapshot (task 5348): report every realized body, not the
    // frontend's selective-demand incremental delta. See the doc-comment above.
    let gui_state = session
        .build_gui_state_full_scene()
        .map_err(|e| format!("build_gui_state_full_scene failed: {e}"))?;
    let default_visible = realization_default_visibility(session);

    let meshes: Vec<serde_json::Value> = gui_state
        .meshes
        .iter()
        .map(|m| {
            serde_json::json!({
                "entity_path": m.entity_path,
                "vertex_count": m.vertices.len() / 3,
                "face_count": m.indices.len() / 3,
                "has_normals": m.normals.is_some(),
                "default_visible": default_visible.get(&m.entity_path).copied(),
            })
        })
        .collect();

    // Selective-demand observability (task 4741 ε), consumed by the debug-MCP /
    // visual-regression harness (NOT the typed React store):
    // * `last_dispatch_count_post_refresh` — the aggregate per-realization
    //   geometry-kernel dispatch tally, derived as the sum of the non-gated
    //   per-realization map.  The `_post_refresh` suffix is load-bearing:
    //   `build_gui_state` above ALREADY re-ran tessellate, which resets +
    //   repopulates the tally, so this value reflects that internal refresh — it
    //   is NOT the tally of a caller's controlled slider session.  Consumers
    //   attributing dispatch to a specific slider session MUST instead use the
    //   pure-read `demand_dispatch` tool (`demand_dispatch_json`), which does NOT
    //   call `build_gui_state` and so preserves the tally exactly as the session
    //   left it.  Exact-by-construction: both the map and the test-gated aggregate
    //   `last_dispatch_count` increment at the single dispatch site and reset at
    //   the same entry points, so this sum equals that aggregate at every read —
    //   surfacing it from the non-gated map keeps production buildable without the
    //   test-instrumentation feature.  Computed as a local so the immutable engine
    //   borrow is released before the `json!` macro re-borrows `session`.
    let last_dispatch_count_post_refresh: usize = session
        .engine()
        .last_dispatch_count_by_realization()
        .values()
        .sum();

    Ok(serde_json::json!({
        "meshes": meshes,
        "values": gui_state.values,
        "constraints": gui_state.constraints,
        "files": gui_state.files,
        "compile_diagnostics": gui_state.compile_diagnostics,
        "tessellation_diagnostics": gui_state.tessellation_diagnostics,
        "stale": session.is_stale(),
        "reload_error": session.reload_error(),
        // `demand_prune_measurement` rides over from `build_gui_state`, which
        // already mirrors `Engine::last_demand_prune_measurement()` onto the
        // owned `gui_state` (Some only after an edit; null on cold-start).
        "demand_prune_measurement": gui_state.demand_prune_measurement,
        "last_dispatch_count_post_refresh": last_dispatch_count_post_refresh,
    }))
}

/// Each realization's hidden-by-default verdict, keyed by the realization
/// node's `entity_path` — the `Entity#realization[N]` key its mesh carries as
/// `MeshData.entity_path`, and the key the frontend's auto-view joins on.
/// `false` for aux and consumed-intermediate realizations (#5195).
fn realization_default_visibility(session: &EngineSession) -> HashMap<String, bool> {
    let mut visibility = HashMap::new();
    let mut pending = session.get_entity_tree();
    while let Some(node) = pending.pop() {
        let crate::types::EntityTreeNode {
            entity_path,
            kind,
            default_visible,
            children,
            ..
        } = node;
        if kind == "realization" {
            visibility.insert(entity_path, default_visible);
        }
        pending.extend(children);
    }
    visibility
}

/// Histogram of a mesh's per-face `element_kind` bytes.
///
/// Returns an empty map when `element_kind` is `None` (tet-only / non-shell meshes
/// carry no per-face classification). `BTreeMap` keeps the byte keys in
/// deterministic ascending order so the serialized JSON object (`{"1": <n>}`) is
/// stable across runs — the PRD §9 θ observable signal.
///
/// Lives here (ungated `commands`), not in the `#[cfg(feature = "gui")]`
/// `debug_server`, so [`mesh_stats_json`] and its headless unit test can reuse it
/// without pulling in the Tauri/gui feature (task 5348).
pub(crate) fn element_kind_count(
    mesh: &crate::types::MeshData,
) -> std::collections::BTreeMap<u8, usize> {
    let mut counts = std::collections::BTreeMap::new();
    if let Some(element_kind) = &mesh.element_kind {
        for &kind in element_kind {
            *counts.entry(kind).or_insert(0) += 1;
        }
    }
    counts
}

/// Build a debug-API JSON projection of per-mesh statistics for the `mesh_stats`
/// tool (task 5348).
///
/// Extracted from `debug_server::handle_mesh_stats` so tests can call it directly
/// without a `DebugServerState` (which wraps a non-headless Tauri `AppHandle`) —
/// the same seam pattern as [`engine_state_json`] / [`demand_dispatch_json`].
/// `handle_mesh_stats` delegates here.
///
/// Uses [`EngineSession::build_gui_state_full_scene`] so the stats cover the FULL
/// realized scene — one entry per realized body — not the frontend's selective-
/// demand incremental delta (the task 5348 under-report fix). Shares that builder
/// and [`realization_default_visibility`] with [`engine_state_json`], so the two
/// debug reads cannot disagree about which meshes exist or which are hidden by
/// default.
///
/// Each entry carries `entity_path`, `vertex_count` (`vertices.len() / 3`),
/// `face_count` (`indices.len() / 3`), `element_kind_count` (the per-face
/// element-kind histogram via [`element_kind_count`]), `bounding_box`
/// (`{min, max}`, or `null` when the mesh has zero vertices), and
/// `default_visible` — the ENGINE's hidden-by-default verdict (`false` for aux
/// and consumed-intermediate realizations, #5195; `null` if no entity-tree
/// realization matched). What is actually drawn also depends on user toggles,
/// views and DisplayOutput routing, all frontend-only; `viewport_state` reports
/// that.
pub fn mesh_stats_json(session: &mut EngineSession) -> Result<serde_json::Value, String> {
    let gui_state = session
        .build_gui_state_full_scene()
        .map_err(|e| format!("build_gui_state_full_scene failed: {e}"))?;
    let default_visible = realization_default_visibility(session);

    let stats: Vec<serde_json::Value> = gui_state
        .meshes
        .iter()
        .map(|m| {
            let vertex_count = m.vertices.len() / 3;
            let face_count = m.indices.len() / 3;

            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for chunk in m.vertices.chunks_exact(3) {
                for i in 0..3 {
                    min[i] = min[i].min(chunk[i]);
                    max[i] = max[i].max(chunk[i]);
                }
            }

            // Per-face element-kind histogram, byte→count as a JSON object with
            // string keys (e.g. {"1": <n>}) — the PRD §9 θ signal. Reuses the
            // `pub(crate)` helper so mesh_stats and its former inline body agree.
            let element_kind_hist: serde_json::Map<String, serde_json::Value> =
                element_kind_count(m)
                    .into_iter()
                    .map(|(kind, count)| (kind.to_string(), serde_json::json!(count)))
                    .collect();

            serde_json::json!({
                "entity_path": m.entity_path,
                "vertex_count": vertex_count,
                "face_count": face_count,
                "element_kind_count": element_kind_hist,
                "bounding_box": if vertex_count > 0 {
                    serde_json::json!({"min": min, "max": max})
                } else {
                    serde_json::json!(null)
                },
                "default_visible": default_visible.get(&m.entity_path).copied(),
            })
        })
        .collect();

    Ok(serde_json::json!({ "meshes": stats }))
}

/// Build a debug-API JSON projection of the engine's selective-demand dispatch
/// state (selective-demand ε, task 4741), consumed by the operator /
/// visual-regression harness (NOT the typed React store).
///
/// Unlike [`engine_state_json`], this is a **pure engine read** — it does NOT
/// call `build_gui_state` (which would re-run tessellate and reset+repopulate
/// the per-realization dispatch tally, masking a controlled slider session).  It
/// reports the tally / eval-set / full-scope flag EXACTLY as left by the
/// caller's most recent `set_parameter` + tessellate, so the headline
/// "zero kernel dispatch attributable to a hidden body across the session"
/// signal (arch §8 row-2) measures the real slider session.
///
/// This is therefore the **session-accurate** path for per-realization dispatch
/// attribution: a consumer measuring dispatch against a controlled slider session
/// MUST read `dispatch_by_realization` here, NOT [`engine_state_json`]'s
/// `last_dispatch_count_post_refresh` (which reflects `build_gui_state`'s internal
/// re-tessellate, not the caller's session).  The two fields cross-reference each
/// other so the right one stays discoverable from either side.
///
/// Returns a `serde_json::Value` object with:
/// * `dispatch_by_realization` — object keyed by `RealizationNodeId` Display
///   (`Entity#realization[N]`, the SAME join key as `MeshData.entity_path`),
///   valued by that realization's geometry-kernel dispatch count for the most
///   recent build.  A demand-pruned (hidden) realization never enters the eval
///   set → `execute_realization_ops` is never called for it → its key is absent
///   (zero dispatch, exact by construction — an op-count equality, not a
///   tolerance).
/// * `eval_set` — the production eval-set, each `NodeId` in Display form.
/// * `full_scope` — the cold full-scope demand override flag.
///
/// Like `engine_state_json`, this can be called directly in tests (no Tauri
/// runtime); `debug_server::handle_demand_dispatch` routes the `demand_dispatch`
/// MCP tool to it through `run_on_engine`.
pub fn demand_dispatch_json(session: &mut EngineSession) -> Result<serde_json::Value, String> {
    let engine = session.engine();

    // Per-realization geometry-kernel dispatch tally, keyed by the realization's
    // Display string so an operator can look up a body's dispatch count by the
    // identical key used for its mesh / visibility.
    let dispatch_by_realization: serde_json::Map<String, serde_json::Value> = engine
        .last_dispatch_count_by_realization()
        .iter()
        .map(|(rid, count)| (rid.to_string(), serde_json::json!(*count)))
        .collect();

    // The production eval-set, each NodeId in Display form (NodeId::Realization
    // Displays as `Entity#realization[N]`, matching the dispatch keys above).
    let eval_set: Vec<serde_json::Value> = engine
        .last_eval_set()
        .iter()
        .map(|node| serde_json::json!(node.to_string()))
        .collect();

    let full_scope = engine.demand_is_full_scope();

    Ok(serde_json::json!({
        "dispatch_by_realization": dispatch_by_realization,
        "eval_set": eval_set,
        "full_scope": full_scope,
    }))
}

/// Reload source for the editor or the file watcher, returning a `GuiState` to
/// emit for any edit it accepts.
///
/// The door both the editor's buffer sync ([`editor_source_edit`]) and the
/// watcher's reload ([`disk_reload_edit`]) pass through.  Unlike
/// `reload_recording_failure`, which returns `Err` on a failed reload, this
/// function **never fails silently**:
///
/// * On success: returns `Ok(fresh GuiState)` identical to
///   `reload_recording_failure`'s output.
/// * On failure (compile error or check()-panic): records staleness via
///   `reload_recording_failure`, then falls back to `get_initial_state_impl`
///   which returns the retained last-good `GuiState` now carrying the
///   reload-error diagnostic synthesised by `build_gui_state`.  The watcher can
///   emit this state to push the Error-severity diagnostic to the frontend.
///
/// A `path` that does not name the session's loaded file is refused with an
/// `Err` before anything is touched: nothing is recorded, and the caller
/// publishes nothing. A session with no loaded file accepts any path. Apart
/// from a refusal, the function propagates an `Err` only if the fallback
/// `build_gui_state` itself fails, which is not expected in normal operation.
pub fn reload_for_watch_impl(
    engine: &Mutex<EngineSession>,
    path: &str,
    content: &str,
) -> Result<GuiState, String> {
    refuse_unless_entry_file(engine, path)?;
    match reload_recording_failure(engine, path, content) {
        Ok(gui_state) => Ok(gui_state),
        Err(_) => {
            // reload_recording_failure already recorded the reload error.
            // Return the retained last-good state; build_gui_state will
            // synthesise the Error-severity diagnostic from last_reload_error.
            get_initial_state_impl(engine)
        }
    }
}

/// [`reload_for_watch_impl`] as a queued sync of the editor's buffer for
/// `path`.
pub fn editor_source_edit(
    engine: Arc<Mutex<EngineSession>>,
    path: String,
    content: String,
    order: EditOrder,
) -> EvalRequest<()> {
    EvalRequest::edit(
        EditIdentity::editor_source(path.as_str(), order),
        move || publish_only(reload_for_watch_impl(&engine, &path, &content)),
    )
}

/// [`reload_for_watch_impl`], skipped entirely when the session already holds
/// `content` — `Ok(None)` meaning nothing was recompiled and there is nothing
/// to emit.
///
/// The FS-watcher's entry point, and the reason it is not
/// `reload_for_watch_impl` itself: the OTHER caller of that function is the
/// editor's `update_source` command, which owes the frontend an answer for
/// every edit (a `GuiState`, or the `Err` refusing an edit for a file that is
/// not the entry) and so has no use for a skip.
///
/// The watcher, by contrast, sees its own tail. Every durable parameter write
/// (`EngineSession::apply_param_to_source`) rewrites the `.ri`, the watcher
/// observes that write and hands the same bytes back here, and recompiling
/// them re-derives exactly the state the write already committed and emitted.
/// That doubles what a user gesture costs — the one recompile per gesture this
/// task's preview/commit split exists to budget for, paid twice — so the echo
/// is dropped here rather than at the watcher, where a caller would have to
/// remember to ask.
///
/// The predicate is [`EngineSession::reload_would_be_a_no_op`], which owns
/// what "already holds" has to mean (identical text AND no failure banner a
/// recompile would lift) and documents the one case it does not cover.
pub fn reload_for_watch_if_changed_impl(
    engine: &Mutex<EngineSession>,
    path: &str,
    content: &str,
) -> Result<Option<GuiState>, String> {
    // Asked under the SAME lock the reload runs under, so nothing can change
    // the session's source between the question and the answer.
    if crate::engine_lock::with_engine_lock(engine, |s| s.reload_would_be_a_no_op(content))? {
        return Ok(None);
    }
    reload_for_watch_impl(engine, path, content).map(Some)
}

/// [`reload_for_watch_if_changed_impl`] as a queued watcher reload of `path`.
///
/// The file is read when the reload RUNS, so a reload queued behind a long
/// evaluation compiles the latest disk content rather than what was there when
/// the watcher fired.
pub fn disk_reload_edit(engine: Arc<Mutex<EngineSession>>, path: PathBuf) -> EvalRequest<()> {
    EvalRequest::edit(EditIdentity::disk_source(path.clone()), move || {
        let reloaded = std::fs::read_to_string(&path)
            .map_err(|e| format!("Error reading {}: {}", path.display(), e))
            .and_then(|content| {
                reload_for_watch_if_changed_impl(&engine, &path.to_string_lossy(), &content)
            });
        match reloaded {
            Ok(publish) => EvalOutcome::succeeded(publish, ()),
            Err(message) => {
                // The watcher does not await its ticket, so this is the only
                // place a failed reload becomes observable.
                tracing::warn!(
                    path = %path.display(),
                    %message,
                    "disk reload failed; the engine keeps its previous source"
                );
                EvalOutcome::failed(message)
            }
        }
    })
}

/// Every export-format spelling a GUI export surface accepts, paired with the
/// format it names; `stp` is an alias of `step`.
pub(crate) const EXPORT_FORMAT_SPELLINGS: [(&str, ExportFormat); 5] = [
    ("step", ExportFormat::Step),
    ("stp", ExportFormat::Step),
    ("stl", ExportFormat::Stl),
    ("obj", ExportFormat::Obj),
    ("3mf", ExportFormat::ThreeMF),
];

/// The ONE map from an export-format spelling to the [`ExportFormat`] it
/// names, read by every GUI export surface: [`export_impl`],
/// `TauriToolContext::export`, and the `reify_export` debug tool.
///
/// It names every format. Whether a format can be WRITTEN is the geometry
/// kernel's decision, refused by the kernel itself.
///
/// Callers surface the `Err` text verbatim.
pub fn parse_export_format(format: &str) -> Result<ExportFormat, String> {
    EXPORT_FORMAT_SPELLINGS
        .iter()
        .find_map(|&(spelling, named)| (spelling == format).then_some(named))
        .ok_or_else(|| format!("Unknown export format: {format}"))
}

/// Export geometry to a file.
pub fn export_impl(engine: &Mutex<EngineSession>, format: &str, path: &str) -> Result<(), String> {
    let export_format = parse_export_format(format)?;
    crate::engine_lock::with_engine_lock(engine, |s| s.export(export_format, Path::new(path)))
        .and_then(std::convert::identity)
}

/// Get source location for an entity path.
pub fn get_source_location_impl(
    engine: &Mutex<EngineSession>,
    entity_path: &str,
) -> Result<SourceLocationInfo, String> {
    crate::engine_lock::with_engine_lock(engine, |s| {
        s.get_source_location(entity_path)
            .ok_or_else(|| format!("No source location found for '{}'", entity_path))
    })
    .and_then(std::convert::identity)
}

/// Open a file from disk (direct fs read, no engine involvement).
///
/// The returned [`FileData::path`] is the canonical absolute realpath of the
/// file (via [`crate::path_key::canonicalize_document_key`]).  This ensures
/// the frontend can use it as a stable document identity key regardless of
/// whether the caller supplied a relative or absolute path.
pub fn open_file_impl(path: &str) -> Result<FileData, String> {
    let canonical = crate::path_key::canonicalize_document_key(path);
    let content = std::fs::read_to_string(&canonical)
        .map_err(|e| format!("Error reading {}: {}", canonical, e))?;
    Ok(FileData {
        path: canonical,
        content,
    })
}

/// Save content to a file (direct fs write, no engine involvement).
pub fn save_file_impl(path: &str, content: &str) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| format!("Error writing {}: {}", path, e))
}

/// Create a new design at `path` (with `.ri` appended when its extension is not
/// `ri`), holding [`crate::new_file_template::new_file_template`] for its stem,
/// and read it back exactly as [`open_file_impl`] does, so the reply carries the
/// canonical document key.
///
/// An existing file is refused, never overwritten: the native save dialog's
/// overwrite prompt is the user's only other guard on an existing design.
pub fn create_new_file_impl(path: &str) -> Result<FileData, String> {
    use std::io::Write;

    let target = if Path::new(path).extension().is_some_and(|ext| ext == "ri") {
        path.to_string()
    } else {
        format!("{path}.ri")
    };
    let stem = Path::new(&target)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Before the file exists: this is the slow, panic-prone step, and a panic
    // must not leave behind an empty file that refuses the retry.
    let template = crate::new_file_template::new_file_template(&stem);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| format!("Error creating {target}: {e}"))?;
    if let Err(e) = file.write_all(template.as_bytes()) {
        // The file is ours (create_new): remove the partial write so a retry is not refused.
        let _ = std::fs::remove_file(&target);
        return Err(format!("Error creating {target}: {e}"));
    }
    open_file_impl(&target)
}

/// [`create_new_file_impl`], awaited on a large-stack thread: the template's
/// parse can be the process's first stdlib compile, which must not run on the
/// GTK main thread.
pub async fn create_new_file_on_large_stack(path: String) -> Result<FileData, String> {
    crate::large_stack::run_on_large_stack(move || create_new_file_impl(&path))
        .await
        .and_then(std::convert::identity)
}

/// A [`GuiState`] fresh out of an engine open (`load_file_into_engine` or
/// [`open_document_even_if_rejected_in_engine`]), whose `files[].path`
/// entries are still stem-only module keys rather than canonical absolute
/// paths. The only way to get a plain [`GuiState`] back out is
/// [`resolve`](Self::resolve) — that keeps the rewrite step paired with the
/// load at the type level, so a future call site cannot return the
/// unresolved state directly (or forget the rewrite) and silently ship
/// stem-only paths to the frontend, which is exactly the class of identity
/// bug #5193 fixed.
pub(crate) struct UnresolvedGuiState(GuiState);

impl UnresolvedGuiState {
    /// Rewrite each stem-only `files[].path` entry to a canonical absolute
    /// path, resolved against `canonical`'s parent directory, and unwrap to
    /// a plain `GuiState`.
    ///
    /// Note: `engine.source_map()` stores entries under `module_key(name)` =
    /// `"{name}.ri"` (a stem-only key). This gives callers a stable absolute
    /// identity key regardless of how the original input path was spelled.
    ///
    /// Deliberately a separate step from the engine open (#5193):
    /// it is filesystem I/O that touches no engine state, so
    /// callers call this AFTER releasing the engine lock that produced
    /// `self`, rather than holding the mutex across N
    /// `std::fs::canonicalize` syscalls.
    pub(crate) fn resolve(mut self, canonical: &Path) -> GuiState {
        rewrite_files_to_abs(&mut self.0, canonical);
        self.0
    }
}

/// Load `canonical` into the engine, adopting its identity via
/// `EngineSession::load_file` (`FilePathUpdate::Set`).
///
/// The debug open funnel's choke-point
/// (`debug_server::open_source_into_engine_and_refresh_baseline`, behind the
/// debug bridge's open_file/load_fixture tools). It refuses a source the
/// engine rejects, so those MCP tools report it as an error; the GUI's own
/// open adopts such a file instead, through
/// [`open_document_even_if_rejected_in_engine`]. Both adopt the opened file's
/// identity on success rather than preserving the previously loaded one
/// (task #5193).
///
/// Returns an [`UnresolvedGuiState`]: callers MUST call
/// [`UnresolvedGuiState::resolve`] to obtain a `GuiState` fit to hand to a
/// caller. See that method's docs for why the step is separate rather than
/// inlined here.
///
/// Gated to its consumer, the `#[cfg(feature = "gui")]` `debug_server`: in the
/// default-feature build it would be dead code under clippy's `-D warnings`.
#[cfg(feature = "gui")]
pub(crate) fn load_file_into_engine(
    session: &mut EngineSession,
    canonical: &Path,
) -> Result<UnresolvedGuiState, String> {
    session.load_file(canonical).map(UnresolvedGuiState)
}

/// Open `canonical` as the engine's document via
/// `EngineSession::open_document_even_if_rejected`: the GUI open funnel's
/// choke-point, behind [`load_initial_file_impl`].
///
/// `Err` only for an unreadable file. A source the engine rejects still
/// opens, as an uncompiled document whose state carries its diagnostics.
///
/// Returns an [`UnresolvedGuiState`], exactly as `load_file_into_engine`
/// does: callers MUST call [`UnresolvedGuiState::resolve`].
fn open_document_even_if_rejected_in_engine(
    session: &mut EngineSession,
    canonical: &Path,
) -> Result<UnresolvedGuiState, String> {
    session
        .open_document_even_if_rejected(canonical)
        .map(UnresolvedGuiState)
}

/// Rewrite each stem-only `GuiState::files[].path` entry to a canonical
/// absolute path, resolved against `canonical`'s parent directory.
///
/// Private implementation detail of [`UnresolvedGuiState::resolve`], the
/// only caller — kept as a separate function for readability.
fn rewrite_files_to_abs(state: &mut GuiState, canonical: &Path) {
    if let Some(entry_dir) = canonical.parent() {
        for f in &mut state.files {
            let resolved = entry_dir.join(&f.path);
            match std::fs::canonicalize(&resolved) {
                Ok(c) => f.path = c.to_string_lossy().into_owned(),
                // Leave `f.path` as its stem-only module key (e.g. "bracket.ri")
                // on failure — still a valid, if ambiguous, identity — rather
                // than erroring the whole open. Warn so a transient FS failure
                // here is observable instead of silently reintroducing the
                // stem-only identity ambiguity #5193 eliminated.
                Err(error) => tracing::warn!(
                    path = %resolved.display(),
                    %error,
                    "rewrite_files_to_abs: canonicalize failed; leaving files[].path as stem-only key {:?}",
                    f.path
                ),
            }
        }
    } else {
        // `canonical.parent()` is `None` only for a root path (e.g. "/") or an
        // empty path — in practice unreachable, since every caller passes a
        // `canonicalize_document_key`/`canonicalize_debug_open_path` realpath,
        // which always has a parent. Warn rather than silently no-op'ing, so a
        // degenerate input is observable instead of quietly reintroducing the
        // stem-only `files[].path` identity ambiguity #5193 eliminated.
        tracing::warn!(
            canonical = %canonical.display(),
            "rewrite_files_to_abs: canonical path has no parent directory; leaving all files[].path entries as stem-only keys"
        );
    }
}

/// Load a file into the engine and return the initial state.
///
/// `Err` means the file is unreadable or the engine failed (a panic). A file
/// whose source the engine rejects opens as an uncompiled document: the state
/// carries its buffer and compile diagnostics, with no geometry.
///
/// The input `path` is canonicalised to an absolute realpath via
/// [`crate::path_key::canonicalize_document_key`], then handed to
/// [`load_initial_file_impl`] — a THIN WRAPPER, deliberately: the two entry
/// points differ ONLY in who canonicalises (this one does it; argv already
/// holds a canonical `PathBuf` from [`resolve_initial_file_path`]), so the
/// load-and-resolve body itself must not be duplicated or the two could drift
/// (#5338 amendment). Canonicalising here is also what structurally satisfies
/// `load_initial_file_impl`'s already-canonical precondition for this caller.
pub fn open_file_engine_impl(
    engine: &Mutex<EngineSession>,
    path: &str,
) -> Result<GuiState, String> {
    let canonical = crate::path_key::canonicalize_document_key(path);
    load_initial_file_impl(engine, Path::new(&canonical))
}

/// [`open_file_engine_impl`] as a queued snapshot: the canonical path the
/// opened session holds, plus the request that opens it, in the same shape as
/// [`begin_initial_file_load`]'s `(canonical, ticket)`.
pub fn open_file_evaluation(
    engine: Arc<Mutex<EngineSession>>,
    path: String,
) -> (PathBuf, EvalRequest<PublishedState>) {
    let canonical = crate::path_key::canonicalize_document_key(&path);
    (
        PathBuf::from(&canonical),
        EvalRequest::snapshot(move || open_file_engine_impl(&engine, &canonical)),
    )
}

/// The ONE load-and-resolve body behind both file-open entry points: the
/// startup **argv** launch ([`begin_initial_file_load`] → here) and File-Open
/// ([`open_file_engine_impl`], which canonicalises and delegates), through the
/// [`open_document_even_if_rejected_in_engine`] choke-point.
///
/// `Err` means the file is unreadable or the engine failed (a panic). A source
/// the engine rejects opens as an uncompiled document whose state carries its
/// diagnostics, so it can be repaired in place — unlike the debug open funnel
/// on `load_file_into_engine`, which refuses it.
///
/// `main()` previously called `EngineSession::load_file` inline and DISCARDED the
/// returned `GuiState`, so [`UnresolvedGuiState::resolve`] never ran on the argv
/// path at all. Routing argv through here leaves ONE load body behind both entry
/// points (they can no longer drift), applies `resolve` to the state this function
/// returns, and makes the startup state observable to tests (#5338).
///
/// SCOPE OF THAT CLAIM — [`UnresolvedGuiState::resolve`] mutates only the returned
/// `GuiState`, never engine state, and the argv launch uses the return value for
/// its `Err` arm only (it is also published, but deltas never carry `files[]`).
/// The frontend's startup path (`initApp` → `get_initial_state` →
/// [`crate::engine::EngineSession::build_gui_state`]) rebuilds `files[]` from the
/// stem-only `source_map()` keys, so an argv-LAUNCHED GUI still paints stem-only
/// `files[].path` — the #5193 identity split is closed at THIS boundary (which is
/// what `load_initial_file_impl_matches_open_file_engine_impl_contract` pins), not
/// end to end on the argv launch. Delivering it end to end means applying the same
/// resolve where the frontend reads it — at `build_gui_state`, against the session's
/// canonical `file_path` — which changes `files[].path` for every `get_initial_state`
/// consumer (including the live-edit `file_key` join in `build_files_with_live_edit`)
/// and is therefore out of scope here; owned by #6257.
///
/// `path` MUST already be canonical — [`resolve_initial_file_path`] is the argv
/// string → canonical `PathBuf` step and stays the caller's responsibility, and
/// [`open_file_engine_impl`] runs [`crate::path_key::canonicalize_document_key`]
/// before delegating. Handed a non-canonical path, the engine's `file_path` and
/// the returned `files[].path` entries would carry that non-canonical spelling.
/// [`UnresolvedGuiState::resolve`] runs AFTER the engine lock is released, so the
/// mutex is not held across its `std::fs::canonicalize` syscalls.
pub fn load_initial_file_impl(
    engine: &Mutex<EngineSession>,
    path: &Path,
) -> Result<GuiState, String> {
    let state = crate::engine_lock::with_engine_lock(engine, |s| {
        open_document_even_if_rejected_in_engine(s, path)
    })
    .and_then(std::convert::identity)?;
    Ok(state.resolve(path))
}

/// Why the argv launch file failed to load: the file, and the load's error.
///
/// The file was unreadable or the engine failed; a source the engine rejects
/// is not a failure, because it opens (see [`load_initial_file_impl`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InitialFileLoadFailure {
    pub path: String,
    pub error: String,
}

/// The argv launch's [`InitialFileLoadFailure`], written by the load's own
/// queued job, so it is set before any later-queued request (the frontend's
/// first `get_initial_state`) runs; the frontend takes it once.
#[derive(Debug, Default)]
pub struct InitialFileLoadFailureSlot(Mutex<Option<InitialFileLoadFailure>>);

impl InitialFileLoadFailureSlot {
    fn record(&self, failure: InitialFileLoadFailure) {
        *self.lock() = Some(failure);
    }

    pub fn take(&self) -> Option<InitialFileLoadFailure> {
        self.lock().take()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<InitialFileLoadFailure>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// [`load_initial_file_impl`] as a queued snapshot of the argv file, recording
/// a failure in `failure_slot` before it replies. A source the engine rejects
/// opens, so it records no failure.
pub fn initial_file_evaluation(
    engine: Arc<Mutex<EngineSession>>,
    canonical: PathBuf,
    failure_slot: Arc<InitialFileLoadFailureSlot>,
) -> EvalRequest<PublishedState> {
    EvalRequest::snapshot(move || {
        load_initial_file_impl(&engine, &canonical).inspect_err(|error| {
            failure_slot.record(InitialFileLoadFailure {
                path: canonical.to_string_lossy().into_owned(),
                error: error.clone(),
            })
        })
    })
}

/// Resolve the CLI argv path to a canonical [`PathBuf`] suitable for
/// passing to `EngineSession::load_file`.
///
/// Rules (mirrors and extends the inline argv-parsing block previously in `main.rs`):
///
/// 1. Returns `None` for an empty `path_str`.
/// 2. Builds a [`PathBuf`] from `path_str`.
/// 3. Returns `None` if `extension()` is not `"ri"` (preserves the existing
///    main.rs filter for non-Reify files).
/// 4. Calls [`crate::path_key::canonicalize_document_key`] to obtain the
///    canonical absolute form.  Falls back to the original string when
///    canonicalize errors (e.g. file not yet on disk), so the caller can
///    still attempt `load_file` and surface the actionable IO error.
/// 5. Returns `Some(PathBuf::from(canonical))`.
///
/// Note: `path.exists()` is intentionally NOT checked here.  The old main.rs
/// code silently ignored non-existent argv files; this helper lets the caller
/// attempt `load_file` and receive a proper IO error instead.
pub fn resolve_initial_file_path(path_str: &str) -> Option<PathBuf> {
    if path_str.is_empty() {
        return None;
    }
    let path = PathBuf::from(path_str);
    if path.extension().is_none_or(|ext| ext != "ri") {
        return None;
    }
    let canonical = crate::path_key::canonicalize_document_key(path_str);
    Some(PathBuf::from(canonical))
}

/// Queue the load of the argv file: its canonical path and the ticket the
/// load's reply arrives on, or `None` when `argv_path` names no `.ri` file.
/// A failed load is also recorded in `failure_slot`.
pub fn begin_initial_file_load(
    queue: &Arc<EvalQueue>,
    engine: Arc<Mutex<EngineSession>>,
    failure_slot: Arc<InitialFileLoadFailureSlot>,
    argv_path: &str,
) -> Option<(PathBuf, EvalTicket<PublishedState>)> {
    let canonical = resolve_initial_file_path(argv_path)?;
    let load = queue.submit(initial_file_evaluation(
        engine,
        canonical.clone(),
        failure_slot,
    ));
    Some((canonical, load))
}

/// Return the hierarchical entity tree for the currently loaded module.
///
/// Returns an empty vec when no module is loaded.
pub fn get_entity_tree_impl(engine: &Mutex<EngineSession>) -> Result<Vec<EntityTreeNode>, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_entity_tree())
}

/// Return the entity identity map (entity_path → EntityIdentity) for the loaded module.
///
/// Returns an empty map when no module is loaded.
pub fn get_entity_identity_map_impl(
    engine: &Mutex<EngineSession>,
) -> Result<HashMap<String, EntityIdentity>, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_entity_identity_map())
}

/// Return a preview GuiState for a single named definition evaluated with its defaults.
///
/// Returns `Err` when no module is loaded or the definition name is not found.
pub fn get_def_preview_impl(
    engine: &Mutex<EngineSession>,
    def_name: &str,
) -> Result<GuiState, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_def_preview(def_name))
        .and_then(std::convert::identity)
}

/// Read the view sidecar file for `ri_path`.
///
/// The sidecar lives at `{ri_path}.views.json` (literal suffix append, NOT
/// `Path::with_extension` which would replace the `.ri` extension).
///
/// Returns:
/// - `Ok(None)` when the sidecar file does not exist.
/// - `Ok(Some(state))` when the file exists and parses successfully.
/// - `Err(message)` when the file exists but contains malformed JSON.
pub fn read_view_sidecar_impl(ri_path: &str) -> Result<Option<PersistentViewState>, String> {
    let sidecar_path = format!("{}.views.json", ri_path);
    match std::fs::read_to_string(&sidecar_path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Error reading {}: {}", sidecar_path, e)),
        Ok(content) => {
            let state: PersistentViewState = serde_json::from_str(&content)
                .map_err(|e| format!("Error parsing {}: {}", sidecar_path, e))?;
            Ok(Some(state))
        }
    }
}

/// Write `state` as pretty-printed JSON to the view sidecar file for `ri_path`.
///
/// The sidecar lives at `{ri_path}.views.json` (literal suffix append).
///
/// The write is atomic: the payload is first written to `{sidecar}.tmp` and
/// then renamed over the final path.  `std::fs::rename` is atomic on POSIX
/// (same-filesystem) and uses MoveFileEx with MOVEFILE_REPLACE_EXISTING on
/// Windows.  A crash or power loss mid-write therefore cannot leave the
/// sidecar truncated or partially written — either the old content survives,
/// or the new content replaces it.  The `.tmp` file is removed on
/// serialisation or write errors to avoid leaving debris.
pub fn write_view_sidecar_impl(ri_path: &str, state: &PersistentViewState) -> Result<(), String> {
    let sidecar_path = format!("{}.views.json", ri_path);
    let tmp_path = format!("{}.tmp", sidecar_path);
    let json =
        serde_json::to_string_pretty(state).map_err(|e| format!("Error serialising: {}", e))?;
    std::fs::write(&tmp_path, json).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("Error writing {}: {}", tmp_path, e)
    })?;
    std::fs::rename(&tmp_path, &sidecar_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("Error renaming {} -> {}: {}", tmp_path, sidecar_path, e)
    })
}

/// Return the innermost definition (structure/occurrence) containing the given
/// 1-based (line, col) source position.
///
/// Returns `Ok(None)` when no module is loaded or the position is outside any definition.
/// Returns `Err` when the engine mutex is poisoned.
pub fn get_containing_definition_impl(
    engine: &Mutex<EngineSession>,
    line: u32,
    col: u32,
) -> Result<Option<DefInfo>, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_containing_definition(line, col))
}

/// Return the entity (and optionally member) at the given 1-based `(line, col)` source position.
///
/// Returns `Ok(Some("Entity.member"))` when the cursor is inside a value cell span,
/// `Ok(Some("Entity"))` when inside a template body but no cell matches,
/// `Ok(None)` when no module is loaded, zero line/col, or outside every template span.
/// Returns `Err` when the engine mutex is poisoned.
pub fn get_entity_at_source_location_impl(
    engine: &Mutex<EngineSession>,
    line: u32,
    col: u32,
) -> Result<Option<String>, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_entity_at_source_location(line, col))
}

/// Return mechanism descriptors for all non-errored mechanisms in the loaded module.
///
/// Each descriptor contains the mechanism's cell id, entity path, name, body count,
/// and a list of joint descriptors with kind, dimension, range bounds, axis, and
/// the resolved driving param cell id (when a `bind(joint, param_ref)` is found
/// via AST traversal).
///
/// Returns an empty vec when no module is loaded or no mechanisms are present.
/// Returns `Err` when the engine mutex is poisoned.
pub fn get_mechanism_descriptors_impl(
    engine: &Mutex<EngineSession>,
) -> Result<Vec<MechanismDescriptor>, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_mechanism_descriptors())
}

/// Production [`crate::engine::SolveCancellationSink`] that writes the
/// in-flight handle into `AppState::pending_solve_cancel` (task γ/4086).
///
/// Constructed in `main.rs::setup()` with the same `Arc<Mutex<...>>` that is
/// stored in `AppState.pending_solve_cancel`, so `cancel_solve_impl` (the
/// consumer) reads the exact slot the engine-side producer writes.
///
/// **Invariant:** `solve_started` fires a `debug_assert!(slot.is_none())`
/// before inserting — holds because publishing is serialized under the
/// session mutex (`with_engine_lock`).  `cancel_solve_impl` always clears
/// via `.take()`, so a successful cancel also resets the slot.
pub struct PendingSolveCancelSink {
    slot: Arc<Mutex<Option<CancellationHandle>>>,
}

impl PendingSolveCancelSink {
    pub fn new(slot: Arc<Mutex<Option<CancellationHandle>>>) -> Self {
        Self { slot }
    }
}

impl crate::engine::SolveCancellationSink for PendingSolveCancelSink {
    fn solve_started(&self, handle: CancellationHandle) {
        let mut guard = self.slot.lock().expect("pending_solve_cancel mutex poisoned");
        // Invariant: slot must be empty because publishing is serialized under the
        // session mutex (at most one solve at a time).  Panics in debug builds.
        debug_assert!(
            guard.is_none(),
            "solve_started called while a handle is already in the slot — stale handle invariant violated"
        );
        // In release builds the debug_assert! above is compiled out.  If the
        // invariant is ever violated (stale handle still present), `*guard = Some(handle)`
        // silently overwrites and drops the prior handle, making the earlier solve
        // permanently uncancellable.  Emit a warn! so invariant breaches remain
        // observable in production logs without needing a debug build.
        if guard.is_some() {
            tracing::warn!(
                "PendingSolveCancelSink::solve_started: slot already occupied — \
                 stale handle overwritten; prior in-flight solve permanently uncancellable. \
                 Invariant breach: expected at most one solve at a time (serialized by session mutex)."
            );
        }
        *guard = Some(handle);
    }

    fn solve_finished(&self) {
        self.slot
            .lock()
            .expect("pending_solve_cancel mutex poisoned")
            .take();
    }
}

/// Cancel an in-flight FEA solve (GR-016 ζ).
///
/// Reads `state.pending_solve_cancel`, calls `.cancel()` on the
/// `CancellationHandle` if one is present, and clears the slot.
/// Returns `Ok(())` in both the "cancelled" and "no-op" cases — there is
/// nothing to cancel when the slot is empty, and that is a valid outcome.
///
/// PRD §11 Q2 / compute-node-contract §2 SLA.
pub fn cancel_solve_impl(state: &AppState) -> Result<(), String> {
    let handle = state
        .pending_solve_cancel
        .lock()
        .map_err(|e| format!("pending_solve_cancel mutex poisoned: {e}"))?
        .take();
    if let Some(h) = handle {
        h.cancel();
    }
    Ok(())
}

/// Return the currently active FEA case name (None = lex-first default, not yet set).
///
/// Part of the case-picker Tauri command pair (task 3026).  Returns `Ok(None)`
/// when the active case has never been set (the engine will use the lex-first
/// BTreeMap key as the default); returns `Ok(Some(name))` after a successful
/// `set_active_fea_case_impl` call.
pub fn get_active_fea_case_impl(
    engine: &Mutex<EngineSession>,
) -> Result<Option<String>, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.get_active_fea_case())
}

/// Switch to the named FEA case and return a rebuilt `GuiState`.
///
/// Delegates to `EngineSession::set_active_fea_case`, which stores the name,
/// clones the cached tessellation snapshot, and re-applies `apply_fea_channels`
/// for the new case — **no re-evaluation and no re-tessellation**.  Mirrors the
/// `set_parameter_impl` command→GuiState→apply pattern.
///
/// An unknown `name` is stored as-is; `apply_fea_channels` falls back to the
/// lex-first default when the name is not present in the cases map, so this
/// call never returns `Err` for an unrecognised name.  Returns `Err` only if
/// no module has been loaded yet.
pub fn set_active_fea_case_impl(
    engine: &Mutex<EngineSession>,
    name: &str,
) -> Result<GuiState, String> {
    crate::engine_lock::with_engine_lock(engine, |s| s.set_active_fea_case(name))
        .and_then(std::convert::identity)
}

/// [`set_active_fea_case_impl`] as a queued evaluation.
pub fn active_fea_case_evaluation(
    engine: Arc<Mutex<EngineSession>>,
    case: String,
) -> EvalRequest<()> {
    EvalRequest::evaluation(move || publish_only(set_active_fea_case_impl(&engine, &case)))
}
