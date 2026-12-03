//! Cross-session persistent cache for `ComputeNode` value types.
//!
//! See `docs/prds/v0_3/persistent-fea-cache.md` for the full PRD. This module
//! owns the on-disk entry format — the [`CacheEntryHeader`] and the `.meta`
//! sidecar layout — the read/write/sweep operations over it
//! ([`write_entry`], [`read_entry`], [`sweep_on_startup`]), and the
//! [`PersistentlyCacheable`] impls for [`BucklingResultCache`] and the
//! [`WithDiagnostics`] envelope.
//!
//! The [`PersistentlyCacheable`] trait itself lives in
//! [`reify_core::persistent_cache`] (#3834), and the FEA solver output
//! [`reify_compute_contract::ElasticResult`] with its impl lives in
//! `reify_compute_contract` (#4934).

use std::path::Path;

mod codecs;
mod diagnostics_wire;
mod entry_io;
mod eviction;
mod layout;
#[cfg(any(test, feature = "test-instrumentation"))]
mod test_support;

#[cfg(test)]
pub(crate) use test_support::all_fea_structured_detail;
#[cfg(any(test, feature = "test-instrumentation"))]
pub use test_support::backdate_mtime;

pub use codecs::{BucklingResultCache, WithDiagnostics};
pub use entry_io::{read_entry, write_entry};
pub use eviction::{EvictionReport, evict_over_cap, eviction_score};
pub use layout::{
    CacheEntryHeader, ENGINE_VERSION_HASH, ENTRY_FORMAT_VERSION, ENTRY_HEADER_ENCODED_LEN,
    SIDECAR_MAGIC_BYTE, entry_bin_path, entry_meta_path, read_sidecar_mtime, shard_dir,
    touch_sidecar, write_sidecar,
};

// ── Startup-sweep public API ─────────────────────────────────────────────────

/// Minimum mtime age for a `.tmp.*` file to be considered a crashed-writer
/// leftover and removed by [`sweep_stale_tempfiles`].
///
/// 1 hour gives any in-flight `write_entry` call plenty of time to finish
/// before its tempfile is collected.
pub const STALE_TEMPFILE_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Minimum mtime age for a non-current engine-version subdirectory to be
/// pruned by [`prune_orphan_engine_version_dirs`].
///
/// 30 days ensures an older build's cache is not discarded during rapid
/// iteration, while still reclaiming disk space over time.
pub const ORPHAN_DIR_AGE: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);

/// Outcome of a startup-sweep operation.
///
/// Mirrors [`EvictionReport`] in shape: a plain `Copy` value returned from
/// each sweep function so callers can log or assert on the results without
/// coupling to internal bookkeeping types.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Number of stale `.tmp.*` files removed by [`sweep_stale_tempfiles`].
    pub tempfiles_removed: u64,
    /// Number of orphan engine-version subdirectories removed by
    /// [`prune_orphan_engine_version_dirs`].
    pub orphan_dirs_removed: u64,
}

/// Delete stale `.tmp.*` crashed-writer leftovers under `cache_root`.
///
/// Recursively walks the entire `cache_root` subtree. Any regular file whose
/// name starts with `.tmp.` and whose mtime is older than [`STALE_TEMPFILE_AGE`]
/// is removed. Files and directories that cannot be read or removed are skipped
/// with a `tracing::debug!` log entry — individual failures never abort the
/// sweep or propagate to the caller.
///
/// Returns a [`SweepReport`] with `tempfiles_removed` set to the number of
/// files actually deleted. `orphan_dirs_removed` is always 0 (this function
/// does not prune directories; see [`prune_orphan_engine_version_dirs`]).
///
/// # Non-blocking
///
/// If `cache_root` does not exist, returns `SweepReport::default()` immediately
/// without any error — the sweep is a no-op on a first run or a clean system.
// G-allow: task #2978 (done) stale-tempfile sweep; called by the sweep_persistent_cache_at_startup engine-admin wrapper
pub fn sweep_stale_tempfiles(cache_root: &Path) -> SweepReport {
    let mut report = SweepReport::default();
    let now = std::time::SystemTime::now();

    // Guard: absent cache_root → silent no-op (mirrors evict_over_cap's
    // NotFound → Ok(default) idiom).
    match std::fs::metadata(cache_root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return report,
        Err(e) => {
            tracing::debug!(
                "sweep_stale_tempfiles: cannot stat cache_root {:?}: {e}",
                cache_root
            );
            return report;
        }
    }

    sweep_stale_tempfiles_recursive(cache_root, now, &mut report);
    report
}

