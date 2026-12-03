//! Flexure PRB-constructor diagnostic classifier.
//!
//! `flexure_diagnose(name, args, result)` is the flexure analogue of
//! `stackup::diagnose` / `fea::diagnose`: a pure post-call classifier invoked
//! from reify-expr's `FunctionCall` arm (task 3871). Unlike the stackup/fea
//! helpers — which return a single `Diagnostic` only on a `Value::Undef` result
//! — `flexure_diagnose` runs on BOTH the success and the `Undef` path and
//! returns a `Vec<Diagnostic>`, because one PRB ctor call can surface several
//! signals at once (PRD `docs/prds/v0_3/compliant-joints.md` §1 / §5.3):
//!   • `W_FlexureYielding`            (Warning) — cached `at_yield == true`
//!   • `W_FlexurePrbOutOfRange`       (Warning) — declared range exceeds ±5°
//!   • `DimensionedArgRejected`       (Error)   — a wrong-dimension input on Undef
//!   • `E_FlexureGeometryInvalid`     (Error)   — degenerate geometry on Undef
//!   • `W_FlexureFatigueCheckMissing` (Info)    — standing advisory, every call
//!
//! The once-per-session dedup of the Info fatigue advisory is the emission
//! layer's responsibility (reify-expr, step-10), not this classifier's.

use std::collections::BTreeMap;

use reify_core::{Diagnostic, DiagnosticCode, DimensionVector};
use reify_ir::{PersistentMap, Value};

use super::common::{InputFault, PRB_ANGLE_LIMIT_RAD};
use super::input_fault;

/// PRB rotational small-deflection bound in degrees — the human-facing spelling
/// of [`PRB_ANGLE_LIMIT_RAD`] cited by the `W_FlexurePrbOutOfRange` advisory.
const PRB_ANGLE_LIMIT_DEG: f64 = 5.0;

/// Classify the diagnostics a PRB flexure constructor call should surface
/// (PRD `docs/prds/v0_3/compliant-joints.md` §1 / §5.3).
///
/// Dispatches on the builtin `name`: the `__flexure_compliance_get` accessor
/// intrinsic is handled by a dedicated arm (surfacing `W_FlexureNonJointArg`
/// for a non-joint argument); any other non-flexure name short-circuits to an
/// empty `Vec` (so unrelated calls never carry a flexure advisory). For a
/// recognised PRB ctor it then reads `result`:
/// - a constructed joint `Value::Map` surfaces `W_FlexureYielding` (cached
///   `at_yield`) and `W_FlexurePrbOutOfRange` (declared angular range past ±5°);
/// - a `Value::Undef` is re-classified by the ctor's own parse fn
///   ([`input_fault`]): a refused wrong-dimension argument or material field
///   surfaces one `DimensionedArgRejected` Error naming it, degenerate geometry
///   surfaces `E_FlexureGeometryInvalid`, and every other refusal stays silent.
///
/// Every recognised PRB ctor call also appends the standing
/// `W_FlexureFatigueCheckMissing` Info advisory; its once-per-eval-session
/// dedup is the reify-expr emission layer's responsibility (step-10), not this
/// classifier's.
pub fn flexure_diagnose(name: &str, args: &[Value], result: &Value) -> Vec<Diagnostic> {
    // Disposition 5 (task 4547), RETAINED as defense-in-depth by task #5476
    // (PRD docs/prds/v0_6/placeholder-type-eradication-ratchet.md §3.6): the
    // `__flexure_compliance_get` accessor intrinsic backs the DSL
    // `flexure_compliance(joint: FlexureJoint)` accessor. The declared arg type is
    // now the nominal `FlexureJoint` marker, so a bare `Length` (the old
    // `joint: Length` placeholder's hole) is rejected at COMPILE time with
    // `DiagnosticCode::NoMatchingOverload`. But `FlexureJoint` is necessarily
    // spellable, so a fabricated `FlexureJoint()` still reaches the intrinsic
    // carrying no `__flexure_compliance` record, and the intrinsic still returns a
    // sentinel-zero record for it (see `mod.rs::flexure_compliance_get`). Surface
    // that residual case here at eval time: warn when args[0] is NOT a joint
    // `Value::Map` carrying the cached `__flexure_compliance` record; a real joint
    // arg emits nothing. This dedicated arm sits BEFORE the `is_flexure_ctor`
    // short-circuit below — the accessor is not a ctor, and adding it to
    // `is_flexure_ctor` would wrongly route it through the ctor success/Undef
    // diagnostic logic. (Full static enforcement rides the future typed-joint
    // work; this runtime warning is the "at minimum" surface.)
    if name == "__flexure_compliance_get" {
        let is_real_joint = matches!(
            args.first(),
            Some(Value::Map(joint)) if compliance_fields(joint).is_some()
        );
        if is_real_joint {
            return Vec::new();
        }
        return vec![
            Diagnostic::warning(
                "W_FLEXURE_NON_JOINT_ARG: flexure_compliance() was called on a value that is \
                 not a flexure joint; the accessor returns a sentinel-zero compliance record \
                 (zero stiffness, no yield datum), silently masking the misuse — pass a joint \
                 produced by a prb_* flexure constructor",
            )
            .with_code(DiagnosticCode::FlexureNonJointArg),
        ];
    }

    if !is_flexure_ctor(name) {
        return Vec::new();
    }

    let mut diags = Vec::new();

    match result {
        // Success path: a constructed joint Map. Read the cached compliance
        // record + the joint range to surface the §5.3 operating-stress warnings.
        Value::Map(joint) => {
            if let Some(fields) = compliance_fields(joint) {
                // W_FlexureYielding — the cached stress-check tripped: peak
                // surface stress at the (declared|auto) range endpoint ≥ yield.
                if rec_bool(fields, "at_yield") == Some(true)
                    && let Some(d) = yielding_diagnostic(fields, joint)
                {
                    diags.push(d);
                }
            }
            // W_FlexurePrbOutOfRange — the user declared an angular operating
            // range beyond the ±5° pseudo-rigid-body small-deflection bound. The
            // auto cap is always ≤ 5°, so an endpoint past 5° can only come from a
            // declared range.
            //
            // DELIBERATE SCOPING (angular families only): this fires solely for
            // ANGLE-dimensioned ranges — `angular_range_endpoint` returns `None`
            // for the LENGTH-dimensioned ranges of the displacement families
            // (fixed-guided / prismatic / parallelogram). The ±5° rotational bound
            // is the only small-deflection limit the PRD
            // (docs/prds/v0_3/compliant-joints.md §5) attaches a number to, so a
            // displacement joint driven past its small-deflection fraction is
            // intentionally NOT surfaced here — its PRB-model degradation is
            // instead caught by the populated yielding stress-check above. If a
            // future PRD revision wants displacement over-range warned too, add a
            // LENGTH-range analogue beside this (with its own fractional bound);
            // the angular/displacement asymmetry is a conscious decision, not an
            // oversight.
            if let Some(endpoint) = angular_range_endpoint(joint)
                && endpoint > PRB_ANGLE_LIMIT_RAD + 1e-9
            {
                diags.push(prb_out_of_range_diagnostic(endpoint));
            }
        }
        // Undef path: the ctor's own verdict names why it refused. The other
        // rejections (bad material / axis / arity) stay silent.
        Value::Undef => match input_fault(name, args) {
            Some(InputFault::Rejected(rejection)) => diags.push(rejection.to_error(name)),
            Some(InputFault::Degenerate(violation)) => diags.push(
                Diagnostic::error(format!(
                    "E_FLEXURE_GEOMETRY_INVALID: {}",
                    violation.describe()
                ))
                .with_code(DiagnosticCode::FlexureGeometryInvalid),
            ),
            Some(InputFault::Invalid) | None => {}
        },
        _ => {}
    }

    // W_FlexureFatigueCheckMissing — a standing Info advisory accompanying every
    // PRB flexure construction (PRD §1): the PRB model carries no fatigue-life
    // check. Deduplicated to once-per-eval-session at the reify-expr emission
    // layer (step-10), not here.
    diags.push(
        Diagnostic::info(
            "W_FLEXURE_FATIGUE_CHECK_MISSING: this pseudo-rigid-body flexure has no \
             fatigue-life check; validate cyclic flexures against the material endurance \
             limit (S–N) for the intended duty cycle",
        )
        .with_code(DiagnosticCode::FlexureFatigueCheckMissing),
    );

    diags
}

