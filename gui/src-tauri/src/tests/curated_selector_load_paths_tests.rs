#![cfg(feature = "gui")]
//! Task #7256: the GUI half of #5208's observable. A design that names its
//! fillet edges with curated topology selectors (`edges_at_height`,
//! `edges_parallel_to`) must realize on the production OCCT kernel through
//! EVERY GUI entry point, not just the CLI. The engine half, publishing each
//! realized handle so a later stage's selector can resolve against it, was
//! #10154; this file pins that the GUI sees it.

use std::path::Path;
use std::sync::{Arc, Mutex};

use reify_constraints::SimpleConstraintChecker;

use super::test_helpers::visible_realization_keys;
use crate::commands;
use crate::engine::EngineSession;
use crate::types::GuiState;

const EXAMPLE: &str = "topology_selectors/bottom_deck_selectors.ri";
const TEMPLATE: &str = "BottomDeckSelectors";
const GEOMETRY_REALIZATION: &str = "geometry";

/// The CLI measures 1.514227852007 kg for this file
/// (`cli_eval_geometry.rs`) and the GUI value string reads 1.51422785201, so
/// the two agree to about 1e-11 relative. 1e-6 relative (about 1.5 mg) clears
/// display rounding with a wide margin, while a dropped or degraded fillet
/// stage moves the volume by grams.
const EXPECTED_MASS_KG: f64 = 1.514227852;
const MASS_RELATIVE_TOLERANCE: f64 = 1e-6;

/// How a row gets its first `GuiState`. Each variant is a production entry
/// point; none is a test-only shortcut.
#[derive(Clone, Copy)]
enum Entry {
    Argv,
    OpenFile,
    Watcher,
    DebugOpen,
}

const ROWS: [(&str, Entry); 4] = [
    ("argv", Entry::Argv),
    ("open_file", Entry::OpenFile),
    ("watcher", Entry::Watcher),
    ("debug_open", Entry::DebugOpen),
];

fn production_engine() -> Arc<Mutex<EngineSession>> {
    Arc::new(Mutex::new(EngineSession::with_registered_kernel(Box::new(
        SimpleConstraintChecker,
    ))))
}

/// Copy the committed example into `dir`, returning the copy's path and text.
fn fixture_copy(dir: &Path) -> (std::path::PathBuf, String) {
    let source = super::examples_path(EXAMPLE);
    let text = std::fs::read_to_string(&source)
        .unwrap_or_else(|e| panic!("failed to read fixture {}: {e}", source.display()));
    let path = dir.join("bottom_deck_selectors.ri");
    std::fs::write(&path, &text).expect("writing the fixture copy should succeed");
    (path, text)
}

/// The debug-MCP `open_file` funnel is async; it runs the engine on its own
/// large-stack thread, so no OCCT call happens inside this runtime.
fn open_through_debug_funnel(
    engine: &Arc<Mutex<EngineSession>>,
    path: &str,
) -> Result<GuiState, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current-thread tokio runtime");
    let last_state = Mutex::new(None);
    runtime.block_on(
        crate::debug_server::open_source_into_engine_and_refresh_baseline(
            engine,
            &last_state,
            &|_: &Path| {},
            path,
        ),
    )
}

fn enter(
    entry: Entry,
    engine: &Arc<Mutex<EngineSession>>,
    path: &Path,
    text: &str,
) -> Result<GuiState, String> {
    let path_str = path.to_str().expect("tempdir paths are UTF-8");
    match entry {
        Entry::Argv => {
            let canonical =
                std::fs::canonicalize(path).map_err(|e| format!("canonicalize: {e}"))?;
            commands::load_initial_file_impl(engine, &canonical)
        }
        Entry::OpenFile => commands::open_file_engine_impl(engine, path_str),
        Entry::Watcher => {
            commands::open_file_engine_impl(engine, path_str)
                .map_err(|e| format!("open before reload: {e}"))?;
            // An external save: different bytes, same design. Identical bytes
            // are the watcher's own echo and it would skip them.
            std::fs::write(path, format!("{text}\n// saved by an external editor\n"))
                .map_err(|e| format!("rewriting the file: {e}"))?;
            let on_disk =
                std::fs::read_to_string(path).map_err(|e| format!("reading the file back: {e}"))?;
            commands::reload_for_watch_if_changed_impl(engine, path_str, &on_disk)
                .map_err(|e| format!("reload_for_watch_if_changed_impl: {e}"))?
                .ok_or_else(|| "the watcher skipped a file whose bytes changed on disk".to_string())
        }
        Entry::DebugOpen => open_through_debug_funnel(engine, path_str),
    }
}

