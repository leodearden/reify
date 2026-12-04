//! The registry: one `registry!` group per [`BindingKind`](crate::BindingKind)
//! that holds rows — EvalBuiltin (parse + analysis), Relation and
//! EnginePostProcess (the representation-tolerance verb). Each group's
//! comment states the basis its rows share; migration history is in
//! `docs/prds/v0_6/builtin-signature-registry.md` and
//! `docs/prds/v0_6/builtin-registry-migration-and-interception-classifier.md`.
//!
//! # EvalBuiltin rows and their legacy anchors
//!
//! Every EvalBuiltin result type reproduces the legacy value VERBATIM. α makes
//! zero corrections (PRD §7.3(6)) — the seed migration's job is to move the
//! source of truth, not to change any answer. Each row's `//` comment names
//! where its type came from, with a `file.rs:LINE` anchor and the originating
//! task, in the multi-row ledger dialect of
//! `crates/reify-eval/src/registry_drift_tests.rs:239-274`.
//!
//! **Reading the `Legacy:` anchors.** Both legacy files were DELETED by this
//! task, so their paths resolve against history, not the worktree. Every
//! anchor below is stated against **`b42c7dd207`** — main's tip at the merge,
//! and the last commit in which either file existed:
//!
//! ```text
//! git show b42c7dd207:crates/reify-compiler/src/analysis_signatures.rs
//! ```
//!
//! The commit is named ONCE, here, rather than repeated per row: a
//! commit-qualified line number is stable forever, but only if the reader can
//! tell WHICH commit it counts against. The anchors were re-derived against
//! that commit at step-31 — they had been written against the pre-merge base,
//! where the same numbers land on unrelated lines of main's post-#6577 file.

use reify_core::Type;

use crate::resolvers::{
    dimensionless_ratio, tensor_scalar_reduction, tensor_scalar_reduction_list,
};
use crate::row::{BindingKind, BuiltinRow};

