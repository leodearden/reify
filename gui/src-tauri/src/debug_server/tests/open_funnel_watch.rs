//! Task 10940: a design opened through the debug or assistant door is the one
//! the file watcher reports, so its edits on disk are reloaded.
//!
//! The open funnel's headless core, `open_source_into_engine_and_refresh_baseline`,
//! is driven with a capability backed by the real `watcher::repoint_watcher`, and
//! the watched file is read back by construction: no filesystem event, no wait.
//! Paths are spelled `std::path::Path` because the parent imports
//! `axum::extract::Path`.

use super::*;

use crate::tests::test_helpers::is_watch_resource_exhaustion;
use crate::watcher::{FileWatcher, repoint_watcher};

/// An engine launched on `a.ri`, with a watcher slot pointed at it the way the
/// launch's own `watch_file` points it, and `b.ri` written in another directory.
struct LaunchedOnA {
    a: String,
    b: String,
    b_dir: tempfile::TempDir,
    _a_dir: tempfile::TempDir,
    engine: Arc<Mutex<EngineSession>>,
    slot: Mutex<Option<FileWatcher>>,
    repoint_error: Mutex<Option<String>>,
}

impl LaunchedOnA {
    /// `None`, after a SKIP line, when the host's inotify resources are exhausted.
    fn new() -> Option<Self> {
        let a_dir = tempfile::tempdir().unwrap();
        let b_dir = tempfile::tempdir().unwrap();
        let source = reify_test_support::bracket_source();
        let a = write_and_canonicalize(a_dir.path(), "a.ri", source);
        let b = write_and_canonicalize(b_dir.path(), "b.ri", source);

        let engine = crate::tests::make_test_engine();
        launch_via_load_file(&engine, &a);

        let slot = Mutex::new(None);
        if let Err(e) = repoint_watcher(&slot, std::path::Path::new(&a), |_| {}) {
            assert!(
                is_watch_resource_exhaustion(&e),
                "watching a.ri failed: {e}"
            );
            eprintln!("SKIP: inotify resources exhausted: {e}");
            return None;
        }

        Some(LaunchedOnA {
            a,
            b,
            b_dir,
            _a_dir: a_dir,
            engine,
            slot,
            repoint_error: Mutex::new(None),
        })
    }

    /// The debug server's re-pointing capability: the real `repoint_watcher`
    /// over this slot, recording a failure instead of losing it.
    fn watch_file(&self, file: &std::path::Path) {
        if let Err(e) = repoint_watcher(&self.slot, file, |_| {}) {
            *self.repoint_error.lock().unwrap() = Some(e);
        }
    }

    /// True, after a SKIP line, when re-pointing failed on inotify exhaustion.
    fn skipped_on_exhaustion(&self) -> bool {
        match self.repoint_error.lock().unwrap().as_deref() {
            None => false,
            Some(e) if is_watch_resource_exhaustion(e) => {
                eprintln!("SKIP: inotify resources exhausted: {e}");
                true
            }
            Some(e) => panic!("re-pointing the watcher failed: {e}"),
        }
    }

    fn watched_file(&self) -> Option<std::path::PathBuf> {
        self.slot
            .lock()
            .unwrap()
            .as_ref()
            .and_then(FileWatcher::watched_file)
    }

    fn session_file(&self) -> Option<std::path::PathBuf> {
        crate::engine_lock::with_engine_lock(&self.engine, |session| {
            session
                .canonical_file_path()
                .map(std::path::Path::to_path_buf)
        })
        .unwrap()
    }
}

#[tokio::test]
async fn a_debug_door_open_points_the_watcher_at_the_opened_file() {
    let Some(launched) = LaunchedOnA::new() else {
        return;
    };
    let last_state = std::sync::Mutex::new(None);
    let watch_file = |file: &std::path::Path| launched.watch_file(file);

    open_source_into_engine_and_refresh_baseline(
        &launched.engine,
        &last_state,
        &watch_file,
        &launched.b,
    )
    .await
    .expect("opening b.ri through the debug door must succeed");
    if launched.skipped_on_exhaustion() {
        return;
    }

    let watched = launched.watched_file();
    assert_eq!(watched, Some(std::path::PathBuf::from(&launched.b)));
    assert_eq!(
        watched,
        launched.session_file(),
        "the watched file must be the one the session holds"
    );
    assert_ne!(watched, Some(std::path::PathBuf::from(&launched.a)));
}

#[tokio::test]
async fn a_failed_debug_door_open_leaves_the_watcher_on_the_previous_file() {
    let Some(launched) = LaunchedOnA::new() else {
        return;
    };
    let last_state = std::sync::Mutex::new(None);
    let watch_file = |file: &std::path::Path| launched.watch_file(file);
    let missing = launched
        .b_dir
        .path()
        .join("missing.ri")
        .to_string_lossy()
        .into_owned();

    open_source_into_engine_and_refresh_baseline(
        &launched.engine,
        &last_state,
        &watch_file,
        &missing,
    )
    .await
    .expect_err("opening a file that does not exist must fail");

    assert_eq!(
        launched.watched_file(),
        Some(std::path::PathBuf::from(&launched.a)),
        "a failed open must not re-point the watcher"
    );
}
