//! The [`PersistentlyCacheable`] value codecs this cache owns: the
//! [`BucklingResultCache`] record, and the [`WithDiagnostics`] envelope that
//! frames a solve's diagnostics and structured detail ahead of any value's
//! body.

use std::io::{self, Read, Write};

use reify_compute_contract::StructuredComputeDetail;
use reify_core::persistent_cache::PersistentlyCacheable;
use serde::{Deserialize, Serialize};

use super::diagnostics_wire;

/// Shared f64-slab codec, imported from [`reify_compute_contract`]
/// (task A / #4934). [`BucklingResultCache`]'s [`PersistentlyCacheable`] impl
/// below is the sole remaining reify-eval consumer.
use reify_compute_contract::{check_f64_vec_len, read_f64_slab, write_f64_slab};

/// On-disk-layout version for [`BucklingResultCache`]. FORMAT_VERSION = 1.
///
/// Separate from `reify_compute_contract`'s private `ELASTIC_RESULT_FORMAT_VERSION`
/// and [`ENGINE_VERSION_HASH`](super::ENGINE_VERSION_HASH)
/// — format bumps invalidate the encoding layout; engine-hash changes
/// invalidate result semantics. Starting at 1 follows the Reify convention.
const BUCKLING_RESULT_FORMAT_VERSION: u32 = 1;

/// Compact bincode-encoded prefix for [`BucklingResultCache`]'s zstd body.
///
/// All `f64` scalars are stored as `u64` bit-patterns (NaN-safe, identical
/// discipline to `reify_compute_contract`'s private `ElasticResultHeader`).
///
/// Layout on disk (bincode 1.3 fixint-LE):
///   n_modes:                   u64 (8 bytes)
///   mode_shape_stride:         u64 (8 bytes) — base_node_positions.len()
///   ps_displacement_len:       u64 (8 bytes)
///   ps_stress_len:             u64 (8 bytes)
///   converged:                 bool (1 byte)
///   iterations:                u32 (4 bytes)
///   ps_max_von_mises_bits:     u64 (8 bytes) — f64 NaN-safe
///   ps_converged:              bool (1 byte)
///   ps_iterations:             u32 (4 bytes)
///   ps_grid_bounds_{min,max}_{x,y,z}_bits: 6 × u64 (48 bytes)
///   ps_grid_count_{x,y,z}:    3 × u64 (24 bytes)
///   solve_time_ms:             u64 (8 bytes)
///
/// Total (fixed): 8+8+8+8+1+4+8+1+4+48+24+8 = 130 bytes.
#[derive(Serialize, Deserialize)]
struct BucklingResultHeader {
    /// Number of buckling modes stored.
    n_modes: u64,
    /// Length of `mode_shapes` per mode AND of `base_node_positions`
    /// (= 3 × n_active_nodes). Total mode_shapes slab = n_modes × mode_shape_stride.
    mode_shape_stride: u64,
    /// Length of `ps_displacement` (= grid_count × 3).
    ps_displacement_len: u64,
    /// Length of `ps_stress` (= grid_count × 9).
    ps_stress_len: u64,
    /// `BucklingResult.converged`.
    converged: bool,
    /// `BucklingResult.iterations` cast to u32.
    iterations: u32,
    /// `pre_stress.max_von_mises` as raw u64 bit-pattern (NaN-safe).
    ps_max_von_mises_bits: u64,
    /// `pre_stress.converged`.
    ps_converged: bool,
    /// `pre_stress.iterations` cast to u32.
    ps_iterations: u32,
    // Grid spec: stored as raw u64 bit-patterns for NaN safety.
    ps_grid_bounds_min_x_bits: u64,
    ps_grid_bounds_min_y_bits: u64,
    ps_grid_bounds_min_z_bits: u64,
    ps_grid_bounds_max_x_bits: u64,
    ps_grid_bounds_max_y_bits: u64,
    ps_grid_bounds_max_z_bits: u64,
    /// Element-interval count along axis 0.
    ps_grid_count_x: u64,
    /// Element-interval count along axis 1.
    ps_grid_count_y: u64,
    /// Element-interval count along axis 2.
    ps_grid_count_z: u64,
    /// Solver wall-time for cost-weighted LRU eviction.
    solve_time_ms: u64,
}

