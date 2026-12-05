//! The eval-side binding of the builtin-signature registry (task #6001 α,
//! `docs/prds/v0_6/builtin-signature-registry.md` §7.3(3)).
//!
//! `reify-stdlib` owns [`BindingKind::EvalBuiltin`], and PRD decision 4 puts
//! exhaustiveness enforcement in the kind's OWNING crate. [`dispatch`]'s
//! missing `_` arm is that enforcement: invariant I-REG-2 — every `BuiltinId`
//! is bound exactly once in its kind's dispatcher — held by the compiler
//! rather than by a test. Adding a row to the `EvalBuiltin` group mints a
//! variant in `EvalBuiltinId` and stops this crate compiling until the arm
//! exists:
//!
//! ```text
//! error[E0004]: non-exhaustive patterns: `EvalBuiltinId::ProbeEighthRow` not covered
//! ```
//!
//! The converse direction needs no guard at all: an arm with no row has no
//! variant to name, so it cannot be written. Both halves die the moment a
//! `_ => …` arm appears here, or `EvalBuiltinId` becomes `#[non_exhaustive]`.
//!
//! That verbatim error IS PRD §8 boundary #6's negative test — observed by
//! adding an eighth row and reverting, at step-16 and again after main merged
//! in, never guessed. Nothing mutating is committed, because the whole point
//! is that the violation fails the BUILD rather than a test run.
//!
//! [`BindingKind::EvalBuiltin`]: reify_builtins::BindingKind::EvalBuiltin

use reify_builtins::{BuiltinId, EvalBuiltinId};
use reify_ir::Value;

use crate::{analysis, parse};

/// Evaluate the builtin a [`EvalBuiltinId`] names.
///
/// Exhaustive over the sub-enum — see the module docs for why there is no
/// `_` arm. Every arm calls the family kernel unchanged; this function
/// routes, it does not compute.
pub(crate) fn dispatch(id: EvalBuiltinId, args: &[Value]) -> Value {
    match id {
        EvalBuiltinId::ParseLength => parse::parse_length(args),
        EvalBuiltinId::ParseLengthR => parse::parse_length_r(args),
        EvalBuiltinId::VonMises => analysis::von_mises(args),
        EvalBuiltinId::MaxShear => analysis::max_shear(args),
        EvalBuiltinId::PrincipalStresses => analysis::principal_stresses(args),
        EvalBuiltinId::SafetyFactor => analysis::safety_factor(args),
        EvalBuiltinId::StressInvariants => analysis::stress_invariants(args),
    }
}

/// Resolve a builtin name to its registry row and evaluate it, or decline.
///
/// `None` is the same "this sub-dispatcher declines" signal every other
/// `eval_*` family member returns, so `eval_builtin`'s chain falls through
/// exactly as before.
///
/// Resolution is [`reify_builtins::lookup`] (argc-keyed), NOT
/// [`reify_builtins::name_group`] (argc-independent) as the compiler seam
/// uses: a same-name arity overload must reach a DIFFERENT kernel here, which
/// is exactly what `lookup` expresses and `name_group` cannot.
pub(crate) fn try_dispatch(name: &str, args: &[Value]) -> Option<Value> {
    let id = reify_builtins::lookup(name, args.len())?;
    Some(dispatch(BuiltinId::as_eval_builtin(id)?, args))
}