/// The display key of the realization named `geometry`, found by name so the
/// test survives a renumbering of the template's realizations.
fn geometry_realization_key(engine: &Mutex<EngineSession>) -> String {
    crate::engine_lock::with_engine_lock(engine, |session| {
        session
            .compiled_for_test()
            .and_then(|module| module.templates.iter().find(|t| t.name == TEMPLATE))
            .and_then(|template| {
                template
                    .realizations
                    .iter()
                    .find(|r| r.name.as_deref() == Some(GEOMETRY_REALIZATION))
            })
            .map(|realization| realization.id.to_string())
    })
    .expect("engine lock")
    .unwrap_or_else(|| panic!("{TEMPLATE} must have a realization named {GEOMETRY_REALIZATION:?}"))
}

fn assert_no_error_diagnostics(state: &GuiState, ctx: &str) {
    let errors: Vec<&str> = state
        .compile_diagnostics
        .iter()
        .chain(&state.tessellation_diagnostics)
        .filter(|d| d.severity == "Error")
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        errors.is_empty(),
        "[{ctx}] no Error diagnostic expected; got {errors:?}"
    );
}

fn assert_mass_determined_and_matches_cli(state: &GuiState, ctx: &str) {
    let cell = state
        .values
        .iter()
        .find(|v| v.entity_path == TEMPLATE && v.name == "mass")
        .unwrap_or_else(|| panic!("[{ctx}] expected a `{TEMPLATE}.mass` cell"));
    assert_eq!(
        cell.determinacy, "determined",
        "[{ctx}] mass must be determined (a selector gone Undef leaves `geometry` \
         unrealized); got value={:?}, reason={:?}, freshness={:?}",
        cell.value, cell.reason, cell.freshness
    );
    assert_eq!(
        cell.freshness, "final",
        "[{ctx}] mass must read `final` in every state, re-render 2 included, where it is \
         retained across the delta gap; got {:?}",
        cell.freshness
    );
    assert!(
        cell.reason.is_none(),
        "[{ctx}] mass must carry no undef-cause reason; got {:?}",
        cell.reason
    );
    let mass: f64 = cell
        .value
        .parse()
        .unwrap_or_else(|e| panic!("[{ctx}] mass value {:?} must parse as f64: {e}", cell.value));
    let relative_error = (mass - EXPECTED_MASS_KG).abs() / EXPECTED_MASS_KG;
    assert!(
        relative_error <= MASS_RELATIVE_TOLERANCE,
        "[{ctx}] mass {mass} kg must match {EXPECTED_MASS_KG} kg within \
         {MASS_RELATIVE_TOLERANCE} relative; off by {relative_error}"
    );
}

fn assert_geometry_mesh_present(state: &GuiState, geometry_key: &str, ctx: &str) {
    let mesh = state
        .meshes
        .iter()
        .find(|m| m.entity_path == geometry_key)
        .unwrap_or_else(|| {
            panic!(
                "[{ctx}] the {geometry_key:?} mesh must be present; have {:?}",
                visible_realization_keys(state)
            )
        });
    assert!(
        !mesh.vertices.is_empty() && !mesh.indices.is_empty(),
        "[{ctx}] the {geometry_key:?} mesh must be non-empty; got {} vertex floats, {} indices",
        mesh.vertices.len(),
        mesh.indices.len()
    );
}

fn assert_geometry_dispatched(engine: &Mutex<EngineSession>, geometry_key: &str, ctx: &str) {
    let dispatch = crate::engine_lock::with_engine_lock(engine, commands::demand_dispatch_json)
        .and_then(std::convert::identity)
        .unwrap_or_else(|e| panic!("[{ctx}] demand_dispatch_json: {e}"));
    let count = dispatch["dispatch_by_realization"][geometry_key]
        .as_u64()
        .unwrap_or_else(|| {
            panic!(
                "[{ctx}] dispatch_by_realization must list {geometry_key:?}; got {}",
                dispatch["dispatch_by_realization"]
            )
        });
    assert!(
        count >= 1,
        "[{ctx}] {geometry_key:?} must be dispatched at least once; got {count}"
    );
}