/// Recursive helper for [`sweep_stale_tempfiles`].
fn sweep_stale_tempfiles_recursive(
    dir: &Path,
    now: std::time::SystemTime,
    report: &mut SweepReport,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            tracing::debug!("sweep_stale_tempfiles: cannot read_dir {:?}: {e}", dir);
            return;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                tracing::debug!(
                    "sweep_stale_tempfiles: cannot read dir entry in {:?}: {e}",
                    dir
                );
                continue;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                tracing::debug!(
                    "sweep_stale_tempfiles: cannot get file_type for {:?}: {e}",
                    path
                );
                continue;
            }
        };

        if file_type.is_dir() {
            sweep_stale_tempfiles_recursive(&path, now, report);
            continue;
        }

        // Only act on regular files whose name starts with ".tmp.".
        if !file_type.is_file() {
            continue;
        }
        let is_tmp = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with(".tmp."))
            .unwrap_or(false);
        if !is_tmp {
            continue;
        }

        // Age check: Err from duration_since (mtime in the future / clock
        // skew) → treat as age 0 → NOT stale (conservative).
        let mtime = match entry.metadata().and_then(|m| m.modified()) {
            Ok(t) => t,
            Err(e) => {
                tracing::debug!(
                    "sweep_stale_tempfiles: cannot read mtime for {:?}: {e}",
                    path
                );
                continue;
            }
        };
        let age = match now.duration_since(mtime) {
            Ok(d) => d,
            Err(_) => continue, // mtime in the future → keep
        };
        if age <= STALE_TEMPFILE_AGE {
            continue;
        }

        match std::fs::remove_file(&path) {
            Ok(()) => {
                tracing::debug!("sweep_stale_tempfiles: removed stale tempfile {:?}", path);
                report.tempfiles_removed += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Concurrently removed by another process — not an error.
            }
            Err(e) => {
                tracing::debug!("sweep_stale_tempfiles: cannot remove {:?}: {e}", path);
            }
        }
    }
}

