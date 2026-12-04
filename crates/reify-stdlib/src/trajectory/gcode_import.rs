//! G-code → motion-segment lowering for the `gcode_import` stdlib builtin
//! (PRD `docs/prds/v0_3/trajectory-input-shaping.md` §7.2, §11 task ο).
//!
//! Two layers live here:
//!
//! 1. A pure, registry-free `lower_gcode(source, dialect) -> GcodeImportResult`
//!    that bridges the `reify-gcode` AST (Marlin/Klipper) to a list of motion
//!    segments — one per contiguous motion run — plus typed diagnostics.
//!    Everything testable about lowering, segmentation, and diagnostics is
//!    asserted at this layer (no `Value` construction required).
//!
//! 2. A thin marshalling arm wired into
//!    [`crate::trajectory::eval_trajectory`] that maps `Value` arguments to the
//!    pure function and the `GcodeImportResult` back to a `Value::List` of
//!    registry-free `GcodeMotionSegment` / `GcodeWaypoint` instances (declared
//!    in `trajectory.ri`).
//!    [`waypoint_to_value`] is the UNIT-REGIME BOUNDARY of that arm: layer 1
//!    stays in native g-code units (millimetres, mm/min) for lossless parse
//!    fidelity, and the DSL-visible projection built here is SI and
//!    dimensioned. See that function's docs for the field-by-field contract.
//!
//! Diagnostics: `E_GcodeParseError` reuses `reify_gcode::ParseError` verbatim;
//! the two `W_` warnings (`DialectUnsupported`, `ShaperConflict`) are a local
//! enum (the shared `reify-core` `DiagnosticCode` set is out of this task's
//! scope). Eval-path diagnostic surfacing is owned by #9281; until it lands
//! they are asserted only at the pure-function level.

use reify_core::DimensionVector;
use reify_ir::Value;

use reify_gcode::{GcodeCommand, ParseError};

use crate::helpers::mint_registry_free_instance;

/// Nominal type names of the values [`eval_gcode_import`] mints. They must
/// match the `structure def`s in `crates/reify-compiler/stdlib/trajectory.ri`,
/// which are what give the DSL its field types.
const SEGMENT_TYPE_NAME: &str = "GcodeMotionSegment";
const WAYPOINT_TYPE_NAME: &str = "GcodeWaypoint";

/// Millimetres → SI metres. Same name and value as the other mm→SI
/// boundaries in the FDM stack (`reify-fdm/src/r0.rs`,
/// `reify-eval/src/compute_targets/as_printed_material_r0.rs`), so grepping
/// `MM_TO_M` enumerates all of them.
///
/// # Why positions MULTIPLY while the feedrate below DIVIDES
///
/// This is a rounded reciprocal, so it is exactly the spelling
/// [`MM_PER_MIN_PER_M_PER_S`] argues against — and the two forms really do
/// differ for positions, not just in principle. Measured:
///
/// - `205.0 * 1.0e-3` == `0x1.a3d70a3d70a3ep-3`, `205.0 / 1_000.0` ==
///   `0x1.a3d70a3d70a3dp-3` — one ULP (2.8e-17 m) apart;
/// - `123.456` mm likewise differs by one ULP;
/// - round values (10, 20, 0.3, 5 mm) are BIT-IDENTICAL under both forms,
///   which is why this module's fixtures can assert exact bits either way.
///
/// The multiply form is kept deliberately: the constant's name, value AND
/// spelling together are what enrol this boundary in the greppable family
/// above, and a locally-exact `/ 1_000.0` would drop it straight back out of
/// the survey that family exists to serve. One ULP at bed scale is 2.8e-17 m
/// — smaller than any tolerance a mechanical design can express, and far
/// below the mm-resolution the g-code source itself carries.
///
/// So the exactness argument stated on [`MM_PER_MIN_PER_M_PER_S`] is about
/// the FEEDRATE ONLY. It applies there and not here for two reasons: that
/// conversion has no family spelling to match (it is new with this boundary),
/// and it is pinned bitwise by `tests::waypoint_feedrate_is_si_velocity`, so
/// the exact form is an enforced contract rather than a preference.
const MM_TO_M: f64 = 1.0e-3;

/// G-code feedrate mm-per-minute → SI m/s, as the DIVISOR (1e3 mm per metre
/// × 60 s per minute), not a reciprocal factor. Dividing is exact for the
/// round feedrates a slicer emits; multiplying by the rounded reciprocal is
/// not — `1800.0 / 60_000.0` is exactly `0.03`, while
/// `1800.0 * (1.0 / 60_000.0)` is `0.030000000000000002`. Pinned by
/// `tests::waypoint_feedrate_is_si_velocity`.
const MM_PER_MIN_PER_M_PER_S: f64 = 60_000.0;

/// Which dialect parser [`lower_gcode`] should drive.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GcodeImportDialect {
    /// Marlin dialect → [`reify_gcode::parse_marlin`].
    Marlin,
    /// Klipper dialect → [`reify_gcode::parse_klipper`].
    Klipper,
    /// An unrecognised dialect selector. The inner `String` is the offending
    /// structure `type_name`, surfaced via `W_GcodeDialectUnsupported`.
    Unsupported(String),
}

