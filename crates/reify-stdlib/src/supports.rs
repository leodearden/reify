//! FEA support (boundary-condition) constructors for the stdlib.
//!
//! Provides the `DisplacementSupport` and `RollerSupport` builtins.  Each
//! returns a `Value::Map` with a `kind` discriminator field, matching the
//! loads/joints constructor pattern.  `FixedSupport` and `PinnedSupport` are
//! `structure def`s in `crates/reify-compiler/stdlib/fea_multi_case.ri`, not
//! builtins.
//!
//! Selector-target validation is delegated to
//! [`crate::helpers::validate_selector_target`].
//!
//! ## BC framework (v0.4 shell-aware contract — PRD T15)
//!
//! The following contracts apply at solver time (task T8 — shell BC
//! application).
//!
//! * **`FixedSupport` on a shell entity** — the solver (T8) automatically
//!   clamps all 6 DOFs: 3 translational + 3 rotational.  This is the
//!   shell-specific extension relative to tet behaviour.
//!
//! * **`PinnedSupport` on a shell entity** — explicit-pin opt-out from the
//!   rotational auto-clamp.  Constrains translational DOFs only (3-DOF pin),
//!   leaving rotational DOFs free.  Use `PinnedSupport` when the physical BC
//!   is a pin joint rather than a rigid wall attachment.
//!
//! * **`FixedSupport` on a tet entity** — unchanged semantics (3 translational
//!   DOFs constrained; tet elements carry no rotational DOFs).
//!
//! * **`PinnedSupport` on a tet entity** — semantically equivalent to
//!   `FixedSupport` on a tet (both constrain the same 3 translational DOFs).
//!   The solver (T8) is responsible for emitting a diagnostic warning when
//!   `PinnedSupport` is applied to a tet target, because the distinction is
//!   meaningful only for shell elements.
//!
//! Selector-target type-compatibility (shell-vs-tet detection) is a
//! solver-side concern at the time of writing.  See
//! `docs/prds/v0_4/structural-analysis-shells.md` § "BC framework" for the
//! full design rationale.

use reify_core::DimensionVector;
use reify_ir::{Value, decode_direction};

use crate::helpers::{make_kind_map, validate_dimensioned_vec3, validate_selector_target};