/// Prune engine-version subdirectories of `cache_root` that have not been
/// touched in [`ORPHAN_DIR_AGE`] (30 days) and are not the current build's
/// directory.
///
/// Only the immediate subdirectories of `cache_root` are inspected — each
/// represents one engine-version-hash. The subdirectory named
/// `current_engine_version` is **never** removed, even if its mtime is
/// somehow older than the threshold.
///
/// Returns a [`SweepReport`] with `orphan_dirs_removed` set to the number of
/// directories recursively deleted. `tempfiles_removed` is always 0.
///
/// Individual metadata-read or `remove_dir_all` failures are swallowed with a
/// `tracing::debug!` and the loop continues (best-effort). An absent
/// `cache_root` returns `SweepReport::default()`.
// G-allow: task #2978 (done) orphan-engine-version pruning; called by the sweep_persistent_cache_at_startup engine-admin wrapper
pub fn prune_orphan_engine_version_dirs(
    cache_root: &Path,
    current_engine_version: &str,
) -> SweepReport {
    let mut report = SweepReport::default();

    // Safety net: an empty current_engine_version means the caller could not
    // determine the live build's version (e.g. a build-time env var
    // resolution failure that silently fell back to ""). In that case we have
    // no reliable way to identify the live cache subdir and must skip the
    // prune entirely rather than risk deleting it.
    if current_engine_version.is_empty() {
        tracing::warn!(
            "prune_orphan_engine_version_dirs: current_engine_version is empty; \
             skipping prune to avoid destroying live cache subdirs"
        );
        return report;
    }

    let now = std::time::SystemTime::now();

    // Guard: absent cache_root → silent no-op.
    match std::fs::metadata(cache_root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return report,
        Err(e) => {
            tracing::debug!(
                "prune_orphan_engine_version_dirs: cannot stat cache_root {:?}: {e}",
                cache_root
            );
            return report;
        }
    }

    let entries = match std::fs::read_dir(cache_root) {
        Ok(e) => e,
        Err(e) => {
            tracing::debug!(
                "prune_orphan_engine_version_dirs: cannot read_dir {:?}: {e}",
                cache_root
            );
            return report;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                tracing::debug!(
                    "prune_orphan_engine_version_dirs: cannot read entry in {:?}: {e}",
                    cache_root
                );
                continue;
            }
        };

        // Only inspect directories.
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                tracing::debug!(
                    "prune_orphan_engine_version_dirs: cannot get file_type for {:?}: {e}",
                    entry.path()
                );
                continue;
            }
        };
        if !file_type.is_dir() {
            continue;
        }

        // Never prune the current-build subdir — check by exact name BEFORE
        // any age check, as specified in the task design decisions.
        let dir_name = entry.file_name();
        if dir_name.to_str() == Some(current_engine_version) {
            continue;
        }

        // Age check via directory mtime.
        //
        // Note: a directory's mtime advances only when a *direct* child is
        // created, removed, or renamed — not when files deeper in the tree
        // are modified or accessed. For an engine-version subdir, direct
        // children are shard dirs (2-hex prefix dirs), so the mtime
        // essentially freezes once all ~256 possible shards exist. This is
        // intentional: non-current engine-version dirs receive no new writes
        // after a build transition, so a stale mtime reliably signals
        // "this version is no longer in use".
        let mtime = match entry.metadata().and_then(|m| m.modified()) {
            Ok(t) => t,
            Err(e) => {
                tracing::debug!(
                    "prune_orphan_engine_version_dirs: cannot read mtime for {:?}: {e}",
                    entry.path()
                );
                continue;
            }
        };
        let age = match now.duration_since(mtime) {
            Ok(d) => d,
            Err(_) => continue, // mtime in the future → keep (conservative)
        };
        if age <= ORPHAN_DIR_AGE {
            continue;
        }

        // Prune this orphan subtree.
        let path = entry.path();
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {
                tracing::debug!(
                    "prune_orphan_engine_version_dirs: removed orphan dir {:?}",
                    path
                );
                report.orphan_dirs_removed += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Concurrently removed — not an error.
            }
            Err(e) => {
                tracing::debug!(
                    "prune_orphan_engine_version_dirs: cannot remove {:?}: {e}",
                    path
                );
            }
        }
    }

    report
}