/// Non-fatal diagnostics collected while lowering (PRD §10.1). The two `W_`
/// codes are a local enum because they are not part of the shared `reify-core`
/// `DiagnosticCode` set (editing that shared crate is out of this task's scope).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GcodeImportWarning {
    /// `W_GcodeDialectUnsupported` — the dialect selector was not recognised;
    /// carries the offending dialect name.
    DialectUnsupported(String),
    /// `W_GcodeDialectShaperConflict` — a file-declared `INPUT_SHAPER` directive
    /// was consumed via `gcode_import` (the in-PRD shaper-design supersedes it).
    ShaperConflict,
    /// A `G2`/`G3` arc move was chord-flattened to its endpoint waypoint: the
    /// `i`/`j`/`k` center offsets and rotation direction were discarded (see
    /// [`lower_commands`]). Surfaced so a consumer can tell a curved move was
    /// approximated by a straight chord rather than silently losing the arc.
    ArcFlattened,
}

/// A single resolved motion waypoint: absolute machine coordinates after
/// applying the running position and any `G92` rebases. `e` is the absolute
/// extruder position whichever mode the source used: relative (`M83`) `E`
/// words are already accumulated. `feedrate` is the feed in effect for the move
/// that produced this waypoint, if one is known.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Waypoint {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub e: f64,
    pub feedrate: Option<f64>,
}

/// One contiguous motion segment, lowered to an ordered waypoint list.
/// Segments are split by non-motion commands (see [`lower_commands`]).
///
/// Waypoints are move **targets**, not move spans: a segment's first waypoint is
/// the destination of its first move, NOT the position the motion started from.
/// The starting position is the running machine position carried over from the
/// prior segment (or the origin for the first segment) and is intentionally not
/// re-recorded here. A consumer reconstructing an absolute path must therefore
/// chain segments against that external running position rather than treating a
/// single segment as self-contained.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MotionSegment {
    pub waypoints: Vec<Waypoint>,
}

/// The outcome of lowering a g-code source: zero or more motion segments, an
/// optional parse error (which short-circuits to zero segments), and any
/// non-fatal warnings collected during lowering.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GcodeImportResult {
    pub segments: Vec<MotionSegment>,
    pub parse_error: Option<ParseError>,
    pub warnings: Vec<GcodeImportWarning>,
}

impl GcodeImportResult {
    /// A short-circuited result carrying a parse error and no segments. The
    /// `reify_gcode::ParseError` is reused verbatim as the `E_GcodeParseError`
    /// carrier (1-indexed line + dialect-specific reason).
    fn from_parse_error(error: ParseError) -> Self {
        GcodeImportResult {
            segments: Vec::new(),
            parse_error: Some(error),
            warnings: Vec::new(),
        }
    }
}

/// How an `E` word reads: `M82` selects [`Absolute`](Self::Absolute) (the word
/// is the extruder position), `M83` [`Relative`](Self::Relative) (the word is a
/// per-move delta).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtrusionMode {
    Absolute,
    Relative,
}

impl ExtrusionMode {
    /// The mode an M-code selects, or `None` for any other code.
    fn selected_by(code: u16) -> Option<Self> {
        match code {
            82 => Some(ExtrusionMode::Absolute),
            83 => Some(ExtrusionMode::Relative),
            _ => None,
        }
    }

    /// The absolute extruder position after a move carrying `word`, given the
    /// `running` position before it. A move without an `E` word leaves it be.
    fn resolve(self, running: f64, word: Option<f64>) -> f64 {
        match (self, word) {
            (_, None) => running,
            (ExtrusionMode::Absolute, Some(e)) => e,
            (ExtrusionMode::Relative, Some(delta)) => running + delta,
        }
    }
}

/// Running kinematic state threaded through the command walk: the absolute
/// position on each axis, the current feedrate, and the extrusion mode that
/// resolves `E` words.
#[derive(Debug, Clone, Copy)]
struct PosState {
    x: f64,
    y: f64,
    z: f64,
    e: f64,
    feedrate: Option<f64>,
    extrusion: ExtrusionMode,
}

impl PosState {
    /// The machine origin with no feedrate yet established and absolute
    /// extrusion, the Marlin/Klipper power-on default.
    fn origin() -> Self {
        PosState {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            e: 0.0,
            feedrate: None,
            extrusion: ExtrusionMode::Absolute,
        }
    }

    /// Snapshot the current absolute position as a [`Waypoint`].
    fn to_waypoint(self) -> Waypoint {
        Waypoint {
            x: self.x,
            y: self.y,
            z: self.z,
            e: self.e,
            feedrate: self.feedrate,
        }
    }

    /// Apply a move's optional axis targets and feedrate to the running state
    /// and return the resolved absolute [`Waypoint`]. Omitted axes inherit the
    /// running position; an omitted feedrate leaves the running feed unchanged.
    /// Shared by the `LinearMove` and `ArcMove` arms so axis-inheritance and
    /// feed-propagation stay in one place (the arc arm additionally discards
    /// `i`/`j`/`k` — see [`lower_commands`]).
    fn apply_move(
        &mut self,
        x: Option<f64>,
        y: Option<f64>,
        z: Option<f64>,
        e: Option<f64>,
        feedrate: Option<f64>,
    ) -> Waypoint {
        self.x = x.unwrap_or(self.x);
        self.y = y.unwrap_or(self.y);
        self.z = z.unwrap_or(self.z);
        self.e = self.extrusion.resolve(self.e, e);
        if let Some(f) = feedrate {
            self.feedrate = Some(f);
        }
        self.to_waypoint()
    }
}