/// The 13 PRB flexure constructor names (beam / notch / hinge / prismatic /
/// compound) — runtime-side single source of truth, consulted by
/// [`is_flexure_ctor`].
///
/// Deliberately a SLICE rather than the `matches!` arm it replaced. A `matches!`
/// arm can only be probed one name at a time, so the fixture test over it could
/// assert "every expected name is accepted" but never "no UNEXPECTED name is
/// accepted" — leaving the paired-fixture anti-drift guard one-directional. With
/// the names in a slice, `is_flexure_ctor_matches_independent_fixture` can and
/// does assert set-EQUALITY in both directions, which is what makes the
/// "duplication is safe because both sides are fixture-guarded" claim in
/// `reify-compiler/src/flexure_signatures.rs`'s module doc actually true.
///
/// Compiler-side twin: `flexure_signatures.rs::FLEXURE_CTOR_FN_NAMES`. Adding a
/// ctor here without adding it there makes the compiler type the new ctor via
/// the first-arg fallback (`Scalar[LENGTH]`), which then fails to overload-match
/// `flexure_compliance(joint: FlexureJoint)` — the exact regression the
/// no-extras assertion now catches at test time instead.
const PRB_CTOR_NAMES: &[&str] = &[
    // beam.rs (2)
    "prb_cantilever_beam",
    "prb_fixed_fixed_beam",
    // notch.rs (3)
    "prb_notch_circular",
    "prb_notch_elliptical",
    "prb_notch_right_circular",
    // hinge.rs (3)
    "prb_living_hinge",
    "prb_cross_spring_pivot",
    "prb_let_joint",
    // prismatic.rs (2)
    "prb_prismatic_blade",
    "prb_two_axis_pivot",
    // compound.rs (3)
    "prb_parallelogram_flexure",
    "prb_double_parallelogram_flexure",
    "prb_cartwheel_flexure",
];

/// Is `name` one of the 13 PRB flexure constructors ([`PRB_CTOR_NAMES`])?
///
/// Only these surface the ctor success/Undef flexure diagnostics; plain builtins
/// short-circuit to an empty `Vec`. The `__flexure_compliance_get` accessor
/// intrinsic is NOT a ctor and is intercepted earlier by a dedicated arm in
/// [`flexure_diagnose`] (it surfaces `W_FlexureNonJointArg` for a non-joint
/// arg), so it never reaches this guard.
///
/// Exact-name match, never a `prb_` PREFIX match: `prb_validity_range` shares
/// the prefix but is a `FlexureCompliance` field.
fn is_flexure_ctor(name: &str) -> bool {
    PRB_CTOR_NAMES.contains(&name)
}

