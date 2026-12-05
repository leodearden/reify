//! The public eval seam of the builtin-signature registry (task #6001 α,
//! `docs/prds/v0_6/builtin-signature-registry.md` §7.3(3), invariant I-REG-2).
//!
//! This file drives only public API: `reify_stdlib::eval_builtin` and the
//! `reify_builtins` row table. It pins four things:
//!
//! - **Row-derived `lookup` arity agreement** (section (a)): every
//!   `BindingKind::EvalBuiltin` row resolves at exactly its declared arity.
//! - **Every `EvalBuiltin` row is probed** (section (a)), matched by name at a
//!   declared arity, so the probe table cannot silently go stale.
//! - **Hand-written expected values** (section (b)): each probe's
//!   `eval_builtin(name, args)` reproduces what the pre-registry string path
//!   returned, so hoisting the registry to the front of the 26-arm dispatch
//!   chain changes which layer resolves the name but nothing a `.ri` author
//!   can observe.
//! - **Undef at a non-declared arity** (section (c)).
//!
//! The id path (`registry_dispatch::dispatch`) and the name path
//! (`registry_dispatch::try_dispatch`) are private to the crate. They are
//! tested in `registry_dispatch`'s own `#[cfg(test)]` module in
//! `src/registry_dispatch.rs`: that `eval_builtin` returns the registry's
//! answer for every `EvalBuiltin` row on that row's representative arguments,
//! that the registry claims exactly its rows' declared arities, and that it
//! declines every name it does not own.
//!
//! # The boundary, recorded for the next author
//!
//! No test here can distinguish "the registry answered" from "a deleted
//! legacy matcher would have answered identically". `eval_parse` and
//! `eval_analysis` no longer exist, and their absence is a BUILD-time fact —
//! an integration test cannot observe a call it cannot make. So this file does
//! not claim dispatch is keyed on the registry *rather than* on the old string
//! matchers; it claims the properties above, which is the honest ceiling for a
//! test that links against the current tree. The exhaustiveness half of
//! I-REG-2 is likewise not a test here: see the "Negative-test proof recipe"
//! on `reify-stdlib`'s `registry_dispatch` module, where a drifting row fails
//! the BUILD with E0004.
//!
//! # Why the expected values are spelled out rather than captured
//!
//! A test that compares one dispatch path against another and nothing else is
//! vacuous once both route through the same code. So each probe carries a
//! HAND-WRITTEN expected `Value` reproducing what the pre-registry string path
//! returned. `registry_dispatch`'s in-crate tests pin that `eval_builtin`
//! returns the registry's answer on each row's representative arguments,
//! which they restate from the well-formed probes here. For those probes,
//! then, these expectations are the registry's values too. The two
//! malformed-input probes (`"bogus"`) have no in-crate counterpart and are
//! pinned through `eval_builtin` alone. Where the
//! arithmetic is exactly representable in `f64` the expectation is spelled as
//! that arithmetic (`parse_length("12mm")` → `12.0 * 0.001`; von Mises of the
//! shared uniaxial window → `√(σ²)` = exactly σ; `safety_factor` →
//! `YIELD_PA / σ`, the kernel's own single division of yield by that exact von
//! Mises). Where it is
//! NOT — `max_shear` and `principal_stresses` both run the iterative
//! `compute_eigenvalues_3x3` — the expectation is built from the crate's own
//! PUBLIC kernel (`reify_stdlib::compute_max_shear_3x3` /
//! `compute_eigenvalues_3x3`), which is honest about what this test pins:
//! α does not touch a kernel body, only the key dispatch is routed on, so the
//! assertion that earns its keep is "dispatch reaches THE SAME kernel and
//! wraps its result identically". No tolerance is used anywhere — every
//! comparison is `Value`'s bit-exact `PartialEq`.