/// Buckling eigensolver output container for the persistent on-disk cache.
///
/// Captures the full [`BucklingResult`]-shaped `Value::StructureInstance` emitted
/// by [`crate::compute_targets::buckling::solve_buckling_trampoline`].
///
/// # Encoding
///
/// Single zstd stream containing:
/// 1. bincode 1.3 fixint-LE [`BucklingResultHeader`] (130 bytes).
/// 2. `eigenvalues` f64 slab (n_modes × 8 bytes).
/// 3. `mode_shapes` f64 slab (n_modes × mode_shape_stride × 8 bytes).
/// 4. `base_node_positions` f64 slab (mode_shape_stride × 8 bytes).
/// 5. `ps_displacement` f64 slab (ps_displacement_len × 8 bytes).
/// 6. `ps_stress` f64 slab (ps_stress_len × 8 bytes).
///
/// All slabs use the same NaN-safe little-endian raw f64 encoding as
/// [`reify_compute_contract::ElasticResult`] (via [`write_f64_slab`] /
/// [`read_f64_slab`] / [`check_f64_vec_len`] /
/// [`reify_compute_contract::MAX_F64_ELEMENTS`]).
///
/// # Hash-identity contract
///
/// [`crate::compute_targets::buckling::value_from_buckling_result`] must
/// reconstruct a `Value` whose `content_hash()` is bit-identical to the
/// original trampoline output. This is guaranteed by reconstructing the
/// `pre_stress` StructureInstance with **exactly 6 fields** (the trampoline's
/// layout), not the 10-field layout of [`crate::compute_targets::elastic_static::value_from_elastic_result`].
#[derive(Debug, Clone, PartialEq)]
pub struct BucklingResultCache {
    /// Buckling eigenvalues λ, one per mode. Length = n_modes.
    pub eigenvalues: Vec<f64>,
    /// Flat displaced positions: all modes concatenated.
    /// Layout: modes[0]||modes[1]||...; each mode has `mode_shape_stride` f64s
    /// (= 3 × n_active_nodes: flat xyz of base + eigenvector per node).
    pub mode_shapes: Vec<f64>,
    /// Undeformed node positions; length = mode_shape_stride (= 3 × n_active_nodes).
    pub base_node_positions: Vec<f64>,
    /// `BucklingResult.converged`.
    pub converged: bool,
    /// `BucklingResult.iterations`.
    pub iterations: u32,
    /// Pre-stress displacement field data (grid resampled, stride 3).
    pub ps_displacement: Vec<f64>,
    /// Pre-stress stress field data (grid resampled, stride 9).
    pub ps_stress: Vec<f64>,
    /// `pre_stress.max_von_mises` (SI Pascals).
    pub ps_max_von_mises: f64,
    /// `pre_stress.converged`.
    pub ps_converged: bool,
    /// `pre_stress.iterations`.
    pub ps_iterations: u32,
    /// Grid lower bounds per axis (SI units). Matches `GridSpec::bounds_min`.
    pub ps_grid_bounds_min: [f64; 3],
    /// Grid upper bounds per axis (SI units). Matches `GridSpec::bounds_max`.
    pub ps_grid_bounds_max: [f64; 3],
    /// Element-interval counts per axis. Grid has `counts[i]+1` nodes per axis.
    pub ps_grid_counts: [u64; 3],
    /// Solver wall-time in milliseconds, for cost-weighted LRU eviction.
    pub solve_time_ms: u64,
}

// Compile-time sentinel: BucklingResultCache: PersistentlyCacheable.
// Lives at module scope (outside #[cfg(test)]) so the trait-bound is enforced
// on every build, not only when `cargo test` links.
const _: fn() = || {
    fn assert_impl<T: PersistentlyCacheable>() {}
    assert_impl::<BucklingResultCache>();
};

impl PersistentlyCacheable for BucklingResultCache {
    const FORMAT_VERSION: u32 = BUCKLING_RESULT_FORMAT_VERSION;

    fn serialize_to_writer(&self, w: &mut impl Write) -> io::Result<()> {
        // Single zstd stream — zstd level 0 (default = 3 in zstd 0.13),
        // byte-deterministic for identical input, single-threaded only.
        let mut encoder = zstd::Encoder::new(w, 0)?;

        let mode_shape_stride = if self.eigenvalues.is_empty() {
            self.base_node_positions.len() as u64
        } else {
            // All modes share the same stride; derive from the total length.
            (self.mode_shapes.len() / self.eigenvalues.len().max(1)) as u64
        };

        // Serialize-time coupling invariant: base_node_positions.len() must
        // equal the per-mode mode_shape stride.  The deserializer reads
        // base_node_positions with stride_cap == mode_shape_stride, so any
        // divergence (e.g. condensed P2 mode shapes) would silently mis-align
        // every subsequent slab.  Enforce the coupling here rather than
        // producing a corrupt cache entry that only fails on read.
        debug_assert_eq!(
            self.base_node_positions.len() as u64,
            mode_shape_stride,
            "BucklingResultCache serialize: base_node_positions.len() ({}) != \
             mode_shape_stride ({}) — a future mode-shape format change diverged; \
             add a base_node_positions_len header field if the lengths must differ",
            self.base_node_positions.len(),
            mode_shape_stride,
        );

        let header = BucklingResultHeader {
            n_modes: self.eigenvalues.len() as u64,
            mode_shape_stride,
            ps_displacement_len: self.ps_displacement.len() as u64,
            ps_stress_len: self.ps_stress.len() as u64,
            converged: self.converged,
            iterations: self.iterations,
            ps_max_von_mises_bits: self.ps_max_von_mises.to_bits(),
            ps_converged: self.ps_converged,
            ps_iterations: self.ps_iterations,
            ps_grid_bounds_min_x_bits: self.ps_grid_bounds_min[0].to_bits(),
            ps_grid_bounds_min_y_bits: self.ps_grid_bounds_min[1].to_bits(),
            ps_grid_bounds_min_z_bits: self.ps_grid_bounds_min[2].to_bits(),
            ps_grid_bounds_max_x_bits: self.ps_grid_bounds_max[0].to_bits(),
            ps_grid_bounds_max_y_bits: self.ps_grid_bounds_max[1].to_bits(),
            ps_grid_bounds_max_z_bits: self.ps_grid_bounds_max[2].to_bits(),
            ps_grid_count_x: self.ps_grid_counts[0],
            ps_grid_count_y: self.ps_grid_counts[1],
            ps_grid_count_z: self.ps_grid_counts[2],
            solve_time_ms: self.solve_time_ms,
        };
        bincode::serialize_into(&mut encoder, &header).map_err(io::Error::other)?;

        // Slabs: eigenvalues → mode_shapes → base_node_positions →
        // ps_displacement → ps_stress.
        write_f64_slab(&mut encoder, &self.eigenvalues)?;
        write_f64_slab(&mut encoder, &self.mode_shapes)?;
        write_f64_slab(&mut encoder, &self.base_node_positions)?;
        write_f64_slab(&mut encoder, &self.ps_displacement)?;
        write_f64_slab(&mut encoder, &self.ps_stress)?;

        encoder.finish()?;
        Ok(())
    }