/// Lower a g-code source to motion segments using the chosen dialect parser.
///
/// Marlin/Klipper drive the corresponding `reify_gcode` parser; a parse failure
/// short-circuits to [`GcodeImportResult::from_parse_error`] (no segments). An
/// `Unsupported` selector skips parsing and emits a `DialectUnsupported`
/// warning with no segments.
pub(crate) fn lower_gcode(source: &str, dialect: GcodeImportDialect) -> GcodeImportResult {
    match dialect {
        GcodeImportDialect::Marlin => match reify_gcode::parse_marlin(source) {
            Ok(commands) => lower_commands(&commands),
            Err(e) => GcodeImportResult::from_parse_error(e),
        },
        GcodeImportDialect::Klipper => match reify_gcode::parse_klipper(source) {
            Ok(commands) => lower_commands(&commands),
            Err(e) => GcodeImportResult::from_parse_error(e),
        },
        // An unrecognised dialect skips parsing entirely and surfaces a single
        // DialectUnsupported warning naming the offending selector.
        GcodeImportDialect::Unsupported(name) => GcodeImportResult {
            segments: Vec::new(),
            parse_error: None,
            warnings: vec![GcodeImportWarning::DialectUnsupported(name)],
        },
    }
}

/// Walk a parsed command stream, lowering it to contiguous motion segments.
///
/// - `LinearMove` appends a waypoint (omitted axes inherit the running position)
///   to the open segment.
/// - `ArcMove` (G2/G3) is **chord-flattened**: it appends only its endpoint
///   waypoint, exactly like a linear move, and the `i`/`j`/`k` center offsets
///   and rotation direction are discarded. Each flattened arc raises a
///   [`GcodeImportWarning::ArcFlattened`] so the approximation is not silent.
/// - `SetPosition` (G92) rebases the running position (`G92 E` rebases the
///   absolute extruder position in either extrusion mode); `Feedrate`
///   (standalone F) updates the running feedrate. Both are in-segment state —
///   no split.
/// - `IgnoredMCode`/`SetVelocityLimit`/`InputShaper` close the open segment
///   (emitting a segment only when it holds ≥1 waypoint). The running position
///   persists across the split. `M82`/`M83` additionally select the
///   [`ExtrusionMode`] that resolves later `E` words.
///
/// Waypoints are move targets (a segment does not re-record its starting
/// position — see [`MotionSegment`]). The trailing open segment is flushed at
/// end-of-input.
fn lower_commands(commands: &[GcodeCommand]) -> GcodeImportResult {
    let mut segments: Vec<MotionSegment> = Vec::new();
    let mut open_segment: Vec<Waypoint> = Vec::new();
    let mut warnings: Vec<GcodeImportWarning> = Vec::new();
    let mut cur = PosState::origin();

    for cmd in commands {
        match cmd {
            GcodeCommand::LinearMove(m) => {
                open_segment.push(cur.apply_move(m.x, m.y, m.z, m.e, m.feedrate));
            }
            // Chord-flattening: a G2/G3 arc is lowered to its endpoint waypoint
            // exactly like a linear move — the i/j/k center offsets and the
            // rotation direction are deliberately discarded, so a curved move
            // becomes the straight chord between its endpoints. This fidelity
            // loss is made visible (not silent) via a ArcFlattened warning so a
            // consumer can tell the path was approximated.
            GcodeCommand::ArcMove(a) => {
                warnings.push(GcodeImportWarning::ArcFlattened);
                open_segment.push(cur.apply_move(a.x, a.y, a.z, a.e, a.feedrate));
            }
            // G92 set-position rebases the running position in place: each
            // supplied axis is set to its new logical value; omitted axes are
            // left untouched. No waypoint is emitted and the segment is not
            // split (a rebase is in-segment state, not a motion boundary).
            GcodeCommand::SetPosition(sp) => {
                if let Some(v) = sp.x {
                    cur.x = v;
                }
                if let Some(v) = sp.y {
                    cur.y = v;
                }
                if let Some(v) = sp.z {
                    cur.z = v;
                }
                if let Some(v) = sp.e {
                    cur.e = v;
                }
            }
            // A standalone `F` updates the running feedrate consumed by
            // subsequent moves; it is in-segment state and never splits.
            GcodeCommand::Feedrate(f) => {
                cur.feedrate = Some(f.value);
            }
            // Non-motion commands close the current motion segment (PRD §7.2);
            // see `close_segment`. An M-code first selects the extrusion mode
            // when it is `M82`/`M83`.
            GcodeCommand::IgnoredMCode(m) => {
                if let Some(mode) = ExtrusionMode::selected_by(m.code) {
                    cur.extrusion = mode;
                }
                close_segment(&mut segments, &mut open_segment);
            }
            GcodeCommand::SetVelocityLimit(_) => {
                close_segment(&mut segments, &mut open_segment);
            }
            // An `INPUT_SHAPER` directive additionally raises a ShaperConflict
            // warning: its presence signals a file-declared shaper that the
            // in-PRD shaper-design supersedes (PRD §10.1; the directive's
            // variant identity is the cross-task signal — see ast.rs).
            GcodeCommand::InputShaper(_) => {
                warnings.push(GcodeImportWarning::ShaperConflict);
                close_segment(&mut segments, &mut open_segment);
            }
        }
    }

    // Flush the trailing open segment at end-of-input.
    close_segment(&mut segments, &mut open_segment);

    GcodeImportResult {
        segments,
        parse_error: None,
        warnings,
    }
}

/// Emit the open run as a segment, only when it holds at least one waypoint, so
/// back-to-back splitters never produce empty segments. The running position
/// persists across the split.
fn close_segment(segments: &mut Vec<MotionSegment>, open_segment: &mut Vec<Waypoint>) {
    if !open_segment.is_empty() {
        segments.push(MotionSegment {
            waypoints: std::mem::take(open_segment),
        });
    }
}