use reify_builtins::{BindingKind, BuiltinId, lookup, rows_bound_by};
use reify_core::DimensionVector;
use reify_ir::{PersistentMap, StructureInstanceData, Value};
use reify_stdlib::{compute_eigenvalues_3x3, compute_max_shear_3x3, eval_builtin};
use reify_test_support::values::{
    UNIAXIAL_STRESS_PA, UNIAXIAL_STRESS_ROWS, uniaxial_stress_tensor,
};

/// Row-major 3×3 window of [`uniaxial_stress_tensor`], as the kernels see it.
const UNIAXIAL_WINDOW: &[f64] = UNIAXIAL_STRESS_ROWS.as_flattened();

/// Yield strength the `safety_factor` probe divides by von Mises.
const YIELD_PA: f64 = 250e6;

fn pressure(si_value: f64) -> Value {
    Value::Scalar {
        si_value,
        dimension: DimensionVector::PRESSURE,
    }
}

fn string(s: &str) -> Value {
    Value::String(s.to_string())
}

/// One (name, args, expected) probe, called through the public `eval_builtin`.
struct Probe {
    name: &'static str,
    args: Vec<Value>,
    expected: Value,
    /// Short label naming the disposition under test, for assertion messages.
    what: &'static str,
}

/// Every seed probe: both `parse_*` dispositions, all five analysis kernels.
fn probes() -> Vec<Probe> {
    let stress = uniaxial_stress_tensor();

    // `unit_symbol_to_si("mm")` is the exact literal 0.001, and
    // `parse_length_value` computes `num * factor` — so `12.0 * 0.001`
    // reproduces the kernel's f64 bit-for-bit.
    let twelve_mm = Value::Scalar {
        si_value: 12.0 * 0.001,
        dimension: DimensionVector::LENGTH,
    };

    let eigs =
        compute_eigenvalues_3x3(UNIAXIAL_WINDOW).expect("uniaxial 3×3 window has real eigenvalues");

    // I1 = trace = σ; I2 = I3 = 0 for a rank-1 diagonal tensor.
    let dim = DimensionVector::PRESSURE;
    let dim2 = dim.mul(&dim);
    let dim3 = dim2.mul(&dim);
    let invariant_fields: PersistentMap<String, Value> = [
        (
            "i1".to_string(),
            Value::Scalar {
                si_value: UNIAXIAL_STRESS_PA,
                dimension: dim,
            },
        ),
        (
            "i2".to_string(),
            Value::Scalar {
                si_value: 0.0,
                dimension: dim2,
            },
        ),
        (
            "i3".to_string(),
            Value::Scalar {
                si_value: 0.0,
                dimension: dim3,
            },
        ),
    ]
    .into_iter()
    .collect();

    vec![
        Probe {
            name: "parse_length",
            args: vec![string("12mm")],
            expected: Value::Option(Some(Box::new(twelve_mm.clone()))),
            what: "parse_length recognises a length",
        },
        Probe {
            name: "parse_length",
            args: vec![string("bogus")],
            expected: Value::Option(None),
            what: "parse_length declines malformed input",
        },
        Probe {
            name: "parse_length_r",
            args: vec![string("12mm")],
            expected: Value::Enum {
                type_name: "Result".to_string(),
                variant: "Ok".to_string(),
                payload: vec![("value".to_string(), twelve_mm)],
            },
            what: "parse_length_r Ok disposition",
        },
        Probe {
            name: "parse_length_r",
            args: vec![string("bogus")],
            expected: Value::Enum {
                type_name: "Result".to_string(),
                variant: "Err".to_string(),
                payload: vec![(
                    "error".to_string(),
                    string("could not parse 'bogus' as a length"),
                )],
            },
            what: "parse_length_r Err disposition",
        },
        Probe {
            name: "von_mises",
            args: vec![stress.clone()],
            // √(0.5·((σ−0)² + 0 + (0−σ)²)) = √(σ²) = σ, exactly.
            expected: pressure(UNIAXIAL_STRESS_PA),
            what: "von_mises of a uniaxial window",
        },
        Probe {
            name: "max_shear",
            args: vec![stress.clone()],
            expected: pressure(compute_max_shear_3x3(UNIAXIAL_WINDOW)),
            what: "max_shear of a uniaxial window",
        },
        Probe {
            name: "principal_stresses",
            args: vec![stress.clone()],
            expected: Value::List(eigs.iter().map(|&e| pressure(e)).collect()),
            what: "principal_stresses of a uniaxial window",
        },
        Probe {
            name: "safety_factor",
            args: vec![stress.clone(), pressure(YIELD_PA)],
            // The kernel returns a bare `Value::Real` of yield / von_mises,
            // and von_mises is exactly σ (see the von_mises probe).
            expected: Value::Real(YIELD_PA / UNIAXIAL_STRESS_PA),
            what: "safety_factor of a uniaxial window",
        },
        Probe {
            name: "stress_invariants",
            args: vec![stress],
            expected: Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
                "StressInvariants",
                invariant_fields,
            ))),
            what: "stress_invariants of a uniaxial window",
        },
    ]
}

