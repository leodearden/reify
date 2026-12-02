//! The compiler seam of the builtin-signature registry (task #6001 α,
//! `docs/prds/v0_6/builtin-signature-registry.md`).
//!
//! Three layers, deliberately separated:
//!
//! **(a) End-to-end cell types.** One `.ri` fixture binds all 7 α seed calls
//! and each cell's compile-time type is pinned. These pass BEFORE the swap
//! (via the legacy `is_parse_typed_fn` / `is_analysis_typed_fn` ladder arms)
//! and must still pass AFTER it — that is the point. They are the regression
//! pin proving the registry swap is type-preserving, NOT the RED signal.
//!
//! **(b) The registry path itself.** Asserted against
//! `reify_compiler::__registry_result_type_for_test`, the `test-support`-gated
//! shim over `builtin_registry::registry_result_type` — the crate's single
//! registry entry point. This layer is the RED signal: `builtin_registry.rs`
//! does not exist yet, so the binary does not compile.
//!
//! **(c) Argument forwarding.** One pin that a `Type::Field` argument crosses
//! the shim unmodified. The Field CONTRACT itself belongs to `reify-builtins`,
//! which pins it over the resolvers directly; replaying the matrix here would
//! make a signature change a three-file edit.
//!
//! Built on the `common::compile_with_stdlib_helper` template of
//! `analysis_stress_fn_compile.rs` (same `cell_type` helper, same
//! zero-Error-diagnostics precondition). Compiles WITH stdlib because
//! `parse_length_r`'s result type is the PRELUDE `Result<T,E>` (task #4035).
//!
//! LAYOUT: this is a module of the `harness_builtin_registry.rs` compile unit
//! (C1 contract, `tests/infra/test_harness_kloc_cap.sh`), not a standalone
//! `tests/*.rs` binary. `common` is therefore declared ONCE at that root and
//! imported here as `use crate::common::…` — a local `mod common;` would load
//! the same source twice in this unit (`clippy::duplicate_mod`).

use crate::common::compile_with_stdlib_helper;
use reify_compiler::__registry_result_type_for_test as registry_result_type;
use reify_core::{DimensionVector, Severity, Type};

/// `.ri` fixture binding every one of α's 7 seed builtins, so a single
/// compile pins the whole seed set's call-site typing.
///
/// The stress tensor is the same 3×3 uniaxial Pressure `matrix([[..Pa..]])`
/// used by `analysis_stress_fn_compile.rs`.
const SEED_TYPE_FIXTURE: &str = r#"
structure def RegistrySeedPins {
    let stress = matrix([[1.0e6Pa, 0.0Pa, 0.0Pa],
                         [0.0Pa, 0.0Pa, 0.0Pa],
                         [0.0Pa, 0.0Pa, 0.0Pa]])

    let pl   = parse_length("3mm")
    let plr  = parse_length_r("3mm")
    let vm   = von_mises(stress)
    let ms   = max_shear(stress)
    let ps   = principal_stresses(stress)
    let sf   = safety_factor(stress, 250.0e6Pa)
    let inv  = stress_invariants(stress)
}
"#;

/// Compile the fixture, asserting zero Error-severity diagnostics.
fn compile_fixture() -> reify_compiler::CompiledModule {
    let module = compile_with_stdlib_helper(SEED_TYPE_FIXTURE);
    let errs: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errs.is_empty(),
        "registry_seed_result_types fixture must produce no Error diagnostics; got: {errs:?}"
    );
    module
}

/// The `cell_type` of `member` on the `RegistrySeedPins` template.
fn cell_type(module: &reify_compiler::CompiledModule, member: &str) -> Type {
    let template = module
        .templates
        .iter()
        .find(|t| t.name == "RegistrySeedPins")
        .unwrap_or_else(|| panic!("RegistrySeedPins template not found"));
    template
        .value_cells
        .iter()
        .find(|c| c.id.member == member)
        .unwrap_or_else(|| {
            panic!(
                "cell '{}' not found on RegistrySeedPins; available: {:?}",
                member,
                template
                    .value_cells
                    .iter()
                    .map(|c| &c.id.member)
                    .collect::<Vec<_>>()
            )
        })
        .cell_type
        .clone()
}

fn scalar_pressure() -> Type {
    Type::Scalar {
        dimension: DimensionVector::PRESSURE,
    }
}

/// `Tensor{rank:2, n:3, quantity: Scalar<PRESSURE>}` — the compile-time type
/// of the fixture's `matrix([[..Pa..]])` stress tensor.
fn pressure_tensor() -> Type {
    Type::Tensor {
        rank: 2,
        n: 3,
        quantity: Box::new(scalar_pressure()),
    }
}

