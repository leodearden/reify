//! Cross-session persistent cache for `ComputeNode` value types, per PRD
//! `docs/prds/v0_3/persistent-fea-cache.md`. This file is the module's whole
//! interface; the children hold the code: `layout` the on-disk entry layout
//! ([`CacheEntryHeader`], the `.meta` sidecar, shard paths and the
//! [`ENTRY_FORMAT_VERSION`] / [`ENGINE_VERSION_HASH`] stamps), `codecs` the
//! [`PersistentlyCacheable`](reify_core::persistent_cache::PersistentlyCacheable)
//! impls for [`BucklingResultCache`] and the [`WithDiagnostics`] envelope,
//! `entry_io` [`write_entry`] and [`read_entry`], `eviction`
//! [`evict_over_cap`], and `sweep` [`sweep_on_startup`]. The trait itself lives
//! in [`reify_core::persistent_cache`] (#3834), and the FEA solver output
//! [`reify_compute_contract::ElasticResult`] with its impl lives in
//! `reify_compute_contract` (#4934).

mod codecs;
mod diagnostics_wire;
mod entry_io;
mod eviction;
mod layout;
mod sweep;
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
pub use sweep::{
    ORPHAN_DIR_AGE, STALE_TEMPFILE_AGE, SweepReport, prune_orphan_engine_version_dirs,
    sweep_on_startup, sweep_stale_tempfiles,
};