/// Every state the GUI can paint carries no Error and the CLI's mass.
fn assert_every_state_holds(state: &GuiState, ctx: &str) {
    assert_no_error_diagnostics(state, ctx);
    assert_mass_determined_and_matches_cli(state, ctx);
}

/// Task #7256: ONE matrix over every GUI entry point that can load a design.
///
/// Four rows, each on its own production session and tempdir copy of the
/// committed example, so no row can mask another:
///
/// | row          | entry point                                         |
/// |--------------|-----------------------------------------------------|
/// | `argv`       | `load_initial_file_impl`                            |
/// | `open_file`  | `open_file_engine_impl`                             |
/// | `watcher`    | open, rewrite the file on disk, then `reload_for_watch_if_changed_impl` (the FS-watcher's entry point) |
/// | `debug_open` | the debug-MCP funnel `open_source_into_engine_and_refresh_baseline` |
///
/// Every row then runs the IDENTICAL post-condition sweep, modelled on
/// `rigid_mass_props_determined_across_all_gui_load_paths`:
///
/// 1. the entry state;
/// 2. after `sync_demand_impl` with the visible keys, two successive
///    `get_initial_state_impl` re-renders, the selective-demand states the GUI
///    actually paints;
/// 3. `build_gui_state_full_scene`, the projection behind the debug-MCP
///    `engine_state` and `mesh_stats` tools.
///
/// Meshes are asserted only where the contract carries them. The second
/// re-render is a hash-exempt delta whose meshes are legitimately absent (the
/// DELTA CONTRACT on `Engine::demand_scoped_unified_pass`), so there the mass
/// cell, retained across the gap, is the observable. This test runs on the
/// production OCCT kernel on purpose: a mock kernel has no topology for the
/// selectors to filter and no real volume behind the mass.
#[test]
fn curated_fillets_realize_across_all_gui_load_paths() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!(
            "skipping curated_fillets_realize_across_all_gui_load_paths: \
             OCCT not available (cfg(has_occt) not set — stub-mode build)"
        );
        return;
    }

    for (row, entry) in ROWS {
        let dir = tempfile::tempdir().expect("tempdir");
        let (path, text) = fixture_copy(dir.path());
        let engine = production_engine();

        let entry_state = enter(entry, &engine, &path, &text)
            .unwrap_or_else(|e| panic!("[{row}] entry point: {e}"));
        let geometry_key = geometry_realization_key(&engine);

        assert_every_state_holds(&entry_state, &format!("{row}: entry state"));
        assert_geometry_mesh_present(&entry_state, &geometry_key, &format!("{row}: entry state"));
        assert_geometry_dispatched(&engine, &geometry_key, &format!("{row}: entry state"));

        let keys = visible_realization_keys(&entry_state);
        assert!(
            !keys.is_empty(),
            "[{row}] the entry state must render at least one realization mesh, else \
             sync_demand is a no-op and this row is vacuous"
        );
        commands::sync_demand_impl(&engine, &keys)
            .unwrap_or_else(|e| panic!("[{row}] sync_demand_impl: {e}"));
        for i in 1..=2 {
            let state = commands::get_initial_state_impl(&engine)
                .unwrap_or_else(|e| panic!("[{row}] get_initial_state_impl #{i}: {e}"));
            assert_every_state_holds(&state, &format!("{row}: re-render {i}"));
        }

        let full_scene =
            crate::engine_lock::with_engine_lock(&engine, |s| s.build_gui_state_full_scene())
                .and_then(std::convert::identity)
                .unwrap_or_else(|e| panic!("[{row}] build_gui_state_full_scene: {e}"));
        assert_every_state_holds(&full_scene, &format!("{row}: full-scene debug read"));
        assert_geometry_mesh_present(
            &full_scene,
            &geometry_key,
            &format!("{row}: full-scene debug read"),
        );
    }
}