// ── (a) end-to-end: the task's named user-observable signal ──────────────────

/// The explicitly required α signal: `compile_source`'s result type for
/// `parse_length(...)` is `Option<Length>` — reached via the registry path
/// after the swap, via `parse_fn_result_type` before it, and identical either
/// way.
#[test]
fn parse_length_cell_type_is_option_length() {
    let module = compile_fixture();
    assert_eq!(
        cell_type(&module, "pl"),
        Type::Option(Box::new(Type::length())),
        "parse_length(...) must compile as Option<Length>"
    );
}

/// `parse_length_r(...)` types as the PRELUDE `Result<T,E>` (task #4035),
/// registered as `Type::Enum("Result")`.
#[test]
fn parse_length_r_cell_type_is_enum_result() {
    let module = compile_fixture();
    assert_eq!(
        cell_type(&module, "plr"),
        Type::Enum("Result".to_string()),
        "parse_length_r(...) must compile as Type::Enum(\"Result\")"
    );
}

/// `von_mises(stress)` / `max_shear(stress)` reduce a `Tensor<PRESSURE>` to
/// `Scalar<PRESSURE>` — NOT the first-arg `Tensor<PRESSURE>` fallback drift.
#[test]
fn von_mises_and_max_shear_cell_types_are_scalar_pressure() {
    let module = compile_fixture();
    for member in ["vm", "ms"] {
        assert_eq!(
            cell_type(&module, member),
            scalar_pressure(),
            "cell '{member}' must compile as Scalar<PRESSURE>"
        );
    }
}

/// `principal_stresses(stress)` types as `List(Scalar<PRESSURE>)`.
#[test]
fn principal_stresses_cell_type_is_list_scalar_pressure() {
    let module = compile_fixture();
    assert_eq!(
        cell_type(&module, "ps"),
        Type::List(Box::new(scalar_pressure())),
        "principal_stresses(...) must compile as List(Scalar<PRESSURE>)"
    );
}

/// `safety_factor(stress, 250.0e6Pa)` is dimensionless — pressure cancels.
#[test]
fn safety_factor_cell_type_is_dimensionless() {
    let module = compile_fixture();
    assert_eq!(
        cell_type(&module, "sf"),
        Type::dimensionless_scalar(),
        "safety_factor(...) must compile as Type::dimensionless_scalar()"
    );
}

/// `stress_invariants(stress)` types as the `StressInvariants` structure
/// declared in `crates/reify-compiler/stdlib/fea.ri`.
#[test]
fn stress_invariants_cell_type_is_structure_ref() {
    let module = compile_fixture();
    assert_eq!(
        cell_type(&module, "inv"),
        Type::StructureRef("StressInvariants".to_string()),
        "stress_invariants(...) must compile as StructureRef(\"StressInvariants\")"
    );
}

// ── (b) the registry path — the RED signal ───────────────────────────────────

/// Every α seed name resolves through `registry_result_type` at its real
/// arity, to exactly the type the legacy arms produced.
#[test]
fn registry_result_type_answers_every_seed_at_its_real_arity() {
    let t = pressure_tensor();

    assert_eq!(
        registry_result_type("parse_length", &[Type::String]),
        Some(Type::Option(Box::new(Type::length())))
    );
    assert_eq!(
        registry_result_type("parse_length_r", &[Type::String]),
        Some(Type::Enum("Result".to_string()))
    );
    assert_eq!(
        registry_result_type("von_mises", std::slice::from_ref(&t)),
        Some(scalar_pressure())
    );
    assert_eq!(
        registry_result_type("max_shear", std::slice::from_ref(&t)),
        Some(scalar_pressure())
    );
    assert_eq!(
        registry_result_type("principal_stresses", std::slice::from_ref(&t)),
        Some(Type::List(Box::new(scalar_pressure())))
    );
    assert_eq!(
        registry_result_type("safety_factor", &[t.clone(), scalar_pressure()]),
        Some(Type::dimensionless_scalar())
    );
    assert_eq!(
        registry_result_type("stress_invariants", std::slice::from_ref(&t)),
        Some(Type::StructureRef("StressInvariants".to_string()))
    );
}