/// Marshal the `gcode_import(source, dialect)` builtin: `Value` arguments in,
/// a `Value::List` of `GcodeMotionSegment` instances out. This is the thin eval-path arm wired
/// into [`crate::trajectory::eval_trajectory`]; all lowering logic lives in the
/// pure [`lower_gcode`] below it.
///
/// Argument contract — any deviation returns [`Value::Undef`] (the stdlib
/// bad-args convention):
/// - exactly two arguments;
/// - `args[0]` is a [`Value::String`] (the g-code source text);
/// - `args[1]` is a [`Value::StructureInstance`] (the dialect selector). Its
///   `type_name` routes the parser — `"MarlinDialect"` / `"KlipperDialect"`;
///   any other name falls to [`GcodeImportDialect::Unsupported`] (zero segments,
///   an empty list).
///
/// A parse error short-circuits to [`Value::Undef`]: the `eval_builtin` path has
/// no diagnostic sink to carry an `E_GcodeParseError` (owned by #9281), so a
/// hard parse failure can only surface as the bad-value sentinel. On a clean
/// parse each lowered segment becomes a registry-free `GcodeMotionSegment` instance (see [`segment_to_value`]) and
/// the set is returned as a `Value::List`. Collected warnings are likewise undeliverable here and are
/// dropped (they are asserted at the pure-function level instead).
pub(crate) fn eval_gcode_import(args: &[Value]) -> Value {
    // Arity guard: exactly (source, dialect).
    let [source, dialect] = args else {
        return Value::Undef;
    };
    // Type guards: a String source and a StructureInstance dialect selector.
    let Value::String(source) = source else {
        return Value::Undef;
    };
    let Value::StructureInstance(data) = dialect else {
        return Value::Undef;
    };
    // Route on the structure `type_name` — a plain String field readable
    // without a StructureRegistry. An unrecognised name drives the
    // Unsupported (→ DialectUnsupported warning) path.
    let dialect = match data.type_name.as_str() {
        "MarlinDialect" => GcodeImportDialect::Marlin,
        "KlipperDialect" => GcodeImportDialect::Klipper,
        other => GcodeImportDialect::Unsupported(other.to_string()),
    };

    let result = lower_gcode(source, dialect);

    // A parse error has no diagnostic sink on this path; surface it as the
    // bad-value sentinel rather than a misleading empty list.
    if result.parse_error.is_some() {
        return Value::Undef;
    }

    Value::List(result.segments.iter().map(segment_to_value).collect())
}

/// Encode one lowered [`MotionSegment`] as a `GcodeMotionSegment` instance.
fn segment_to_value(segment: &MotionSegment) -> Value {
    let waypoints = segment.waypoints.iter().map(waypoint_to_value).collect();
    mint_registry_free_instance(
        SEGMENT_TYPE_NAME,
        vec![("waypoints".to_string(), Value::List(waypoints))],
    )
}