    fn deserialize_from_reader(r: &mut impl Read) -> io::Result<Self> {
        let mut decoder = zstd::Decoder::new(r)?;

        let header: BucklingResultHeader =
            bincode::deserialize_from(&mut decoder).map_err(io::Error::other)?;

        // Validate all slab lengths before allocation.
        let n_modes_cap = check_f64_vec_len("buckling.eigenvalues", header.n_modes)?;
        let stride_cap =
            check_f64_vec_len("buckling.mode_shape_stride", header.mode_shape_stride)?;
        // Total mode_shapes slab = n_modes × stride; check for overflow and cap.
        let mode_shapes_total = header
            .n_modes
            .checked_mul(header.mode_shape_stride)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "BucklingResultCache: n_modes × mode_shape_stride overflows u64 \
                     (corrupted or tampered cache entry?)",
                )
            })?;
        let mode_shapes_cap =
            check_f64_vec_len("buckling.mode_shapes_total", mode_shapes_total)?;
        let ps_displacement_cap =
            check_f64_vec_len("buckling.ps_displacement", header.ps_displacement_len)?;
        let ps_stress_cap = check_f64_vec_len("buckling.ps_stress", header.ps_stress_len)?;

        // Decode slabs in order.
        let eigenvalues = read_f64_slab(&mut decoder, n_modes_cap)?;
        let mode_shapes = read_f64_slab(&mut decoder, mode_shapes_cap)?;
        let base_node_positions = read_f64_slab(&mut decoder, stride_cap)?;
        let ps_displacement = read_f64_slab(&mut decoder, ps_displacement_cap)?;
        let ps_stress = read_f64_slab(&mut decoder, ps_stress_cap)?;

        Ok(BucklingResultCache {
            eigenvalues,
            mode_shapes,
            base_node_positions,
            converged: header.converged,
            iterations: header.iterations,
            ps_displacement,
            ps_stress,
            ps_max_von_mises: f64::from_bits(header.ps_max_von_mises_bits),
            ps_converged: header.ps_converged,
            ps_iterations: header.ps_iterations,
            ps_grid_bounds_min: [
                f64::from_bits(header.ps_grid_bounds_min_x_bits),
                f64::from_bits(header.ps_grid_bounds_min_y_bits),
                f64::from_bits(header.ps_grid_bounds_min_z_bits),
            ],
            ps_grid_bounds_max: [
                f64::from_bits(header.ps_grid_bounds_max_x_bits),
                f64::from_bits(header.ps_grid_bounds_max_y_bits),
                f64::from_bits(header.ps_grid_bounds_max_z_bits),
            ],
            ps_grid_counts: [
                header.ps_grid_count_x,
                header.ps_grid_count_y,
                header.ps_grid_count_z,
            ],
            solve_time_ms: header.solve_time_ms,
        })
    }

    fn uncompressed_byte_size(&self) -> u64 {
        // bincode 1.3 fixint-LE serialized size of BucklingResultHeader (130 bytes).
        let mode_shape_stride = if self.eigenvalues.is_empty() {
            self.base_node_positions.len() as u64
        } else {
            (self.mode_shapes.len() / self.eigenvalues.len().max(1)) as u64
        };
        let header = BucklingResultHeader {
            n_modes: self.eigenvalues.len() as u64,
            mode_shape_stride,
            ps_displacement_len: self.ps_displacement.len() as u64,
            ps_stress_len: self.ps_stress.len() as u64,
            converged: self.converged,
            iterations: self.iterations,
            ps_max_von_mises_bits: self.ps_max_von_mises.to_bits(),
            ps_converged: self.ps_converged,
            ps_iterations: self.ps_iterations,
            ps_grid_bounds_min_x_bits: self.ps_grid_bounds_min[0].to_bits(),
            ps_grid_bounds_min_y_bits: self.ps_grid_bounds_min[1].to_bits(),
            ps_grid_bounds_min_z_bits: self.ps_grid_bounds_min[2].to_bits(),
            ps_grid_bounds_max_x_bits: self.ps_grid_bounds_max[0].to_bits(),
            ps_grid_bounds_max_y_bits: self.ps_grid_bounds_max[1].to_bits(),
            ps_grid_bounds_max_z_bits: self.ps_grid_bounds_max[2].to_bits(),
            ps_grid_count_x: self.ps_grid_counts[0],
            ps_grid_count_y: self.ps_grid_counts[1],
            ps_grid_count_z: self.ps_grid_counts[2],
            solve_time_ms: self.solve_time_ms,
        };
        let header_bytes = bincode::serialized_size(&header).expect(
            "BucklingResultHeader has only fixed-size fields; \
             bincode::serialized_size cannot fail.",
        );
        let slab_bytes = 8
            * (self.eigenvalues.len() as u64
                + self.mode_shapes.len() as u64
                + self.base_node_positions.len() as u64
                + self.ps_displacement.len() as u64
                + self.ps_stress.len() as u64);
        header_bytes + slab_bytes
    }

    fn solve_time_ms(&self) -> u64 {
        self.solve_time_ms
    }
}

// ── Diagnostics envelope (task 7245) ─────────────────────────────────────────

