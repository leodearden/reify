// SPDX-License-Identifier: AGPL-3.0-or-later

//! Turns an FDM (fused deposition modeling) part's print process, or its sliced
//! toolpath, into the anisotropic constitutive constants an FEA solve needs.
//!
//! See `docs/prds/v0_5/fdm-as-printed-fea.md` for the design.
//!
//! The modules form two fidelity rungs:
//!
//! - **R-fast**, from the stdlib `FDMProcess` alone: [`zone`] classifies a point
//!   as Wall / Skin / Infill, [`correlation`] maps a base filament plus infill
//!   density and pattern to effective constants, and [`as_printed`] combines the
//!   two per point and holds the rung-selection policy ([`select_rungs`]).
//! - **R0**, from a real slice: [`slice`](mod@slice) runs PrusaSlicer as a
//!   subprocess, [`toolpath`] parses its G-code into a [`Toolpath`], and [`r0`]
//!   maps that toolpath to per-zone orthotropic constants.
//!
//! The crate depends on no evaluator crate (the compute targets that wire it
//! into evaluation live in the crates that depend on it); its dependencies, and
//! the reason for each, are listed in its `Cargo.toml`.

pub mod zone;

pub mod correlation;

pub mod as_printed;

pub mod toolpath;

// task η — PrusaSlicer subprocess invocation core (discover / compose / run /
// slice_body). Symbols are re-exported as they land across steps 2–12.
pub mod slice;

pub use slice::{
    DEFAULT_SLICER_NAMES, SliceError, SliceRunOutcome, SliceSettings, compose_slicer_args,
    discover_slicer, infill_pattern_arg, run_slicer, serialize_toolpath_canonical, slice_body,
};

// task θ — R0 constitutive mapping (Toolpath → orthotropic per-zone constants).
pub mod r0;

pub use r0::{
    Fibre, R0Options, R0Region, R0RegionMaterials, RasterMesostructure, halpin_tsai_modulus,
    halpin_tsai_reinforced, lumped_cooling_z_ratio, r0_region_materials, rodriguez_orthotropic,
};

pub use zone::{
    AxisAlignedBox, DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD, Zone, ZoneProbe, ZoneProcessParams,
    classify_zone, is_top_or_bottom_normal,
};

pub use as_printed::{
    Rung, classify_point, material_constants_at, orthotropic_constants_at, select_rungs,
    zone_solid_fraction,
};

pub use correlation::{
    BUILD_Z_MODULUS_RATIO, BUILD_Z_MODULUS_RATIO_PROVENANCE, BUILD_Z_STRENGTH_RATIO,
    BUILD_Z_STRENGTH_RATIO_PROVENANCE, BaseElastic, CorrelationProvenance, CouponOverride,
    DIRECTIONAL_FACTOR_PROVENANCE, DIRECTIONAL_STRONG_FACTOR, DIRECTIONAL_WEAK_FACTOR,
    GIBSON_ASHBY_C, GIBSON_ASHBY_C_PROVENANCE, GIBSON_ASHBY_N, GIBSON_ASHBY_N_PROVENANCE,
    InfillPattern, NEAR_ISOTROPIC_FACTOR, OrthotropicConstants, PatternFactors,
    TransverseIsoConstants, effective_orthotropic, effective_transverse_isotropic,
    gibson_ashby_infill_factor, pattern_factors,
};

// task ζ — Toolpath value type + PrusaSlicer parser.
pub use toolpath::{
    Bead, BeadRole, Layer, Toolpath, ToolpathParseError, parse_prusaslicer_gcode,
    role_from_prusaslicer_type,
};