// ── (a) row-derived entry-point agreement ───────────────────────────────────

#[test]
fn every_eval_row_resolves_exactly_at_its_declared_arity() {
    for row in rows_bound_by(BindingKind::EvalBuiltin) {
        for argc in 0..=3usize {
            let resolved = lookup(row.name, argc).and_then(BuiltinId::as_eval_builtin);
            if row.arity.matches(argc) {
                assert!(
                    resolved.is_some(),
                    "row '{}' declares {:?} but lookup(name, {argc}) did not \
                     resolve to an EvalBuiltinId",
                    row.name,
                    row.arity
                );
            } else {
                assert!(
                    resolved.is_none(),
                    "row '{}' declares {:?} yet lookup(name, {argc}) resolved \
                     to {resolved:?} — a non-declared arity must not resolve",
                    row.name,
                    row.arity
                );
            }
        }
    }
}

#[test]
fn every_eval_row_is_reachable_from_a_probe() {
    // Guards the probe table against silently going stale: a seed row with no
    // probe would let a dispatch regression through unobserved.
    let probes = probes();
    for row in rows_bound_by(BindingKind::EvalBuiltin) {
        assert!(
            probes
                .iter()
                .any(|p| p.name == row.name && row.arity.matches(p.args.len())),
            "seed row '{}' ({:?}) has no probe at a declared arity in this test",
            row.name,
            row.arity
        );
    }
}

// ── (b) the legacy values through the public path: the hoist is inert ──────

#[test]
fn eval_builtin_reproduces_the_legacy_string_path_values() {
    for probe in probes() {
        assert_eq!(
            eval_builtin(probe.name, &probe.args),
            probe.expected,
            "eval_builtin('{}') changed the value of {}",
            probe.name,
            probe.what
        );
    }
}

// ── (c) arity: a non-declared arity still yields Undef ──────────────────────

#[test]
fn eval_builtin_yields_undef_at_a_non_declared_arity() {
    // Routing arity through `lookup` instead of through `helpers::unary` /
    // `binary`'s argc guard moves WHICH layer declines, not WHAT is observed:
    // an unresolved name falls through to `eval_builtin`'s terminal
    // `Value::Undef`, exactly what the old `None` fall-through produced. This
    // also pins that no OTHER member of the 26-arm chain claims a seed name —
    // if one did, it would answer here with something other than `Undef`.
    let filler = Value::Real(1.0);
    for row in rows_bound_by(BindingKind::EvalBuiltin) {
        for argc in 0..=3usize {
            if row.arity.matches(argc) {
                continue;
            }
            let args = vec![filler.clone(); argc];
            let result = eval_builtin(row.name, &args);
            assert!(
                result.is_undef(),
                "eval_builtin('{}') with {argc} arg(s) must be Undef (the row \
                 declares {:?}), got {result:?}",
                row.name,
                row.arity
            );
        }
    }
}