/// Upper bound on the encoded diagnostics block, enforced on both sides by
/// [`check_diagnostics_block_len`].
///
/// On read it is the same discipline as [`check_f64_vec_len`] on the slab
/// lengths: a corrupt or tampered length frame must be rejected as
/// `InvalidData` (which `read_entry` turns into a clean miss) rather than
/// driving an unbounded allocation. On write it refuses a block the reader
/// would reject, before any byte is written, so such an entry is never
/// published as a perpetual miss. Diagnostics are a handful of short strings,
/// but the structured-detail list can carry element-id lists at 8 bytes per
/// id, so the block size is data dependent; 1 MiB still holds ~130k ids.
const MAX_DIAGNOSTICS_BLOCK_BYTES: u64 = 1 << 20;

/// Reject a diagnostics block longer than [`MAX_DIAGNOSTICS_BLOCK_BYTES`].
fn check_diagnostics_block_len(len: u64) -> io::Result<()> {
    if len > MAX_DIAGNOSTICS_BLOCK_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "diagnostics block length {len} exceeds MAX_DIAGNOSTICS_BLOCK_BYTES \
                 ({MAX_DIAGNOSTICS_BLOCK_BYTES})"
            ),
        ));
    }
    Ok(())
}

/// A persistable value paired with the diagnostics and structured detail its
/// solve emitted.
///
/// # Why an envelope rather than a field on each record type
///
/// Diagnostics are an orthogonal dimension to the per-target value payload.
/// One envelope generic over `V: PersistentlyCacheable` gives a single codec
/// (SPOT) that covers `ElasticResult`, `BucklingResultCache`,
/// `ShellExtractionResult` and any future persistable target by construction,
/// instead of three copies of the same encode/decode. On the elastic side a
/// per-record field is also blocked outright: `elastic_result_from_value` is
/// pinned by a hash-identity contract, so diagnostics must not enter the
/// `Value` — and that bridge has no diagnostics to populate a field with
/// anyway, since they arrive separately from the trampoline.
///
/// This mirrors the in-memory cache's own stance (#5062): diagnostics are entry
/// METADATA, explicitly not part of the result hash. Structured detail is the
/// typed half of the same metadata and rides the same block.
///
/// # Wire layout — the prefix is load-bearing
///
/// ```text
/// [u64 LE block length][bincode PersistedDiagnosticsBlock][V's body]
///
/// PersistedDiagnosticsBlock =
///     [Vec<PersistedDiagnostic>][Vec<PersistedStructuredDetail>]
/// ```
///
/// The diagnostics block is written BEFORE `V`'s body, never appended after
/// it. `ElasticResult`'s body ends with a CONDITIONAL probe-byte tail:
/// reify-compute-contract's `read_aposteriori_tail` does a greedy
/// `r.read(&mut probe)` and treats `probe_n == 0` as "no tail".
/// For the very common entry with `aposteriori: None` AND a non-empty
/// diagnostics list, a suffix would have that read swallow the block's first
/// byte and decode it as an aposteriori discriminant — a silent wrong-data
/// path, the worst failure mode for a cache. A prefix is fully self-delimiting
/// and cannot interact with any `V`'s internal greedy tails.
///
/// A prefix is not backward-readable, so introducing this envelope bumped
/// [`ENTRY_FORMAT_VERSION`](super::ENTRY_FORMAT_VERSION) (see its version
/// history): `verify_format_version`
/// runs BEFORE the body decode, so every pre-envelope entry becomes a clean
/// miss and a one-time cold recompute.
#[derive(Debug, Clone)]
pub struct WithDiagnostics<V> {
    /// Diagnostics emitted by the solve that produced `value`, replayed on a
    /// warm serve without their source labels (see
    /// `diagnostics_wire::PersistedDiagnostic`).
    pub diagnostics: Vec<reify_core::Diagnostic>,
    /// Structured-detail overlays emitted by the same solve, replayed on a
    /// warm serve exactly as the cold solve emitted them.
    pub structured_detail: Vec<StructuredComputeDetail>,
    /// The persisted result payload.
    pub value: V,
}

impl<V> WithDiagnostics<V> {
    /// Replace the payload, keeping the solve's diagnostics and structured
    /// detail unchanged.
    pub fn map_value<U>(self, f: impl FnOnce(V) -> U) -> WithDiagnostics<U> {
        WithDiagnostics {
            diagnostics: self.diagnostics,
            structured_detail: self.structured_detail,
            value: f(self.value),
        }
    }

    /// Encode the prefix block.
    ///
    /// Single source of truth for the block bytes, shared by
    /// [`PersistentlyCacheable::serialize_to_writer`] and
    /// [`PersistentlyCacheable::uncompressed_byte_size`] so the header's
    /// declared size and the bytes actually written can never drift apart.
    fn encode_diagnostics_block(&self) -> Vec<u8> {
        diagnostics_wire::encode_block(&self.diagnostics, &self.structured_detail)
    }
}

impl<V: PersistentlyCacheable> PersistentlyCacheable for WithDiagnostics<V> {
    /// Tracks the wrapped type's body format. The on-the-wire stale-entry guard
    /// is [`ENTRY_FORMAT_VERSION`](super::ENTRY_FORMAT_VERSION) in the entry
    /// header, which is what actually
    /// rejects pre-envelope entries; this const is not written to disk today.
    const FORMAT_VERSION: u32 = V::FORMAT_VERSION;

    fn serialize_to_writer(&self, w: &mut impl Write) -> io::Result<()> {
        let block = self.encode_diagnostics_block();
        check_diagnostics_block_len(block.len() as u64)?;
        w.write_all(&(block.len() as u64).to_le_bytes())?;
        w.write_all(&block)?;
        self.value.serialize_to_writer(w)
    }