/// The id path ([`dispatch`]) and the name path ([`try_dispatch`]) of the
/// eval binding, tested against each other and against the public
/// [`crate::eval_builtin`].
///
/// The hand-written expected values live once, in
/// `tests/registry_dispatch_seed_parity.rs`, which drives the public
/// `eval_builtin`. The first three tests here tie both private paths to that
/// public answer on each row's representative arguments ([`probe_args`],
/// restated from that file's well-formed probes), so the expectations are not
/// restated here.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval_builtin;
    use reify_builtins::{BindingKind, BuiltinRow, rows, rows_bound_by};
    use reify_core::DimensionVector;
    use reify_test_support::values::uniaxial_stress_tensor;

    /// Arguments each kernel accepts. No `_` arm, for the same reason
    /// [`dispatch`] has none: a new row stops this compiling until it is
    /// probed.
    fn probe_args(id: EvalBuiltinId) -> Vec<Value> {
        match id {
            EvalBuiltinId::ParseLength | EvalBuiltinId::ParseLengthR => {
                vec![Value::String("12mm".into())]
            }
            EvalBuiltinId::VonMises
            | EvalBuiltinId::MaxShear
            | EvalBuiltinId::PrincipalStresses
            | EvalBuiltinId::StressInvariants => vec![uniaxial_stress_tensor()],
            EvalBuiltinId::SafetyFactor => vec![
                uniaxial_stress_tensor(),
                Value::Scalar {
                    si_value: 250e6,
                    dimension: DimensionVector::PRESSURE,
                },
            ],
        }
    }

    /// Every `EvalBuiltin` row, with the id it narrows to.
    fn eval_rows() -> impl Iterator<Item = (&'static BuiltinRow, EvalBuiltinId)> {
        rows_bound_by(BindingKind::EvalBuiltin).map(|row| {
            let id = row
                .id
                .as_eval_builtin()
                .expect("an EvalBuiltin-bound row narrows to EvalBuiltinId");
            (row, id)
        })
    }

    #[test]
    fn dispatch_reaches_a_kernel_for_every_eval_row() {
        for (row, id) in eval_rows() {
            let args = probe_args(id);
            assert!(
                row.arity.matches(args.len()),
                "premise: probe_args({id:?}) has {} arg(s), but row '{}' \
                 declares {:?}",
                args.len(),
                row.name,
                row.arity
            );
            let value = dispatch(id, &args);
            assert!(
                !value.is_undef(),
                "dispatch({id:?}) refused the arguments row '{}' declares, \
                 so its arm does not reach a kernel for that shape",
                row.name
            );
        }
    }

    #[test]
    fn try_dispatch_resolves_every_eval_row_to_its_own_id() {
        for (row, id) in eval_rows() {
            let args = probe_args(id);
            assert_eq!(
                try_dispatch(row.name, &args),
                Some(dispatch(id, &args)),
                "try_dispatch('{}') did not return dispatch({id:?})'s answer",
                row.name
            );
        }
    }

    #[test]
    fn the_public_entry_point_returns_the_registrys_answer_for_every_eval_row() {
        for (row, id) in eval_rows() {
            let args = probe_args(id);
            assert_eq!(
                eval_builtin(row.name, &args),
                dispatch(id, &args),
                "eval_builtin('{}') did not return the registry's answer \
                 (dispatch({id:?}))",
                row.name
            );
        }
    }

    /// Row-derived, never a restated list: the registry answers for exactly
    /// the `EvalBuiltin` rows, at exactly their declared arities.
    ///
    /// This is the sweep `crates/reify-stdlib/src/lib.rs`'s registry-first comment
    /// points at: a name the registry does not own must yield `None` so the
    /// hoisted arm falls through instead of shadowing a later dispatcher.
    #[test]
    fn try_dispatch_answers_for_exactly_the_eval_rows_at_their_declared_arities() {
        let filler = Value::Real(1.0);
        for row in rows_bound_by(BindingKind::EvalBuiltin) {
            for argc in 0..=3usize {
                let args = vec![filler.clone(); argc];
                // Arg TYPES are irrelevant here — a kernel handed a filler may
                // well answer `Undef`. What is under test is whether the registry
                // CLAIMS the (name, argc) pair at all.
                let answered = try_dispatch(row.name, &args).is_some();
                assert_eq!(
                    answered,
                    row.arity.matches(argc),
                    "row '{}' declares {:?}, so try_dispatch(name, {argc} arg(s)) \
                     must {} — the registry must claim exactly its declared \
                     arities and decline the rest",
                    row.name,
                    row.arity,
                    if row.arity.matches(argc) {
                        "answer"
                    } else {
                        "decline"
                    }
                );
            }
        }
    }

    /// The decline is what keeps the hoist from shadowing: names owned by
    /// dispatchers LATER in `eval_builtin`'s chain must fall through untouched.
    ///
    /// Both sibling names are real and still answered by the public entry point,
    /// so the assertion is not vacuous: the registry declines a name that IS a
    /// builtin, rather than a name nothing claims.
    #[test]
    fn try_dispatch_declines_every_name_the_registry_does_not_own() {
        let registered: std::collections::BTreeSet<&str> = rows().iter().map(|r| r.name).collect();

        // (name, args, owned by a later dispatcher?)
        let cases: Vec<(&str, Vec<Value>, bool)> = vec![
            ("abs", vec![Value::Real(-5.0)], true),
            ("single", vec![Value::List(vec![Value::Real(7.0)])], true),
            (
                "definitely_not_a_builtin_6001",
                vec![Value::Real(1.0)],
                false,
            ),
        ];

        for (name, args, owned_by_sibling) in cases {
            assert!(
                !registered.contains(name),
                "fixture guard: '{name}' must not be a registered row, or this \
                 case would stop testing the fall-through"
            );
            assert_eq!(
                try_dispatch(name, &args),
                None,
                "the registry must DECLINE '{name}' so the hoisted arm falls \
                 through to the dispatcher that owns it"
            );
            let public = eval_builtin(name, &args);
            if owned_by_sibling {
                assert!(
                    !public.is_undef(),
                    "'{name}' must still be answered by a later member of the \
                     chain — otherwise this case pins nothing about shadowing"
                );
            } else {
                assert!(
                    public.is_undef(),
                    "an unregistered, unowned name must reach eval_builtin's \
                     terminal Undef, got {public:?}"
                );
            }
        }
    }

    /// A row bound by ANOTHER kind is declined at every arity it accepts:
    /// `lookup` resolves it, and the `as_eval_builtin` narrowing in
    /// `try_dispatch` is what declines it, so the call falls through to the
    /// dispatcher that owns the name instead of panicking or being routed here.
    #[test]
    fn try_dispatch_declines_every_row_it_does_not_bind() {
        let foreign: Vec<_> = rows()
            .iter()
            .filter(|r| r.binding != BindingKind::EvalBuiltin)
            .collect();
        assert!(
            !foreign.is_empty(),
            "premise guard: every row is an EvalBuiltin, so the sweep asserts nothing"
        );
        for row in foreign {
            for argc in (0..=4usize).filter(|argc| row.arity.matches(*argc)) {
                assert_eq!(
                    try_dispatch(row.name, &vec![Value::Undef; argc]),
                    None,
                    "row '{}' is bound by {:?}, so try_dispatch(name, {argc} arg(s)) \
                     must decline it",
                    row.name,
                    row.binding
                );
            }
        }
    }
}
