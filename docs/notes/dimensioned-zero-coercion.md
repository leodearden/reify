# Dimensioned-zero coercion — the `DIMENSIONED-ZERO CONVENTION` referenced from stdlib

**Task #6038 | 2026-09-02** — supersedes the stale esc-3115-112 rationale (`task #3115`).

Operational digest for the syntactic-zero operand coercion landed by **task-4485/β**.
Implementation authority is `coerce_zero_operand`'s rustdoc in
`crates/reify-compiler/src/expr.rs` (with `type_compat::is_syntactic_zero_literal`); design
authority is `docs/prds/v0_6/type-hygiene.md` §3 decision 4 (the contract section is §7.2
"Polymorphic-zero contract (compile-time literal rewrite)"). This note exists so the stdlib `.ri` comments that lean on the mechanism can
point at a **stable path** rather than at one structure's constraint comment — the previous
canonical statement lived inside `StepForce.magnitude > 0N` in `modal_analysis.ri`, and renaming
or deleting `StepForce` would have silently broken six pointers.

---

## The rule

In **comparison / additive operand position** a zero adopts the *sibling* operand's **type** at
compile time, before the dimension guard and type inference run. Concretely, `coerce_zero_operand`
fires when one operand is a syntactic zero (or `const_folds_to_zero`) whose compiled type is
dimensionless, and rewrites it according to the sibling's compiled type:

- `Type::Scalar{D}` with non-dimensionless `D` → the dimensioned literal `Scalar<D>(0.0)`;
- `Type::TypeParam` (a generic purpose subject's member such as `subject.width`, or a generic fn
  param), whose kind is known only at run time → `sibling * 0`, i.e. whatever zero the existing
  `eval_mul` makes of the sibling's runtime value: `Scalar<m>(0)` for a Length, `Int(0)` for an
  Int; a zero aggregate for a Vector, Point, Tensor, Direction or Complex; Undef for any other
  value (a String, Bool, Enum or structure instance);
- any other type → the zero is left unchanged.

The `TypeParam` arm is task #10398's fix, option (a): a compile-time rewrite. The value layer is
untouched because type-hygiene PRD §3 decision 4 bounds the polymorphic zero to a compile-time
rewrite, so `eval_cmp` / `eval_eq` and `dimensions_incomparable` (the single comparability rule
since task 10027) are unchanged. Its consequences:

- the sibling subtree is evaluated twice (evaluation is pure);
- a non-numeric `TypeParam` sibling compared with `0` still has no verdict, and its refusal names
  the `*` (`subject.label > 0` against a String reports "`*` is undefined for these operands:
  String, Int");
- an Enum `TypeParam` sibling's `== 0` is now that refusal rather than `false`;
- an aggregate `TypeParam` sibling adopts in additive position (`subject.v + 0` is `v`;
  `subject.p - 0` is a Vector); for a Point only `-` adopts (`p + 0` stays Undef), and a
  Direction never does; comparisons against an aggregate still refuse. Type-hygiene PRD §3
  decision 4 states this widening as the rule of record (confirmed by Leo, esc-10746-2).

For a CONCRETE sibling the zero is left as written (the `_ => zero` arm of
`zero_adopting_sibling`). In a comparison against a concrete aggregate that is the operand-kind
guard error `E_CmpOperandKind` (`emit_comparison_operand_diagnostics`). In additive position a
`Direction` sibling (`direction_operators::add_sub_direction_reject`) or a dimensioned `Complex`
sibling (`type_compat::add_sub_dimensioned_complex_reject`) is `E_ArithOperandKind`; a concrete
`Vector`/`Point`/`Tensor` `v + 0` compiles with no diagnostic and evaluates to Undef, because no
Add/Sub operand guard covers those kinds, `infer_binop_type`'s Add/Sub arm types the result as
the left operand, and `eval_add`/`eval_sub` have no aggregate-vs-Int arm. A concrete Enum's
`== 0` is a defined `false` (`is_equatable_kind` accepts Enum and Int; `eval_eq` answers `false`
for Enum vs non-Enum).

It covers:

| Axis | Coverage | Why |
|---|---|---|
| Literal form | `0`, `0.0`, and negated `-0` / `-0.0`; also constant-folded zeros such as `1 - 1` | `is_syntactic_zero_literal` recurses through the `UnOp{"-"}` wrapper; `const_numeric_value` catches the folded case |
| Dimension family | every family — base, compound-product, compound-quotient | the gate is dimension-agnostic; it copies `D` off the sibling |
| Operator | `Lt Le Gt Ge Eq Ne Add Sub`, and every pair of a chained comparison (`0 < x < 10mm`) | the `matches!` gate in `compile_binop`, plus a call per pair in its chained-comparison desugaring; both run BEFORE `infer_binop_type` |
| Operand order | both | two symmetric arms in `coerce_zero_operand` |
| Sibling shape | any expression whose COMPILED TYPE is one [The rule](#the-rule) rewrites against, `CompiledExprKind::IndexAccess` included — and BOTH the member-access form (`material.density`) and the subscript form (`moi_principal[0]`) lower to that one node kind, as `assert_density_positive_constraint_present` in `crates/reify-compiler/tests/harness_geometry_solver/structural_physical_tests.rs` shows by destructuring `material.density` as `IndexAccess { object: ValueRef("material"), index: Literal(String("density")) }` | the rewrite keys on that type, not on the sibling's expression shape |

**Consequence.** A dimensioned RHS literal is never *required* in this position. `magnitude > 0N`
and `magnitude > 0` compile to the same thing, and the compiled RHS is dimensioned by the time
`eval_cmp` checks dim-equality at runtime either way. Where the stdlib keeps the dimensioned form
(`0N`, `0Hz`, `0kg`, `0kg/m^3`, `0.0V/m`, `0 * 1N * 1s`) it is a **readability convention**, not a
requirement.

## Where the rule does NOT reach

The discriminator for this section: a true non-reach is a property of the **compiler** — the
rewrite *cannot* fire. A site that merely declines to depend on the rewrite is a property of one
**call site**, and belongs in the next section.

- **Non-zero literals are never coerced.** `resistivity < 0.0001` really is a compile error
  (`Scalar[m^3·kg·s^-3·A^-2]` vs `Real`), so `materials_electrical.ri`'s `trait Conductive` bound
  genuinely needs its `ohm*m`. This is the load-bearing distinction the sweep preserves.
- **Param defaults.** `coerce_zero_operand` is called only from `compile_binop` (a single operator
  or a chained-comparison pair), so the rewrite never reaches a param default:
  `param phase : Angle = 0` is rejected (`ParamDefaultTypeMismatch`), and the diagnostic does not
  rewrite the stored dimensionless default. `= 0deg` is the spelling — see the `HarmonicForce.phase : Angle = 0deg` note in
  `modal_analysis.ri`.
- **`Type::ScalarParam` siblings.** A dimension-generic fn param (`x : Scalar<Q>`) is neither a
  concrete `Scalar` nor a `TypeParam`, so `x > 0` inside such a body keeps a dimensionless zero.
  Owned by #7837.

## Sites that deliberately do not rely on it

- **`structural_physical.ri`'s `trait Rigid` PD constraint.** The coercion DOES reach an
  `IndexAccess` operand. Measured: with `param moi : Tensor<2,3,MomentOfInertia>` and
  `let eig = eigenvalues(moi)`, `constraint eig[0] > 0` compiles with ZERO error diagnostics, while
  `constraint eig[0] > 1m` errors `dimension mismatch in comparison: Scalar[m^2·kg] vs Scalar[m]`
  (the mismatch arm is what makes the clean compile a measurement: it proves the operand really
  typed as a dimensioned `Scalar`). So `moi_principal[0] > 0.0 * 1kg * 1m * 1m` keeps its
  dimensioned RHS by **choice**, exactly as the `0N` / `0kg` sites above do.

  No shape-based carve-out is expressible in the first place: `coerce_zero_operand`
  (in `crates/reify-compiler/src/expr.rs`) gates ONLY on the sibling's compiled `result_type`
  — it never inspects the sibling's expression shape.
  Stating this once is the point: the earlier version of this note filed the subscript form as a
  place the rule "does NOT reach" while the table above filed the member-access form as covered,
  and the two are the same node kind.

## Why a clean compile is a real signal (and when it is not)

A "no error diagnostics" probe is only evidence that the zero WAS coerced if the same shape with a
*mismatched* operand would have errored. Two guards make that true:

- Scalar-vs-Scalar with differing dimensions → `DiagnosticCode::DimensionMismatch`.
- Dimensioned `Scalar` vs non-dimensionless `Int` → an "incompatible types in comparison" error
  (note: **no `code`** is attached on this arm, so assert on the message, not on a
  `DiagnosticCode`).

Both live in `emit_comparison_operand_diagnostics`. So a regressed coercion is **loud**, not a
silent degradation to `Satisfaction::Indeterminate`.

**The trait-body vacuity condition — measured, task #6038 amendment pass.** A trait body compiled with
**NO conformer** is not dimension-checked at all: `trait T { param material : Material; constraint
material.density > 1m }` yields *zero* diagnostics. Add a conformer and the same body emits
`DimensionMismatch`. So the vacuity condition is precisely *trait body with no conformer* — a
trait-body probe written **with** a conformer is fully checkable at compile level, and is pinned
that way.

**`TypeParam` siblings are never checked at compile time.** `emit_comparison_operand_diagnostics`
returns early on a `Type::TypeParam` operand (PRD §3 decision 6, guard gradualism), so a clean
compile proves nothing for a generic purpose subject's member. Its pins evaluate the compiled
constraint instead.

## Test pins

| Level | File | What it pins |
|---|---|---|
| Compile | `crates/reify-compiler/tests/harness_type_checking/polymorphic_zero_tests.rs` | operand/operator/dimension/shape breadth, including trait-body-with-conformer and both `IndexAccess` forms — `member_access_lhs_gt_zero_no_error` and `index_access_subscript_gt_zero_no_error` — each with its `*_mismatched_non_zero_still_errors` non-vacuity guard |
| Compile (`TypeParam` siblings) | `crates/reify-compiler/tests/harness_type_checking/polymorphic_zero_tests.rs`, section "TypeParam siblings (task 10398)" | evaluates the compiled purpose constraint: `subject.width > 0`, `0 < subject.width`, `== 0` and `+ 0` decide in the member's dimension; `subject.label > 0` against a String stays Undef |
| Compile (chained) | same file, section "Chained comparisons" | `0 < len < 10mm` compiles clean, with `1 < len < 10mm` erroring as its non-vacuity guard; `0 < subject.width < 10mm` evaluates in the member's dimension |
| Compile (vacuity carve-out) | `crates/reify-compiler/tests/harness_traits/trait_body_deferred_check_tests.rs` | `trait_body_without_conformer_is_not_dimension_checked` — the conformer-less carve-out pin, paired with its conformed non-vacuity guard and a fires-on-the-defect control |
| Compile (negatives) | `crates/reify-compiler/tests/harness_type_checking/comparison_operand_guard_tests.rs` | the guards that make a clean compile meaningful |
| Eval | `crates/reify-eval/tests/polymorphic_zero_eval.rs` | `Satisfaction::Satisfied` at runtime, incl. compound dimensions |
| CLI | `crates/reify-cli/tests/harness_cli_surface/cli_check_operation_refused.rs`, `bare_zero_*` | a bare `0` against a purpose subject's member (single and chained) or a generic fn param reports OK (exit 0) and, for a negative width, VIOLATED: checked, not refused |
| Eval (trait bodies) | `crates/reify-eval/tests/harness_engine/polymorphic_zero_trait_eval.rs` | the runtime satisfaction signal for the two trait-body stdlib sites — `Satisfied` vs `Violated`, which no compile pin can express |

## Stdlib sites pointing here

`modal_analysis.ri` (`StepForce.magnitude`, `ImpulseForce.impulse`, `HarmonicForce.amplitude` /
`.frequency`), `dynamics.ri` (`MassProperties.mass >= 0kg`), `trajectory.ri`
(`ZVShaper.target_frequency`), `structural_physical.ri` (`trait Physical`, `trait Flexible`),
`materials_electrical.ri` (`trait Insulating`).