    fn deserialize_from_reader(r: &mut impl Read) -> io::Result<Self> {
        let mut len_frame = [0u8; 8];
        r.read_exact(&mut len_frame)?;
        let block_len = u64::from_le_bytes(len_frame);
        check_diagnostics_block_len(block_len)?;
        let mut block = vec![0u8; block_len as usize];
        r.read_exact(&mut block)?;
        let (diagnostics, structured_detail) = diagnostics_wire::decode_block(&block)?;
        let value = V::deserialize_from_reader(r)?;
        Ok(Self {
            diagnostics,
            structured_detail,
            value,
        })
    }

    fn uncompressed_byte_size(&self) -> u64 {
        // The block is stored uncompressed, so it counts verbatim alongside its
        // 8-byte length frame; only `V`'s body passes through zstd.
        8 + self.encode_diagnostics_block().len() as u64 + self.value.uncompressed_byte_size()
    }

    fn solve_time_ms(&self) -> u64 {
        self.value.solve_time_ms()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistent_cache::test_support::{all_fea_structured_detail, make_sample_result};
    use crate::persistent_cache::{
        CacheEntryHeader, ENGINE_VERSION_HASH, entry_bin_path, read_entry, write_entry,
    };
    use reify_compute_contract::{AposterioriEstimate, ElasticResult};
    use reify_solver_elastic::{DofDirection, ElementId, FeaDiagnosticDetail};

    // ── step-1 RED (task #3459): BucklingResultCache round-trip ──────────────
    //
    // Fails to compile until step-2 defines `BucklingResultCache` and its
    // `PersistentlyCacheable` implementation.

    #[test]
    fn buckling_result_cache_format_version_and_round_trip() {
        // 2×2×2 node grid (counts=[1,1,1] → 2 nodes per axis → 8 total).
        let n_nodes: usize = 8;
        let n_modes: usize = 2;
        let stride: usize = n_nodes * 3; // 24 f64 per mode (displaced positions)

        let original = BucklingResultCache {
            eigenvalues: vec![1.5_f64, 3.0_f64],
            mode_shapes: vec![0.5_f64; n_modes * stride],
            base_node_positions: vec![0.1_f64; stride],
            converged: true,
            iterations: 0_u32,
            ps_displacement: vec![0.1_f64; n_nodes * 3],
            ps_stress: vec![0.2_f64; n_nodes * 9],
            ps_max_von_mises: 42.0_f64,
            ps_converged: true,
            ps_iterations: 3_u32,
            ps_grid_bounds_min: [0.0_f64, 0.0_f64, 0.0_f64],
            ps_grid_bounds_max: [1.0_f64, 1.0_f64, 1.0_f64],
            ps_grid_counts: [1_u64, 1_u64, 1_u64], // 2 nodes per axis
            solve_time_ms: 100_u64,
        };

        let tmp = tempfile::TempDir::new().unwrap();
        let input_hash = "aa11bb22cc33dd44aa11bb22cc33dd44";

        write_entry::<BucklingResultCache>(tmp.path(), ENGINE_VERSION_HASH, input_hash, &original)
            .expect("write_entry for BucklingResultCache must succeed");

        let bin_path = entry_bin_path(tmp.path(), ENGINE_VERSION_HASH, input_hash);
        assert!(
            bin_path.exists(),
            "BucklingResultCache .bin must exist after write_entry: {:?}",
            bin_path,
        );

        let read_back =
            read_entry::<BucklingResultCache>(tmp.path(), ENGINE_VERSION_HASH, input_hash)
                .expect("read_entry must not return Err")
                .expect("read_entry must return Some for a just-written entry");

        assert_eq!(read_back.eigenvalues, original.eigenvalues, "eigenvalues must round-trip");
        assert_eq!(read_back.mode_shapes, original.mode_shapes, "mode_shapes must round-trip");
        assert_eq!(
            read_back.base_node_positions,
            original.base_node_positions,
            "base_node_positions must round-trip"
        );
        assert_eq!(read_back.converged, original.converged, "converged must round-trip");
        assert_eq!(read_back.iterations, original.iterations, "iterations must round-trip");
        assert_eq!(
            read_back.ps_displacement,
            original.ps_displacement,
            "ps_displacement must round-trip"
        );
        assert_eq!(read_back.ps_stress, original.ps_stress, "ps_stress must round-trip");
        assert_eq!(
            read_back.ps_max_von_mises.to_bits(),
            original.ps_max_von_mises.to_bits(),
            "ps_max_von_mises must round-trip bit-identically"
        );
        assert_eq!(read_back.ps_converged, original.ps_converged, "ps_converged must round-trip");
        assert_eq!(
            read_back.ps_iterations,
            original.ps_iterations,
            "ps_iterations must round-trip"
        );
        assert_eq!(
            read_back.ps_grid_bounds_min,
            original.ps_grid_bounds_min,
            "ps_grid_bounds_min must round-trip"
        );
        assert_eq!(
            read_back.ps_grid_bounds_max,
            original.ps_grid_bounds_max,
            "ps_grid_bounds_max must round-trip"
        );
        assert_eq!(
            read_back.ps_grid_counts,
            original.ps_grid_counts,
            "ps_grid_counts must round-trip"
        );
        assert_eq!(
            read_back.solve_time_ms,
            original.solve_time_ms,
            "solve_time_ms must round-trip (used for cost-weighted LRU eviction)"
        );

        // FORMAT_VERSION must be 1 for BucklingResultCache.
        assert_eq!(
            <BucklingResultCache as PersistentlyCacheable>::FORMAT_VERSION,
            1,
            "BucklingResultCache FORMAT_VERSION must be 1"
        );
    }

    // ── WithDiagnostics<V> envelope tests (task 7245) ─────────────────────────

    /// The canonical too-thick warning, shaped exactly as the solver emits it
    /// (`Diagnostic::warning(..).with_code(..)`, no labels, no candidates) —
    /// see elastic_static.rs's `FailurePolicy::TetFallbackWithWarning` arm.
    fn shell_too_thick_warning() -> reify_core::Diagnostic {
        reify_core::Diagnostic::warning(
            "shell candidate too thick for shell elements; falling back to tet mesh",
        )
        .with_code(reify_core::DiagnosticCode::ShellTooThick)
    }

    /// `make_sample_result` with the task-#4942 aposteriori tail PRESENT, so the
    /// round-trip covers a body whose full tail chain is written.
    fn sample_result_with_aposteriori() -> ElasticResult {
        let mut er = make_sample_result();
        er.aposteriori = Some(AposterioriEstimate {
            convergence_status: reify_solver_elastic::ConvergenceStatus::Converged {
                final_indicator: 1.5e-3,
            },
            error_indicator: Some(vec![0.1, 0.2, 0.3]),
            global_relative_energy_error: Some(1.5e-3),
        });
        er
    }

    #[test]
    fn with_diagnostics_round_trips_structured_detail_of_every_fea_variant() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455aaa1";

        let original = WithDiagnostics {
            diagnostics: vec![shell_too_thick_warning()],
            structured_detail: all_fea_structured_detail(),
            value: sample_result_with_aposteriori(),
        };
        write_entry(root, eng, inp, &original).unwrap();
        let read_back = read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
            .unwrap()
            .expect("entry must be a hit");

        assert_eq!(
            read_back.structured_detail, original.structured_detail,
            "every structured-detail overlay must be replayed exactly as written"
        );
        assert_eq!(
            read_back.diagnostics[0].code,
            Some(reify_core::DiagnosticCode::ShellTooThick),
            "the diagnostics list must survive alongside the structured detail"
        );
        assert_eq!(read_back.value, original.value);
    }