/// A name α has not seeded must yield `None`, so the `expr.rs` ladder falls
/// through to the surviving legacy arms and the terminal first-arg fallback.
/// This is I-REG-3's pre-ω carve-out: the registry is authoritative for the
/// names it holds and silent about every other.
#[test]
fn registry_result_type_declines_unseeded_names() {
    let t = pressure_tensor();
    for name in ["sqrt", "volume", ""] {
        assert_eq!(
            registry_result_type(name, std::slice::from_ref(&t)),
            None,
            "{name:?} is not an α seed row — the registry must decline it so the \
             legacy ladder arms still see it"
        );
    }
}

/// **Arity-mismatch preservation — the byte-identical guard.**
///
/// The compiler ladder is arity-INSENSITIVE today: `is_parse_typed_fn` /
/// `is_analysis_typed_fn` gate on the NAME only, so an arity-mismatched call
/// still gets the family's result type. α must not change that, or a
/// mis-arity call would silently start typing through the terminal first-arg
/// fallback instead. Real arity diagnostics arrive with the first genuine
/// overload in τ-numeric.
#[test]
fn registry_result_type_is_arity_insensitive_like_the_legacy_arms() {
    let t = pressure_tensor();

    // Legacy: `analysis_fn_result_type("safety_factor", &[])` →
    // `Type::dimensionless_scalar()` (pinned by the deleted
    // `safety_factor_is_always_real` unit test).
    assert_eq!(
        registry_result_type("safety_factor", &[]),
        Some(Type::dimensionless_scalar()),
        "safety_factor at the WRONG arity must still answer — the ladder never \
         gated on argc"
    );

    // A 1-arg row called with 2 args still yields the 1-arg answer, computed
    // from arg0 exactly as the legacy resolver did.
    assert_eq!(
        registry_result_type("von_mises", &[t.clone(), t.clone()]),
        Some(scalar_pressure()),
        "von_mises at the WRONG arity must still reduce arg0"
    );
    assert_eq!(
        registry_result_type("stress_invariants", &[]),
        Some(Type::StructureRef("StressInvariants".to_string())),
        "stress_invariants with no args must still answer"
    );
    assert_eq!(
        registry_result_type("parse_length", &[]),
        Some(Type::Option(Box::new(Type::length()))),
        "parse_length with no args must still answer — its result is \
         arg-independent"
    );
}

/// **The ladder arm's cheap-miss guard is behaviour-neutral.**
///
/// `expr.rs`'s registry arm projects `compiled_args` into a `Vec<Type>` (an
/// allocation plus a deep `Type::clone` per argument) before it can ask
/// `registry_result_type` anything, so it guards that projection on
/// `registry_owns(name)` — a name-only test — and pays the projection only on
/// a hit. That is safe for exactly one reason: `registry_owns` is
/// `registry_result_type`'s OWN precondition, so a `false` there can never
/// suppress an answer the registry would otherwise have given.
///
/// This pins that implication in both directions it admits:
///
/// - Row-derived, never a restated list: every registered name outside the
///   Relation kind is `owns`, swept over `reify_builtins::rows()` so a name
///   added by a later τ is covered without touching this test. Relation rows
///   are declined by the seam on purpose; see
///   `relation_rows_are_not_typed_through_the_registry_seam`.
/// - `!owns(n)` ⇒ `registry_result_type(n, args) == None`, checked over the
///   unregistered names AND at several arities, since the guard drops the
///   argument types entirely.
///
/// The converse is not part of the precondition contract: an `ArgAware` row may
/// own a name and still legally decline the arguments it is handed. That no
/// registered row declines today is pinned separately, by
/// `registry_result_type_is_total_over_every_name_registry_owns`.
#[test]
fn registry_owns_is_exactly_registry_result_type_s_precondition() {
    use reify_compiler::__registry_owns_for_test as registry_owns;

    let t = pressure_tensor();
    let arg_shapes: [&[Type]; 3] = [&[], std::slice::from_ref(&t), &[t.clone(), t.clone()]];

    let typed_rows: Vec<_> = reify_builtins::rows()
        .iter()
        .filter(|r| r.binding != reify_builtins::BindingKind::Relation)
        .collect();
    assert!(
        !typed_rows.is_empty(),
        "premise guard: no non-Relation row exists, so the sweep asserts nothing"
    );
    for r in typed_rows {
        assert!(
            registry_owns(r.name),
            "registry row {:?} must be claimed by registry_owns — otherwise \
             expr.rs's guard skips the projection and the ladder falls through \
             to the first-arg fallback, silently mis-typing every call to it",
            r.name
        );
    }

    for name in ["sqrt", "volume", "envelope_von_mises", "transform3", ""] {
        assert!(
            !registry_owns(name),
            "{name:?} holds no registry row, so registry_owns must decline it"
        );
        for args in arg_shapes {
            assert_eq!(
                registry_result_type(name, args),
                None,
                "registry_owns({name:?}) is false, so registry_result_type must \
                 be None at every arity — the guard drops the argument types, so \
                 any answer here would be one expr.rs never asks for"
            );
        }
    }
}