/// Build the `W_FlexureYielding` warning from the cached compliance record.
///
/// The material yield and safety factor are recovered from the record alone —
/// no per-family material-arg extraction needed:
///   `yield_margin = (yield − max_stress) / yield`
///   ⇒ `yield = max_stress / (1 − yield_margin)`, `safety_factor = 1 / (1 − yield_margin)`.
/// In the at-yield regime `yield_margin ≤ 0`, so `(1 − yield_margin) ≥ 1 > 0`
/// (no divide-by-zero; the no-yield sentinel margin `1.0` never reaches here
/// because `at_yield` is always `false` without a yield datum).
fn yielding_diagnostic(
    fields: &PersistentMap<String, Value>,
    joint: &BTreeMap<Value, Value>,
) -> Option<Diagnostic> {
    let max_stress = rec_pressure(fields, "max_stress")?;
    let yield_margin = rec_real(fields, "yield_margin")?;
    let denom = 1.0 - yield_margin;
    if denom <= 0.0 || !denom.is_finite() {
        return None;
    }
    let yield_si = max_stress / denom;
    let safety_factor = 1.0 / denom;

    // Suggested narrower range = the auto SAFE PRB-valid bound stored in the
    // record, formatted per the joint's dimensional family.
    // `prb_validity_range` is a `Value::Range` (since task 4576) — prismatic
    // families carry Range<Length> (task 4587), angular families Range<Angle>.
    let suggestion = match joint_kind(joint) {
        Some("prismatic") => match rec_range_upper_si(
            fields,
            "prb_validity_range",
            DimensionVector::LENGTH,
        ) {
            Some(half_m) => format!("±{:.3} mm", half_m * 1e3),
            None => "the PRB-valid operating range".to_string(),
        },
        _ => match rec_range_upper_si(
            fields,
            "prb_validity_range",
            DimensionVector::ANGLE,
        ) {
            Some(half_rad) => format!("±{:.2}°", half_rad.to_degrees()),
            None => "the PRB-valid operating range".to_string(),
        },
    };

    Some(
        Diagnostic::warning(format!(
            "W_FLEXURE_YIELDING: peak surface stress {:.1} MPa exceeds the material yield \
             strength {:.1} MPa (safety factor {:.2}); narrow the declared operating range \
             to {} to keep the flexure below yield",
            max_stress / 1e6,
            yield_si / 1e6,
            safety_factor,
            suggestion,
        ))
        .with_code(DiagnosticCode::FlexureYielding),
    )
}

/// Build the `W_FlexurePrbOutOfRange` warning citing the ±5° bound and the
/// bookmarked nonlinear-FEA escalation path (PRD §5).
fn prb_out_of_range_diagnostic(endpoint_rad: f64) -> Diagnostic {
    Diagnostic::warning(format!(
        "W_FLEXURE_PRB_OUT_OF_RANGE: declared operating range ±{:.2}° exceeds the ±{:.0}° \
         pseudo-rigid-body small-deflection bound; beyond this the linear PRB model loses \
         fidelity — validate the joint with a nonlinear FEA sweep \
         (see docs/prds/v0_3/compliant-joints.md §5)",
        endpoint_rad.to_degrees(),
        PRB_ANGLE_LIMIT_DEG,
    ))
    .with_code(DiagnosticCode::FlexurePrbOutOfRange)
}

/// The half-width SI magnitude of an angular (ANGLE-dimensioned) joint range's
/// upper bound, or `None` for an absent / non-angular / unbounded range (the
/// displacement families carry a LENGTH-dimensioned range, which returns `None`).
fn angular_range_endpoint(joint: &BTreeMap<Value, Value>) -> Option<f64> {
    match joint_field(joint, "range")? {
        Value::Range { upper: Some(up), .. } => match up.as_ref() {
            Value::Scalar {
                si_value,
                dimension,
            } if *dimension == DimensionVector::ANGLE && si_value.is_finite() => {
                Some(si_value.abs())
            }
            _ => None,
        },
        _ => None,
    }
}

/// Look up a string-keyed entry in a joint `Value::Map`.
fn joint_field<'a>(joint: &'a BTreeMap<Value, Value>, key: &str) -> Option<&'a Value> {
    joint.get(&Value::String(key.to_string()))
}

/// Read the joint's `kind` discriminant ("revolute" / "prismatic" / …).
fn joint_kind(joint: &BTreeMap<Value, Value>) -> Option<&str> {
    match joint_field(joint, "kind")? {
        Value::String(s) => Some(s.as_str()),
        _ => None,
    }
}

/// The cached `FlexureCompliance` record's fields, if the joint carries one
/// under the reserved hidden `__flexure_compliance` key.
fn compliance_fields(joint: &BTreeMap<Value, Value>) -> Option<&PersistentMap<String, Value>> {
    match joint_field(joint, "__flexure_compliance")? {
        Value::StructureInstance(d) => Some(&d.fields),
        _ => None,
    }
}