    #[test]
    fn with_diagnostics_structured_detail_prefix_survives_absent_aposteriori_tail() {
        // The #7245 prefix-ordering regression for the structured-detail list:
        // with the conditional tail ABSENT, any metadata byte placed after V's
        // body would be read as an aposteriori discriminant.
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455aaa2";

        let value = make_sample_result();
        assert!(
            value.aposteriori.is_none(),
            "this test is only meaningful when the conditional tail is ABSENT"
        );
        let original = WithDiagnostics {
            diagnostics: vec![],
            structured_detail: all_fea_structured_detail(),
            value,
        };
        write_entry(root, eng, inp, &original).unwrap();
        let read_back = read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
            .unwrap()
            .expect("entry must be a hit, not a decode failure");

        assert!(
            read_back.value.aposteriori.is_none(),
            "structured detail must not leak into the aposteriori tail; got {:?}",
            read_back.value.aposteriori
        );
        assert_eq!(read_back.value, original.value);
        assert_eq!(read_back.structured_detail, original.structured_detail);
    }

    #[test]
    fn with_diagnostics_refuses_to_write_a_block_over_the_read_bound() {
        // An element-id list scales with the mesh, so the block size is data
        // dependent. A block the reader would reject must never be published:
        // it would be a perpetual miss that still costs a write and disk.
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455aaa3";

        let oversized = WithDiagnostics {
            diagnostics: vec![],
            structured_detail: vec![StructuredComputeDetail::Fea(
                FeaDiagnosticDetail::ProblemElements {
                    ids: (0..(MAX_DIAGNOSTICS_BLOCK_BYTES as usize / 8 + 1))
                        .map(ElementId)
                        .collect(),
                },
            )],
            value: make_sample_result(),
        };
        assert!(
            write_entry(root, eng, inp, &oversized).is_err(),
            "a block over MAX_DIAGNOSTICS_BLOCK_BYTES must be refused on write"
        );
        assert!(
            !entry_bin_path(root, eng, inp).exists(),
            "a refused write must not publish a .bin"
        );
        assert!(
            read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
                .unwrap()
                .is_none(),
            "a refused write must leave a clean miss"
        );
    }

    #[test]
    fn structured_detail_rejects_an_unknown_dof_direction_byte() {
        // Hand-encoded block: an empty diagnostics list, then one
        // Fea(Unconstrained) overlay carrying a single rigid-body-mode byte.
        let entry_with_mode_byte = |mode: u8| -> Vec<u8> {
            let mut block: Vec<u8> = Vec::new();
            block.extend_from_slice(&0u64.to_le_bytes()); // diagnostics: []
            block.extend_from_slice(&1u64.to_le_bytes()); // one overlay
            block.extend_from_slice(&0u32.to_le_bytes()); // Fea
            block.extend_from_slice(&0u32.to_le_bytes()); // Unconstrained
            block.extend_from_slice(&1u64.to_le_bytes()); // one mode
            block.push(mode);
            let mut bytes = (block.len() as u64).to_le_bytes().to_vec();
            bytes.extend_from_slice(&block);
            make_sample_result()
                .serialize_to_writer(&mut bytes)
                .expect("serialize_to_writer into a Vec must not fail");
            bytes
        };

        // Non-vacuity: the same bytes with the last valid code decode cleanly.
        let valid = WithDiagnostics::<ElasticResult>::deserialize_from_reader(
            &mut entry_with_mode_byte(5).as_slice(),
        )
        .expect("a well-formed block must decode");
        assert_eq!(
            valid.structured_detail,
            vec![StructuredComputeDetail::Fea(
                FeaDiagnosticDetail::Unconstrained {
                    rigid_body_modes: vec![DofDirection::RotationZ],
                }
            )]
        );

        let err = WithDiagnostics::<ElasticResult>::deserialize_from_reader(
            &mut entry_with_mode_byte(6).as_slice(),
        )
        .expect_err("an unknown DofDirection byte must not decode");
        assert_eq!(
            err.kind(),
            io::ErrorKind::InvalidData,
            "expected InvalidData (never a silently wrong direction), got {err:?}"
        );
        assert!(
            err.to_string().contains('6'),
            "the rejection must name the offending byte, got: {err}"
        );
    }