/// **Past the guard, the registry always answers.**
///
/// For every name `registry_owns` claims, `registry_result_type` is `Some` at
/// every argument sequence (argc 0..=3) over the alphabet below. `expr.rs`'s
/// registry-arm comment relies on this: its `let Some(t)` failing is
/// unreachable today. This is the converse half that
/// `registry_owns_is_exactly_registry_result_type_s_precondition` leaves out.
///
/// Names are row-derived over `reify_builtins::rows()`, so a new row is swept
/// automatically. The alphabet is not: it must grow when a resolver reads an
/// argument type outside it.
#[test]
fn registry_result_type_is_total_over_every_name_registry_owns() {
    use reify_compiler::__registry_owns_for_test as registry_owns;

    let owned: std::collections::BTreeSet<&str> = reify_builtins::rows()
        .iter()
        .map(|r| r.name)
        .filter(|name| registry_owns(name))
        .collect();
    assert!(
        !owned.is_empty(),
        "premise guard: registry_owns claims no row, so the sweep asserts nothing"
    );
    assert!(
        reify_builtins::rows()
            .iter()
            .any(|r| registry_owns(r.name) && r.result.const_type().is_none()),
        "premise guard: no owned row is ArgAware, so the sweep reaches no resolver"
    );

    let field_of = |codomain: Type| Type::Field {
        domain: Box::new(Type::point3(Type::Scalar {
            dimension: DimensionVector::LENGTH,
        })),
        codomain: Box::new(codomain),
    };
    let string_tensor = Type::Tensor {
        rank: 2,
        n: 3,
        quantity: Box::new(Type::String),
    };
    let alphabet = [
        Type::String,
        Type::Plane,
        Type::Int,
        Type::dimensionless_scalar(),
        Type::List(Box::new(pressure_tensor())),
        scalar_pressure(),
        pressure_tensor(),
        Type::Matrix {
            m: 3,
            n: 3,
            quantity: Box::new(scalar_pressure()),
        },
        string_tensor.clone(),
        field_of(pressure_tensor()),
        field_of(Type::Matrix {
            m: 3,
            n: 3,
            quantity: Box::new(Type::Int),
        }),
        field_of(string_tensor),
        field_of(scalar_pressure()),
    ];

    let mut calls: Vec<Vec<Type>> = vec![Vec::new()];
    let mut frontier: Vec<Vec<Type>> = vec![Vec::new()];
    for _ in 0..3 {
        frontier = frontier
            .iter()
            .flat_map(|prefix| {
                alphabet.iter().map(move |t| {
                    let mut call = prefix.clone();
                    call.push(t.clone());
                    call
                })
            })
            .collect();
        calls.extend(frontier.iter().cloned());
    }

    let declined: Vec<String> = owned
        .iter()
        .flat_map(|name| calls.iter().map(move |args| (*name, args)))
        .filter(|(name, args)| registry_result_type(name, args).is_none())
        .map(|(name, args)| format!("{name}({args:?})"))
        .collect();
    assert!(
        declined.is_empty(),
        "registry_owns admitted these calls, so expr.rs's registry ladder arm \
         reached `let Some(t) = registry_result_type(..)` and fell through \
         SILENTLY to the arms below and the first-arg fallback. A declining \
         resolver is τ-numeric's `E_BuiltinArgShape` work (PRD §3 decision 5): \
         wire the diagnostic at that arm, then narrow this pin.\n{}",
        declined.join("\n")
    );
}

