//! Test fixtures shared by persistent_cache's tests: mtime setters for the
//! eviction and sweep age thresholds, and sample values to write as entries.
//! [`backdate_mtime`] is also reachable from dev-dependents through the
//! `test-instrumentation` feature; everything else is `cfg(test)`.

use std::path::Path;

#[cfg(test)]
use reify_compute_contract::{ElasticResult, StructuredComputeDetail};

/// Backdate the mtime of `path` to `age_secs` seconds in the past.
///
/// Works for both regular files (opened write-only) and directories
/// (opened read-only; on Linux `futimens` only requires ownership of the
/// inode, not write access on the file descriptor).
///
/// Test support only: compiled for this crate's unit tests (`cfg(test)`) and
/// for dev-dependents that enable the `test-instrumentation` feature (see
/// `crates/reify-eval/Cargo.toml` `[features]`); never part of a production
/// build.
#[cfg(any(test, feature = "test-instrumentation"))]
pub fn backdate_mtime(path: &std::path::Path, age_secs: u64) {
    use std::time::{Duration, SystemTime};
    let t = SystemTime::now()
        .checked_sub(Duration::from_secs(age_secs))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    set_mtime(path, t);
}

/// Forward-date the mtime of `path` to `secs_in_future` seconds in the future.
///
/// Mirror of [`backdate_mtime`]: uses `checked_add` instead of `checked_sub`.
/// Falls back to `SystemTime::now()` on overflow (astronomically unlikely).
///
/// Simulates clock-skew scenarios (NTP correction, live-migration, etc.) where
/// a file's mtime appears to be ahead of the current wall clock. The sweep
/// functions guard `now.duration_since(mtime)` with `Err(_) => continue` to
/// keep such entries rather than treating them as stale.
///
/// Exposed `pub(super)` for persistent_cache's sweep tests, its only users.
#[cfg(test)]
pub(super) fn forward_mtime(path: &std::path::Path, secs_in_future: u64) {
    use std::time::{Duration, SystemTime};
    let t = SystemTime::now()
        .checked_add(Duration::from_secs(secs_in_future))
        .unwrap_or_else(SystemTime::now);
    set_mtime(path, t);
}

/// Set the mtime of the file or directory at `path` to `mtime`.
#[cfg(any(test, feature = "test-instrumentation"))]
fn set_mtime(path: &Path, mtime: std::time::SystemTime) {
    let times = std::fs::FileTimes::new().set_modified(mtime);
    let opened = if path.is_dir() {
        // Directories can be opened O_RDONLY; futimens checks ownership not
        // fd write-access on Linux.
        std::fs::File::open(path)
    } else {
        std::fs::File::options().write(true).open(path)
    };
    let f = opened.unwrap_or_else(|e| panic!("set_mtime: open {}: {e}", path.display()));
    f.set_times(times)
        .unwrap_or_else(|e| panic!("set_mtime: set_times on {}: {e}", path.display()));
}

/// One overlay of every `FeaDiagnosticDetail` variant, so a round trip
/// covers each wire-mirror arm.
///
/// Exposed `pub(crate)` so every persistence test that must cover all variants
/// shares ONE list: a new variant is added here once.
#[cfg(test)]
pub(crate) fn all_fea_structured_detail() -> Vec<StructuredComputeDetail> {
    use reify_solver_elastic::{DofDirection, ElementId, FeaDiagnosticDetail};
    vec![
        StructuredComputeDetail::Fea(FeaDiagnosticDetail::Unconstrained {
            rigid_body_modes: DofDirection::all_rigid_body_modes().into(),
        }),
        StructuredComputeDetail::Fea(FeaDiagnosticDetail::ProblemElements {
            ids: vec![ElementId(3), ElementId(5)],
        }),
        StructuredComputeDetail::Fea(FeaDiagnosticDetail::UnresolvedSelector {
            selector_path: "top".into(),
        }),
    ]
}

/// Build an ElasticResult populated with the same non-trivial values used
/// by persistent_cache's entry-layer (write_entry/read_entry/eviction/codec)
/// tests, so each test gets a fresh copy.
///
/// Duplicated from `reify_compute_contract::elastic_result`'s own
/// `make_sample_result` (task A / #4934): that copy backs the
/// ElasticResult-only serialization tests which moved with the type;
/// this copy backs the cache-entry-layer tests that stay in reify-eval
/// and merely need a concrete `PersistentlyCacheable` sample value.
#[cfg(test)]
pub(super) fn make_sample_result() -> ElasticResult {
    ElasticResult {
        displacement: vec![1.0, -2.5, std::f64::consts::PI, 0.0, 1e-9],
        stress: vec![100e6, -50e6, 0.0, 250e6],
        max_von_mises: 250e6,
        converged: true,
        iterations: 423,
        solve_time_ms: 1234,
        shell_channels: None,
        grid_bounds_min: [0.0, 0.0, 0.0],
        grid_bounds_max: [0.0, 0.0, 0.0],
        grid_counts: [0, 0, 0],
        divergence: Vec::new(),
        gradient: Vec::new(),
        curl: Vec::new(),
        aposteriori: None,
    }
}