/// Read a `Value::Bool` field from a compliance record.
fn rec_bool(fields: &PersistentMap<String, Value>, key: &str) -> Option<bool> {
    match fields.get(&key.to_string())? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

/// Read a finite bare `Value::Real` field from a compliance record.
fn rec_real(fields: &PersistentMap<String, Value>, key: &str) -> Option<f64> {
    match fields.get(&key.to_string())? {
        Value::Real(r) if r.is_finite() => Some(*r),
        _ => None,
    }
}

/// Read a finite PRESSURE-dimensioned `Value::Scalar` field's `si_value` from a
/// compliance record.
fn rec_pressure(fields: &PersistentMap<String, Value>, key: &str) -> Option<f64> {
    match fields.get(&key.to_string())? {
        Value::Scalar {
            si_value,
            dimension,
        } if *dimension == DimensionVector::PRESSURE && si_value.is_finite() => Some(*si_value),
        _ => None,
    }
}

/// Read the upper-bound SI value from a `Value::Range` field whose upper bound is
/// a `dimension`-dimensioned finite Scalar. Returns `None` for absent, non-range,
/// unbounded, non-finite, or wrong-dimension fields.
fn rec_range_upper_si(
    fields: &PersistentMap<String, Value>,
    key: &str,
    dimension: DimensionVector,
) -> Option<f64> {
    match fields.get(&key.to_string())? {
        Value::Range { upper: Some(up), .. } => match up.as_ref() {
            Value::Scalar { si_value, dimension: dim }
                if *dim == dimension && si_value.is_finite() =>
            {
                Some(*si_value)
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::flexure_diagnose;
    use reify_core::{Diagnostic, DiagnosticCode, Severity};
    use reify_ir::Value;

    /// First diagnostic in `diags` carrying `code` (panics with the observed
    /// code set if none match).
    fn find(diags: &[Diagnostic], code: DiagnosticCode) -> &Diagnostic {
        diags
            .iter()
            .find(|d| d.code == Some(code))
            .unwrap_or_else(|| {
                let codes: Vec<_> = diags.iter().map(|d| d.code).collect();
                panic!("expected a diagnostic with code {code:?}; got codes {codes:?}")
            })
    }

    fn has_code(diags: &[Diagnostic], code: DiagnosticCode) -> bool {
        diags.iter().any(|d| d.code == Some(code))
    }

    fn count_code(diags: &[Diagnostic], code: DiagnosticCode) -> usize {
        diags.iter().filter(|d| d.code == Some(code)).count()
    }

    /// Yielding-cantilever call args: t=0.05 mm, L=2 mm, w=5 mm, steel, neutral
    /// 0°, declared ±10° (σ(10°) ≈ 447 MPa > 310 MPa yield, and 10° > the ±5°
    /// PRB bound), mirroring examples/flexures/yield_warning.ri.
    fn yielding_args() -> Vec<Value> {
        let ten_deg = 10.0_f64 * std::f64::consts::PI / 180.0;
        vec![
            Value::length(0.002),
            Value::length(0.005),
            Value::length(0.00005),
            steel(),
            origin(),
            axis_y(),
            Value::angle(0.0),
            Value::angle(ten_deg),
        ]
    }

    #[test]
    fn flexure_diagnose_prb_out_of_range_cites_the_five_degree_bound() {
        let args = yielding_args();
        let result = crate::eval_builtin("prb_cantilever_beam", &args);
        let diags = flexure_diagnose("prb_cantilever_beam", &args, &result);
        let oor = find(&diags, DiagnosticCode::FlexurePrbOutOfRange);
        assert!(
            oor.message.contains("±5°"),
            "out-of-range message cites the ±5° PRB bound: {}",
            oor.message
        );
    }

    #[test]
    fn flexure_diagnose_yielding_cantilever_emits_yielding_and_prb_out_of_range() {
        let args = yielding_args();
        let result = crate::eval_builtin("prb_cantilever_beam", &args);
        assert!(!result.is_undef(), "yielding cantilever is still a valid joint");
        let diags = flexure_diagnose("prb_cantilever_beam", &args, &result);

        // (a) W_FlexureYielding (Warning). The regression contract is the CODE
        // (asserted via `find`) and the SEVERITY; the exact message prose
        // (surface stress / yield / "safety factor" / "narrow ... range") is
        // user-facing wording free to evolve, so it is intentionally not asserted
        // here — pinning several narrative substrings only invites spurious
        // failures on a harmless rewording.
        let yielding = find(&diags, DiagnosticCode::FlexureYielding);
        assert_eq!(
            yielding.severity,
            Severity::Warning,
            "FlexureYielding is a Warning"
        );

        // (b) W_FlexurePrbOutOfRange (Warning). Beyond code + severity, assert
        // only the single genuinely contractual substring: the bookmarked PRD
        // escalation path the user must follow next. The "nonlinear FEA"
        // narrative wording is deliberately left unasserted (brittle prose); the
        // cited ±5° bound has its own pin,
        // `flexure_diagnose_prb_out_of_range_cites_the_five_degree_bound`.
        let oor = find(&diags, DiagnosticCode::FlexurePrbOutOfRange);
        assert_eq!(
            oor.severity,
            Severity::Warning,
            "FlexurePrbOutOfRange is a Warning"
        );
        assert!(
            oor.message.contains("compliant-joints"),
            "out-of-range message bookmarks the PRD escalation path: {}",
            oor.message
        );

        // (d) W_FlexureFatigueCheckMissing (Info) accompanies any prb_* call —
        // code + severity are the contract.
        let fatigue = find(&diags, DiagnosticCode::FlexureFatigueCheckMissing);
        assert_eq!(
            fatigue.severity,
            Severity::Info,
            "FlexureFatigueCheckMissing is Info (advisory)"
        );
    }

    #[test]
    fn flexure_diagnose_geometry_invalid_only_for_degenerate_geometry() {
        // (c.1) Degenerate geometry: thickness (3 mm) ≥ length (2 mm) ⇒ Undef ⇒
        // E_FlexureGeometryInvalid (Error).
        let degenerate = vec![
            Value::length(0.002), // L = 2 mm
            Value::length(0.005),
            Value::length(0.003), // t = 3 mm ≥ L (degenerate)
            steel(),
            origin(),
            axis_y(),
        ];
        let result = crate::eval_builtin("prb_cantilever_beam", &degenerate);
        assert!(result.is_undef(), "degenerate geometry returns Undef");
        let diags = flexure_diagnose("prb_cantilever_beam", &degenerate, &result);
        let geo = find(&diags, DiagnosticCode::FlexureGeometryInvalid);
        assert_eq!(
            geo.severity,
            Severity::Error,
            "FlexureGeometryInvalid is an Error"
        );
        assert!(
            geo.message.to_lowercase().contains("geometry"),
            "geometry-invalid message describes the degeneracy: {}",
            geo.message
        );

        // (c.2) Non-geometry Undef: VALID geometry (t=0.5 mm < L=20 mm) but a
        // bad material ⇒ Undef. The geometry diagnostic must NOT fire.
        let bad_material = vec![
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            Value::Real(1.0), // not a material StructureInstance
            origin(),
            axis_y(),
        ];
        let result = crate::eval_builtin("prb_cantilever_beam", &bad_material);
        assert!(result.is_undef(), "bad material returns Undef");
        let diags = flexure_diagnose("prb_cantilever_beam", &bad_material, &result);
        assert!(
            !has_code(&diags, DiagnosticCode::FlexureGeometryInvalid),
            "valid geometry + bad material does NOT emit FlexureGeometryInvalid"
        );
    }

    #[test]
    fn flexure_diagnose_names_a_refused_bare_geometry_length() {
        // A bare thickness on otherwise degenerate geometry (t ≥ L): the
        // dimension refusal comes first and is the one Error, named by its
        // argument; the geometry is never read, so no geometry Error joins it.
        let bare_thickness = vec![
            Value::length(0.002),
            Value::length(0.005),
            Value::Real(0.003),
            steel(),
            origin(),
            axis_y(),
        ];
        let result = crate::eval_builtin("prb_cantilever_beam", &bare_thickness);
        assert!(result.is_undef(), "a bare thickness returns Undef");
        let diags = flexure_diagnose("prb_cantilever_beam", &bare_thickness, &result);
        assert_eq!(count_code(&diags, DiagnosticCode::DimensionedArgRejected), 1);
        let rejected = find(&diags, DiagnosticCode::DimensionedArgRejected);
        assert_eq!(rejected.severity, Severity::Error);
        assert!(
            rejected.message.starts_with("prb_cantilever_beam: thickness argument expects"),
            "the Error names the builtin and the refused argument: {}",
            rejected.message
        );
        assert!(!has_code(&diags, DiagnosticCode::FlexureGeometryInvalid));
    }

    #[test]
    fn flexure_diagnose_valid_call_emits_fatigue_info() {
        // Plain safe 6-arg cantilever (no declared range): not yielding, in
        // range (auto ±5° cap), so only the standing fatigue advisory fires.
        let args = vec![
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            steel(),
            origin(),
            axis_y(),
        ];
        let result = crate::eval_builtin("prb_cantilever_beam", &args);
        assert!(!result.is_undef());
        let diags = flexure_diagnose("prb_cantilever_beam", &args, &result);

        // (d) Exactly one Info fatigue advisory per call.
        assert_eq!(
            count_code(&diags, DiagnosticCode::FlexureFatigueCheckMissing),
            1,
            "valid prb_* call emits one fatigue Info"
        );
        // A safe, in-range call emits neither yielding nor out-of-range.
        assert!(
            !has_code(&diags, DiagnosticCode::FlexureYielding),
            "safe geometry does not yield"
        );
        assert!(
            !has_code(&diags, DiagnosticCode::FlexurePrbOutOfRange),
            "auto ±5° range is within the PRB bound"
        );
    }

    #[test]
    fn flexure_diagnose_non_flexure_name_is_empty() {
        // (e) A non-flexure builtin name yields no diagnostics, regardless of
        // the result value.
        assert!(flexure_diagnose("box", &[], &Value::Undef).is_empty());
        assert!(flexure_diagnose("stackup_rss", &[], &Value::Undef).is_empty());

        // Even when handed a real joint Map under a non-flexure name, the
        // classifier short-circuits to empty (it dispatches on the name).
        let joint = crate::eval_builtin(
            "prb_cantilever_beam",
            &[
                Value::length(0.02),
                Value::length(0.005),
                Value::length(0.0005),
                steel(),
                origin(),
                axis_y(),
            ],
        );
        assert!(
            flexure_diagnose("not_a_flexure", &[], &joint).is_empty(),
            "non-flexure name short-circuits to empty even with a joint result"
        );
    }

    #[test]
    fn flexure_diagnose_displacement_family_geometry_invalid() {
        // The displacement-family ctors (fixed-fixed beam, prismatic blade) reject
        // degenerate geometry (thickness ≥ length) with Undef; flexure_diagnose
        // re-classifies that Undef as E_FlexureGeometryInvalid (Error), exactly
        // like the cantilever path (step-7) — confirming their parse fns report
        // the degeneracy too.
        let degenerate = vec![
            Value::length(0.002), // L = 2 mm
            Value::length(0.005),
            Value::length(0.003), // t = 3 mm ≥ L (degenerate)
            steel(),
            origin(),
            axis_y(),
        ];
        for name in ["prb_fixed_fixed_beam", "prb_prismatic_blade"] {
            let result = crate::eval_builtin(name, &degenerate);
            assert!(result.is_undef(), "{name}: degenerate geometry returns Undef");
            let diags = flexure_diagnose(name, &degenerate, &result);
            let geo = find(&diags, DiagnosticCode::FlexureGeometryInvalid);
            assert_eq!(
                geo.severity,
                Severity::Error,
                "{name}: FlexureGeometryInvalid is an Error"
            );
            assert!(
                geo.message.to_lowercase().contains("geometry"),
                "{name}: geometry-invalid message describes the degeneracy: {}",
                geo.message
            );
        }
    }

    #[test]
    fn flexure_diagnose_notch_geometry_invalid() {
        // The notch family rejects degenerate geometry t ≥ 2r (web ≥ notch
        // diameter) with Undef; flexure_diagnose re-classifies that Undef as
        // E_FlexureGeometryInvalid (Error) for all three notch variants —
        // confirming the notch parse fn reports its own layout's degeneracy
        // (radius at index 0, web thickness at index 1), distinct from the
        // slender-beam (thickness at index 2) layout.
        let degenerate = vec![
            Value::length(0.001), // r = 1 mm (2r = 2 mm)
            Value::length(0.002), // t = 2 mm ≥ 2r (degenerate web)
            Value::length(0.005),
            steel(),
            origin(),
            axis_y(),
        ];
        for name in [
            "prb_notch_circular",
            "prb_notch_elliptical",
            "prb_notch_right_circular",
        ] {
            let result = crate::eval_builtin(name, &degenerate);
            assert!(result.is_undef(), "{name}: degenerate t≥2r returns Undef");
            let diags = flexure_diagnose(name, &degenerate, &result);
            let geo = find(&diags, DiagnosticCode::FlexureGeometryInvalid);
            assert_eq!(
                geo.severity,
                Severity::Error,
                "{name}: FlexureGeometryInvalid is an Error"
            );
            assert!(
                geo.message.to_lowercase().contains("geometry"),
                "{name}: geometry-invalid message describes the degeneracy: {}",
                geo.message
            );
            assert!(
                geo.message.to_lowercase().contains("notch"),
                "{name}: notch geometry message cites the notch degeneracy: {}",
                geo.message
            );
        }
    }

    /// `prb_validity_range` is a `Value::Range` (since task 4576), so the
    /// yielding-suggestion reader must extract the half-width from the Range's
    /// upper bound, not from a bare `Value::Real`.  The format is family-gated:
    /// angular joints get `±X°`, prismatic joints get `±X mm`.
    #[test]
    fn yielding_diagnostic_formats_range_per_family() {
        // (a) Revolute (cantilever): W_FlexureYielding suggestion cites degrees.
        // yielding_args() declares ±10° which exceeds delta_yield for that geometry.
        let cantilever_args = yielding_args();
        let result = crate::eval_builtin("prb_cantilever_beam", &cantilever_args);
        assert!(!result.is_undef(), "yielding cantilever is a valid joint");
        let diags = flexure_diagnose("prb_cantilever_beam", &cantilever_args, &result);
        let msg = &find(&diags, DiagnosticCode::FlexureYielding).message;
        assert!(msg.contains('°'), "revolute suggestion cites degrees: {msg}");
        assert!(!msg.contains(" mm"), "revolute suggestion does not cite mm: {msg}");

        // (b) Prismatic (blade): W_FlexureYielding suggestion cites mm.
        // L=20mm, w=5mm, t=0.5mm, steel → delta_yield ≈ 0.807mm (cantilever formula).
        // 8-arg form: neutral=0, declared endpoint=2mm > delta_yield → at_yield=true.
        let prismatic_args = vec![
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            steel(),
            origin(),
            axis_y(),
            Value::length(0.0),   // neutral offset
            Value::length(0.002), // declared endpoint = 2 mm > delta_yield
        ];
        let result = crate::eval_builtin("prb_prismatic_blade", &prismatic_args);
        assert!(!result.is_undef(), "yielding prismatic is a valid joint");
        let diags = flexure_diagnose("prb_prismatic_blade", &prismatic_args, &result);
        let msg = &find(&diags, DiagnosticCode::FlexureYielding).message;
        assert!(msg.contains(" mm"), "prismatic suggestion cites mm: {msg}");
        assert!(!msg.contains('°'), "prismatic suggestion does not cite degrees: {msg}");
    }

    /// Disposition 5 (task 4547), RETAINED by task #5476 (PRD §3.6): the
    /// `flexure_compliance(joint: FlexureJoint)` accessor (body
    /// `__flexure_compliance_get(joint)`) still returns a sentinel-zero record for
    /// an arg that is not a joint `Value::Map` carrying `__flexure_compliance` —
    /// reachable now only via a fabricated `FlexureJoint()`, since a bare `Length`
    /// is rejected at compile time. `flexure_diagnose` surfaces that at eval time
    /// via a dedicated `__flexure_compliance_get` arm (placed BEFORE the
    /// `is_flexure_ctor` short-circuit), emitting `W_FlexureNonJointArg`
    /// (Warning) when `args[0]` is not a joint Map carrying the compliance record.
    #[test]
    fn flexure_diagnose_compliance_get_non_joint_arg_warns() {
        // A bare LENGTH (5 mm) is NOT a joint Map carrying __flexure_compliance:
        // the accessor returns a sentinel-zero record for it, masking the misuse.
        let non_joint = Value::length(0.005);
        let result =
            crate::eval_builtin("__flexure_compliance_get", std::slice::from_ref(&non_joint));
        let diags = flexure_diagnose("__flexure_compliance_get", &[non_joint], &result);
        let d = find(&diags, DiagnosticCode::FlexureNonJointArg);
        assert_eq!(
            d.severity,
            Severity::Warning,
            "FlexureNonJointArg is a Warning"
        );
    }

    /// Companion: a real joint Map (carrying the cached `__flexure_compliance`
    /// StructureInstance produced by a PRB ctor) is the legitimate accessor arg,
    /// so NO `FlexureNonJointArg` fires.
    #[test]
    fn flexure_diagnose_compliance_get_real_joint_arg_is_clean() {
        let joint = crate::eval_builtin(
            "prb_cantilever_beam",
            &[
                Value::length(0.02),
                Value::length(0.005),
                Value::length(0.0005),
                steel(),
                origin(),
                axis_y(),
            ],
        );
        assert!(
            matches!(joint, Value::Map(_)),
            "prb ctor yields a joint Map carrying __flexure_compliance"
        );
        let result = crate::eval_builtin("__flexure_compliance_get", std::slice::from_ref(&joint));
        let diags = flexure_diagnose("__flexure_compliance_get", &[joint], &result);
        assert!(
            !has_code(&diags, DiagnosticCode::FlexureNonJointArg),
            "a real joint arg does not trigger FlexureNonJointArg"
        );
    }

    // ── PRB ctor name family — runtime half of the cross-crate drift guard ───
    //
    // Task #5476 (placeholder-ratchet α) added a COMPILER-side twin of this
    // list: `crates/reify-compiler/src/flexure_signatures.rs::FLEXURE_CTOR_FN_NAMES`,
    // which types every one of these ctors as `StructureRef("FlexureJoint")`.
    //
    // The two lists are deliberately duplicated rather than shared: `reify-compiler`
    // depends only on reify-core + reify-ir, NOT on reify-stdlib, so a shared
    // constant would need either a cross-crate dependency in the wrong direction
    // or a widening of reify-compiler's public API. The house precedent for this
    // is `JOINT_TYPED_FN_NAMES`, which restates the runtime joint names the same
    // way.
    //
    // The safety property that makes duplication acceptable is that BOTH sides
    // carry an INDEPENDENT fixture test asserting SET-EQUALITY against it —
    // this one and `flexure_ctor_fn_names_match_independent_fixture` over
    // there. Each test checks both directions (every fixture name present AND
    // no entry beyond the fixture), so neither list can gain, lose, or rename a
    // ctor without failing its own test. A one-directional "all fixture names
    // are accepted" check would NOT be sufficient: it lets a list GROW
    // silently, and a compiler-side list that is missing a runtime ctor is
    // precisely how a legitimate `flexure_compliance(prb_new_ctor(...))` starts
    // failing with `no matching overload`.

    /// Independent fixture — the 13 PRB flexure constructor names, hard-coded
    /// rather than derived from `is_flexure_ctor`, so a drift in that function
    /// is caught against this list.
    ///
    /// Compiler-side twin:
    /// `crates/reify-compiler/src/flexure_signatures.rs::FLEXURE_CTOR_FN_NAMES`.
    /// Keep the two in lockstep; each is guarded by its own fixture test.
    const EXPECTED_PRB_CTOR_NAMES: [&str; 13] = [
        // beam.rs (2)
        "prb_cantilever_beam",
        "prb_fixed_fixed_beam",
        // notch.rs (3)
        "prb_notch_circular",
        "prb_notch_elliptical",
        "prb_notch_right_circular",
        // hinge.rs (3)
        "prb_living_hinge",
        "prb_cross_spring_pivot",
        "prb_let_joint",
        // prismatic.rs (2)
        "prb_prismatic_blade",
        "prb_two_axis_pivot",
        // compound.rs (3)
        "prb_parallelogram_flexure",
        "prb_double_parallelogram_flexure",
        "prb_cartwheel_flexure",
    ];

    /// `is_flexure_ctor` accepts exactly the 13 names in the fixture — no
    /// fewer AND no more — and rejects the two near-misses that must never be
    /// treated as ctors.
    ///
    /// SET-EQUALITY, both directions. The "no extras" half is the load-bearing
    /// one for the cross-crate lockstep claim: without it, a future task could
    /// add (say) `prb_torsion_bar` to `PRB_CTOR_NAMES` and the runtime dispatch,
    /// leave `FLEXURE_CTOR_FN_NAMES` at 13, and pass BOTH crates' suites
    /// unchanged — while the compiler silently typed `prb_torsion_bar(...)` via
    /// the first-arg fallback as `Scalar[LENGTH]`, so the wholly legitimate
    /// `flexure_compliance(prb_torsion_bar(...))` failed with
    /// `no matching overload`. (That direction was only assertable once
    /// `is_flexure_ctor` was backed by a slice instead of a `matches!` arm; a
    /// `matches!` arm is not enumerable.)
    ///
    /// - **`prb_validity_range`** shares the `prb_` prefix but is a
    ///   `FlexureCompliance` FIELD emitted by all five family modules — not a
    ///   ctor.
    /// - **`__flexure_compliance_get`** is the accessor intrinsic, intercepted
    ///   by a dedicated arm in `flexure_diagnose` placed BEFORE this
    ///   short-circuit, per the doc comment on `is_flexure_ctor`.
    #[test]
    fn is_flexure_ctor_matches_independent_fixture() {
        // (a) Every expected name is accepted.
        for name in EXPECTED_PRB_CTOR_NAMES {
            assert!(
                super::is_flexure_ctor(name),
                "is_flexure_ctor({name:?}) must be true — it is one of the 13 PRB \
                 ctors; if this fails the compiler-side twin \
                 (reify-compiler/src/flexure_signatures.rs::FLEXURE_CTOR_FN_NAMES) \
                 has drifted out of lockstep with this list"
            );
        }
        // (b) …and NOTHING beyond them is (mirrors the compiler-side no-extras
        // loop in flexure_ctor_fn_names_match_independent_fixture).
        assert_eq!(
            super::PRB_CTOR_NAMES.len(),
            EXPECTED_PRB_CTOR_NAMES.len(),
            "PRB_CTOR_NAMES must hold exactly {} names, got {:?}",
            EXPECTED_PRB_CTOR_NAMES.len(),
            super::PRB_CTOR_NAMES
        );
        for name in super::PRB_CTOR_NAMES {
            assert!(
                EXPECTED_PRB_CTOR_NAMES.contains(name),
                "PRB_CTOR_NAMES has unexpected entry {name:?} not in the independent \
                 fixture. A ctor added here MUST also be added to the compiler-side \
                 twin (reify-compiler/src/flexure_signatures.rs::FLEXURE_CTOR_FN_NAMES) \
                 and to both fixtures — otherwise the compiler types it via the \
                 first-arg fallback and flexure_compliance() rejects it with \
                 `no matching overload`"
            );
        }
        assert!(
            !super::is_flexure_ctor("prb_validity_range"),
            "must reject 'prb_validity_range' — a FlexureCompliance FIELD, not a \
             ctor; matching it would mean this guard is matching the `prb_` PREFIX \
             rather than exact names"
        );
        assert!(
            !super::is_flexure_ctor("__flexure_compliance_get"),
            "must reject '__flexure_compliance_get' — the accessor intrinsic is \
             intercepted by its own earlier arm in flexure_diagnose and must never \
             reach this ctor guard"
        );
    }

    /// One known-valid call per PRB ctor with `axis` at its axis slot, as
    /// `(name, args, axis_index, stores_axis)`. The geometry and material
    /// mirror each family module's own valid fixture; the rows follow
    /// [`EXPECTED_PRB_CTOR_NAMES`] order. `prb_two_axis_pivot` validates its
    /// axis but builds an axis-isotropic spherical joint with no `"axis"` key.
    fn prb_ctor_calls_with_axis(axis: &Value) -> Vec<(&'static str, Vec<Value>, usize, bool)> {
        let blade = vec![
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            steel(),
            origin(),
            axis.clone(),
        ];
        let notch = vec![
            Value::length(1e-3),
            Value::length(2e-4),
            Value::length(5e-3),
            steel(),
            origin(),
            axis.clone(),
        ];
        let let_joint = vec![
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            Value::Int(2),
            steel(),
            origin(),
            axis.clone(),
        ];
        let compound = vec![
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            Value::length(0.010),
            steel(),
            axis.clone(),
            origin(),
        ];
        let cartwheel = vec![
            Value::Int(4),
            Value::length(0.02),
            Value::length(0.005),
            Value::length(0.0005),
            steel(),
            origin(),
            axis.clone(),
        ];
        vec![
            ("prb_cantilever_beam", blade.clone(), 5, true),
            ("prb_fixed_fixed_beam", blade.clone(), 5, true),
            ("prb_notch_circular", notch.clone(), 5, true),
            ("prb_notch_elliptical", notch.clone(), 5, true),
            ("prb_notch_right_circular", notch, 5, true),
            ("prb_living_hinge", blade.clone(), 5, true),
            ("prb_cross_spring_pivot", blade.clone(), 5, true),
            ("prb_let_joint", let_joint, 6, true),
            ("prb_prismatic_blade", blade.clone(), 5, true),
            ("prb_two_axis_pivot", blade, 5, false),
            ("prb_parallelogram_flexure", compound.clone(), 5, true),
            ("prb_double_parallelogram_flexure", compound, 5, true),
            ("prb_cartwheel_flexure", cartwheel, 6, true),
        ]
    }

    /// Every PRB ctor takes its axis as a Direction and builds a joint Map,
    /// storing the Direction unchanged as `"axis"` when the joint has one; the
    /// same components spelled as a dimensionless `Value::Vector` evaluate to
    /// `Undef`.
    #[test]
    fn every_prb_ctor_takes_its_axis_as_a_direction() {
        let direction = reify_test_support::direction_val(0.0, 1.0, 0.0);
        let vector = Value::Vector(vec![Value::Real(0.0), Value::Real(1.0), Value::Real(0.0)]);
        let calls = prb_ctor_calls_with_axis(&direction);
        let names: Vec<&str> = calls.iter().map(|(name, ..)| *name).collect();
        assert_eq!(names, EXPECTED_PRB_CTOR_NAMES, "one row per PRB ctor");

        for (name, args, axis_index, stores_axis) in &calls {
            assert_eq!(args[*axis_index], direction, "{name}: axis slot");
            let joint = crate::eval_builtin(name, args);
            assert!(
                matches!(joint, Value::Map(_)),
                "{name}: a Direction axis must build a joint Map, got {joint:?}"
            );
            let expected_axis = stores_axis.then_some(&direction);
            assert_eq!(
                map_get(&joint, "axis"),
                expected_axis,
                "{name}: stored axis"
            );

            let mut with_vector = args.clone();
            with_vector[*axis_index] = vector.clone();
            assert!(
                crate::eval_builtin(name, &with_vector).is_undef(),
                "{name}: a Vector axis must evaluate to Undef"
            );
        }
    }
}