    #[test]
    fn with_diagnostics_round_trips_value_and_diagnostics() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455667f";

        let original = WithDiagnostics {
            diagnostics: vec![shell_too_thick_warning()],
            structured_detail: vec![],
            value: sample_result_with_aposteriori(),
        };
        write_entry(root, eng, inp, &original).unwrap();
        let read_back = read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
            .unwrap()
            .expect("entry must be a hit");

        assert_eq!(
            read_back.value.max_von_mises, original.value.max_von_mises,
            "max_von_mises must round-trip"
        );
        assert_eq!(
            read_back.value, original.value,
            "the whole ElasticResult record must round-trip unchanged — the \
             diagnostics prefix must not perturb the body encoding"
        );
        assert_eq!(read_back.diagnostics.len(), 1, "one diagnostic was written");
        assert_eq!(read_back.diagnostics[0].severity, reify_core::Severity::Warning);
        assert_eq!(
            read_back.diagnostics[0].code,
            Some(reify_core::DiagnosticCode::ShellTooThick),
            "the replayed diagnostic must keep its code"
        );
        assert_eq!(
            read_back.diagnostics[0].message, original.diagnostics[0].message,
            "the replayed diagnostic must keep its message verbatim"
        );
    }

    #[test]
    fn with_diagnostics_round_trips_empty_diagnostics_as_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455667e";

        let original = WithDiagnostics {
            diagnostics: Vec::new(),
            structured_detail: vec![],
            value: make_sample_result(),
        };
        write_entry(root, eng, inp, &original).unwrap();
        let read_back = read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
            .unwrap()
            .expect("entry must be a hit");

        assert!(
            read_back.diagnostics.is_empty(),
            "an empty diagnostics list must round-trip empty, got {:?}",
            read_back.diagnostics
        );
        assert_eq!(read_back.value, original.value);
    }

    #[test]
    fn with_diagnostics_prefix_survives_absent_aposteriori_tail() {
        // THE prefix-ordering regression; see `WithDiagnostics`'s wire layout.
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455667d";

        let value = make_sample_result();
        assert!(
            value.aposteriori.is_none(),
            "this test is only meaningful when the conditional tail is ABSENT"
        );
        let original = WithDiagnostics {
            diagnostics: vec![
                shell_too_thick_warning(),
                reify_core::Diagnostic::info("adaptive refinement converged"),
            ],
            structured_detail: vec![],
            value,
        };
        write_entry(root, eng, inp, &original).unwrap();
        let read_back = read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
            .unwrap()
            .expect("entry must be a hit, not a decode failure");

        assert!(
            read_back.value.aposteriori.is_none(),
            "a suffix layout would have decoded the diagnostics block's first \
             byte as an aposteriori discriminant; got {:?}",
            read_back.value.aposteriori
        );
        assert_eq!(read_back.value, original.value);
        assert_eq!(read_back.diagnostics.len(), 2);
        assert_eq!(
            read_back.diagnostics[0].code,
            Some(reify_core::DiagnosticCode::ShellTooThick)
        );
        assert_eq!(read_back.diagnostics[1].severity, reify_core::Severity::Info);
    }

    #[test]
    fn with_diagnostics_header_byte_size_matches_uncompressed_body() {
        // Forwarding pin: `solve_time_ms` passes through to `V`, and
        // `uncompressed_byte_size` accounts for the diagnostics prefix so
        // `CacheEntryHeader.byte_size` stays the true uncompressed body length —
        // the invariant held by
        // `write_entry_populates_byte_size_field_with_actually_uncompressed_body_byte_count`
        // for the bare-`V` case.
        use std::fs::File;
        use std::io::Read as _;

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "deadbeef00112233deadbeef00112233";
        let inp = "cafebabe44556677cafebabe4455667c";

        let original = WithDiagnostics {
            diagnostics: vec![shell_too_thick_warning()],
            structured_detail: vec![],
            value: make_sample_result(),
        };
        write_entry(root, eng, inp, &original).unwrap();

        let mut f = File::open(entry_bin_path(root, eng, inp)).unwrap();
        let header = CacheEntryHeader::read_from(&mut f).unwrap();

        assert_eq!(
            header.solve_time_ms,
            original.value.solve_time_ms,
            "solve_time_ms must be forwarded to V — it is the cost term in \
             cost-weighted LRU eviction"
        );

        // Body layout: [u64 LE block length][diagnostics block][zstd frame of V].
        let mut body: Vec<u8> = Vec::new();
        f.read_to_end(&mut body).unwrap();
        let block_len =
            u64::from_le_bytes(body[..8].try_into().expect("8-byte length frame")) as usize;
        let mut decompressed: Vec<u8> = Vec::new();
        zstd::Decoder::new(&body[8 + block_len..])
            .unwrap()
            .read_to_end(&mut decompressed)
            .unwrap();

        assert_eq!(
            header.byte_size,
            (8 + block_len + decompressed.len()) as u64,
            "byte_size must be the uncompressed body byte count: the 8-byte \
             length frame plus the diagnostics block plus the decompressed V body"
        );
    }

    #[test]
    fn with_diagnostics_prefix_encoding_matches_pinned_bytes() {
        // The prefix is on-disk layout, pinned like the header in
        // `cache_entry_header_bincode_encoding_matches_pinned_hex_literal`.
        let entry = WithDiagnostics {
            diagnostics: vec![
                reify_core::Diagnostic::warning("m")
                    .with_code(reify_core::DiagnosticCode::ShellTooThick)
                    .with_candidates(["c"]),
            ],
            structured_detail: vec![
                StructuredComputeDetail::Fea(FeaDiagnosticDetail::Unconstrained {
                    rigid_body_modes: DofDirection::all_rigid_body_modes().into(),
                }),
                StructuredComputeDetail::Fea(FeaDiagnosticDetail::ProblemElements {
                    ids: vec![ElementId(3)],
                }),
                StructuredComputeDetail::Fea(FeaDiagnosticDetail::UnresolvedSelector {
                    selector_path: "top".into(),
                }),
            ],
            value: make_sample_result(),
        };
        let mut encoded: Vec<u8> = Vec::new();
        entry
            .serialize_to_writer(&mut encoded)
            .expect("serialize_to_writer into a Vec must not fail");

        // bincode 1.3 fixint-LE: u64 lengths, a u8 `Option` tag, u32 enum
        // variant tags, fields in declaration order.
        #[rustfmt::skip]
        let expected: [u8; 138] = [
            // block length frame = 130 (u64): 57 diagnostics + 73 structured
            0x82, 0, 0, 0, 0, 0, 0, 0,
            // Vec<PersistedDiagnostic> length = 1 (u64)
            0x01, 0, 0, 0, 0, 0, 0, 0,
            // severity = Warning
            0x01,
            // message = "m" (u64 length, UTF-8)
            0x01, 0, 0, 0, 0, 0, 0, 0, b'm',
            // code = Some("ShellTooThick") (tag, u64 length, UTF-8)
            0x01, 0x0D, 0, 0, 0, 0, 0, 0, 0,
            b'S', b'h', b'e', b'l', b'l', b'T', b'o', b'o', b'T', b'h', b'i', b'c', b'k',
            // candidates = ["c"] (u64 count, then one u64-length string)
            0x01, 0, 0, 0, 0, 0, 0, 0, 0x01, 0, 0, 0, 0, 0, 0, 0, b'c',
            // Vec<PersistedStructuredDetail> length = 3 (u64)
            0x03, 0, 0, 0, 0, 0, 0, 0,
            // Fea (u32 tag 0) / Unconstrained (u32 tag 0), modes = [0..=5]
            0, 0, 0, 0, 0, 0, 0, 0,
            0x06, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5,
            // Fea (u32 tag 0) / ProblemElements (u32 tag 1), element_ids = [3]
            0, 0, 0, 0, 0x01, 0, 0, 0,
            0x01, 0, 0, 0, 0, 0, 0, 0, 0x03, 0, 0, 0, 0, 0, 0, 0,
            // Fea (u32 tag 0) / UnresolvedSelector (u32 tag 2), selector_path = "top"
            0, 0, 0, 0, 0x02, 0, 0, 0,
            0x03, 0, 0, 0, 0, 0, 0, 0, b't', b'o', b'p',
        ];
        assert_eq!(
            &encoded[..expected.len()],
            &expected[..],
            "the diagnostics prefix encoding has drifted from the pinned bytes; \
             if intentional, bump ENTRY_FORMAT_VERSION in the SAME commit and \
             update this literal"
        );
    }

    #[test]
    fn with_diagnostics_round_trip_drops_labels_and_keeps_candidates() {
        // Both halves turn on one question — is the field meaningful without
        // the source text the key does not identify? See
        // `diagnostics_wire::PersistedDiagnostic`.
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let eng = "abcdef0123456789abcdef0123456789";
        let inp = "0011223344556677001122334455667c";

        let rich = reify_core::Diagnostic::warning("decorated")
            .with_code(reify_core::DiagnosticCode::ShellTooThick)
            .with_label(reify_core::DiagnosticLabel::new(
                reify_core::SourceSpan::new(3, 9),
                "here",
            ))
            .with_candidates(vec!["foo::Bar".to_string()]);
        assert!(!rich.labels.is_empty() && !rich.candidates.is_empty());

        write_entry(
            root,
            eng,
            inp,
            &WithDiagnostics {
                diagnostics: vec![rich],
                structured_detail: vec![],
                value: make_sample_result(),
            },
        )
        .unwrap();
        let read_back = read_entry::<WithDiagnostics<ElasticResult>>(root, eng, inp)
            .unwrap()
            .expect("entry must be a hit");

        let got = &read_back.diagnostics[0];
        assert_eq!(got.message, "decorated");
        assert_eq!(got.code, Some(reify_core::DiagnosticCode::ShellTooThick));
        assert!(
            got.labels.is_empty(),
            "a warm serve must replay the diagnostic UNANCHORED — a persisted \
             span is only meaningful against source this key does not identify, \
             got {got:?}"
        );
        assert_eq!(
            got.candidates,
            vec!["foo::Bar".to_string()],
            "candidates must survive"
        );
    }
}
