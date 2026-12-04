//! Cost-weighted LRU eviction within the current engine version:
//! [`evict_over_cap`] removes the entries with the highest
//! [`eviction_score`] (old and cheap to recompute) until the `.bin` footprint
//! is at or below the cap.

use std::io;
use std::path::{Path, PathBuf};

use super::layout::{CacheEntryHeader, read_sidecar_mtime};

/// Result returned by [`evict_over_cap`] describing what was removed.
///
/// All three fields together give the caller — and `reify cache stats` —
/// everything needed to understand the post-eviction state:
/// * `evicted_count` + `evicted_bytes` describe what was removed.
/// * `remaining_bytes` describes the post-eviction footprint (callers can
///   assert the cap was actually met by checking `remaining_bytes <= cap_bytes`).
///
/// Excluded intentionally: per-entry detail (would couple the report shape to
/// the internal candidate format), time taken (callers can measure externally),
/// and the cap echo (the caller supplied it).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EvictionReport {
    /// Number of `.bin` entries removed.
    pub evicted_count: u64,
    /// Total bytes removed (sum of evicted `.bin` file sizes).
    pub evicted_bytes: u64,
    /// On-disk `.bin` byte total that remains after eviction.
    pub remaining_bytes: u64,
}

/// Evict entries from `cache_root/<engine_version_hash>` until the total
/// `.bin` footprint is at or below `cap_bytes`.
///
/// # Scope
///
/// Only the subdir for `engine_version_hash` is walked. Cross-version GC
/// is a separate startup-sweep task per PRD `docs/prds/v0_3/persistent-fea-cache.md`
/// §"GC policy".
///
/// # Algorithm
///
/// 1. Walk every `.bin` file in `<cache_root>/<engine_version_hash>/**/*.bin`.
///    `.tmp.*` in-flight writes and `.meta` sidecars are skipped.
/// 2. Read [`CacheEntryHeader`] (92 bytes, no body decompression) for `solve_time_ms`.
/// 3. Last-access signal = `.meta` sidecar mtime via [`read_sidecar_mtime`];
///    if the sidecar is absent (crash-orphan `.bin`), falls back to `.bin` mtime.
/// 4. Sort candidates by [`eviction_score`] **descending** (highest score = first to evict).
/// 5. Remove `.bin` + `.meta` pairs in score order until `remaining ≤ cap_bytes`.
///
/// # Errors
///
/// Returns `Ok(EvictionReport::default())` when the engine-version subdir does
/// not exist (no entries → nothing to evict). Other `io::Error` kinds propagate.
///
/// # Observability
///
/// Emits one `tracing::info!` event at the `reify_eval::persistent_cache::gc`
/// target (message: `"evict_over_cap complete"`) **only** on the happy-path
/// return — i.e., after the eviction loop completes without error.  Early-return
/// paths (engine-version subdir absent, total already ≤ cap) stay silent.
/// Any `Err` propagated from within the eviction loop exits without emitting the
/// INFO summary; callers that want GC diagnostics on error paths must inspect the
/// returned `io::Error` value directly.
pub fn evict_over_cap(
    cache_root: &Path,
    engine_version_hash: &str,
    cap_bytes: u64,
) -> io::Result<EvictionReport> {
    let subdir = cache_root.join(engine_version_hash);
    match subdir.metadata() {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(EvictionReport::default());
        }
        Err(e) => return Err(e),
    }

    // Walk engine-version subdir: shard_dirs are the two-char subdirs under subdir.
    // Collect all .bin candidates (skip .tmp.* in-flight writes and .meta sidecars).
    let mut candidates: Vec<EvictionCandidate> = Vec::new();
    let mut total_bytes: u64 = 0;

    for shard_entry in std::fs::read_dir(&subdir)? {
        let shard_entry = shard_entry?;
        let shard_path = shard_entry.path();
        if !shard_path.is_dir() {
            // Non-directory entries directly under the engine-version subdir
            // (e.g., a stale debug-touch file or a partial cross-version migration
            // leftover) are silently skipped.  A future `reify cache fsck` pass
            // will surface these; no action needed here.
            continue;
        }
        for file_entry in std::fs::read_dir(&shard_path)? {
            let file_entry = file_entry?;
            let file_path = file_entry.path();
            // Only include .bin files; skip .tmp.*, .meta, and anything else.
            match file_path.extension().and_then(|e| e.to_str()) {
                Some("bin") => {}
                _ => continue,
            }
            // Also skip .tmp.* prefixed files (in-flight tempfile writes).
            if file_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(".tmp."))
                .unwrap_or(false)
            {
                continue;
            }
            // Derive .meta path: same stem, .meta extension.
            let meta_path = file_path.with_extension("meta");

            // Read last-access from sidecar mtime.  When the sidecar is absent
            // (crash-orphan .bin: `write_entry` persists `.bin` then calls
            // `write_sidecar`; a crash between those two steps leaves an orphan
            // `.bin` with no `.meta`), fall back to the `.bin` file's own mtime.
            // `.bin` mtime is set at write time and is a safe substitute until
            // the sidecar is recreated by the next `read_entry` hit.
            // Any other I/O error propagates.
            //
            // Race site #1 — concurrent eviction: another reify process may
            // have removed this .bin between read_dir and here (see the
            // `we_removed_bin` match in the remove loop below for the same
            // race on the eviction side).  On NotFound from metadata(),
            // skip to the next file_entry rather than propagating the
            // transient error.
            let last_access = match read_sidecar_mtime(&meta_path) {
                Ok(t) => t,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    // Sidecar absent — fall back to .bin mtime.  If .bin is
                    // also gone (concurrent eviction hit after read_dir),
                    // continue to the next file_entry.
                    match std::fs::metadata(&file_path) {
                        Ok(m) => m.modified()?,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            };

            // Open .bin once: read both the file size and the 92-byte fixed-length
            // header from the same file descriptor, saving one stat(2) syscall per
            // candidate compared to `file_entry.metadata()` + a second `File::open`.
            //
            // On a corrupt or truncated .bin (header decode fails), assign
            // `solve_time_ms = 0` so the entry scores maximally high and self-heals
            // on the next GC run — mirroring `read_entry` which returns `Ok(None)`
            // on header mismatch rather than propagating the error.
            //
            // Race site #2/3 — concurrent eviction: File::open or f.metadata()
            // returns NotFound when another process deletes the .bin after
            // read_dir listed it but before we open it (race site #2), or in
            // the narrow window between open(2) and fstat(2) (race site #3).
            // Both cases: continue to the next file_entry.  Mirrors race site
            // #1 above and the `we_removed_bin` NotFound suppression in the
            // eviction loop below.
            use std::fs::File;
            use std::io::BufReader;
            let f = match File::open(&file_path) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // race site #2
                Err(e) => return Err(e),
            };
            let bin_size = match f.metadata() {
                Ok(m) => m.len(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // race site #3
                Err(e) => return Err(e),
            };
            let solve_time_ms = match CacheEntryHeader::read_from(&mut BufReader::new(f)) {
                Ok(hdr) => hdr.solve_time_ms,
                Err(_) => 0, // corrupt/truncated: treat as free-to-evict; self-heals
            };

            total_bytes += bin_size;
            candidates.push(EvictionCandidate {
                bin_path: file_path,
                meta_path,
                bin_size,
                last_access,
                solve_time_ms,
            });
        }
    }

    // Under cap — nothing to evict; report the actual on-disk total.
    if total_bytes <= cap_bytes {
        return Ok(EvictionReport {
            evicted_count: 0,
            evicted_bytes: 0,
            remaining_bytes: total_bytes,
        });
    }

    // Cost-aware sort: highest eviction_score first.
    //
    // `eviction_score(now, last_access, solve_time_ms) = age_secs / max(solve_time_ms, 1)`
    // per PRD `docs/prds/v0_3/persistent-fea-cache.md` §"GC policy". A high score
    // means the entry is cheap to recompute AND has not been accessed recently —
    // evict it before an expensive-but-recently-accessed entry.
    //
    // `f64::partial_cmp` covers all finite values; NaN is impossible here (age_secs
    // is non-negative, denominator is ≥ 1), but `unwrap_or(Equal)` is used for
    // soundness rather than panicking on a hypothetical NaN.
    let now = std::time::SystemTime::now();
    candidates.sort_by(|a, b| {
        let sa = eviction_score(now, a.last_access, a.solve_time_ms);
        let sb = eviction_score(now, b.last_access, b.solve_time_ms);
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });

    // Evict candidates in order until remaining ≤ cap_bytes.
    let mut evicted_count: u64 = 0;
    let mut evicted_bytes: u64 = 0;
    let mut remaining: u64 = total_bytes;

    for candidate in &candidates {
        if remaining <= cap_bytes {
            break;
        }
        // Remove .bin; suppress NotFound (concurrent eviction race: another
        // `reify` process may have removed this entry between the candidate-walk
        // above and now).  Regardless of who removed the file the bytes are gone
        // from disk — `remaining` is always decremented.  Only `evicted_count`
        // and `evicted_bytes` credit work done by THIS invocation.
        let we_removed_bin = match std::fs::remove_file(&candidate.bin_path) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        // Remove .meta — suppress NotFound only (crash-orphan .bin never had one,
        // or a concurrent eviction already cleaned it up).
        // All other errors propagate via `?`.
        match std::fs::remove_file(&candidate.meta_path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        if we_removed_bin {
            evicted_count += 1;
            evicted_bytes += candidate.bin_size;
            let age_secs = now
                .duration_since(candidate.last_access)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            // Hot-path: fires once per evicted entry inside the eviction loop.
            // With `RUST_LOG=reify_eval::persistent_cache::gc=debug` enabled on
            // a large cache, bin_path formatting + field encoding will dominate
            // loop cost.  Keep at DEBUG; do NOT elevate to INFO.
            tracing::debug!(
                target: "reify_eval::persistent_cache::gc",
                bin_path = %candidate.bin_path.display(),
                bin_size = candidate.bin_size,
                solve_time_ms = candidate.solve_time_ms,
                age_secs,
                "evicting cache entry"
            );
        }
        remaining -= candidate.bin_size;

        // Best-effort shard-dir housekeeping: attempt to prune the two-char
        // shard dir once this candidate's files are gone.  Three cases:
        //   `Ok(())`             — shard is now empty and was removed.
        //   `DirectoryNotEmpty`  — other entries in this shard survive this
        //                          eviction run; will be pruned on a future
        //                          call that drains the shard.
        //   `NotFound`           — a concurrent reify process already pruned it.
        //   `Err(_)` catch-all   — PermissionDenied and other unexpected kinds
        //                          are silently swallowed so that housekeeping
        //                          never aborts an otherwise-successful eviction.
        // Intentionally does NOT attempt to remove the engine-version subdir —
        // that is owned by the startup-sweep task (cross-version orphan pruning).
        if let Some(parent) = candidate.bin_path.parent() {
            match std::fs::remove_dir(parent) {
                Ok(()) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                    ) => {}
                Err(e) => {
                    // Unexpected error kind (e.g. PermissionDenied, Interrupted,
                    // ReadOnlyFilesystem from a FUSE backend).  Best-effort:
                    // shard-dir housekeeping must never abort an otherwise-successful
                    // eviction run.  Log at debug so the error is observable in
                    // diagnostics without surfacing to the caller.
                    tracing::debug!(
                        ?e,
                        shard_dir = %parent.display(),
                        "evict_over_cap: unexpected error pruning shard dir (suppressed; best-effort)"
                    );
                }
            }
        }
    }

    tracing::info!(
        target: "reify_eval::persistent_cache::gc",
        evicted_count,
        evicted_bytes,
        remaining_bytes = remaining,
        cap_bytes,
        engine_version_hash = %engine_version_hash,
        "evict_over_cap complete"
    );

    Ok(EvictionReport {
        evicted_count,
        evicted_bytes,
        remaining_bytes: remaining,
    })
}