/// Encode one [`Waypoint`] as a `GcodeWaypoint` instance of its absolute
/// coordinates `x`, `y`, `z`, `e` and its `feedrate`.
///
/// # This function is the unit-regime boundary
///
/// Two regimes meet here, and the split is deliberate:
///
/// - The [`Waypoint`] STRUCT (and everything in the pure `lower_gcode` layer
///   below it) stays in NATIVE G-CODE UNITS: millimetres for `x`/`y`/`z`/`e`
///   and millimetres-per-minute for `feedrate`, lifted verbatim from the
///   source so parse fidelity is lossless.
/// - The DSL-VISIBLE PROJECTION built here is SI and dimensioned, field for
///   field:
///   - `x`, `y`, `z`, `e` → `Length` scalars in SI metres (via [`MM_TO_M`]);
///   - `feedrate` → an `Option` of a `Velocity` scalar in m/s (via
///     [`MM_PER_MIN_PER_M_PER_S`]), `None` when no feed is in effect for the
///     move — never a `0.0` sentinel.
///
/// The conversion is TOTAL over the dimensional fields: every field names its
/// own unit, so there is no carve-out left for a reader to have to remember.
///
/// # The FDM slice surface shares this regime
///
/// Worth knowing before writing the next g-code-derived payload: the sibling
/// one agrees, field for field. `reify_eval::compute_targets::fdm_slice`'s
/// `toolpath_to_value` converts at its own projection too, and
/// `crates/reify-compiler/stdlib/fdm_slice.ri` declares the units there —
/// `Bead.width` / `.height` / `.layer_z` and `Layer.z` as `Length`, `.speed`
/// as `Velocity`, `.nominal_temp` as `Temperature`, and the centerline as
/// `List<Point3<Length>>`. Its parser-side `reify_fdm::Toolpath` stays in
/// native millimetres for exactly the lossless-fidelity reason this module's
/// [`Waypoint`] does.
///
/// So converting at the projection is THE convention for a DSL-visible
/// payload. It is what lets a design author's
/// dimensional arithmetic see the units at all, and it keeps the whole
/// conversion at one nameable boundary instead of spreading it through
/// downstream consumers.
fn waypoint_to_value(wp: &Waypoint) -> Value {
    let feedrate = wp.feedrate.map(|f| {
        Box::new(Value::Scalar {
            si_value: f / MM_PER_MIN_PER_M_PER_S,
            dimension: DimensionVector::VELOCITY,
        })
    });
    mint_registry_free_instance(
        WAYPOINT_TYPE_NAME,
        vec![
            ("x".to_string(), Value::length(wp.x * MM_TO_M)),
            ("y".to_string(), Value::length(wp.y * MM_TO_M)),
            ("z".to_string(), Value::length(wp.z * MM_TO_M)),
            ("e".to_string(), Value::length(wp.e * MM_TO_M)),
            ("feedrate".to_string(), Value::Option(feedrate)),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use reify_ir::{PersistentMap, StructureInstanceData, StructureTypeId};

    /// A three-move Marlin run with no non-motion commands lowers to exactly
    /// ONE motion segment whose ordered waypoints are the absolute move
    /// targets (0,0) → (10,0) → (10,10). Establishes the `GcodeImportDialect`
    /// enum, the `GcodeImportResult` type, and the per-segment waypoint shape.
    #[test]
    fn marlin_three_linear_moves_lower_to_one_segment() {
        let src = "G1 X0 Y0\nG1 X10 Y0\nG1 X10 Y10";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        assert!(
            result.parse_error.is_none(),
            "expected a clean parse, got {:?}",
            result.parse_error
        );
        assert_eq!(
            result.segments.len(),
            1,
            "a contiguous motion run must lower to exactly one segment"
        );

        let wps = &result.segments[0].waypoints;
        assert_eq!(wps.len(), 3, "expected three ordered waypoints");
        assert_eq!((wps[0].x, wps[0].y), (0.0, 0.0), "waypoint 0 = G1 X0 Y0");
        assert_eq!((wps[1].x, wps[1].y), (10.0, 0.0), "waypoint 1 = G1 X10 Y0");
        assert_eq!(
            (wps[2].x, wps[2].y),
            (10.0, 10.0),
            "waypoint 2 = G1 X10 Y10"
        );
    }

    /// An ignored M-code interleaved between two moves splits the contiguous
    /// run into TWO segments. The running machine position persists across the
    /// split (the second segment's waypoint is the absolute `G1 X20` target).
    #[test]
    fn marlin_ignored_mcode_splits_into_two_segments() {
        let src = "G1 X10\nM104 S200\nG1 X20";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            2,
            "the ignored M104 must split the run into two segments"
        );
        assert_eq!(
            result.segments[0].waypoints.len(),
            1,
            "first segment holds the pre-M104 move"
        );
        assert_eq!(result.segments[0].waypoints[0].x, 10.0, "G1 X10");
        assert_eq!(
            result.segments[1].waypoints.len(),
            1,
            "second segment holds the post-M104 move"
        );
        assert_eq!(result.segments[1].waypoints[0].x, 20.0, "G1 X20");
    }

    /// A `G92` set-position and a standalone `F` feedrate line interleaved
    /// between two moves do NOT split the run (single segment). The `G92`
    /// rebases the running position so a subsequent move that omits the rebased
    /// axis inherits the rebased value, and the standalone `F` updates the
    /// running feedrate consumed by that move.
    #[test]
    fn marlin_g92_and_feedrate_are_in_segment_state_updates() {
        let src = "G1 X10 Y0\nG92 X0\nF1200\nG1 Y10";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            1,
            "G92 and standalone F must not split the segment"
        );

        let wps = &result.segments[0].waypoints;
        assert_eq!(wps.len(), 2, "two motion waypoints in the single segment");
        assert_eq!((wps[0].x, wps[0].y), (10.0, 0.0), "first move target");
        // `G92 X0` rebased x→0; the `G1 Y10` move omits X, so it inherits the
        // rebased x=0 rather than the pre-rebase x=10.
        assert_eq!(
            (wps[1].x, wps[1].y),
            (0.0, 10.0),
            "G92 rebased x to 0; subsequent move inherits the rebased x"
        );
        assert_eq!(
            wps[1].feedrate,
            Some(1200.0),
            "standalone F1200 updates the running feedrate consumed by G1 Y10"
        );
    }

    /// A parse failure short-circuits: the `reify_gcode::ParseError` is carried
    /// verbatim in `parse_error` (1-indexed line + `UnknownCommand` reason) and
    /// no segments are emitted (even the valid line-1 move is discarded).
    #[test]
    fn marlin_parse_error_is_carried_with_no_segments() {
        let src = "G1 X10\nG99 BOGUS";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        let err = result
            .parse_error
            .expect("a malformed line must surface as parse_error");
        assert_eq!(err.line, 2, "G99 is on the second physical line");
        assert!(
            matches!(err.kind, reify_gcode::error::ParseErrorKind::UnknownCommand(_)),
            "G99 is an unrecognised command, got {:?}",
            err.kind
        );
        assert!(
            result.segments.is_empty(),
            "a parse error short-circuits to zero segments"
        );
    }

    /// A Klipper source containing an `INPUT_SHAPER` directive collects exactly
    /// one `ShaperConflict` warning (the directive also splits the motion run,
    /// per step-4). Satisfies task ν's "emits W_GcodeDialectShaperConflict when
    /// consumed via gcode_import".
    #[test]
    fn klipper_input_shaper_collects_one_shaper_conflict_warning() {
        let src = "G1 X10 Y0\nINPUT_SHAPER SHAPER_TYPE_X=mzv SHAPER_FREQ_X=40\nG1 X20 Y0";
        let result = lower_gcode(src, GcodeImportDialect::Klipper);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            2,
            "INPUT_SHAPER splits the run into two segments"
        );
        let shaper_warnings = result
            .warnings
            .iter()
            .filter(|w| matches!(w, GcodeImportWarning::ShaperConflict))
            .count();
        assert_eq!(
            shaper_warnings, 1,
            "exactly one ShaperConflict warning for the single INPUT_SHAPER"
        );
    }

    /// A Klipper source with only `SET_VELOCITY_LIMIT` (no `INPUT_SHAPER`)
    /// collects zero shaper-conflict warnings — the velocity-limit directive
    /// still splits segments but is not a shaper conflict.
    #[test]
    fn klipper_velocity_limit_only_collects_no_shaper_conflict() {
        let src = "G1 X10\nSET_VELOCITY_LIMIT VELOCITY=200 ACCEL=3000\nG1 X20";
        let result = lower_gcode(src, GcodeImportDialect::Klipper);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            2,
            "SET_VELOCITY_LIMIT splits the run into two segments"
        );
        let shaper_warnings = result
            .warnings
            .iter()
            .filter(|w| matches!(w, GcodeImportWarning::ShaperConflict))
            .count();
        assert_eq!(
            shaper_warnings, 0,
            "SET_VELOCITY_LIMIT must not raise a ShaperConflict"
        );
    }

    /// An unsupported dialect selector skips parsing entirely: zero segments
    /// and exactly one `DialectUnsupported` warning naming the offending
    /// dialect.
    #[test]
    fn unsupported_dialect_yields_no_segments_and_one_warning() {
        let result = lower_gcode(
            "G1 X10\nG1 X20",
            GcodeImportDialect::Unsupported("FooDialect".to_string()),
        );

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert!(
            result.segments.is_empty(),
            "an unsupported dialect parses nothing"
        );
        assert_eq!(result.warnings.len(), 1, "exactly one warning");
        assert!(
            matches!(
                &result.warnings[0],
                GcodeImportWarning::DialectUnsupported(name) if name == "FooDialect"
            ),
            "the warning names the offending dialect, got {:?}",
            result.warnings
        );
    }

    /// A `G2` arc move is chord-flattened: it contributes a single endpoint
    /// waypoint (the `I`/`J` center offsets are discarded, so no intermediate
    /// arc points appear), the move's in-line feedrate propagates, and exactly
    /// one `ArcFlattened` warning is raised. The arc is motion (not a splitter),
    /// so the preceding `G1` and the arc share one segment.
    #[test]
    fn arc_move_is_chord_flattened_to_endpoint_with_warning() {
        let src = "G1 X0 Y0 F600\nG2 X10 Y0 I5 J0 F1200";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            1,
            "the arc is motion, not a splitter: G1 + G2 form one segment"
        );

        let wps = &result.segments[0].waypoints;
        assert_eq!(
            wps.len(),
            2,
            "chord-flattening yields one endpoint waypoint per move (no intermediate arc points)"
        );
        assert_eq!((wps[0].x, wps[0].y), (0.0, 0.0), "G1 start move");
        // The arc collapses to its endpoint; the I5/J0 center offsets and the
        // CW rotation sense are discarded.
        assert_eq!(
            (wps[1].x, wps[1].y),
            (10.0, 0.0),
            "G2 endpoint chord (I/J center offsets discarded)"
        );
        assert_eq!(
            wps[1].feedrate,
            Some(1200.0),
            "the arc's in-line F1200 propagates to its waypoint"
        );

        let arc_warnings = result
            .warnings
            .iter()
            .filter(|w| matches!(w, GcodeImportWarning::ArcFlattened))
            .count();
        assert_eq!(
            arc_warnings, 1,
            "exactly one ArcFlattened warning for the single G2 arc"
        );
    }

    /// Two consecutive non-motion commands between moves never emit an empty
    /// middle segment: the `if !open_segment.is_empty()` guard means the second
    /// splitter (whose segment was already flushed) produces nothing. The run
    /// lowers to exactly TWO segments, one per surrounding move.
    #[test]
    fn back_to_back_splitters_emit_no_empty_middle_segment() {
        let src = "G1 X10\nM104 S200\nM109 S200\nG1 X20";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            2,
            "back-to-back M-codes must not produce an empty middle segment"
        );
        assert_eq!(result.segments[0].waypoints.len(), 1, "first move only");
        assert_eq!(result.segments[0].waypoints[0].x, 10.0, "G1 X10");
        assert_eq!(result.segments[1].waypoints.len(), 1, "second move only");
        assert_eq!(result.segments[1].waypoints[0].x, 20.0, "G1 X20");
    }

    /// A source ending with an M-code flushes exactly the preceding waypoints
    /// and produces no empty trailing segment: the splitter closes the open
    /// segment, and end-of-input then finds an already-empty segment (nothing
    /// to flush). One segment holding both leading moves results.
    #[test]
    fn trailing_splitter_flushes_without_empty_trailing_segment() {
        let src = "G1 X10\nG1 X20\nM104 S200";
        let result = lower_gcode(src, GcodeImportDialect::Marlin);

        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        assert_eq!(
            result.segments.len(),
            1,
            "the trailing M-code must not create an empty trailing segment"
        );
        let wps = &result.segments[0].waypoints;
        assert_eq!(wps.len(), 2, "both pre-M104 moves flush together");
        assert_eq!(wps[0].x, 10.0, "G1 X10");
        assert_eq!(wps[1].x, 20.0, "G1 X20");
    }

    // ── Extrusion mode: M82/M83 select how E words resolve to absolute E ──

    /// Lower a Marlin source and return each segment's waypoint `e` values
    /// (native mm), asserting a clean parse.
    fn waypoint_e_per_segment(src: &str) -> Vec<Vec<f64>> {
        let result = lower_gcode(src, GcodeImportDialect::Marlin);
        assert!(result.parse_error.is_none(), "{:?}", result.parse_error);
        result
            .segments
            .iter()
            .map(|segment| segment.waypoints.iter().map(|wp| wp.e).collect())
            .collect()
    }

    /// Under `M83` each E word is a per-move delta; the published waypoint `e`
    /// is the accumulated absolute extruder position. A move with no E word
    /// adds nothing. `M83` precedes every move, so its split emits no segment.
    #[test]
    fn m83_relative_e_words_accumulate_into_absolute_waypoint_e() {
        let e = waypoint_e_per_segment("M83\nG1 X10 E1\nG1 X20 E2\nG1 X30\nG1 X40 E0.5");
        assert_eq!(e, vec![vec![1.0, 3.0, 3.0, 3.5]]);
    }

    /// `M82` switches back to absolute E words, taken verbatim. Both mode
    /// codes still split the motion run.
    #[test]
    fn m82_restores_absolute_e_after_m83() {
        let e = waypoint_e_per_segment("M83\nG1 X10 E1\nG1 X20 E2\nM82\nG1 X30 E10\nG1 X40 E12");
        assert_eq!(e, vec![vec![1.0, 3.0], vec![10.0, 12.0]]);
    }

    /// `G92 E` rebases the absolute extruder position in either mode; later
    /// relative E words accumulate from the rebased value.
    #[test]
    fn g92_e_rebases_the_relative_e_accumulator() {
        let e = waypoint_e_per_segment("M83\nG1 X10 E2\nG92 E5\nG1 X20 E1");
        assert_eq!(e, vec![vec![2.0, 6.0]]);
    }

    /// A `G2`/`G3` arc resolves its E word through the same path as a linear
    /// move, so relative E accumulates across a mixed linear/arc run.
    #[test]
    fn m83_arc_e_word_accumulates_like_a_linear_move() {
        let e = waypoint_e_per_segment("M83\nG1 X0 Y0 E1\nG2 X10 Y0 I5 J0 E2");
        assert_eq!(e, vec![vec![1.0, 3.0]]);
    }

    /// Without `M82`/`M83` the extruder is in absolute mode (the Marlin and
    /// Klipper power-on default): E words are taken verbatim.
    #[test]
    fn absolute_e_is_the_default_without_m82_or_m83() {
        let e = waypoint_e_per_segment("G1 X10 E1\nG1 X20 E2");
        assert_eq!(e, vec![vec![1.0, 2.0]]);
    }

    // ── Unit-regime contract: the DSL-visible payload is SI and dimensioned ──

    /// Build a `MarlinDialect` dialect value as the eval path receives it: a
    /// `Value::StructureInstance` whose `type_name` is `"MarlinDialect"` (only
    /// that name is read by the dispatcher — no StructureRegistry is involved).
    /// Same construction as the eval-boundary test in `trajectory/mod.rs`.
    fn marlin_dialect_value() -> Value {
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(0),
            type_name: "MarlinDialect".to_string(),
            version: 0,
            fields: PersistentMap::default(),
        }))
    }

    /// Drive `eval_gcode_import` and dig out the fields of every waypoint of
    /// the single lowered segment: `List -> GcodeMotionSegment instance ->
    /// "waypoints" List -> GcodeWaypoint instances`. Panics with a pointed
    /// message at every level.
    fn waypoint_records(src: &str) -> Vec<PersistentMap<String, Value>> {
        let result = eval_gcode_import(&[Value::String(src.to_string()), marlin_dialect_value()]);
        let Value::List(segments) = result else {
            panic!("expected a Value::List of segments, got {result:?}")
        };
        assert_eq!(
            segments.len(),
            1,
            "expected exactly one segment: {segments:?}"
        );
        let Value::StructureInstance(segment) = &segments[0] else {
            panic!(
                "expected a GcodeMotionSegment instance, got {:?}",
                segments[0]
            )
        };
        assert_eq!(segment.type_name, SEGMENT_TYPE_NAME);
        let Some(Value::List(waypoints)) = segment.fields.get("waypoints") else {
            panic!("segment should carry a \"waypoints\" list, got {segment:?}")
        };
        waypoints
            .iter()
            .map(|w| match w {
                Value::StructureInstance(wp) if wp.type_name == WAYPOINT_TYPE_NAME => {
                    wp.fields.clone()
                }
                other => panic!("expected a GcodeWaypoint instance, got {other:?}"),
            })
            .collect()
    }

    /// [`waypoint_records`] narrowed to a fixture that must lower to exactly
    /// one waypoint.
    fn sole_waypoint_record(src: &str) -> PersistentMap<String, Value> {
        let mut wps = waypoint_records(src);
        assert_eq!(wps.len(), 1, "expected exactly one waypoint: {wps:?}");
        wps.remove(0)
    }

    /// Read one field out of a waypoint record, panicking if it is absent.
    fn field(wp: &PersistentMap<String, Value>, key: &str) -> Value {
        wp.get(key)
            .unwrap_or_else(|| panic!("waypoint should carry a {key:?} field: {wp:?}"))
            .clone()
    }

    /// The `feedrate` a waypoint carries into the DSL is an SI `Velocity`
    /// (m/s), converted from the g-code's native mm-per-minute.
    ///
    /// # F1800 is the discriminating fixture — do not "simplify" it
    ///
    /// This test pins the DIVISOR form, not merely the magnitude. Measured:
    ///
    /// - `1800.0 / 60_000.0`         == 0.03                 (`0x1.eb851eb851eb8p-6`)
    /// - `1800.0 * (1.0 / 60_000.0)` == 0.030000000000000002 (`0x1.eb851eb851eb9p-6`)
    ///
    /// One ULP apart, so the exact `assert_eq!` below FAILS if the conversion
    /// is ever refactored into a multiply-by-reciprocal. F1200, F600 and F3000
    /// give BIT-IDENTICAL results under both forms and would make this test
    /// vacuous — F1800 (= 30 mm/s, a realistic print speed) is the point.
    /// Never weaken the comparison to a tolerance either: a tolerance is
    /// precisely what cannot discriminate a one-ULP difference.
    #[test]
    fn waypoint_feedrate_is_si_velocity() {
        let wp = sole_waypoint_record("G1 X10 Y0 F1800");

        let Value::Option(Some(got)) = field(&wp, "feedrate") else {
            panic!("waypoint.feedrate should be Some(<velocity>) under F1800: {wp:?}")
        };
        match *got {
            Value::Scalar {
                si_value,
                dimension,
            } => {
                assert_eq!(
                    si_value, 0.03,
                    "F1800 mm/min is exactly 0.03 m/s under the divisor form \
                     (1800.0 / 60_000.0); got {si_value} — a multiply by the \
                     rounded reciprocal yields 0.030000000000000002 instead"
                );
                assert_eq!(
                    dimension,
                    DimensionVector::VELOCITY,
                    "feedrate should carry the VELOCITY dimension, got {dimension:?}"
                );
            }
            other => panic!(
                "waypoint.feedrate should be a dimensioned Value::Scalar, got {other:?} — \
                 an undimensioned Real leaves the unit regime unstated"
            ),
        }

        // The positions ride along in the same record and stay SI Lengths.
        assert_eq!(
            field(&wp, "x"),
            Value::length(0.01),
            "X10 mm is 0.01 m: {wp:?}"
        );
    }

    /// EVERY position axis crosses the mm→m boundary, and EVERY waypoint does
    /// — not just `x`, and not just the first record.
    ///
    /// Both neighbouring pins are blind to most of that. The shipped e2e
    /// fixture is `"G1 X10 Y10"`, so `z` and `e` are only ever asserted at
    /// `0.0` — a scale-invariant value, which any factor (or none at all)
    /// reproduces. Deleting `* MM_TO_M` from the `z` or `e` insert, or
    /// applying a wrong factor there, would leave every other test in the
    /// module green; `e` is the axis a slicer-emitted program exercises
    /// hardest. `sole_waypoint_record` additionally asserts a single waypoint, so
    /// nothing else reaches a second record's conversion.
    ///
    /// Fixture design: the four axes land on four DISTINCT magnitudes
    /// (0.01 / 0.02 / 0.0003 / 0.005 m) and the tail move's `x` on a fifth
    /// (0.04 m), so a crossed-wire axis swap cannot pass this by coincidence.
    /// The second move carries only `X`, making it a modal continuation — `y`,
    /// `z`, `e` and the feed ride through from the first record, which is
    /// exactly the tail conversion being pinned. All five values are bit-exact
    /// under `* 1.0e-3` (measured: 10, 20, 0.3, 5 and 40 mm all give the same
    /// bits as the divisor form), so `assert_eq!` needs no tolerance.
    #[test]
    fn every_axis_and_every_waypoint_is_an_si_length() {
        let wps = waypoint_records("G1 X10 Y20 Z0.3 E5 F1800\nG1 X40");
        assert_eq!(wps.len(), 2, "two linear moves lower to two waypoints: {wps:?}");

        // Waypoint 0 — every axis named explicitly in the move.
        assert_eq!(field(&wps[0], "x"), Value::length(0.01), "X10 mm is 0.01 m");
        assert_eq!(field(&wps[0], "y"), Value::length(0.02), "Y20 mm is 0.02 m");
        assert_eq!(
            field(&wps[0], "z"),
            Value::length(0.0003),
            "Z0.3 mm is 0.0003 m — the layer-height axis, asserted only at 0.0 elsewhere"
        );
        assert_eq!(
            field(&wps[0], "e"),
            Value::length(0.005),
            "E5 mm is 0.005 m — the extrusion axis, asserted only at 0.0 elsewhere"
        );

        // Waypoint 1 — the modal continuation. Its own `x` converts, and the
        // ridden-through axes stay converted rather than reverting to mm.
        assert_eq!(field(&wps[1], "x"), Value::length(0.04), "X40 mm is 0.04 m");
        assert_eq!(field(&wps[1], "y"), Value::length(0.02), "modal Y20 mm stays 0.02 m");
        assert_eq!(field(&wps[1], "z"), Value::length(0.0003), "modal Z0.3 mm stays 0.0003 m");
        assert_eq!(field(&wps[1], "e"), Value::length(0.005), "modal E5 mm stays 0.005 m");

        // `Value::length` carries DimensionVector::LENGTH, so the assertions
        // above pin the dimension too — but state it once explicitly, because
        // that is the half an undimensioned `Real` regression would drop.
        for (i, wp) in wps.iter().enumerate() {
            for key in ["x", "y", "z", "e"] {
                match field(wp, key) {
                    Value::Scalar { dimension, .. } => assert_eq!(
                        dimension,
                        DimensionVector::LENGTH,
                        "waypoint[{i}].{key} should carry the LENGTH dimension"
                    ),
                    other => panic!(
                        "waypoint[{i}].{key} should be a dimensioned Value::Scalar, got {other:?}"
                    ),
                }
            }
        }

        // The modal feed converts on both records too (F1800 -> 0.03 m/s).
        for (i, wp) in wps.iter().enumerate() {
            assert_eq!(
                field(wp, "feedrate"),
                Value::Option(Some(Box::new(Value::Scalar {
                    si_value: 0.03,
                    dimension: DimensionVector::VELOCITY,
                }))),
                "waypoint[{i}] should carry the modal F1800 as Some(0.03 m/s)"
            );
        }
    }

    /// With no `F` word in effect the declared `feedrate : Option<Velocity>`
    /// field is `none` — always present, never absent, and never a `0.0`
    /// velocity sentinel that would default the missing feed to a real (and
    /// wrong) speed.
    #[test]
    fn waypoint_without_feed_has_none_feedrate() {
        let wp = sole_waypoint_record("G1 X10 Y0");
        assert_eq!(
            field(&wp, "feedrate"),
            Value::Option(None),
            "no feed is in effect, so feedrate must be none (not a 0.0 sentinel)"
        );
    }
}