/// Perform the full startup-sweep of `cache_root`: stale tempfiles first,
/// then orphan engine-version directories.
///
/// This is the canonical entry point for the two-pass startup cleanup. It
/// composites [`sweep_stale_tempfiles`] and
/// [`prune_orphan_engine_version_dirs`] in a fixed order:
///
/// 1. **Tempfile sweep** — removes `.tmp.*` crashed-writer leftovers.
/// 2. **Orphan-dir prune** — removes engine-version subdirs older than 30 days
///    (except `current_engine_version`).
///
/// The fixed order is documented so callers can reason about the interaction:
/// a `.tmp.*` file inside an orphan dir may be collected by the tempfile pass
/// before the dir is pruned, or the dir prune may subsume it — both outcomes
/// are correct. Each pass is independently idempotent, so the composition is
/// also idempotent.
///
/// **Performance note:** because the tempfile sweep runs first and recurses the
/// entire `cache_root` subtree unconditionally, it descends into orphan
/// engine-version dirs that the subsequent prune pass will remove wholesale.
/// For a long-lived cache with several stale build dirs this is a small amount
/// of wasted stat(2) work. It is accepted for v1 given the startup-sweep
/// framing ("cheap, run synchronously") and the simplicity of keeping the two
/// passes independent. A future optimisation could run prune first and then
/// limit the tempfile walk to surviving subdirs, but that would couple the
/// passes.
///
/// Returns the field-wise sum of the two [`SweepReport`]s. An absent
/// `cache_root` returns `SweepReport::default()`.
pub fn sweep_on_startup(cache_root: &Path, current_engine_version: &str) -> SweepReport {
    let a = sweep_stale_tempfiles(cache_root);
    let b = prune_orphan_engine_version_dirs(cache_root, current_engine_version);
    SweepReport {
        tempfiles_removed: a.tempfiles_removed + b.tempfiles_removed,
        orphan_dirs_removed: a.orphan_dirs_removed + b.orphan_dirs_removed,
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::forward_mtime;
    use super::*;

    // ── startup-sweep tests ──────────────────────────────────────────────────

    /// Step-1 RED: `sweep_stale_tempfiles` removes only old `.tmp.*` files.
    ///
    /// Fixture: a shard dir containing
    /// * a fresh `.tmp.fresh` file (mtime ≈ now),
    /// * an old `.tmp.old` file (backdated well past `STALE_TEMPFILE_AGE`),
    /// * a `.bin` and `.meta` pair also backdated past the threshold (but
    ///   NOT `.tmp.*`-prefixed, so they must survive).
    ///
    /// After `sweep_stale_tempfiles(cache_root)`:
    /// * `.tmp.old` is gone,
    /// * `.tmp.fresh`, `.bin`, `.meta` all remain,
    /// * `SweepReport { tempfiles_removed: 1, orphan_dirs_removed: 0 }`.
    #[test]
    fn sweep_stale_tempfiles_removes_only_old_tmp_files_not_bin_or_meta() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "aabb000000000000000000000000aabb";
        let inp = "ccdd111111111111111111111111ccdd";

        let sd = shard_dir(root, eng, inp);
        std::fs::create_dir_all(&sd).unwrap();

        // Fresh .tmp file — mtime = now, must NOT be swept.
        let fresh = sd.join(".tmp.fresh");
        std::fs::write(&fresh, b"in-flight write").unwrap();

        // Old .tmp file — backdated past threshold, must be swept.
        let old_tmp = sd.join(".tmp.old");
        std::fs::write(&old_tmp, b"crashed-writer leftover").unwrap();
        backdate_mtime(&old_tmp, STALE_TEMPFILE_AGE.as_secs() + 60);

        // Old .bin + .meta pair — old but NOT .tmp.* prefixed → must survive.
        let bin = entry_bin_path(root, eng, inp);
        let meta = entry_meta_path(root, eng, inp);
        std::fs::write(&bin, b"bin-data").unwrap();
        std::fs::write(&meta, b"meta-data").unwrap();
        backdate_mtime(&bin, STALE_TEMPFILE_AGE.as_secs() + 60);
        backdate_mtime(&meta, STALE_TEMPFILE_AGE.as_secs() + 60);

        let report = sweep_stale_tempfiles(root);

        assert!(
            !old_tmp.exists(),
            ".tmp.old must be removed by sweep_stale_tempfiles"
        );
        assert!(fresh.exists(), ".tmp.fresh must survive (mtime is recent)");
        assert!(
            bin.exists(),
            ".bin must survive regardless of age (not a .tmp.* file)"
        );
        assert!(
            meta.exists(),
            ".meta must survive regardless of age (not a .tmp.* file)"
        );
        assert_eq!(
            report.tempfiles_removed, 1,
            "SweepReport.tempfiles_removed must be 1"
        );
        assert_eq!(
            report.orphan_dirs_removed, 0,
            "sweep_stale_tempfiles must not touch dirs (orphan_dirs_removed == 0)"
        );
    }

    // ── step-3 defensiveness tests ───────────────────────────────────────────

    /// Step-3(a): `sweep_stale_tempfiles` on a non-existent `cache_root`
    /// returns `SweepReport::default()` without panicking or returning Err.
    #[test]
    fn sweep_stale_tempfiles_absent_cache_root_returns_default_no_panic() {
        let tmp = tempfile::TempDir::new().unwrap();
        // Point to a path that definitely doesn't exist.
        let nonexistent = tmp.path().join("no_such_cache_root");
        let report = sweep_stale_tempfiles(&nonexistent);
        assert_eq!(
            report,
            SweepReport::default(),
            "absent cache_root must yield SweepReport::default()"
        );
    }

    /// Step-3(b): `sweep_stale_tempfiles` on an empty `cache_root` returns a
    /// zeroed report and makes no filesystem changes.
    #[test]
    fn sweep_stale_tempfiles_empty_cache_root_returns_default_no_fs_change() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let report = sweep_stale_tempfiles(root);
        assert_eq!(
            report,
            SweepReport::default(),
            "empty cache_root must yield SweepReport::default()"
        );
        // The tempdir itself must still exist.
        assert!(root.exists(), "empty cache_root directory must still exist");
    }

    /// Step-3(c): an old `.tmp.*` file placed inside a non-current
    /// engine-version subdir (orphan subdir) is swept by
    /// `sweep_stale_tempfiles` — proves the walker recurses across the whole
    /// subtree, not just the live subdir.
    ///
    /// Layout: `cache_root/<orphan_eng_ver>/ab/.tmp.x` (backdated > threshold).
    #[test]
    fn sweep_stale_tempfiles_recurses_into_orphan_engine_version_subdirs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();

        // Use a hash that is NOT the live ENGINE_VERSION_HASH.
        let orphan_eng = "dead000000000000000000000000dead";
        let inp = "abcd111111111111111111111111abcd";

        let sd = shard_dir(root, orphan_eng, inp);
        std::fs::create_dir_all(&sd).unwrap();

        let stale_tmp = sd.join(".tmp.x");
        std::fs::write(&stale_tmp, b"orphan-shard-crash-leftover").unwrap();
        backdate_mtime(&stale_tmp, STALE_TEMPFILE_AGE.as_secs() + 120);

        let report = sweep_stale_tempfiles(root);

        assert!(
            !stale_tmp.exists(),
            ".tmp.x inside an orphan engine-version subdir must be swept"
        );
        assert_eq!(
            report.tempfiles_removed, 1,
            "tempfiles_removed must be 1 for the file in the orphan subdir"
        );
        assert_eq!(report.orphan_dirs_removed, 0);
    }

    /// Clock-skew defensiveness: entries whose mtime is in the **future**
    /// relative to `now` cause `now.duration_since(mtime)` to return
    /// `Err(SystemTimeError)`. Both sweep functions guard this with
    /// `Err(_) => continue` (the `Err(_) => continue` arm in
    /// `sweep_stale_tempfiles_recursive`; the matching `Err(_) => continue`
    /// arm in the candidate loop of `prune_orphan_engine_version_dirs`),
    /// keeping the entry rather than treating it as stale.
    ///
    /// This test pins that conservative-keep behavior. If either `Err(_) =>
    /// continue` branch were changed to treat the error as "stale" (e.g.
    /// `Err(_) => Duration::from_secs(u64::MAX)`), the file and directory below
    /// would be removed and both assertions would fail.
    #[test]
    fn sweep_keeps_entries_with_future_mtime_under_clock_skew() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();

        // Use a hash distinct from ENGINE_VERSION_HASH so the orphan dir is a
        // genuine prune candidate (name != current).
        let orphan_eng = "dead000000000000000000000000dead";
        let inp = "abcd111111111111111111111111abcd";

        // Create a .tmp.* file inside the orphan shard dir.
        let sd = shard_dir(root, orphan_eng, inp);
        std::fs::create_dir_all(&sd).unwrap();
        let future_tmp = sd.join(".tmp.fresh_skew");
        std::fs::write(&future_tmp, b"in-flight write from the future").unwrap();
        // Forward-date well past STALE_TEMPFILE_AGE: if the function treated
        // future mtimes as stale this file would be removed.
        forward_mtime(&future_tmp, STALE_TEMPFILE_AGE.as_secs() + 60);

        // Forward-date the orphan engine-version dir itself well past
        // ORPHAN_DIR_AGE: if the function treated future mtimes as stale this
        // dir would be pruned.
        // NOTE: this call must come AFTER creating the shard dir and writing the
        // tmp file above — those fs operations update orphan_dir's mtime to ~now,
        // which would make it look fresh (age <= ORPHAN_DIR_AGE) and let it
        // survive for the wrong reason, masking any regression in the Err(_)
        // branch.
        let orphan_dir = root.join(orphan_eng);
        forward_mtime(&orphan_dir, ORPHAN_DIR_AGE.as_secs() + 60);
        // Defensive re-stat: confirm forward_mtime actually advanced the
        // directory's mtime well into the future (at least ORPHAN_DIR_AGE/2
        // past now).  A bare `mtime > now` check would pass even if
        // File::set_times silently updated the dir mtime to ~now rather than
        // the intended now + ORPHAN_DIR_AGE + 60s — the failure mode on some
        // tmpfs/overlayfs configs where set_times on directory FDs is a
        // no-op.  prune_orphan_engine_version_dirs would then see the dir as
        // fresh (age <= ORPHAN_DIR_AGE → continue), passing the test for the
        // wrong reason and masking any regression in the Err(_) branch.
        let threshold = std::time::SystemTime::now()
            .checked_add(ORPHAN_DIR_AGE / 2)
            .expect("ORPHAN_DIR_AGE/2 overflow is astronomically unlikely");
        assert!(
            std::fs::metadata(&orphan_dir).unwrap().modified().unwrap() > threshold,
            "forward_mtime must advance orphan_dir's mtime by more than \
             ORPHAN_DIR_AGE/2 (≈15 days) past `now`; a bare `mtime > now` \
             passes even when set_times silently updates the dir mtime to ~now \
             (the no-op case on some tmpfs/overlayfs configs), masking \
             regressions in the `Err(_) => continue` branch of \
             prune_orphan_engine_version_dirs"
        );

        // Use a current version distinct from orphan_eng so orphan_dir is
        // considered a candidate by prune_orphan_engine_version_dirs.
        let current = "cccc000000000000000000000000cccc";

        let report_a = sweep_stale_tempfiles(root);
        assert_eq!(
            report_a,
            SweepReport::default(),
            "sweep_stale_tempfiles must not remove a .tmp.* file with a future mtime (clock skew)"
        );
        assert!(
            future_tmp.exists(),
            ".tmp.fresh_skew must survive: future mtime → Err(_) → keep branch"
        );

        let report_b = prune_orphan_engine_version_dirs(root, current);
        assert_eq!(
            report_b,
            SweepReport::default(),
            "prune_orphan_engine_version_dirs must not prune a dir with a future mtime (clock skew)"
        );
        assert!(
            orphan_dir.exists(),
            "orphan dir must survive: future mtime → Err(_) → keep branch"
        );
    }

    // ── prune_orphan_engine_version_dirs core behavior (step-5) ─────────────

    /// Step-5 RED: core behavior of `prune_orphan_engine_version_dirs`.
    ///
    /// Fixture: `cache_root` with three immediate subdirs:
    /// * `"old_orphan"` — backdated `> ORPHAN_DIR_AGE`, contains a file → must
    ///   be removed recursively.
    /// * `"fresh_orphan"` — recent mtime → must be kept.
    /// * one subdir named exactly equal to `current` and backdated `> 30d` →
    ///   must be kept (never prune the live cache dir).
    ///
    /// After the call:
    /// * `old_orphan` is gone (recursively),
    /// * `fresh_orphan` and the current-named subdir both remain,
    /// * `SweepReport { orphan_dirs_removed: 1, tempfiles_removed: 0 }`.
    #[test]
    fn prune_orphan_engine_version_dirs_removes_old_orphan_keeps_fresh_and_current() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let current = "cccc000000000000000000000000cccc";

        // old_orphan: old dir with a file inside → must be pruned recursively.
        let old_orphan = root.join("aaaa111111111111111111111111aaaa");
        std::fs::create_dir_all(&old_orphan).unwrap();
        std::fs::write(old_orphan.join("some_entry.bin"), b"data").unwrap();
        backdate_mtime(&old_orphan, ORPHAN_DIR_AGE.as_secs() + 60);

        // fresh_orphan: recent mtime → must be kept.
        let fresh_orphan = root.join("bbbb222222222222222222222222bbbb");
        std::fs::create_dir_all(&fresh_orphan).unwrap();
        // mtime = now (just created)

        // current subdir: old mtime, but must NEVER be pruned.
        let current_dir = root.join(current);
        std::fs::create_dir_all(&current_dir).unwrap();
        backdate_mtime(&current_dir, ORPHAN_DIR_AGE.as_secs() + 60);

        let report = prune_orphan_engine_version_dirs(root, current);

        assert!(
            !old_orphan.exists(),
            "old_orphan must be removed (older than ORPHAN_DIR_AGE)"
        );
        assert!(
            fresh_orphan.exists(),
            "fresh_orphan must survive (mtime is recent)"
        );
        assert!(
            current_dir.exists(),
            "current engine-version subdir must NEVER be pruned, even if old"
        );
        assert_eq!(
            report.orphan_dirs_removed, 1,
            "orphan_dirs_removed must be 1"
        );
        assert_eq!(
            report.tempfiles_removed, 0,
            "prune_orphan_engine_version_dirs must not touch tempfiles"
        );
    }

    // ── prune_orphan_engine_version_dirs defensiveness (step-7) ─────────────

    /// Step-7(a): `prune_orphan_engine_version_dirs` on a non-existent
    /// `cache_root` returns `SweepReport::default()` without panicking.
    #[test]
    fn prune_orphan_engine_version_dirs_absent_cache_root_returns_default() {
        let tmp = tempfile::TempDir::new().unwrap();
        let nonexistent = tmp.path().join("no_such_cache");
        let report =
            prune_orphan_engine_version_dirs(&nonexistent, "aaaa0000000000000000000000000000");
        assert_eq!(
            report,
            SweepReport::default(),
            "absent cache_root must yield SweepReport::default()"
        );
    }

    /// Step-7(b): a stray non-directory file directly under `cache_root`
    /// (even if old) is ignored — only directories are candidates for pruning.
    /// `orphan_dirs_removed` counts only dirs, never plain files.
    #[test]
    fn prune_orphan_engine_version_dirs_ignores_stray_files_at_top_level() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let current = "cccc000000000000000000000000cccc";

        // Stray non-directory file at cache_root level (e.g. leftover index).
        let stray = root.join(".tmp.junk");
        std::fs::write(&stray, b"stray").unwrap();
        backdate_mtime(&stray, ORPHAN_DIR_AGE.as_secs() + 60);

        let report = prune_orphan_engine_version_dirs(root, current);

        // Stray file must not be removed (only dirs are candidates).
        assert!(stray.exists(), "stray non-dir file must not be removed");
        assert_eq!(
            report.orphan_dirs_removed, 0,
            "orphan_dirs_removed must be 0 (no dirs pruned)"
        );
    }

    /// Step-7(c): an unfamiliar-named subdir (not 32-hex) that is old IS
    /// pruned by age alone — no hash-format validation is applied. The current
    /// subdir is still never touched.
    #[test]
    fn prune_orphan_engine_version_dirs_prunes_unfamiliar_named_old_subdir() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let current = "cccc000000000000000000000000cccc";

        // Old subdir with an unusual name (not 32-hex).
        let weird_old = root.join("legacy-build-2024");
        std::fs::create_dir_all(&weird_old).unwrap();
        backdate_mtime(&weird_old, ORPHAN_DIR_AGE.as_secs() + 60);

        // Current subdir (old mtime but must not be pruned).
        let current_dir = root.join(current);
        std::fs::create_dir_all(&current_dir).unwrap();
        backdate_mtime(&current_dir, ORPHAN_DIR_AGE.as_secs() + 60);

        let report = prune_orphan_engine_version_dirs(root, current);

        assert!(
            !weird_old.exists(),
            "unfamiliar-named old subdir must be pruned by age alone"
        );
        assert!(
            current_dir.exists(),
            "current engine-version subdir must never be pruned"
        );
        assert_eq!(report.orphan_dirs_removed, 1);
        assert_eq!(report.tempfiles_removed, 0);
    }

    /// Empty-`current_engine_version` safeguard: when the caller cannot
    /// determine the live build's engine-version hash (e.g. a build-time env
    /// var resolution failure that silently fell back to `""`), the prune is
    /// skipped wholesale to avoid catastrophically deleting the live cache
    /// subdir (which would also be unidentifiable).
    ///
    /// This test pins the `if current_engine_version.is_empty()` early-return
    /// guard at the top of `prune_orphan_engine_version_dirs`. If that guard
    /// were removed, the old subdir created below would be pruned and the
    /// `old_orphan.exists()` assertion would fail.
    #[test]
    fn prune_orphan_engine_version_dirs_with_empty_current_version_skips_all() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();

        // Create an old orphan-looking subdir that would normally be pruned if
        // given a real current_engine_version.
        let old_orphan = root.join("aaaa111111111111111111111111aaaa");
        std::fs::create_dir_all(&old_orphan).unwrap();
        backdate_mtime(&old_orphan, ORPHAN_DIR_AGE.as_secs() + 60);

        let report = prune_orphan_engine_version_dirs(root, "");

        assert!(
            old_orphan.exists(),
            "empty current_engine_version must skip the prune entirely; no dirs removed"
        );
        assert_eq!(
            report,
            SweepReport::default(),
            "empty current_engine_version must return SweepReport::default() without pruning"
        );
    }

    // ── sweep_on_startup composition + idempotence (step-9) ─────────────────

    /// Step-9 RED: `sweep_on_startup` aggregates both passes and is idempotent.
    ///
    /// Combined fixture:
    /// * An old `.tmp.*` file in an orphan shard dir.
    /// * An old orphan engine-version subdir (different from `current`).
    /// * The `current`-named subdir backdated > 30d (must survive).
    /// * A fresh regular entry (must survive).
    ///
    /// First call: both removals happen; `SweepReport` aggregates counts.
    /// Second call on the now-swept tree: `SweepReport::default()` (idempotent).
    /// Absent-root call: `SweepReport::default()` with no error.
    #[test]
    fn sweep_on_startup_aggregates_both_passes_and_is_idempotent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let current = ENGINE_VERSION_HASH;

        // Old orphan engine-version subdir (will be pruned).
        let orphan_eng = "dead000000000000000000000000dead";
        let orphan_dir = root.join(orphan_eng);
        std::fs::create_dir_all(orphan_dir.join("ab")).unwrap();

        // Stale .tmp.* inside the orphan subdir — will be swept by tempfile pass.
        let stale_tmp = orphan_dir.join("ab").join(".tmp.crashed");
        std::fs::write(&stale_tmp, b"crash").unwrap();
        backdate_mtime(&stale_tmp, STALE_TEMPFILE_AGE.as_secs() + 120);
        // Backdate the orphan dir itself so the dir-prune pass removes it.
        backdate_mtime(&orphan_dir, ORPHAN_DIR_AGE.as_secs() + 60);

        // Current engine-version subdir — old mtime but must survive.
        let current_dir = root.join(current);
        std::fs::create_dir_all(&current_dir).unwrap();
        backdate_mtime(&current_dir, ORPHAN_DIR_AGE.as_secs() + 60);

        // Fresh regular entry in the current subdir (must survive).
        let live_sd = shard_dir(root, current, "ff001111111111111111111111111111");
        std::fs::create_dir_all(&live_sd).unwrap();
        let live_bin = live_sd.join("ff001111111111111111111111111111.bin");
        std::fs::write(&live_bin, b"live-data").unwrap();

        let report = sweep_on_startup(root, current);

        // tempfiles_removed: stale .tmp.* was swept (may be 0 if the orphan dir
        // was pruned first — the fixed order is tempfiles first, dir prune second,
        // so the stale tempfile pass runs first and collects 1 file, then the
        // dir prune removes the orphan dir).
        assert_eq!(
            report.tempfiles_removed, 1,
            "stale .tmp.* in the orphan dir must be swept by the tempfile pass (runs first)"
        );
        assert_eq!(
            report.orphan_dirs_removed, 1,
            "the orphan engine-version dir must be pruned"
        );
        assert!(
            current_dir.exists(),
            "current engine-version subdir must survive"
        );
        assert!(
            live_bin.exists(),
            "live entry in current subdir must survive"
        );

        // Second call: idempotent — tree is already clean.
        let report2 = sweep_on_startup(root, current);
        assert_eq!(
            report2,
            SweepReport::default(),
            "second sweep_on_startup call on a clean tree must return SweepReport::default()"
        );

        // Absent cache_root: silent no-op.
        let tmp2 = tempfile::TempDir::new().unwrap();
        let nonexistent = tmp2.path().join("no_cache");
        let report3 = sweep_on_startup(&nonexistent, current);
        assert_eq!(
            report3,
            SweepReport::default(),
            "absent cache_root must yield SweepReport::default()"
        );
    }
}