/// Evaluate a supports stdlib function by name.
///
/// Returns `Some(Value)` for known function names (including
/// `Some(Value::Undef)` on validation failure), or `None` for unknown names.
pub(crate) fn eval_supports(name: &str, args: &[Value]) -> Option<Value> {
    Some(match name {
        // task 3540 (SIR-α wave-1, step-20): `FixedSupport` retired. The
        // `structure def FixedSupport : Support { ... }` in
        // `crates/reify-compiler/stdlib/fea_multi_case.ri` takes over via the
        // `CompiledExprKind::StructureInstanceCtor` lowering; source-level
        // `FixedSupport(...)` evals to a `Value::StructureInstance`. Returning
        // `None` here makes `eval_builtin("FixedSupport", ...)` fall through
        // to `Value::Undef` (the unknown-name contract). The `target` field
        // shape is preserved by the structure-def per Q-SIR-4.
        // task 3546 (SIR-β-sup wave-2, step-4): `PinnedSupport` retired.
        // The `structure def PinnedSupport : Support { ... }` in
        // `crates/reify-compiler/stdlib/fea_multi_case.ri` takes over via the
        // `CompiledExprKind::StructureInstanceCtor` lowering; source-level
        // `PinnedSupport(...)` evals to a `Value::StructureInstance`. Returning
        // `None` here makes `eval_builtin("PinnedSupport", ...)` fall through
        // to `Value::Undef` (the unknown-name contract). The `target` field
        // shape is preserved by the structure-def per Q-SIR-4
        // (PRD §8 Phase 2, `docs/prds/v0_3/structure-instance-runtime.md`).
        "DisplacementSupport" => {
            if args.len() != 2 {
                return Some(Value::Undef);
            }
            if validate_selector_target(&args[0]).is_none() {
                return Some(Value::Undef);
            }
            if validate_dimensioned_vec3(&args[1], DimensionVector::LENGTH).is_none() {
                return Some(Value::Undef);
            }
            make_kind_map(
                "displacement_support",
                vec![
                    ("displacement", args[1].clone()),
                    ("target", args[0].clone()),
                ],
            )
        }
        "RollerSupport" => {
            if args.len() != 2 {
                return Some(Value::Undef);
            }
            if validate_selector_target(&args[0]).is_none() {
                return Some(Value::Undef);
            }
            if decode_direction(&args[1]).is_err() {
                return Some(Value::Undef);
            }
            make_kind_map(
                "roller_support",
                vec![("normal", args[1].clone()), ("target", args[0].clone())],
            )
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crate::eval_builtin;
    use crate::test_macros::make_scalar_vec3;
    use reify_core::DimensionVector;
    use reify_ir::Value;
    use reify_test_support::direction_val;
    use std::collections::BTreeMap;

    /// Build a simple opaque selector stub (Map with kind="point_stub").
    fn point_selector_stub() -> Value {
        Value::Map({
            let mut m = BTreeMap::new();
            m.insert(
                Value::String("kind".to_string()),
                Value::String("point_stub".to_string()),
            );
            m
        })
    }

    // ── FixedSupport constructor: RETIRED (SIR-α wave-1, task 3540 step-20) ──
    //
    // The `FixedSupport` name-dispatched builtin was retired in favour of the
    // `structure def FixedSupport : Support { ... }` declaration in
    // `crates/reify-compiler/stdlib/fea_multi_case.ri`. Source-level
    // `FixedSupport(...)` calls now lower to
    // `CompiledExprKind::StructureInstanceCtor` and eval to a
    // `Value::StructureInstance`.
    //
    // The Rust API contract — `eval_builtin("FixedSupport", ...)` returns
    // `Value::Undef` — is pinned by
    // `fixed_support_eval_builtin_returns_undef_post_retirement` above. The
    // former happy-path + per-argument validation tests are intentionally
    // removed: with the arm gone, every input collapses to `Undef`, so those
    // assertions no longer exercise distinct behaviour. The shell-aware 6-DOF
    // clamp contract documented in this module's header now applies to the
    // structure-def evaluation path (solver task T8).

    // ── PinnedSupport constructor: RETIRED (SIR-β-sup wave-2, task 3546 step-4) ──
    //
    // The `PinnedSupport` name-dispatched builtin was retired in favour of the
    // `structure def PinnedSupport : Support { ... }` declaration in
    // `crates/reify-compiler/stdlib/fea_multi_case.ri`. Source-level
    // `PinnedSupport(...)` calls now lower to
    // `CompiledExprKind::StructureInstanceCtor` and eval to a
    // `Value::StructureInstance`.
    //
    // The Rust API contract — `eval_builtin("PinnedSupport", ...)` returns
    // `Value::Undef` — is pinned by
    // `pinned_support_eval_builtin_returns_undef_post_retirement` above. The
    // former happy-path + per-argument validation tests are intentionally
    // removed: with the arm gone, every input collapses to `Undef`, so those
    // assertions no longer exercise distinct behaviour. The shell-aware 3-DOF
    // translational-only constraint documented in this module's header now
    // applies to the structure-def evaluation path (solver task T8).

    // ── DisplacementSupport constructor: happy path ───────────────────────────

    #[test]
    fn displacement_support_returns_map_with_correct_fields() {
        let target = point_selector_stub();
        let displacement = make_scalar_vec3([0.001, 0.0, 0.0], DimensionVector::LENGTH);

        let result = eval_builtin(
            "DisplacementSupport",
            &[target.clone(), displacement.clone()],
        );

        let map = match result {
            Value::Map(m) => m,
            other => panic!("expected Value::Map, got {:?}", other),
        };

        assert_eq!(
            map.get(&Value::String("kind".to_string())),
            Some(&Value::String("displacement_support".to_string())),
            "kind field should be 'displacement_support'"
        );
        assert_eq!(
            map.get(&Value::String("target".to_string())),
            Some(&target),
            "target field should round-trip the input"
        );
        assert_eq!(
            map.get(&Value::String("displacement".to_string())),
            Some(&displacement),
            "displacement field should round-trip the input"
        );
    }

    // ── DisplacementSupport constructor: failure modes ────────────────────────

    #[test]
    fn displacement_support_zero_args_returns_undef() {
        assert!(eval_builtin("DisplacementSupport", &[]).is_undef());
    }

    #[test]
    fn displacement_support_one_arg_returns_undef() {
        assert!(eval_builtin("DisplacementSupport", &[point_selector_stub()]).is_undef());
    }

    #[test]
    fn displacement_support_three_args_returns_undef() {
        let disp = make_scalar_vec3([0.001, 0.0, 0.0], DimensionVector::LENGTH);
        assert!(
            eval_builtin(
                "DisplacementSupport",
                &[point_selector_stub(), disp.clone(), disp]
            )
            .is_undef()
        );
    }

    #[test]
    fn displacement_support_invalid_target_returns_undef() {
        let disp = make_scalar_vec3([0.001, 0.0, 0.0], DimensionVector::LENGTH);
        assert!(eval_builtin("DisplacementSupport", &[Value::Real(1.0), disp]).is_undef());
    }

    #[test]
    fn displacement_support_dimensionless_displacement_returns_undef() {
        // A raw dimensionless vector (Value::Real components) — not LENGTH-dimensioned.
        let dimensionless =
            Value::Vector(vec![Value::Real(0.001), Value::Real(0.0), Value::Real(0.0)]);
        assert!(
            eval_builtin(
                "DisplacementSupport",
                &[point_selector_stub(), dimensionless]
            )
            .is_undef()
        );
    }

    #[test]
    fn displacement_support_force_dimensioned_displacement_returns_undef() {
        let force_vec = make_scalar_vec3([1.0, 0.0, 0.0], DimensionVector::FORCE);
        assert!(
            eval_builtin("DisplacementSupport", &[point_selector_stub(), force_vec]).is_undef()
        );
    }

    #[test]
    fn displacement_support_two_component_displacement_returns_undef() {
        // Only 2 LENGTH-dimensioned scalar components — wrong arity.
        let two_comp = Value::Vector(vec![
            Value::Scalar {
                si_value: 0.001,
                dimension: DimensionVector::LENGTH,
            },
            Value::Scalar {
                si_value: 0.0,
                dimension: DimensionVector::LENGTH,
            },
        ]);
        assert!(eval_builtin("DisplacementSupport", &[point_selector_stub(), two_comp]).is_undef());
    }

    #[test]
    fn displacement_support_nan_displacement_returns_undef() {
        let nan_disp = make_scalar_vec3([f64::NAN, 0.0, 0.0], DimensionVector::LENGTH);
        assert!(eval_builtin("DisplacementSupport", &[point_selector_stub(), nan_disp]).is_undef());
    }

    #[test]
    fn displacement_support_inf_displacement_returns_undef() {
        let inf_disp = make_scalar_vec3([f64::INFINITY, 0.0, 0.0], DimensionVector::LENGTH);
        assert!(eval_builtin("DisplacementSupport", &[point_selector_stub(), inf_disp]).is_undef());
    }

    #[test]
    fn displacement_support_non_vector_displacement_returns_undef() {
        assert!(
            eval_builtin(
                "DisplacementSupport",
                &[point_selector_stub(), Value::Real(0.001)]
            )
            .is_undef()
        );
    }

    // ── RollerSupport constructor: happy path ─────────────────────────────────

    #[test]
    fn roller_support_returns_map_with_correct_fields() {
        let target = point_selector_stub();
        let normal = direction_val(0.0, 0.0, 1.0);

        let result = eval_builtin("RollerSupport", &[target.clone(), normal.clone()]);

        let map = match result {
            Value::Map(m) => m,
            other => panic!("expected Value::Map, got {:?}", other),
        };

        assert_eq!(
            map.get(&Value::String("kind".to_string())),
            Some(&Value::String("roller_support".to_string())),
            "kind field should be 'roller_support'"
        );
        assert_eq!(
            map.get(&Value::String("target".to_string())),
            Some(&target),
            "target field should round-trip the input"
        );
        assert_eq!(
            map.get(&Value::String("normal".to_string())),
            Some(&normal),
            "normal field should store the Direction unchanged"
        );
    }

    #[test]
    fn roller_support_rejects_a_vector_normal() {
        // The same components as the happy-path Direction, spelled as a
        // dimensionless Vector: a Vector is not a direction.
        let normal = Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(1.0)]);
        assert!(eval_builtin("RollerSupport", &[point_selector_stub(), normal]).is_undef());
    }

    // ── RollerSupport constructor: failure modes ──────────────────────────────

    #[test]
    fn roller_support_zero_args_returns_undef() {
        assert!(eval_builtin("RollerSupport", &[]).is_undef());
    }

    #[test]
    fn roller_support_one_arg_returns_undef() {
        assert!(eval_builtin("RollerSupport", &[point_selector_stub()]).is_undef());
    }

    #[test]
    fn roller_support_three_args_returns_undef() {
        let normal = direction_val(0.0, 0.0, 1.0);
        assert!(
            eval_builtin(
                "RollerSupport",
                &[point_selector_stub(), normal.clone(), normal]
            )
            .is_undef()
        );
    }

    #[test]
    fn roller_support_invalid_target_returns_undef() {
        let normal = direction_val(0.0, 0.0, 1.0);
        assert!(eval_builtin("RollerSupport", &[Value::Real(1.0), normal]).is_undef());
    }

    #[test]
    fn roller_support_zero_magnitude_normal_returns_undef() {
        let zero_normal = Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(0.0)]);
        assert!(eval_builtin("RollerSupport", &[point_selector_stub(), zero_normal]).is_undef());
    }

    #[test]
    fn roller_support_nan_normal_returns_undef() {
        let nan_normal = Value::Vector(vec![
            Value::Real(f64::NAN),
            Value::Real(0.0),
            Value::Real(1.0),
        ]);
        assert!(eval_builtin("RollerSupport", &[point_selector_stub(), nan_normal]).is_undef());
    }

    #[test]
    fn roller_support_inf_normal_returns_undef() {
        let inf_normal = Value::Vector(vec![
            Value::Real(f64::INFINITY),
            Value::Real(0.0),
            Value::Real(1.0),
        ]);
        assert!(eval_builtin("RollerSupport", &[point_selector_stub(), inf_normal]).is_undef());
    }

    #[test]
    fn roller_support_length_dimensioned_normal_returns_undef() {
        // LENGTH-dimensioned rather than dimensionless — should reject.
        let length_normal = make_scalar_vec3([0.0, 0.0, 1.0], DimensionVector::LENGTH);
        assert!(eval_builtin("RollerSupport", &[point_selector_stub(), length_normal]).is_undef());
    }

    #[test]
    fn roller_support_two_component_normal_returns_undef() {
        let two_comp = Value::Vector(vec![Value::Real(0.0), Value::Real(1.0)]);
        assert!(eval_builtin("RollerSupport", &[point_selector_stub(), two_comp]).is_undef());
    }

    #[test]
    fn roller_support_non_vector_normal_returns_undef() {
        assert!(
            eval_builtin("RollerSupport", &[point_selector_stub(), Value::Real(1.0)]).is_undef()
        );
    }

    // ── task 3540 step-19 (RED): post-retirement contract ────────────────────
    //
    // After step-20 (SIR-α stdlib swap), `FixedSupport` is no longer a
    // name-dispatched builtin — its role is taken by the
    // `structure def FixedSupport : Support { ... }` declaration in
    // `crates/reify-compiler/stdlib/fea_multi_case.ri`. Source-level
    // `FixedSupport(...)` calls then lower to
    // `CompiledExprKind::StructureInstanceCtor` (precedence path from step-16)
    // and eval into a `Value::StructureInstance`. The
    // `eval_builtin("FixedSupport", ...)` Rust API path (used by tests below)
    // returns `Value::Undef` because the dispatch arm in `eval_supports` is
    // removed.

    #[test]
    fn fixed_support_eval_builtin_returns_undef_post_retirement() {
        let selector = point_selector_stub();
        assert!(
            eval_builtin("FixedSupport", &[selector]).is_undef(),
            "after step-20 retirement, eval_builtin('FixedSupport', ...) must \
             return Undef; the structure-instance ctor path replaces the \
             builtin entirely (PRD §6, Q-SIR-4 — FixedSupport → structure def)"
        );
    }

    // ── task 3546 step-3 (RED): PinnedSupport post-retirement contract ────────
    //
    // After step-4 (SIR-β-sup retirement), `PinnedSupport` is no longer a
    // name-dispatched builtin — its role is taken by the
    // `structure def PinnedSupport : Support { ... }` declaration in
    // `crates/reify-compiler/stdlib/fea_multi_case.ri`. Source-level
    // `PinnedSupport(...)` calls then lower to
    // `CompiledExprKind::StructureInstanceCtor` and eval into a
    // `Value::StructureInstance`. The `eval_builtin("PinnedSupport", ...)`
    // Rust API path returns `Value::Undef` because the dispatch arm in
    // `eval_supports` is removed.

    #[test]
    fn pinned_support_eval_builtin_returns_undef_post_retirement() {
        let selector = point_selector_stub();
        assert!(
            eval_builtin("PinnedSupport", &[selector]).is_undef(),
            "after step-4 SIR-β-sup retirement (task 3546), \
             eval_builtin('PinnedSupport', ...) must return Undef; the \
             structure-def ctor path replaces the builtin entirely \
             (PRD §8 Phase 2, Q-SIR-4 — PinnedSupport → structure def)"
        );
    }
}