crate::macros::registry! {
    EvalBuiltin => EvalBuiltinId, as_eval_builtin {
        // ── Family::Parse (task #4535) ──────────────────────────────────────
        //
        // Both rows are arg-INDEPENDENT: `eval_parse` returns the same VARIANT
        // for a given name whatever the (String) argument's value, so `Const`
        // is exact rather than an approximation.

        // parse_length -> Option<Length>.
        // Legacy: crates/reify-compiler/src/parse_signatures.rs:51.
        // #4535 rules the Option shape; the ladder arm exists because the
        // first-arg fallback would otherwise type this as the arg's own
        // Type::String, breaking both the consumer's match{Some/None} check
        // and the eval-time value_type_kind_matches guard (the eval'd value is
        // a real Value::Option, never a Value::String).
        ParseLength {
            name: "parse_length",
            family: Parse,
            arity: Exact(1),
            arg_slots: [Any],
            result: Const(Type::Option(Box::new(Type::length()))),
            basis: Ruling("#4535")
        },

        // parse_length_r -> the PRELUDE Result<T,E> of dependency task #4035,
        // registered as Type::Enum("Result") so the eval-time
        // value_type_kind_matches guard passes against the
        // Value::Enum{type_name:"Result", ..} that eval_parse constructs.
        // Legacy: crates/reify-compiler/src/parse_signatures.rs:52.
        ParseLengthR {
            name: "parse_length_r",
            family: Parse,
            arity: Exact(1),
            arg_slots: [Any],
            result: Const(Type::Enum("Result".to_string())),
            basis: Ruling("#4535")
        },

        // ── Family::Analysis (FEA-5, task #2884) ────────────────────────────
        //
        // Arities come from the eval kernels, not from the compiler: four of
        // the five are built on `helpers::unary` and safety_factor on
        // `helpers::binary` (crates/reify-stdlib/src/analysis.rs).

        // von_mises -> scalar_or_real(tensor_quantity(arg0)).
        // Legacy: crates/reify-compiler/src/analysis_signatures.rs:145.
        //
        // ARTIFACT (ratified 2026-08-17, Leo, unblock of #6001). #2884 rules
        // BOTH halves of this signature: `von_mises(stress: Tensor<2,3,Pressure>)
        // -> Pressure` — a constrained input slot AND a fixed Pressure result.
        // This row implements NEITHER: `arg_slots: [Any]` accepts any argument,
        // and the ArgAware form generalises the result to the tensor's own
        // quantity. That generalisation exists only to keep accepting inputs
        // #2884 says should be rejected, so it cannot cite #2884 — nor the
        // Q7/#6165 restatement of #2884's output half, which drops the input
        // half and would fabricate a PRESSURE result for a dimensionless
        // argument. Left unresolved here because the end-state needs machinery α
        // does not have: an `ArgSlot` vocabulary richer than `Any` and
        // `ResultSpec::ArgAware`'s `None` wired to an `E_BuiltinArgShape`
        // diagnostic (both τ-numeric, PRD §3 decision 5), plus the corpus
        // migration of examples/fields_analysis.ri owned by leaf θ of
        // docs/prds/v0_6/dimension-checked-readers.md.
        VonMises {
            name: "von_mises",
            family: Analysis,
            arity: Exact(1),
            arg_slots: [Any],
            result: ArgAware(tensor_scalar_reduction),
            basis: Artifact
        },

        // max_shear -> the same reduction as von_mises.
        // Legacy: crates/reify-compiler/src/analysis_signatures.rs:145 (shared arm).
        //
        // ARTIFACT (ratified 2026-08-17, Leo, unblock of #6001). NOT ruled by
        // #2884 — that task's text names von_mises, principal_stresses and
        // stress_invariants only. The former Physics cite ("max shear =
        // (σ₁−σ₃)/2 is a stress, so it carries the tensor's quantity") justifies
        // the ArgAware GENERALISATION, not the signature: max shear is a stress,
        // so under #2884's family-wide input discipline the argument is always a
        // Pressure tensor and the arg-aware form collapses to Const(Pressure).
        // The generalisation therefore earns its keep only from inputs that
        // should be rejected — which is what Artifact declares. Same unresolved
        // dependencies as von_mises above.
        MaxShear {
            name: "max_shear",
            family: Analysis,
            arity: Exact(1),
            arg_slots: [Any],
            result: ArgAware(tensor_scalar_reduction),
            basis: Artifact
        },

        // principal_stresses -> List(scalar_or_real(tensor_quantity(arg0))).
        // Legacy: crates/reify-compiler/src/analysis_signatures.rs:150.
        //
        // ARTIFACT (ratified 2026-08-17, Leo, unblock of #6001). #2884 rules
        // `principal_stresses(stress: Tensor<2,3,Pressure>) -> List<Pressure>`;
        // as with von_mises this row implements neither the input slot nor the
        // fixed element type. Same unresolved dependencies as von_mises above.
        PrincipalStresses {
            name: "principal_stresses",
            family: Analysis,
            arity: Exact(1),
            arg_slots: [Any],
            result: ArgAware(tensor_scalar_reduction_list),
            basis: Artifact
        },

        // safety_factor -> dimensionless, whatever the args.
        // Legacy: crates/reify-compiler/src/analysis_signatures.rs:154 (concrete
        // form) and :125 (the Field form task #6577 added), whose own
        // Field-forms table records the derivation at :88.
        // Like max_shear, NOT ruled by #2884 — the derivation is the basis.
        //
        // ArgAware, not Const, since #6577: the DIMENSION is arg-independent but
        // the argument's SHAPE is not, because a Field argument must answer
        // Field<D, Real> rather than Real. The basis string below is re-derived
        // to justify both forms rather than silently widened — the pointwise
        // claim is what makes the Field form follow from the same physics, and
        // it is stated, not left implied.
        SafetyFactor {
            name: "safety_factor",
            family: Analysis,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: ArgAware(dimensionless_ratio),
            basis: Physics("yield/von_mises — pressure cancels, so the ratio is dimensionless for any arg dimension; over a field argument it cancels POINTWISE, which fixes the codomain dimensionless and leaves only eval's lazy Field wrapper to carry")
        },

        // stress_invariants -> StructureRef("StressInvariants"), the struct def
        // in crates/reify-compiler/stdlib/fea.ri.
        // Legacy: crates/reify-compiler/src/analysis_signatures.rs:159.
        // #2884 rules the `{I1,I2,I3}` result; mirrors is_dynamics_query ->
        // StructureRef("MassProperties").
        StressInvariants {
            name: "stress_invariants",
            family: Analysis,
            arity: Exact(1),
            arg_slots: [Any],
            result: Const(Type::StructureRef("StressInvariants".to_string())),
            basis: Ruling("#2884")
        },
    }

    // ── Relation group ──────────────────────────────────────────────────────
    //
    // The geometric-relation vocabulary. Every row types to `Type::Relation`,
    // a DOF-removal directive. The arities are the ones reify-compiler's
    // relation_signatures enforces: `relation_fn_result_type`'s arity-3 gates
    // for offset, angle and distance (their arity-2 forms are the datum
    // constructor and the geometry queries, which are NOT these rows), and
    // `TangentCombo::arity` for tangent's two datums plus one radius per
    // curved surface. Compiler typing of these names stays in
    // relation_signatures until S9 λ #8741 rewires it onto these rows, and the
    // owning exhaustive binding of `RelationKind` (I-REG-2) is S6 γ #8830's.
    // Every arg slot is `Any`: operand policy is not encoded in the row.
    //
    // tangent is ARTIFACT: the design doc rules only the 2-operand
    // `<HasAxis & HasRadius>` surface form (#5588, pending). This row encodes
    // #5540's trailing-radius 3|4 form, which #5588 keeps as the
    // explicit-override path.
    Relation => RelationKind, as_relation {
        Coincident {
            name: "coincident",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
        On {
            name: "on",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
        Parallel {
            name: "parallel",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
        Antiparallel {
            name: "antiparallel",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
        Perpendicular {
            name: "perpendicular",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.4")
        },
        Concentric {
            name: "concentric",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §7")
        },
        Flush {
            name: "flush",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §7")
        },
        Offset {
            name: "offset",
            family: Relation,
            arity: Exact(3),
            arg_slots: [Any, Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §7")
        },
        Tangent {
            name: "tangent",
            family: Relation,
            arity: Range(3, 4),
            arg_slots: [Any, Any, Any, Any],
            result: Const(Type::Relation),
            basis: Artifact
        },
        Fasten {
            name: "fasten",
            family: Relation,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
        Angle {
            name: "angle",
            family: Relation,
            arity: Exact(3),
            arg_slots: [Any, Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
        Distance {
            name: "distance",
            family: Relation,
            arity: Exact(3),
            arg_slots: [Any, Any, Any],
            result: Const(Type::Relation),
            basis: Doc("docs/design/geometric-relations.md §3.1")
        },
    }

    // ── EnginePostProcess group ─────────────────────────────────────────────
    //
    // The representation-tolerance constraint verb. Its spec's home is
    // docs/prds/v0_6/builtin-signature-registry.md §9 (τ-queries/selectors).
    // The name is PascalCase on purpose: the engine compares the exact string.
    // Compiler typing comes from this row through reify-compiler's
    // builtin_registry seam, and the call stays a FunctionCall. The exhaustive
    // reify-eval binding of `EnginePostProcessId` (retiring
    // tolerance_combine.rs's exact-name compare) and the move of the fixtures
    // to the id are #6944's.
    //
    // Ledgered exemption: in value position the call types Bool but has no
    // evaluator (eval_builtin answers Undef, as it did before the row). A
    // value-position diagnostic is #6944's.
    EnginePostProcess => EnginePostProcessId, as_engine_post_process {
        RepresentationWithin {
            name: "RepresentationWithin",
            family: RepresentationTolerance,
            arity: Exact(2),
            arg_slots: [Any, Any],
            result: Const(Type::Bool),
            basis: Ruling("#7035")
        },
    }
}

/// The names of every row whose signature has no independent justification
/// — the I-REG-7 ledger.
///
/// This is a **reviewed ratchet toward zero**, not a diagnostic: a
/// [`Basis::Artifact`](crate::row::Basis::Artifact) row is legal, just
/// conspicuous. The lint test below pins the returned set, so adding an
/// unjustified row makes the count move visibly instead of passing silently,
/// and PRD §7.3(7) requires each τ task text to enumerate its Artifact rows
/// with one sentence each on why they were left unresolved.
///
/// The analysis reductions `von_mises`, `max_shear` and `principal_stresses`
/// (ratified 2026-08-17, Leo, unblock of #6001) reproduce the legacy arg-aware
/// reduction rather than the constrained-input, Pressure-fixed signature #2884
/// actually rules, and no document or ruling decides `tangent`'s
/// trailing-radius 3|4 arity. The per-row and group comments say why each was
/// left unresolved; every other row cites a Ruling, a Physics derivation or a
/// design doc.
// G-allow: intentional registry-table accessor — the I-REG-7 Artifact-basis ledger (PRD §7.3(7)), consumed by this module's artifact_basis_ledger_matches_the_reviewed_set lint test and by review, never by production code
pub fn artifact_basis_rows() -> Vec<&'static str> {
    rows()
        .iter()
        .filter(|r| r.basis.is_artifact())
        .map(|r| r.name)
        .collect()
}

/// Every row whose binding is `kind`, in declaration order — the one
/// derivation of a binding-kind group's membership.
// G-allow: intentional registry-table accessor, test-consumed by design — the one binding-group membership filter shared by cross-crate registry parity tests (reify-eval registry_parity_tests::eval_builtin_rows, reify-stdlib registry_dispatch_seed_parity)
pub fn rows_bound_by(kind: BindingKind) -> impl Iterator<Item = &'static BuiltinRow<BuiltinId>> {
    rows().iter().filter(move |row| row.binding == kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::row::{Arity, BindingKind, Family};
    use reify_core::{DimensionVector, Type};
    use strum::{EnumCount, IntoEnumIterator};

    /// The 7 α seed names, in declaration order.
    const SEED_NAMES: [&str; 7] = [
        "parse_length",
        "parse_length_r",
        "von_mises",
        "max_shear",
        "principal_stresses",
        "safety_factor",
        "stress_invariants",
    ];

    /// The 12 Relation rows and their arities, in declaration order —
    /// restated independently of the table so a drifted row reds here.
    const RELATION_ROWS: [(&str, Arity); 12] = [
        ("coincident", Arity::Exact(2)),
        ("on", Arity::Exact(2)),
        ("parallel", Arity::Exact(2)),
        ("antiparallel", Arity::Exact(2)),
        ("perpendicular", Arity::Exact(2)),
        ("concentric", Arity::Exact(2)),
        ("flush", Arity::Exact(2)),
        ("offset", Arity::Exact(3)),
        ("tangent", Arity::Range(3, 4)),
        ("fasten", Arity::Exact(2)),
        ("angle", Arity::Exact(3)),
        ("distance", Arity::Exact(3)),
    ];

    fn scalar(dim: DimensionVector) -> Type {
        Type::Scalar { dimension: dim }
    }

    /// `Tensor{rank:2, n:3, quantity: Scalar<PRESSURE>}` — a stress tensor.
    fn pressure_tensor() -> Type {
        Type::Tensor {
            rank: 2,
            n: 3,
            quantity: Box::new(scalar(DimensionVector::PRESSURE)),
        }
    }

    /// `Field<Point3<Length>, Tensor<2,3,Scalar<PRESSURE>>>` — the compile-time
    /// type of `solve_elastic_static(..).stress`.
    fn pressure_tensor_field() -> Type {
        Type::Field {
            domain: Box::new(Type::point3(scalar(DimensionVector::LENGTH))),
            codomain: Box::new(pressure_tensor()),
        }
    }

    fn dimensionless_tensor() -> Type {
        Type::Tensor {
            rank: 2,
            n: 3,
            quantity: Box::new(Type::dimensionless_scalar()),
        }
    }

    /// `Matrix{m:3, n:3, quantity: Scalar<PRESSURE>}` — legacy `tensor_quantity`
    /// matched `Tensor` and `Matrix` in ONE arm, so both must resolve alike.
    fn pressure_matrix() -> Type {
        Type::Matrix {
            m: 3,
            n: 3,
            quantity: Box::new(scalar(DimensionVector::PRESSURE)),
        }
    }

    fn row_named(name: &str) -> &'static crate::row::BuiltinRow<BuiltinId> {
        rows()
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no seed row named {name:?}"))
    }

    /// Resolve a row's result type for the given args.
    fn resolve(name: &str, args: &[Type]) -> Option<Type> {
        row_named(name).result.resolve(args)
    }

    // ── table shape ──────────────────────────────────────────────────────────

    /// α's EvalBuiltin group holds exactly its 7 seed rows, in declaration
    /// order.
    #[test]
    fn the_seed_table_holds_exactly_the_seven_alpha_rows() {
        assert_eq!(
            rows_bound_by(BindingKind::EvalBuiltin)
                .map(|r| r.name)
                .collect::<Vec<_>>(),
            SEED_NAMES.to_vec(),
            "α seeds the parse family (2) and the analysis family (5)"
        );
    }

    /// Every `BindingKind` variant, so the partition below covers the table.
    const ALL_KINDS: [BindingKind; 6] = [
        BindingKind::EvalBuiltin,
        BindingKind::ExprIntercept,
        BindingKind::EnginePostProcess,
        BindingKind::GeometryOp,
        BindingKind::CompileOnly,
        BindingKind::Relation,
    ];

    /// `rows_bound_by` partitions the table: each kind yields only its own
    /// rows, the kinds together yield every row, and each group's size agrees
    /// with the cardinality of the sub-enum the macro minted for it.
    #[test]
    fn rows_bound_by_partitions_the_table_by_binding_kind() {
        let mut yielded = 0;
        for kind in ALL_KINDS {
            for row in rows_bound_by(kind) {
                assert_eq!(row.binding, kind, "{} yielded under {kind:?}", row.name);
                yielded += 1;
            }
        }
        assert_eq!(
            yielded,
            rows().len(),
            "every row belongs to exactly one kind in ALL_KINDS"
        );
        assert_eq!(
            rows_bound_by(BindingKind::EvalBuiltin).count(),
            EvalBuiltinId::COUNT
        );
        assert_eq!(
            rows_bound_by(BindingKind::Relation).count(),
            RelationKind::COUNT
        );
        assert_eq!(
            rows_bound_by(BindingKind::EnginePostProcess).count(),
            EnginePostProcessId::COUNT
        );
    }

    /// Every seed row is an `EvalBuiltin`, in its declared family.
    #[test]
    fn seed_rows_carry_their_family_and_binding_kind() {
        for name in ["parse_length", "parse_length_r"] {
            assert_eq!(row_named(name).family, Family::Parse, "{name}");
        }
        for name in [
            "von_mises",
            "max_shear",
            "principal_stresses",
            "safety_factor",
            "stress_invariants",
        ] {
            assert_eq!(row_named(name).family, Family::Analysis, "{name}");
        }
        for name in SEED_NAMES {
            assert_eq!(
                row_named(name).binding,
                BindingKind::EvalBuiltin,
                "{name} is dispatched by reify_stdlib::eval_builtin"
            );
        }
    }

    /// Arities are derived from the EVAL kernels, not guessed:
    /// `crates/reify-stdlib/src/analysis.rs` builds von_mises /
    /// principal_stresses / max_shear / stress_invariants on `helpers::unary`
    /// and safety_factor on `helpers::binary`; `parse.rs`'s arms take
    /// `single_string_arg`.
    #[test]
    fn seed_arities_match_their_eval_kernels() {
        for name in [
            "parse_length",
            "parse_length_r",
            "von_mises",
            "max_shear",
            "principal_stresses",
            "stress_invariants",
        ] {
            assert_eq!(
                row_named(name).arity,
                Arity::Exact(1),
                "{name} is a 1-arg kernel"
            );
        }
        assert_eq!(
            row_named("safety_factor").arity,
            Arity::Exact(2),
            "safety_factor is helpers::binary — (tensor, yield)"
        );
    }

    // ── the Relation group ───────────────────────────────────────────────────

    /// The Relation group mints `RelationKind` with one variant per row, and
    /// its rows are exactly [`RELATION_ROWS`], in order.
    #[test]
    fn relation_group_mints_relation_kind_with_one_variant_per_row() {
        assert_eq!(RelationKind::iter().count(), 12);
        assert_eq!(RelationKind::COUNT, 12);
        assert_eq!(
            rows_bound_by(BindingKind::Relation)
                .map(|r| r.name)
                .collect::<Vec<_>>(),
            RELATION_ROWS.map(|(name, _)| name).to_vec(),
            "the Relation-bound rows must be exactly the 12 relation names, in order"
        );
    }

    /// Each Relation row declares its arity, its kind and family, and a
    /// `Type::Relation` result.
    #[test]
    fn relation_rows_declare_their_arity_and_type_to_relation() {
        for (name, arity) in RELATION_ROWS {
            let r = row_named(name);
            assert_eq!(r.arity, arity, "{name}");
            assert_eq!(r.binding, BindingKind::Relation, "{name}");
            assert_eq!(r.family, Family::Relation, "{name}");
            assert_eq!(r.result.const_type(), Some(&Type::Relation), "{name}");
        }
    }

    /// `RelationKind` widens to `BuiltinId` and narrows back, and a widened
    /// relation id is never an `EvalBuiltin`.
    #[test]
    fn relation_kind_widens_and_narrows_losslessly() {
        for k in RelationKind::iter() {
            let id = BuiltinId::from(k);
            assert_eq!(id.as_relation(), Some(k), "{k:?} must round-trip");
            assert_eq!(id.as_eval_builtin(), None, "{k:?} is not an EvalBuiltin");
            assert_eq!(row_for(id).binding, BindingKind::Relation, "{k:?}");
        }
    }

    /// A relation row resolves at exactly its declared arity. The arity-2
    /// datum / geometry-query forms of `offset`, `angle` and `distance` stay
    /// with their legacy families, and tangent's two arities are ONE row.
    #[test]
    fn lookup_resolves_relation_rows_only_at_their_declared_arity() {
        for (name, arity) in RELATION_ROWS {
            for argc in 0..=5 {
                assert_eq!(
                    lookup(name, argc)
                        .and_then(BuiltinId::as_relation)
                        .is_some(),
                    arity.matches(argc),
                    "{name}@{argc}: the row declares {arity:?}"
                );
            }
        }
        for name in ["offset", "angle", "distance", "tangent"] {
            assert_eq!(
                lookup(name, 2),
                None,
                "{name}@2 must not resolve to a registry row — its arity-2 form \
                 belongs to a legacy family"
            );
        }
        assert_eq!(lookup("tangent", 3), Some(BuiltinId::Tangent));
        assert_eq!(lookup("tangent", 4), Some(BuiltinId::Tangent));
    }

    // ── result types: every one reproduces today's legacy value verbatim ─────

    /// `parse_length -> Option<Length>` (task #4535).
    #[test]
    fn parse_length_resolves_to_option_length() {
        assert_eq!(
            resolve("parse_length", &[Type::String]),
            Some(Type::Option(Box::new(Type::length())))
        );
    }

    /// `parse_length_r -> Result` — the PRELUDE `Result<T,E>` of task #4035,
    /// registered as `Type::Enum("Result")`.
    #[test]
    fn parse_length_r_resolves_to_enum_result() {
        assert_eq!(
            resolve("parse_length_r", &[Type::String]),
            Some(Type::Enum("Result".to_string()))
        );
    }

    /// `von_mises` / `max_shear` reduce the tensor to a scalar carrying its
    /// quantity.
    #[test]
    fn von_mises_and_max_shear_reduce_to_the_tensors_quantity() {
        for name in ["von_mises", "max_shear"] {
            assert_eq!(
                resolve(name, &[pressure_tensor()]),
                Some(scalar(DimensionVector::PRESSURE)),
                "{name} over a Pressure tensor must yield Scalar<PRESSURE>"
            );
            assert_eq!(
                resolve(name, &[dimensionless_tensor()]),
                Some(Type::dimensionless_scalar()),
                "{name} over a dimensionless tensor must yield \
                 Type::dimensionless_scalar(), NOT Scalar<DIMENSIONLESS> — \
                 the scalar_or_real eval boundary"
            );
        }
    }

    /// `principal_stresses` is the same reduction wrapped in a `List`.
    #[test]
    fn principal_stresses_resolves_to_a_list_of_the_reduced_scalar() {
        assert_eq!(
            resolve("principal_stresses", &[pressure_tensor()]),
            Some(Type::List(Box::new(scalar(DimensionVector::PRESSURE))))
        );
        assert_eq!(
            resolve("principal_stresses", &[dimensionless_tensor()]),
            Some(Type::List(Box::new(Type::dimensionless_scalar())))
        );
    }

    /// `safety_factor` is dimensionless whatever its args — yield/von_mises,
    /// pressure cancels.
    #[test]
    fn safety_factor_is_always_dimensionless() {
        assert_eq!(
            resolve(
                "safety_factor",
                &[pressure_tensor(), scalar(DimensionVector::PRESSURE)]
            ),
            Some(Type::dimensionless_scalar())
        );
    }

    /// `stress_invariants` returns the `StressInvariants` structure declared in
    /// `crates/reify-compiler/stdlib/fea.ri`.
    ///
    /// A **Field** argument changes nothing: `stress_invariants` is the one
    /// analysis name with NO Field arm in eval's dispatch ladder (task #6577),
    /// so its row stays `ResultSpec::Const` and a Field-typed answer here would
    /// be a claim eval cannot honour. This is the boundary guard that keeps the
    /// Field prelude from being "simplified" into covering the whole family.
    ///
    /// FALSIFIABILITY (measured): re-tagging the row
    /// `result: ArgAware(tensor_scalar_reduction)` makes the Field case below
    /// fail with `left: Some(Field { .. })` against
    /// `right: Some(StructureRef("StressInvariants"))`. Reverted.
    #[test]
    fn stress_invariants_resolves_to_its_structure_ref() {
        assert_eq!(
            resolve("stress_invariants", &[pressure_tensor()]),
            Some(Type::StructureRef("StressInvariants".to_string()))
        );
        assert_eq!(
            resolve("stress_invariants", &[pressure_tensor_field()]),
            Some(Type::StructureRef("StressInvariants".to_string())),
            "eval has no Field arm for stress_invariants, so the registry must \
             keep answering StructureRef under a Field argument"
        );
    }

    /// Legacy `tensor_quantity` matched `Tensor` and `Matrix` in one arm, so a
    /// `Matrix` arg must resolve identically to the equivalent `Tensor`.
    #[test]
    fn matrix_args_resolve_identically_to_tensor_args() {
        for name in ["von_mises", "max_shear", "principal_stresses"] {
            assert_eq!(
                resolve(name, &[pressure_matrix()]),
                resolve(name, &[pressure_tensor()]),
                "{name}: Matrix and Tensor carry the quantity the same way"
            );
        }
    }

    /// A non-tensor arg0 and an EMPTY arg slice both fall to DIMENSIONLESS —
    /// the legacy default — rather than panicking or returning `None`.
    ///
    /// α's resolvers are deliberately TOTAL: legacy behaviour never rejected,
    /// and wiring `None` to an `E_BuiltinArgShape` diagnostic is τ-numeric's.
    #[test]
    fn mis_shaped_and_absent_args_fall_to_the_legacy_dimensionless_default() {
        for name in ["von_mises", "max_shear"] {
            assert_eq!(
                resolve(name, &[Type::String]),
                Some(Type::dimensionless_scalar()),
                "{name} over a non-tensor must not panic"
            );
            assert_eq!(
                resolve(name, &[]),
                Some(Type::dimensionless_scalar()),
                "{name} with no args must not panic"
            );
        }
        assert_eq!(
            resolve("principal_stresses", &[]),
            Some(Type::List(Box::new(Type::dimensionless_scalar())))
        );
    }

    // ── lookup / name_group over the seeds ───────────────────────────────────

    /// Each seed name resolves at its declared arity and NOWHERE else in
    /// 0..=3.
    #[test]
    fn lookup_resolves_each_seed_at_its_arity_only() {
        for name in SEED_NAMES {
            let declared = match row_named(name).arity {
                Arity::Exact(n) => n,
                other => panic!("α seeds only Exact arities, {name} has {other:?}"),
            };
            for argc in 0..=3 {
                let got = lookup(name, argc);
                if argc == declared {
                    assert_eq!(
                        got,
                        Some(row_named(name).id),
                        "{name}@{argc} must resolve to its own row"
                    );
                } else {
                    assert_eq!(got, None, "{name}@{argc} must not resolve");
                }
            }
        }
        assert_eq!(lookup("not_a_builtin", 1), None);
    }

    /// **α has ZERO same-name overloads.**
    ///
    /// This is the precondition the compiler's arity-insensitive
    /// single-row fallback relies on (`registry_result_type`'s
    /// `group.len() == 1` guard), so it is pinned explicitly rather than left
    /// implicit in the row list.
    #[test]
    fn every_seed_name_group_holds_exactly_one_row() {
        for name in SEED_NAMES {
            assert_eq!(
                name_group(name).len(),
                1,
                "{name} must have exactly one row — α seeds no arity overloads, \
                 and the compiler's single-row arity-parity fallback is only \
                 sound while that holds"
            );
        }
        assert!(name_group("not_a_builtin").is_empty());
    }
}

/// The I-REG-7 registry-crate lint: invariants over the row DATA itself.
///
/// Structured-data assertions, not docstring/prose matching — the ledger below
/// is the enforcement, and the `Basis` doc-comment is deliberately NOT pinned
/// by a prose test.
#[cfg(test)]
mod lint {
    use super::*;
    use crate::row::{Arity, Basis};
    use strum::{EnumCount, IntoEnumIterator};

    /// PascalCase → snake_case, the transform the macro cannot perform itself.
    fn to_snake_case(pascal: &str) -> String {
        let mut out = String::with_capacity(pascal.len() + 4);
        for (i, ch) in pascal.chars().enumerate() {
            if ch.is_uppercase() {
                if i != 0 {
                    out.push('_');
                }
                out.extend(ch.to_lowercase());
            } else {
                out.push(ch);
            }
        }
        out
    }

    /// Every row carries a basis, and the string-carrying variants carry a
    /// non-empty payload. A `Ruling` payload must be a canonical `#NNNN` task
    /// cite — the same form the PTODO convention requires, checked here
    /// against the rows rather than duplicating that gate.
    #[test]
    fn every_row_carries_a_well_formed_basis() {
        for r in rows() {
            match r.basis {
                Basis::Ruling(cite) => {
                    assert!(
                        cite.len() > 1
                            && cite.starts_with('#')
                            && cite[1..].chars().all(|c| c.is_ascii_digit()),
                        "{}: Ruling basis must be a canonical #NNNN task cite, got {cite:?}",
                        r.name
                    );
                }
                Basis::Physics(why) | Basis::Doc(why) => {
                    assert!(
                        !why.trim().is_empty(),
                        "{}: a Physics/Doc basis must say WHY, not carry an empty string",
                        r.name
                    );
                }
                // Artifact carries no payload by construction — the tag itself
                // is the statement. Counted by the ratchet below.
                Basis::Artifact => {}
            }
        }
    }

    /// **The I-REG-7 ratchet.** The `Artifact` ledger is pinned to its expected
    /// set, and the failure message reports the count AND the names so a future
    /// τ that adds one sees the number move rather than a silent pass.
    #[test]
    fn artifact_basis_ledger_matches_the_reviewed_set() {
        /// The reviewed ledger, in `rows()` order. The three analysis
        /// reductions reproduce the legacy arg-aware form instead of the
        /// constrained-input, Pressure-fixed signature #2884 rules; ratified as
        /// Artifact 2026-08-17 (Leo, unblock of #6001) so the gap is COUNTED
        /// rather than hidden behind a Ruling cite the rows do not honour.
        /// Retiring those three is the analysis family's end-state migration —
        /// it needs τ-numeric's ArgSlot vocabulary + `E_BuiltinArgShape` wiring
        /// and leaf θ's corpus migration, and must land as one diff.
        /// `tangent` encodes #5540's trailing-radius 3|4 arity, which no
        /// document or ruling decides — the design doc rules only the
        /// 2-operand surface form, pending #5588.
        /// Per PRD §7.3(7) this set is a claim, not an omission: every other
        /// row asserts an independent basis.
        const EXPECTED_ARTIFACT_ROWS: &[&str] =
            &["von_mises", "max_shear", "principal_stresses", "tangent"];

        let actual = artifact_basis_rows();
        assert_eq!(
            actual,
            EXPECTED_ARTIFACT_ROWS.to_vec(),
            "Artifact-basis ledger moved: {} row(s) now carry `basis: Artifact` \
             ({actual:?}), expected {} ({EXPECTED_ARTIFACT_ROWS:?}). I-REG-7 makes \
             this count a reviewed ratchet toward zero — if the new row is \
             genuinely unjustifiable, add it here AND enumerate it in the task \
             text with one sentence on why it was left unresolved.",
            actual.len(),
            EXPECTED_ARTIFACT_ROWS.len()
        );
        // The ledger IS the metric: a caller wanting only the number writes
        // `artifact_basis_rows().len()`. α ships no separate count accessor,
        // so there is no second scan that could disagree with this one.
    }

    /// The macro takes each row's variant ident and its name literal
    /// INDEPENDENTLY, so nothing but this test prevents
    /// `ParseLength { name: "parse_lenght", .. }`.
    ///
    /// Iterates via `strum::IntoEnumIterator` so a new variant cannot escape by
    /// simply not being listed here.
    ///
    /// # Arity overloads are the deliberate exception
    ///
    /// Equality can only hold for a name owned by ONE row. A same-name arity
    /// overload — the shape `lookup(name, argc)`, [`name_group`] and
    /// [`Arity`] all exist to support (`floor`@1/@2, `offset`@2/@3; the
    /// macro's own test table proves it with `Foo`/`FooPair`, both named
    /// `"foo"`) — needs two DISTINCT idents for one name, so at most one of
    /// them can snake_case back to it. Overloaded groups are therefore
    /// skipped here and held to the weaker relation the shape admits: each
    /// variant's snake_case form must START with its row name, so `Floor` and a
    /// role-suffixed sibling still cannot drift onto some unrelated name. The
    /// naming convention itself is documented in `macros.rs`.
    ///
    /// α seeds no overloads (`every_seed_name_group_holds_exactly_one_row`),
    /// so the skip is unreachable today. It exists so the first τ to register
    /// one gets a green test and a documented rule instead of a mystery
    /// failure in a lint it had no reason to read.
    ///
    /// # A PascalCase name is its own ident
    ///
    /// `RepresentationWithin` is spelled in PascalCase at the surface, and the
    /// engine compares that exact string, so its ident is the name verbatim.
    /// A name starting with an uppercase letter is therefore compared with the
    /// ident itself rather than with the ident's snake_case form.
    #[test]
    fn every_variant_ident_matches_its_row_name() {
        for id in BuiltinId::iter() {
            let variant = format!("{id:?}");
            let r = row_for(id);
            let form = if r.name.starts_with(|c: char| c.is_ascii_uppercase()) {
                variant.clone()
            } else {
                to_snake_case(&variant)
            };
            if name_group(r.name).len() > 1 {
                // Overloaded name: two idents, one name — see the doc above.
                assert!(
                    form.starts_with(r.name),
                    "BuiltinId::{variant} is one row of the overloaded name \
                     group {:?}, so its name form {form:?} is not required to \
                     EQUAL the name — but it must still start with it, or the \
                     ident has drifted onto an unrelated builtin",
                    r.name
                );
                continue;
            }
            assert_eq!(
                form, r.name,
                "BuiltinId::{variant} declares name {:?}, but its name form is \
                 {form:?} — the macro takes the two independently, so a typo in \
                 either shows up only here",
                r.name
            );
        }
    }

    /// The id enum and the row table stay total over each other.
    #[test]
    fn every_id_is_row_resolvable_and_the_counts_agree() {
        assert_eq!(
            BuiltinId::COUNT,
            rows().len(),
            "a BuiltinId variant without a row (or vice versa) means the two \
             stopped sharing the registry! repetition"
        );
        for id in BuiltinId::iter() {
            assert_eq!(row_for(id).id, id, "row_for({id:?}) must be {id:?}'s own row");
        }
    }

    /// Every pair of rows sharing a name whose arities BOTH accept some argc,
    /// reported as one line per pair naming both variants and the colliding
    /// argc.
    ///
    /// `lookup(name, argc)` returns the FIRST `NAME_INDEX` entry whose name
    /// matches and whose `Arity::matches(argc)` holds. That is well-defined
    /// only while a name group's arities are mutually exclusive. Nothing in
    /// `registry!` enforces it — the macro will happily accept `Variadic`
    /// alongside `Exact(1)`, or two overlapping `Range`s, under one name — and
    /// the consequence is silent: the call routes to whichever row was
    /// DECLARED FIRST, with no compile error and no other failing test.
    ///
    /// Probes `0..=max declared bound + 1`, so a `Variadic` row (which accepts
    /// every argc) collides with anything sharing its name, and the `+1`
    /// catches a `Variadic`/`Variadic` pair even in a table whose declared
    /// bounds are all zero.
    ///
    /// Takes a `(name, arity, label)` table rather than `&[BuiltinRow]` so the
    /// check itself can be exercised on synthetic groups — α seeds no
    /// overloads, so run over `rows()` alone it would be vacuous.
    fn ambiguous_arity_overloads(table: &[(&str, Arity, String)]) -> Vec<String> {
        let probe_max = table
            .iter()
            .map(|(_, arity, _)| match arity {
                Arity::Exact(n) => *n,
                Arity::Range(_, hi) => *hi,
                Arity::Variadic => 0,
            })
            .max()
            .unwrap_or(0)
            + 1;

        let mut out = Vec::new();
        for (i, (name_a, arity_a, label_a)) in table.iter().enumerate() {
            for (name_b, arity_b, label_b) in table.iter().skip(i + 1) {
                if name_a != name_b {
                    continue;
                }
                if let Some(argc) =
                    (0..=probe_max).find(|c| arity_a.matches(*c) && arity_b.matches(*c))
                {
                    out.push(format!(
                        "{name_a:?}: {label_a} ({arity_a:?}) and {label_b} ({arity_b:?}) \
                         both accept argc={argc}"
                    ));
                }
            }
        }
        out.sort();
        out
    }

    /// **No name group may hold two rows that could answer the same call.**
    ///
    /// Vacuous over α's rows by construction (`SEED_NAMES` are all single-row,
    /// pinned by `every_seed_name_group_holds_exactly_one_row`) — it is here
    /// for the first τ that registers a genuine overload, which is exactly when
    /// `lookup`'s declaration-order tie-break stops being unreachable.
    #[test]
    fn no_name_group_declares_overlapping_arities() {
        let table: Vec<(&str, Arity, String)> = rows()
            .iter()
            .map(|r| (r.name, r.arity, format!("BuiltinId::{:?}", r.id)))
            .collect();

        let ambiguous = ambiguous_arity_overloads(&table);
        assert!(
            ambiguous.is_empty(),
            "{} ambiguous arity overload(s): `lookup(name, argc)` would answer \
             from DECLARATION ORDER, silently routing the call to whichever row \
             `registry!` happened to list first.\n{}\n\nSplit the arities so \
             they are mutually exclusive, or give the rows distinct names.",
            ambiguous.len(),
            ambiguous.join("\n")
        );
    }

    /// The ambiguity check above cannot fail on today's rows, so its teeth are
    /// pinned on synthetic groups instead — otherwise a check that stopped
    /// detecting anything would still pass.
    #[test]
    fn the_arity_ambiguity_check_catches_the_shapes_it_is_for() {
        let t = |name: &'static str, arity: Arity, label: &str| (name, arity, label.to_string());

        // Disjoint overloads — the shape `lookup` is FOR (`floor`@1/@2).
        assert!(
            ambiguous_arity_overloads(&[
                t("floor", Arity::Exact(1), "FloorOne"),
                t("floor", Arity::Exact(2), "FloorTwo"),
            ])
            .is_empty(),
            "an arity-disjoint overload pair is exactly what the registry supports"
        );
        // Same arity, DIFFERENT names: not an overload at all.
        assert!(
            ambiguous_arity_overloads(&[
                t("floor", Arity::Exact(1), "Floor"),
                t("ceil", Arity::Exact(1), "Ceil"),
            ])
            .is_empty(),
            "arity overlap only matters WITHIN a name group"
        );
        // Adjacent, non-overlapping ranges.
        assert!(
            ambiguous_arity_overloads(&[
                t("remap", Arity::Range(1, 2), "RemapNarrow"),
                t("remap", Arity::Range(3, 4), "RemapWide"),
            ])
            .is_empty(),
            "abutting ranges do not overlap"
        );

        // Variadic swallows every argc in its group.
        let variadic = ambiguous_arity_overloads(&[
            t("concat", Arity::Variadic, "ConcatAny"),
            t("concat", Arity::Exact(1), "ConcatOne"),
        ]);
        assert_eq!(variadic.len(), 1, "got {variadic:?}");
        assert!(
            variadic[0].contains("ConcatAny")
                && variadic[0].contains("ConcatOne")
                && variadic[0].contains("argc=1"),
            "the failure must name BOTH variants and the FIRST colliding argc \
             (1, not 0 — Exact(1) declines a zero-arg call): {variadic:?}"
        );

        // Two variadics — the case the `+1` probe bound exists for.
        assert_eq!(
            ambiguous_arity_overloads(&[
                t("concat", Arity::Variadic, "ConcatA"),
                t("concat", Arity::Variadic, "ConcatB"),
            ])
            .len(),
            1,
            "two Variadic rows under one name always collide"
        );

        // Overlapping ranges.
        let overlap = ambiguous_arity_overloads(&[
            t("offset", Arity::Range(1, 3), "OffsetLow"),
            t("offset", Arity::Range(3, 5), "OffsetHigh"),
        ]);
        assert_eq!(overlap.len(), 1, "got {overlap:?}");
        assert!(
            overlap[0].contains("argc=3"),
            "the first colliding argc must be reported: {overlap:?}"
        );

        // A Range that contains an Exact.
        assert_eq!(
            ambiguous_arity_overloads(&[
                t("offset", Arity::Range(2, 3), "OffsetRange"),
                t("offset", Arity::Exact(2), "OffsetExact"),
            ])
            .len(),
            1,
            "an Exact inside a Range is an overlap"
        );
    }

    /// The snake_case transform itself, pinned on the shapes the seed rows use
    /// — including the trailing-capital `ParseLengthR` case, which a naive
    /// implementation gets wrong.
    #[test]
    fn snake_case_transform_handles_the_seed_shapes() {
        assert_eq!(to_snake_case("ParseLength"), "parse_length");
        assert_eq!(to_snake_case("ParseLengthR"), "parse_length_r");
        assert_eq!(to_snake_case("VonMises"), "von_mises");
        assert_eq!(to_snake_case("PrincipalStresses"), "principal_stresses");
    }
}