/// Internal candidate record used by the eviction loop.
struct EvictionCandidate {
    bin_path: PathBuf,
    meta_path: PathBuf,
    bin_size: u64,
    last_access: std::time::SystemTime,
    solve_time_ms: u64,
}

/// Compute the cost-weighted LRU eviction score for a cache entry.
///
/// Formula per PRD `docs/prds/v0_3/persistent-fea-cache.md` §"GC policy":
///
/// ```text
/// score = age_secs / max(solve_time_ms, 1)
/// ```
///
/// A **higher** score means the entry should be evicted **first** — it is
/// old (large numerator) and cheap to re-compute (small denominator).
///
/// # Arguments
///
/// * `now` — wall-clock instant used as the reference for age calculation.
///   Pass `SystemTime::now()` once per eviction run and reuse it for all
///   candidates to produce a stable total ordering.
/// * `last_access` — mtime of the `.meta` sidecar file, or `.bin` mtime as
///   a fallback (see [`evict_over_cap`]).
/// * `solve_time_ms` — solver wall-time from [`CacheEntryHeader::solve_time_ms`].
///   The `max(_, 1)` clamp prevents division-by-zero for sub-millisecond
///   solves (those entries are essentially free to recompute and score very
///   high, which is correct behaviour — evict them first).
///
/// # Clock-skew safety
///
/// If `last_access` is in the future relative to `now`
/// (`SystemTime::duration_since` returns `Err`), the age is treated as `0.0`
/// seconds — the entry is considered just-touched and scores low. This is the
/// conservative choice for clock-skew scenarios.
pub fn eviction_score(
    now: std::time::SystemTime,
    last_access: std::time::SystemTime,
    solve_time_ms: u64,
) -> f64 {
    let age_secs = now
        .duration_since(last_access)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    age_secs / solve_time_ms.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistent_cache::test_support::{backdate_mtime, make_sample_result};
    use crate::persistent_cache::{entry_bin_path, entry_meta_path, shard_dir, write_entry};
    use reify_compute_contract::ElasticResult;

    // ── Eviction primitive tests ──────────────────────────────────────────────

    #[test]
    fn eviction_score_formula_is_age_secs_over_max_solve_time_ms_one() {
        use std::time::{Duration, SystemTime};

        const EPS: f64 = 1e-9;

        let now = SystemTime::now();

        // (a) Ordinary case: last_access 100 s ago, solve_time_ms=10 → 100.0/10 = 10.0.
        let last_access_a = now - Duration::from_secs(100);
        let score_a = eviction_score(now, last_access_a, 10);
        assert!(
            (score_a - 10.0).abs() < EPS,
            "ordinary case: expected 10.0, got {score_a}"
        );

        // (b) Zero-clamp: last_access 60 s ago, solve_time_ms=0 → 60.0/max(0,1)=60.0 (NOT INFINITY).
        let last_access_b = now - Duration::from_secs(60);
        let score_b = eviction_score(now, last_access_b, 0);
        assert!(
            (score_b - 60.0).abs() < EPS,
            "zero-clamp case: expected 60.0, got {score_b}"
        );

        // (c) Just-touched: last_access == now, solve_time_ms=5 → 0.0.
        let score_c = eviction_score(now, now, 5);
        assert!(
            score_c.abs() < EPS,
            "just-touched case: expected 0.0, got {score_c}"
        );
    }

    /// Core PRD eviction policy test (deterministic RED/GREEN structure).
    ///
    /// Two entries in eng_A; one sentinel in eng_B.
    ///
    /// The discriminating scenario: `(a)` is CHEAP (solve_time_ms=1) with a
    /// slightly NEWER mtime than `(b)`; `(b)` is EXPENSIVE (solve_time_ms=10_000)
    /// with a slightly OLDER mtime.
    ///
    /// Naive LRU (sort by mtime ascending) evicts `(b)` first (oldest mtime).
    /// Cost-aware sort by `eviction_score` descending picks `(a)` first:
    ///   score(a) ≈ age_a / 1        (huge — cheap)
    ///   score(b) ≈ age_b / 10_000   (10_000× smaller — expensive)
    /// Since both are backdated to ~1970, age_a ≈ age_b and score(a) >> score(b).
    ///
    /// Cap = sz(b) so exactly one entry survives in eng_A.
    ///
    /// With cost-aware sort: evict (a) → remaining = sz(b) = cap → break.
    ///   → (a) gone, (b) survives: test PASSES.
    /// With naive LRU: evict (b) → remaining = sz(a); sz(a) ≤ cap = sz(b)
    ///   → (b) evicted, (a) survives: assertion "(a) .bin must be evicted" FAILS.
    #[test]
    fn evict_over_cap_evicts_cheap_stale_first_keeps_expensive_old_removes_meta_and_respects_engine_version_scope()
     {
        use std::time::{Duration, UNIX_EPOCH};

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng_a = "aaaa0000000000000000000000000000";
        let eng_b = "bbbb0000000000000000000000000000";

        // (a) cheap-stale: low solve_time_ms, mtime = epoch_base + 60 s (slightly newer).
        // (b) expensive-old: high solve_time_ms, mtime = epoch_base (slightly older).
        // (d) sentinel in eng_B: untouched by eviction scoped to eng_A.
        let inp_a = "aa00000000000000000000000000aaaa"; // cheap-stale
        let inp_b = "bb00000000000000000000000000bbbb"; // expensive-old
        let inp_d = "dd00000000000000000000000000dddd"; // sentinel in eng_B

        let cheap = ElasticResult {
            solve_time_ms: 1,
            ..make_sample_result()
        };
        let expensive = ElasticResult {
            solve_time_ms: 10_000,
            ..make_sample_result()
        };

        write_entry(root, eng_a, inp_a, &cheap).unwrap();
        write_entry(root, eng_a, inp_b, &expensive).unwrap();
        write_entry(root, eng_b, inp_d, &cheap).unwrap();

        // epoch_base is ~1970 so both entries are "ancient" relative to now.
        // (a) is 60 s newer than (b) — naive LRU evicts (b) first.
        // score(a) = age_a/1 >> score(b) = age_b/10_000 — cost-aware evicts (a) first.
        let epoch_base = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mtime_a = epoch_base + Duration::from_secs(60); // newer mtime
        let mtime_b = epoch_base; // older mtime

        for (inp, mtime) in [(inp_a, mtime_a), (inp_b, mtime_b)] {
            let meta = entry_meta_path(root, eng_a, inp);
            let f = std::fs::File::options()
                .write(true)
                .open(&meta)
                .expect("must open sidecar");
            f.set_times(std::fs::FileTimes::new().set_modified(mtime))
                .expect("must set mtime");
        }

        // Cap = sz(b): cost-aware evicts (a) → remaining = sz(b) = cap → break,
        // leaving (b) intact.  Naive LRU evicts (b) → remaining = sz(a) which may
        // be ≤ cap but assertion "(a) gone" then fails.
        let sz_a = std::fs::metadata(entry_bin_path(root, eng_a, inp_a))
            .unwrap()
            .len();
        let sz_b = std::fs::metadata(entry_bin_path(root, eng_a, inp_b))
            .unwrap()
            .len();
        let cap = sz_b;

        let report = evict_over_cap(root, eng_a, cap).unwrap();

        // (a) cheap-stale must be evicted (higher cost-weighted eviction score).
        assert!(
            !entry_bin_path(root, eng_a, inp_a).exists(),
            "(a) cheap-stale .bin must be evicted (cost-weighted score is higher)"
        );
        assert!(
            !entry_meta_path(root, eng_a, inp_a).exists(),
            "(a) cheap-stale .meta must be removed alongside .bin"
        );

        // (b) expensive-old must survive (lower cost-weighted score despite older mtime).
        assert!(
            entry_bin_path(root, eng_a, inp_b).exists(),
            "(b) expensive-old .bin must survive"
        );
        assert!(
            entry_meta_path(root, eng_a, inp_b).exists(),
            "(b) expensive-old .meta must survive"
        );

        // (d) sentinel in eng_B must be entirely untouched (engine-version scope).
        assert!(
            entry_bin_path(root, eng_b, inp_d).exists(),
            "(d) sentinel in eng_B .bin must be untouched"
        );
        assert!(
            entry_meta_path(root, eng_b, inp_d).exists(),
            "(d) sentinel in eng_B .meta must be untouched"
        );

        assert!(
            report.remaining_bytes <= cap,
            "remaining_bytes {} must be <= cap {}",
            report.remaining_bytes,
            cap
        );

        // Pin the report counters surfaced to `reify cache stats` — prevents a
        // future refactor from silently double-counting or misreporting.
        assert_eq!(
            report.evicted_count, 1,
            "exactly one entry must be evicted (only (a) cheap-stale)"
        );
        assert_eq!(
            report.evicted_bytes, sz_a,
            "evicted_bytes must equal the on-disk size of evicted entry (a)"
        );

        // No orphaned .meta files in eng_A (only (b)'s .meta should remain).
        for shard in std::fs::read_dir(root.join(eng_a)).unwrap() {
            let shard = shard.unwrap();
            for f in std::fs::read_dir(shard.path()).unwrap() {
                let f = f.unwrap();
                if f.path().extension().and_then(|e| e.to_str()) == Some("meta") {
                    let stem = f.path().file_stem().unwrap().to_str().unwrap().to_owned();
                    assert_eq!(
                        stem,
                        inp_b,
                        "unexpected orphaned .meta in eng_A: {:?}",
                        f.path()
                    );
                }
            }
        }
    }

    #[test]
    fn evict_over_cap_reduces_total_bytes_to_at_or_under_cap_when_over_cap() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "cccccccccccccccccccccccccccccc00";
        let inp1 = "aaaa111111111111111111111111aabb";
        let inp2 = "bbbb111111111111111111111111ccdd";
        let inp3 = "cccc111111111111111111111111eeff";

        let v = make_sample_result();
        write_entry(root, eng, inp1, &v).unwrap();
        write_entry(root, eng, inp2, &v).unwrap();
        write_entry(root, eng, inp3, &v).unwrap();

        // Measure one entry size and set cap so only ~1 entry can remain.
        let sz = std::fs::metadata(entry_bin_path(root, eng, inp1))
            .unwrap()
            .len();
        let total = sz * 3;
        // Cap just above one entry → at least two must evict.
        let cap = sz + sz / 2;
        assert!(total > cap, "test precondition: total must exceed cap");

        let report = evict_over_cap(root, eng, cap).unwrap();

        assert!(
            report.remaining_bytes <= cap,
            "remaining_bytes {} must be <= cap {}",
            report.remaining_bytes,
            cap
        );
        assert!(
            report.evicted_count >= 1,
            "at least one entry must have been evicted"
        );
        assert!(
            report.evicted_bytes >= 1,
            "evicted_bytes must be non-zero when entries were evicted"
        );

        // Recompute on-disk total and verify it matches remaining_bytes.
        let on_disk: u64 = [inp1, inp2, inp3]
            .iter()
            .filter_map(|inp| {
                let p = entry_bin_path(root, eng, inp);
                std::fs::metadata(&p).ok().map(|m| m.len())
            })
            .sum();
        assert_eq!(
            on_disk, report.remaining_bytes,
            "on-disk total must equal report.remaining_bytes"
        );
    }

    #[test]
    fn evict_over_cap_returns_zero_evictions_with_correct_remaining_bytes_when_under_cap() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb00";
        let inp1 = "1111111111111111111111111111aabb";
        let inp2 = "2222222222222222222222222222ccdd";

        let v1 = make_sample_result();
        let v2 = make_sample_result();
        write_entry(root, eng, inp1, &v1).unwrap();
        write_entry(root, eng, inp2, &v2).unwrap();

        // Measure the on-disk .bin sizes.
        let bin1 = entry_bin_path(root, eng, inp1);
        let bin2 = entry_bin_path(root, eng, inp2);
        let sz1 = std::fs::metadata(&bin1).unwrap().len();
        let sz2 = std::fs::metadata(&bin2).unwrap().len();
        let total = sz1 + sz2;

        // Cap is well above current total — nothing should be evicted.
        let cap = total + 1024;
        let report = evict_over_cap(root, eng, cap).unwrap();

        assert_eq!(
            report.evicted_count, 0,
            "evicted_count must be 0 when under cap"
        );
        assert_eq!(
            report.evicted_bytes, 0,
            "evicted_bytes must be 0 when under cap"
        );
        assert_eq!(
            report.remaining_bytes, total,
            "remaining_bytes must equal total .bin size: got {} expected {}",
            report.remaining_bytes, total
        );

        // Both .bin and .meta files must still exist.
        assert!(bin1.exists(), ".bin for inp1 must survive under-cap call");
        assert!(bin2.exists(), ".bin for inp2 must survive under-cap call");
        assert!(
            entry_meta_path(root, eng, inp1).exists(),
            ".meta for inp1 must survive"
        );
        assert!(
            entry_meta_path(root, eng, inp2).exists(),
            ".meta for inp2 must survive"
        );
    }

    #[test]
    fn evict_over_cap_returns_zero_evictions_when_engine_version_subdir_is_absent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        // 32-char hex engine-version hash; no subdir created under root.
        let eng = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa0";

        let report = evict_over_cap(root, eng, 1024).unwrap();
        assert_eq!(report.evicted_count, 0, "evicted_count");
        assert_eq!(report.evicted_bytes, 0, "evicted_bytes");
        assert_eq!(report.remaining_bytes, 0, "remaining_bytes");
    }

    /// Verify that a corrupt or zero-byte `.bin` file does not abort the entire
    /// eviction run.  The `read_entry` path already returns `Ok(None)` on a bad
    /// header; the GC path must be at least as forgiving.  A corrupt entry is
    /// treated as maximally evictable (`solve_time_ms = 0`) so it self-heals on
    /// the next GC run.
    #[test]
    fn evict_over_cap_treats_corrupt_bin_as_maximally_evictable_and_does_not_abort() {
        use std::time::{Duration, UNIX_EPOCH};

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "cc00000000000000000000000000cccc";
        let inp_good = "gg00000000000000000000000000gggg"; // well-formed entry
        let inp_bad = "bb00000000000000000000000000bbbb"; // will be overwritten with garbage

        // Write two real entries first so shard dirs exist.
        let good_val = ElasticResult {
            solve_time_ms: 10_000, // expensive — should be last to evict normally
            ..make_sample_result()
        };
        write_entry(root, eng, inp_good, &good_val).unwrap();
        write_entry(root, eng, inp_bad, &make_sample_result()).unwrap();

        // Overwrite the "bad" .bin with a 4-byte truncated body — header decode fails.
        let bad_bin = entry_bin_path(root, eng, inp_bad);
        std::fs::write(&bad_bin, b"\x00\x00\x00\x00").unwrap();

        // Back-date the bad entry's .meta so it is "ancient" relative to now.
        // (The good entry will have a recent mtime.)
        let ancient = UNIX_EPOCH + Duration::from_secs(1_000);
        let bad_meta = entry_meta_path(root, eng, inp_bad);
        {
            let f = std::fs::File::options()
                .write(true)
                .open(&bad_meta)
                .unwrap();
            f.set_times(std::fs::FileTimes::new().set_modified(ancient))
                .expect("must set mtime");
        }

        let sz_good = std::fs::metadata(entry_bin_path(root, eng, inp_good))
            .unwrap()
            .len();
        let sz_bad = std::fs::metadata(&bad_bin).unwrap().len();
        let total = sz_good + sz_bad;

        // Cap = sz_good → exactly one eviction needed.
        let cap = sz_good;
        assert!(total > cap, "test precondition");

        // Must NOT return Err — corrupt header must not abort the eviction run.
        let report = evict_over_cap(root, eng, cap)
            .expect("evict_over_cap must not abort on corrupt .bin header");

        // The corrupt (bad) entry must be evicted (solve_time_ms=0 → maximal score).
        assert!(!bad_bin.exists(), "corrupt .bin must be evicted");

        // The well-formed expensive entry must survive.
        assert!(
            entry_bin_path(root, eng, inp_good).exists(),
            "well-formed expensive .bin must survive"
        );

        assert!(
            report.remaining_bytes <= cap,
            "remaining_bytes {} must be <= cap {}",
            report.remaining_bytes,
            cap
        );
        assert_eq!(report.evicted_count, 1, "exactly one entry evicted");
    }

    /// Verify that the eviction walker skips in-flight `.tmp.*` tempfiles,
    /// orphaned `.meta` files without a companion `.bin`, and files with
    /// non-`.bin` extensions.  If any of these decoys were included,
    /// `remaining_bytes` would be inflated and — in the `.tmp.*` case — a
    /// future eviction could corrupt a concurrent `write_entry` caller's
    /// in-flight tempfile.
    #[test]
    fn evict_over_cap_skips_tmp_prefix_files_orphaned_meta_and_non_bin_extensions() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "ff00000000000000000000000000ffff";
        let inp = "ff00000000000000000000000000ffee";

        // Write one real entry so a shard dir exists for dropping decoys into.
        let v = make_sample_result();
        write_entry(root, eng, inp, &v).unwrap();
        let real_bin = entry_bin_path(root, eng, inp);
        let real_sz = std::fs::metadata(&real_bin).unwrap().len();

        // Locate the shard directory and drop three decoy files into it.
        let shard = shard_dir(root, eng, inp);

        // Decoy 1: `.tmp.deadbeef.bin` — has `.bin` extension but `.tmp.` prefix.
        //           Simulates an in-flight `write_entry` tempfile; must never be evicted.
        let decoy_tmp = shard.join(".tmp.deadbeef.bin");
        std::fs::write(&decoy_tmp, b"in-flight").unwrap();

        // Decoy 2: `orphan.meta` — `.meta` extension with no companion `.bin`.
        //           Simulates a leaked sidecar; walker must not count or touch it.
        let decoy_meta = shard.join("orphan.meta");
        std::fs::write(&decoy_meta, b"orphan").unwrap();

        // Decoy 3: `notes.txt` — wrong extension entirely.
        let decoy_txt = shard.join("notes.txt");
        std::fs::write(&decoy_txt, b"notes").unwrap();

        // Cap well above the real entry — nothing should be evicted.
        let cap = real_sz + 4096;
        let report = evict_over_cap(root, eng, cap).unwrap();

        // Only the real .bin is counted; decoys must not inflate remaining_bytes.
        assert_eq!(
            report.remaining_bytes, real_sz,
            "remaining_bytes must equal only the real .bin size; decoys must not be counted"
        );
        assert_eq!(
            report.evicted_count, 0,
            "nothing should be evicted when under cap"
        );
        assert_eq!(
            report.evicted_bytes, 0,
            "evicted_bytes must be 0 when under cap"
        );

        // All decoy files must be untouched.
        assert!(
            decoy_tmp.exists(),
            ".tmp.* in-flight file must not be touched"
        );
        assert!(
            decoy_meta.exists(),
            "orphaned .meta file must not be touched"
        );
        assert!(decoy_txt.exists(), "non-.bin file must not be touched");
    }

    /// Step-11 RED: verify that `evict_over_cap` does NOT propagate
    /// `io::ErrorKind::NotFound` when a `.bin` entry has no companion `.meta`
    /// sidecar, simulating the `write_entry` crash window where `.bin` was
    /// persisted but `write_sidecar` was not yet called.
    ///
    /// When the sidecar is absent the `.bin` file's **own mtime** should be
    /// used as the LRU signal.  Under step-8's naive impl, `read_sidecar_mtime`
    /// propagates `NotFound` — so the call returns `Err` rather than `Ok`.
    /// This test surfaces that gap.
    #[test]
    fn evict_over_cap_uses_bin_mtime_as_lru_fallback_when_meta_sidecar_is_absent() {
        use std::time::{Duration, UNIX_EPOCH};

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "ee00000000000000000000000000eeee";
        let inp_orphan = "oo00000000000000000000000000oooo"; // orphan: no sidecar
        let inp_normal = "nn00000000000000000000000000nnnn"; // normal: sidecar present

        let v = make_sample_result();
        write_entry(root, eng, inp_orphan, &v).unwrap();
        write_entry(root, eng, inp_normal, &v).unwrap();

        // Remove the orphan's sidecar to simulate a crash between write_entry's
        // persist(.bin) step and its write_sidecar(.meta) step.
        let meta_orphan = entry_meta_path(root, eng, inp_orphan);
        std::fs::remove_file(&meta_orphan).expect("orphan .meta must be present to remove");

        // Back-date the orphan .bin mtime so it is the oldest on disk and will
        // be chosen for eviction (highest LRU score via .bin mtime fallback).
        let ancient = UNIX_EPOCH + Duration::from_secs(1_000);
        let bin_orphan = entry_bin_path(root, eng, inp_orphan);
        {
            let f = std::fs::File::options()
                .write(true)
                .open(&bin_orphan)
                .unwrap();
            f.set_times(std::fs::FileTimes::new().set_modified(ancient))
                .expect("must set .bin mtime");
        }

        // Measure sizes; set cap so only one entry can survive.
        let sz_orphan = std::fs::metadata(&bin_orphan).unwrap().len();
        let sz_normal = std::fs::metadata(entry_bin_path(root, eng, inp_normal))
            .unwrap()
            .len();
        let total = sz_orphan + sz_normal;
        // cap = sz_normal → exactly one eviction required.
        let cap = sz_normal;
        assert!(total > cap, "test precondition: total must exceed cap");

        // MUST NOT return Err — NotFound from absent .meta must be caught.
        let report = evict_over_cap(root, eng, cap)
            .expect("evict_over_cap must not propagate NotFound when .meta is absent");

        // The orphan .bin (oldest by file mtime) must be the one evicted.
        assert!(
            !bin_orphan.exists(),
            "orphan .bin (oldest by .bin mtime) must be evicted"
        );

        // Normal entry must survive.
        assert!(
            entry_bin_path(root, eng, inp_normal).exists(),
            "normal .bin must survive"
        );

        assert!(
            report.remaining_bytes <= cap,
            "remaining_bytes {} must be ≤ cap {}",
            report.remaining_bytes,
            cap
        );
        assert_eq!(report.evicted_count, 1, "exactly one entry must be evicted");
    }

    // Shared fixture for both dangling-symlink race-site tests below.
    //
    // with_meta = true  → race site #2: sidecar present, File::open(.bin) returns NotFound
    // with_meta = false → race site #1: sidecar absent, metadata(.bin) returns NotFound
    //
    // Creates a temp-dir with three hash entries for `eng`:
    //   inp1 — phantom: shard dir + dangling .bin symlink + optional .meta
    //   inp2, inp3 — real entries written via write_entry
    // Sets cap = size_of(inp2) (one entry), calls evict_over_cap, and asserts
    // the four shared invariants (a)–(d).
    #[cfg(unix)]
    fn run_dangling_symlink_race_scenario(
        with_meta: bool,
        eng: &str,
        inp1: &str,
        inp2: &str,
        inp3: &str,
    ) {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();

        let v = make_sample_result();
        write_entry(root, eng, inp2, &v).unwrap();
        write_entry(root, eng, inp3, &v).unwrap();

        // Measure size from a real entry (all entries written with the same
        // value, so they serialize to identical sizes).
        let sz = std::fs::metadata(entry_bin_path(root, eng, inp2))
            .unwrap()
            .len();

        // Plant inp1 to simulate the concurrent-removal race:
        //   1. Create the shard dir (same layout as write_entry).
        //   2. Conditionally create a .meta sidecar: with_meta = true plants a
        //      real .meta so read_sidecar_mtime succeeds (race window is
        //      File::open of .bin); with_meta = false leaves no .meta so the
        //      sidecar-absent fallback path is exercised instead.
        //   3. Create a dangling symlink as .bin: read_dir sees the entry, but
        //      the subsequent open/metadata call follows the symlink and returns
        //      ENOENT (NotFound) because the target does not exist.
        let shard1 = shard_dir(root, eng, inp1);
        std::fs::create_dir_all(&shard1).unwrap();
        if with_meta {
            std::fs::write(entry_meta_path(root, eng, inp1), b"").unwrap();
        }
        let bin1 = entry_bin_path(root, eng, inp1);
        std::os::unix::fs::symlink("/nonexistent/reify-race-simulation", &bin1).unwrap();

        // cap = sz (one entry): walker skips the dangling-symlink inp1 and
        // observes two real candidates (inp2, inp3) summing to 2*sz > cap,
        // so exactly one must be evicted to bring remaining ≤ cap.
        let cap = sz;

        // (a) Must not propagate Err(NotFound).
        let report = evict_over_cap(root, eng, cap)
            .expect("evict_over_cap must not propagate NotFound on dangling-symlink phantom entry");

        // (b) Exactly one eviction — the phantom inp1 was skipped, not counted.
        assert_eq!(report.evicted_count, 1, "evicted_count must be 1");

        // (c) evicted_bytes must equal the size of the one real .bin removed.
        assert_eq!(
            report.evicted_bytes, sz,
            "evicted_bytes must equal one entry's size"
        );

        // (d) On-disk .bin total (metadata() on a dangling symlink returns
        //     NotFound and is filtered out by .ok()) must be ≤ cap.
        let on_disk: u64 = [inp1, inp2, inp3]
            .iter()
            .filter_map(|inp| {
                std::fs::metadata(entry_bin_path(root, eng, inp))
                    .ok()
                    .map(|m| m.len())
            })
            .sum();
        assert_eq!(
            on_disk, cap,
            "on-disk .bin total {} must equal cap {} (dangling symlink filtered; exactly one real entry survives)",
            on_disk, cap
        );
    }

    /// Step-1 RED: verify that `evict_over_cap` tolerates `NotFound` in the
    /// candidate-walker loop when a concurrent reify-process has removed a
    /// candidate's `.bin` between the `read_dir` scan and the `File::open` at
    /// `evict_over_cap`'s race site #2.  The `.meta` is left in place to exercise the primary race
    /// window: `read_sidecar_mtime` succeeds (sidecar present) but the
    /// subsequent `File::open(&file_path)?` returns `NotFound`.
    ///
    /// To reproduce the race from a single-threaded test we plant inp1 as a
    /// dangling symlink: `read_dir` lists it (the directory entry exists) but
    /// `File::open` follows the symlink and returns `NotFound` because the
    /// target does not exist — the same `ENOENT` the kernel surfaces when
    /// another process deletes the file between `readdir(3)` and `open(2)`.
    ///
    /// The current impl propagates `Err(NotFound)` at that `?`; after the fix
    /// the walker continues to the next `file_entry`.
    #[cfg(unix)]
    #[test]
    fn evict_over_cap_tolerates_notfound_in_candidate_walker_when_bin_concurrently_removed() {
        run_dangling_symlink_race_scenario(
            true, // with_meta: race site #2 — sidecar present, File::open returns NotFound
            "ff00000000000000000000000000ffff",
            "cc00000000000000000000000000cccc",
            "dd00000000000000000000000000dddd",
            "ee00000000000000000000000000eeee",
        );
    }

    /// Amendment (suggestion 3): verify that `evict_over_cap` tolerates
    /// `NotFound` from `std::fs::metadata(&file_path)` in the sidecar-absent
    /// fallback path (race site #1).
    ///
    /// When the sidecar (`.meta`) is absent, the walker falls back to the `.bin`
    /// mtime via `std::fs::metadata(&file_path)`.  If the `.bin` has also been
    /// concurrently removed (simulated here with a dangling symlink so that
    /// `metadata()` — which follows symlinks — returns `NotFound`), the new
    /// `continue` arm at race site #1 must fire, skipping the phantom entry
    /// rather than propagating the error.
    ///
    /// This complements step-1 (`evict_over_cap_tolerates_notfound_in_candidate_walker_when_bin_concurrently_removed`),
    /// which covers race site #2 (sidecar present, `File::open` returns NotFound).
    /// Here the sidecar is intentionally absent, exercising the
    /// `Err(e) if e.kind() == io::ErrorKind::NotFound => continue` arm inside
    /// the sidecar-absent fallback of `evict_over_cap`'s candidate walker.
    #[cfg(unix)]
    #[test]
    fn evict_over_cap_tolerates_notfound_when_both_meta_and_bin_concurrently_removed() {
        run_dangling_symlink_race_scenario(
            false, // with_meta: race site #1 — sidecar absent, metadata() returns NotFound
            "gg00000000000000000000000000gggg",
            "hh00000000000000000000000000hhhh",
            "ii00000000000000000000000000iiii",
            "jj00000000000000000000000000jjjj",
        );
    }

    /// Step-3 RED: verify that `evict_over_cap` prunes the two-char shard dir
    /// after evicting ALL entries from it, reclaiming dirs that would otherwise
    /// accumulate forever as the cache turns over.
    ///
    /// Two input hashes sharing the same two-character prefix are used so they
    /// hash into the same shard dir.  `cap = 0` forces the eviction loop to
    /// remove every entry, fully draining the shard.  After the call the shard
    /// dir must not exist on disk, but the engine-version subdir must survive
    /// (pruning the version dir is the startup-sweep task's concern, not this
    /// function's).
    ///
    /// Test must FAIL on current main because no shard-dir cleanup is wired in.
    #[test]
    fn evict_over_cap_prunes_empty_shard_dir_after_evicting_all_entries_from_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "aa00000000000000000000000000aaaa";
        // Both hashes share "aa" prefix → same shard dir.
        let inp1 = "aa00000000000000000000000000aabb";
        let inp2 = "aa00000000000000000000000000aacc";

        let v = make_sample_result();
        write_entry(root, eng, inp1, &v).unwrap();
        write_entry(root, eng, inp2, &v).unwrap();

        // Precondition: shard dir must exist before the call.
        let shard = shard_dir(root, eng, inp1);
        assert!(
            shard.exists(),
            "shard dir must exist before evict_over_cap (test precondition)"
        );
        // Both hashes share the same shard dir.
        assert_eq!(
            shard,
            shard_dir(root, eng, inp2),
            "inp1 and inp2 must share the same shard dir"
        );

        // cap = 0 → evict every entry, fully draining the shard.
        let report = evict_over_cap(root, eng, 0)
            .expect("evict_over_cap must return Ok when draining the cache");

        // (a) Ok — already asserted above via .expect()
        // (b) Both entries evicted by THIS call.
        assert_eq!(report.evicted_count, 2, "evicted_count must be 2");
        // (c) No bytes remain.
        assert_eq!(report.remaining_bytes, 0, "remaining_bytes must be 0");
        // (d) The shared shard dir must have been pruned.
        assert!(
            !shard.exists(),
            "shard dir must be pruned after all entries evicted"
        );
        // (e) Engine-version subdir must survive — pruning the version dir is
        //     owned by the startup-sweep task (cross-version orphan pruning),
        //     NOT this function.
        assert!(
            root.join(eng).exists(),
            "engine-version subdir must survive after shard-dir pruning"
        );
    }

    /// Amendment (suggestion 4): verify that `evict_over_cap` does NOT prune
    /// the shard dir when entries remain in it after a partial eviction.
    ///
    /// Three entries share the same two-character shard prefix so they all land
    /// in the same shard dir.  The cap is set so that exactly one entry is evicted
    /// (cap = 2 × entry_size; after evicting one the remaining 2 × entry_size ≤ cap
    /// triggers the break).  After the call the shard dir must still exist and must
    /// contain the two surviving `.bin` + `.meta` pairs — locking in the
    /// `DirectoryNotEmpty` branch and preventing accidental `force_remove_dir_all`
    /// regressions.
    #[test]
    fn evict_over_cap_preserves_shard_dir_when_entries_remain_in_it() {
        use std::time::{Duration, UNIX_EPOCH};

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "dd00000000000000000000000000dddd";
        // All three hashes share "bb" prefix → same shard dir.
        let inp1 = "bb01000000000000000000000000bb11";
        let inp2 = "bb02000000000000000000000000bb22";
        let inp3 = "bb03000000000000000000000000bb33";

        let v = make_sample_result();
        write_entry(root, eng, inp1, &v).unwrap();
        write_entry(root, eng, inp2, &v).unwrap();
        write_entry(root, eng, inp3, &v).unwrap();

        // All entries are written with the same value → identical file size.
        let sz = std::fs::metadata(entry_bin_path(root, eng, inp1))
            .unwrap()
            .len();
        let total = 3 * sz;

        // Back-date inp1's .meta so it is oldest and will be evicted first
        // (highest eviction score: max age / same solve_time_ms).
        let ancient = UNIX_EPOCH + Duration::from_secs(1_000);
        let meta1 = entry_meta_path(root, eng, inp1);
        {
            let f = std::fs::File::options().write(true).open(&meta1).unwrap();
            f.set_times(std::fs::FileTimes::new().set_modified(ancient))
                .expect("must set .meta mtime for inp1");
        }

        // cap = 2*sz: total (3*sz) > cap → evict one; remaining (2*sz) = cap → stop.
        let cap = 2 * sz;
        assert!(total > cap, "test precondition: total must exceed cap");

        let shard = shard_dir(root, eng, inp1);
        assert!(
            shard.exists(),
            "shard dir must exist before call (test precondition)"
        );
        // All three share the same shard.
        assert_eq!(shard, shard_dir(root, eng, inp2), "inp2 same shard as inp1");
        assert_eq!(shard, shard_dir(root, eng, inp3), "inp3 same shard as inp1");

        let report = evict_over_cap(root, eng, cap)
            .expect("evict_over_cap must return Ok for partial eviction");

        // Exactly one entry evicted (the oldest, inp1).
        assert_eq!(report.evicted_count, 1, "evicted_count must be 1");
        assert_eq!(
            report.remaining_bytes,
            2 * sz,
            "remaining_bytes must equal 2 surviving entries"
        );

        // Shard dir must still exist because two entries remain inside it.
        assert!(
            shard.exists(),
            "shard dir must be preserved when entries remain in it"
        );

        // Surviving entries (inp2, inp3) must still have both .bin and .meta.
        assert!(
            entry_bin_path(root, eng, inp2).exists(),
            "inp2 .bin must survive"
        );
        assert!(
            entry_meta_path(root, eng, inp2).exists(),
            "inp2 .meta must survive"
        );
        assert!(
            entry_bin_path(root, eng, inp3).exists(),
            "inp3 .bin must survive"
        );
        assert!(
            entry_meta_path(root, eng, inp3).exists(),
            "inp3 .meta must survive"
        );

        // Evicted entry (inp1) must no longer have a .bin on disk.
        assert!(
            !entry_bin_path(root, eng, inp1).exists(),
            "inp1 .bin must be removed"
        );
    }

    // ── evict_over_cap tracing tests ─────────────────────────────────────────

    /// Step-1 RED: `evict_over_cap` must emit exactly one INFO event at the
    /// `reify_eval::persistent_cache::gc` target when eviction actually runs,
    /// with message `"evict_over_cap complete"` and structured fields
    /// `evicted_count`, `evicted_bytes`, `remaining_bytes`, `cap_bytes`,
    /// `engine_version_hash`.
    ///
    /// Fails RED before the `tracing::info!` site is added in step-2.
    #[test]
    fn evict_over_cap_emits_info_summary_with_expected_fields() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "dddddddddddddddddddddddddddddd00";
        let inp1 = "1111111111111111111111111111aaaa";
        let inp2 = "2222222222222222222222222222bbbb";
        let inp3 = "3333333333333333333333333333cccc";

        let v = make_sample_result();
        write_entry(root, eng, inp1, &v).unwrap();
        write_entry(root, eng, inp2, &v).unwrap();
        write_entry(root, eng, inp3, &v).unwrap();

        // Measure one entry size; set cap to evict at least 2 entries.
        let sz = std::fs::metadata(entry_bin_path(root, eng, inp1))
            .unwrap()
            .len();
        let cap = sz + sz / 2;

        let (subscriber, capture) =
            reify_test_support::CapturingSubscriberBuilder::new(tracing::Level::INFO)
                .target_prefix("reify_eval::persistent_cache::gc")
                .build();

        let report = tracing::subscriber::with_default(subscriber, || {
            evict_over_cap(root, eng, cap).unwrap()
        });

        assert!(
            report.evicted_count >= 1,
            "test precondition: at least 1 entry must have been evicted"
        );

        let msgs = capture.messages();
        assert_eq!(
            msgs.len(),
            1,
            "expected exactly 1 INFO event at reify_eval::persistent_cache::gc target; got {}",
            msgs.len()
        );
        assert_eq!(
            msgs[0], "evict_over_cap complete",
            "INFO event message mismatch"
        );

        let all_fields = capture.fields_by_event();
        let f = &all_fields[0];

        assert!(
            f.contains_key("evicted_count"),
            "field 'evicted_count' missing from INFO event; got: {f:?}"
        );
        assert!(
            f.contains_key("evicted_bytes"),
            "field 'evicted_bytes' missing from INFO event; got: {f:?}"
        );
        assert!(
            f.contains_key("remaining_bytes"),
            "field 'remaining_bytes' missing from INFO event; got: {f:?}"
        );
        assert!(
            f.contains_key("cap_bytes"),
            "field 'cap_bytes' missing from INFO event; got: {f:?}"
        );
        assert!(
            f.contains_key("engine_version_hash"),
            "field 'engine_version_hash' missing from INFO event; got: {f:?}"
        );

        // Verify field values match the report and the inputs.
        assert_eq!(
            f["evicted_count"],
            report.evicted_count.to_string(),
            "evicted_count field value mismatch"
        );
        assert_eq!(
            f["evicted_bytes"],
            report.evicted_bytes.to_string(),
            "evicted_bytes field value mismatch"
        );
        assert_eq!(
            f["remaining_bytes"],
            report.remaining_bytes.to_string(),
            "remaining_bytes field value mismatch"
        );
        assert_eq!(
            f["cap_bytes"],
            cap.to_string(),
            "cap_bytes field value mismatch"
        );
        assert_eq!(
            f["engine_version_hash"], eng,
            "engine_version_hash field value mismatch"
        );
    }

    /// Step-3 RED: `evict_over_cap` must emit exactly one DEBUG event at the
    /// `reify_eval::persistent_cache::gc` target for each entry that was
    /// actually evicted by THIS invocation (i.e. `we_removed_bin == true`).
    ///
    /// Setup: 3 entries, backdated so LRU order is deterministic (inp1 is
    /// oldest); cap set to evict exactly 2 entries.  Expected DEBUG count == 2.
    /// Also pins `report.evicted_count == 2` to anchor the count equality.
    ///
    /// Fails RED before the `tracing::debug!` site is added in step-4.
    #[test]
    fn evict_over_cap_debug_count_equals_evicted_count() {
        use reify_test_support::CountingSubscriberBuilder;
        use std::sync::atomic::Ordering;

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeee00";
        let inp1 = "1111111111111111111111111111dddd";
        let inp2 = "2222222222222222222222222222eeee";
        let inp3 = "3333333333333333333333333333ffff";

        let v = make_sample_result();
        write_entry(root, eng, inp1, &v).unwrap();
        write_entry(root, eng, inp2, &v).unwrap();
        write_entry(root, eng, inp3, &v).unwrap();

        // Backdate inp1 and inp2 metas so they score highest (oldest, cheapest)
        // and are evicted before inp3.
        backdate_mtime(&entry_meta_path(root, eng, inp1), 7200);
        backdate_mtime(&entry_meta_path(root, eng, inp2), 3600);

        let sz = std::fs::metadata(entry_bin_path(root, eng, inp1))
            .unwrap()
            .len();

        // Cap: allow exactly 1 entry to remain → evict exactly 2.
        let cap = sz + sz / 2;

        let (subscriber, counters) = CountingSubscriberBuilder::new()
            .count_level(tracing::Level::DEBUG)
            .target_prefix("reify_eval::persistent_cache::gc")
            .build();
        let debug_count = counters[&tracing::Level::DEBUG].clone();

        let report = tracing::subscriber::with_default(subscriber, || {
            evict_over_cap(root, eng, cap).unwrap()
        });

        assert_eq!(
            report.evicted_count, 2,
            "test precondition: exactly 2 entries must have been evicted"
        );
        assert_eq!(
            debug_count.load(Ordering::Acquire),
            2,
            "expected exactly 2 DEBUG events at reify_eval::persistent_cache::gc \
             (one per actually-evicted entry); got {}",
            debug_count.load(Ordering::Acquire)
        );
    }

    /// Regression guard: `evict_over_cap` must NOT emit any event at the
    /// `reify_eval::persistent_cache::gc` target for either silent early-
    /// return path:
    ///
    /// - Sub-scenario A: two entries totalling under cap → under-cap fast-path
    ///   returns without evicting anything.
    /// - Sub-scenario B: engine-version subdir entirely absent → first early
    ///   return at the top of the function.
    ///
    /// Both INFO and DEBUG counters must stay at 0 for both paths.  Pins the
    /// negative-space contract defined in design-decision #1 and prevents
    /// future regressions that would add an info!/debug! at the wrong site.
    ///
    /// This guard test passes immediately against the step-2 + step-4 impl
    /// because those sites were deliberately placed at the post-loop return
    /// only.
    #[test]
    fn evict_over_cap_silent_on_under_cap_and_absent_subdir() {
        use reify_test_support::CountingSubscriberBuilder;
        use std::sync::atomic::Ordering;

        // ── Sub-scenario A: under-cap fast path ─────────────────────────────
        {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = tmp.path();
            let eng = "ffffffffffffffffffffffffffffffff";
            let inp1 = "1111111111111111111111111111aaaa";
            let inp2 = "2222222222222222222222222222bbbb";

            let v = make_sample_result();
            write_entry(root, eng, inp1, &v).unwrap();
            write_entry(root, eng, inp2, &v).unwrap();

            let sz1 = std::fs::metadata(entry_bin_path(root, eng, inp1))
                .unwrap()
                .len();
            let sz2 = std::fs::metadata(entry_bin_path(root, eng, inp2))
                .unwrap()
                .len();
            // Cap well above total → under-cap fast path, no eviction.
            let cap = sz1 + sz2 + 1024;

            let (subscriber, counters) = CountingSubscriberBuilder::new()
                .count_level(tracing::Level::INFO)
                .count_level(tracing::Level::DEBUG)
                .target_prefix("reify_eval::persistent_cache::gc")
                .build();
            let info_count = counters[&tracing::Level::INFO].clone();
            let debug_count = counters[&tracing::Level::DEBUG].clone();

            let report = tracing::subscriber::with_default(subscriber, || {
                evict_over_cap(root, eng, cap).unwrap()
            });

            assert_eq!(
                report.evicted_count, 0,
                "sub-scenario A: no eviction should occur under cap"
            );
            assert_eq!(
                info_count.load(Ordering::Acquire),
                0,
                "sub-scenario A: under-cap fast path must emit NO INFO events \
                 at reify_eval::persistent_cache::gc"
            );
            assert_eq!(
                debug_count.load(Ordering::Acquire),
                0,
                "sub-scenario A: under-cap fast path must emit NO DEBUG events \
                 at reify_eval::persistent_cache::gc"
            );
        }

        // ── Sub-scenario B: absent engine-version subdir ─────────────────────
        {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = tmp.path();
            // 32-char hex engine hash; no subdir created under root.
            let eng = "0000000000000000000000000000dead";

            let (subscriber, counters) = CountingSubscriberBuilder::new()
                .count_level(tracing::Level::INFO)
                .count_level(tracing::Level::DEBUG)
                .target_prefix("reify_eval::persistent_cache::gc")
                .build();
            let info_count = counters[&tracing::Level::INFO].clone();
            let debug_count = counters[&tracing::Level::DEBUG].clone();

            let report = tracing::subscriber::with_default(subscriber, || {
                evict_over_cap(root, eng, 1024).unwrap()
            });

            assert_eq!(
                report.evicted_count, 0,
                "sub-scenario B: no eviction should occur when subdir is absent"
            );
            assert_eq!(
                info_count.load(Ordering::Acquire),
                0,
                "sub-scenario B: absent-subdir early-return must emit NO INFO events \
                 at reify_eval::persistent_cache::gc"
            );
            assert_eq!(
                debug_count.load(Ordering::Acquire),
                0,
                "sub-scenario B: absent-subdir early-return must emit NO DEBUG events \
                 at reify_eval::persistent_cache::gc"
            );
        }
    }
}