/// **Relation rows are declined by the compiler seam.**
///
/// expr.rs reaches the registry arm only after the relation, datum-constructor
/// and geometry-query arms have declined, and the seam does not look at argc.
/// If it answered for a relation name it would claim calls those arity-gated
/// arms deliberately decline — `offset(x)` at argc 1 would type as
/// `Relation` instead of reaching the first-arg fallback. Relation typing
/// stays in relation_signatures until S9 λ #8741 rewires it onto the rows.
#[test]
fn relation_rows_are_not_typed_through_the_registry_seam() {
    use reify_compiler::__registry_owns_for_test as registry_owns;

    let relation_rows: Vec<_> = reify_builtins::rows()
        .iter()
        .filter(|r| r.binding == reify_builtins::BindingKind::Relation)
        .collect();
    assert!(
        !relation_rows.is_empty(),
        "premise guard: no Relation row exists, so the sweep asserts nothing"
    );
    for r in relation_rows {
        assert!(
            !registry_owns(r.name),
            "Relation row {:?} must not be claimed by registry_owns",
            r.name
        );
        for argc in 0..=4 {
            assert_eq!(
                registry_result_type(r.name, &vec![Type::Plane; argc]),
                None,
                "Relation row {:?} must not be typed through the registry seam \
                 at argc {argc}",
                r.name
            );
        }
    }

    assert_eq!(
        registry_result_type("offset", &[Type::Plane]),
        None,
        "`offset(plane)` at argc 1 must keep reaching expr.rs's first-arg \
         fallback, as before the relation rows existed; relation typing stays \
         in relation_signatures until S9 λ #8741"
    );
}

// ── (c) #6577's Field-argument contract reaches the resolver ────────────────
//
// Carried onto the registry surface when α merged main forward and resolved
// `analysis_signatures.rs` as DELETE: main had taught `analysis_fn_result_type`
// a Field prelude (task #6577) inside the very file α deletes, so the registry
// must reproduce it or the merge silently regresses that task.
//
// The CONTRACT — which argument shape yields which `Field` answer, per name and
// per arity — is pinned once, where it is implemented: `reify-builtins`'
// `resolvers.rs` and `registry.rs` unit tests. The end-to-end witness is
// `harness_geometry_solver::solver_elastic_static_stdlib_compile`'s
// `von_mises_over_solver_stress_field_types_as_pressure_field`. What is
// seam-specific, and therefore pinned HERE, is only that this crate's shim
// hands the argument types to the resolver unmodified — a `Field` argument in,
// the resolver's `Field` answer out.

/// A `Type::Field` argument survives the seam intact.
///
/// `registry_result_type` forwards `args` verbatim into the row's `ArgAware`
/// resolver, so the resolver's Field answer arrives unreduced. A `Scalar` here
/// would be a kind lie, not merely a dimension slip: eval hands back a
/// `Value::Field`, and `value_type_kind_matches`
/// (`crates/reify-eval/src/lib.rs:330`) maps that onto `Type::Field` alone.
#[test]
fn registry_result_type_forwards_a_field_argument_to_the_resolver_unmodified() {
    let domain = Type::point3(Type::Scalar {
        dimension: DimensionVector::LENGTH,
    });
    let stress_field = Type::Field {
        domain: Box::new(domain.clone()),
        codomain: Box::new(pressure_tensor()),
    };

    assert_eq!(
        registry_result_type("von_mises", std::slice::from_ref(&stress_field)),
        Some(Type::Field {
            domain: Box::new(domain),
            codomain: Box::new(scalar_pressure()),
        }),
        "von_mises(Field<D, Tensor<2,3,Pressure>>) must type as \
         Field<D, Scalar<Pressure>> — task #6577's contract, reached through \
         the compiler's registry seam"
    );
}

// ── `RepresentationWithin` is a Bool constraint verb (#7035, τ8) ────────────

/// `RepresentationWithin(subject, bound)` is typed `Bool` through its registry
/// row, so a constraint written with it is a `Bool` and draws no
/// non-Bool-constraint warning. Before the row, the first-arg fallback typed
/// the call as its subject's structure.
#[test]
fn representation_within_is_typed_bool_through_the_registry() {
    assert_eq!(
        registry_result_type(
            "RepresentationWithin",
            &[Type::StructureRef("S".to_string()), Type::length()],
        ),
        Some(Type::Bool),
        "RepresentationWithin(S, Length) types Bool through the registry seam"
    );

    let module = compile_with_stdlib_helper(
        "structure S { param r : Length = 1mm }\n\
         structure C {\n    param subject : S\n    constraint RepresentationWithin(subject, 1mm)\n}\n",
    );
    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "the RepresentationWithin fixture compiles with no Error diagnostics: {errors:#?}"
    );
    let template = module
        .templates
        .iter()
        .find(|t| t.name == "C")
        .unwrap_or_else(|| panic!("template C not found"));
    let [constraint] = template.constraints.as_slice() else {
        panic!(
            "template C compiles exactly its one constraint; got {:#?}",
            template.constraints
        );
    };
    assert_eq!(
        constraint.expr.result_type,
        Type::Bool,
        "a RepresentationWithin constraint compiles to a Bool"
    );
}
