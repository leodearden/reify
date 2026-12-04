# Reify Standard Library Reference

**Version:** 0.1
**Date:** 2026-03-13
**Status:** Draft
**Companion to:** Reify Language Specification v0.1

---

This document is the complete API reference for the Reify standard library. It is a companion to the Reify Language Specification, which defines the core language. The prelude (automatically imported into every module) is defined in the language specification (Section 7.6). This document covers all `std.*` modules beyond the prelude.

Many standard-library traits (e.g. `Sealed`, `MaterialSpec`, geometry traits in §3.10) appear as bounds on `auto:` type parameters. For the resolution algorithm — per-parameter BFS, cap of 10 candidates, lexicographic tiebreak by FQN, and deferral of cross-parameter backtracking to v0.2 — see `docs/auto-type-param-resolution.md`.

---

## Module Overview

```
std
  prelude
  math
    numeric
    trig
    linalg
    complex
  units
    dimensions
    si
    imperial
    constants
  geometry
    constructors
    primitive
    compound
    boolean
    modify
    sweep
    transform
    pattern
    query
    traits
  structural
    traits
  ports
    mod.ri
    mechanical
    electrical
    thermal
    fluid
  materials
    mod.ri
    mechanical
    thermal
    electrical
    optical
    chemical
  tolerancing
    dimensional
    geometric
    surface
  process
    mod.ri         // Process trait, categories
    dfm            // DFMRule trait
  io
    mod.ri         // Source, Sink, Input, Buy, Output, Discard
    formats        // STEP, STL, 3MF, Display, PointCloud
  analysis
    mod.ri         // Analysis trait
    stress         // von_mises, principal_stresses, safety_factor
    result         // AnalysisResult trait
  fields
    mod.ri         // Field<D,C>
    interpolation  // constant_field, fn_field, from_samples
    spatial        // compose, sample, restrict, differential operators
  determinacy
    mod.ri         // determined(), constrained(), undetermined()
    purposes       // design_review, simulation_ready
  mechanism
    joints       // Prismatic, Revolute, Coupling, transform_at
    builder      // mechanism(), .body() chaining, closed-chain detection
    snapshot     // snapshot(), bodies(), transform_of(), center_of_mass(), bounding_box()
    sweep        // sweep(), sweep_grid()
    query        // interferes(), interferes_with(), min_clearance()
  result
    mod.ri         // Result<T,E>, unwrap_or, is_ok, is_err, or_else, map_err, ok_or
  fea              // StressInvariants — result of stress_invariants()
  solver
    elastic        // ElementOrder, ElasticOptions, ElasticResult, solve_elastic_static (§16)
```

---

## 1. `std.math`

### 1.1 `std.math.numeric`

```
fn abs<Q: Dimension>(x: Scalar<Q>) -> Scalar<Q>
fn min<Q: Dimension>(a: Scalar<Q>, b: Scalar<Q>) -> Scalar<Q>
fn max<Q: Dimension>(a: Scalar<Q>, b: Scalar<Q>) -> Scalar<Q>
fn clamp<Q: Dimension>(x: Scalar<Q>, lo: Scalar<Q>, hi: Scalar<Q>) -> Scalar<Q>
fn lerp<Q: Dimension>(a: Scalar<Q>, b: Scalar<Q>, t: Real) -> Scalar<Q>
fn remap(x: Real, from_lo: Real, from_hi: Real, to_lo: Real, to_hi: Real) -> Real
fn sqrt<Q: Dimension>(x: Scalar<Q>) -> Scalar<Q^(1/2)>   // Compiler signature (math_signatures.rs) + eval-time DimensionVector::root(2) (numeric.rs)
fn pow(base: Real, exp: Real) -> Real                      // Dimensionless only; use the `^` operator for dimensioned integer powers
fn log(x: Real) -> Real
fn log10(x: Real) -> Real
fn exp(x: Real) -> Real
fn sign<Q: Dimension>(x: Scalar<Q>) -> Real
fn floor(x: Real) -> Int
fn ceil(x: Real) -> Int
fn round(x: Real) -> Int
fn mod(x: Int, y: Int) -> Int
```

**Dimensional `sqrt`:** `sqrt` propagates dimension via a compiler signature wired in `math_signatures.rs` (halves each exponent to produce `Q^(1/2)`) plus eval-time `DimensionVector::root(2)` in `numeric.rs` — it is not a free-standing compiler intrinsic. `pow` is dimensionless-only (it always returns `Real`; see `numeric.rs:88`). Dimensioned integer powers are handled by the `^` operator (`eval_pow` in `reify-expr`, tasks 3805/4106), not by `pow`. `pow` with non-integer exponents is restricted to dimensionless in v0.1.

### 1.2 `std.math.trig`

```
fn sin(x: Angle) -> Real
fn cos(x: Angle) -> Real
fn tan(x: Angle) -> Real
fn asin(x: Real) -> Angle
fn acos(x: Real) -> Angle
fn atan(x: Real) -> Angle
fn atan2<Q: Dimension>(y: Scalar<Q>, x: Scalar<Q>) -> Angle
fn sinh(x: Real) -> Real
fn cosh(x: Real) -> Real
fn tanh(x: Real) -> Real
```

Trig functions take `Angle` (not `Real`), enforcing the 8th-dimension distinction.

**`Real` vs `Dimensionless` — style guide:** `Real` and `Dimensionless` are the same type (`Scalar<Dimensionless>` at the type layer); both spellings are interchangeable everywhere. The project convention is connotation-only:
- Use `Real` for plain numbers — trig results (`sin` → `Real`), math-constant returns, and quantities that are conceptually just numbers with no physical-ratio meaning.
- Use `Dimensionless` for physical/derived ratios — strain (`ΔL/L`), unit-vector components (`Length/Length`), efficiency (`Power_out/Power_in`), and similar quantities where the "dimensionless" origin is meaningful.

Neither spelling is wrong. The distinction is documentation intent, not type enforcement.

### 1.3 `std.math.linalg`

```
fn dot<N: Nat, Q1: Dimension, Q2: Dimension>(a: Vector<N,Q1>, b: Vector<N,Q2>) -> Scalar<Q1*Q2>
fn cross<Q1: Dimension, Q2: Dimension>(a: Vector<3,Q1>, b: Vector<3,Q2>) -> Vector<3, Q1*Q2>
fn normalize<N: Nat, Q: Dimension>(v: Vector<N,Q>) -> Vector<N, Dimensionless>
fn magnitude<N: Nat, Q: Dimension>(v: Vector<N,Q>) -> Scalar<Q>
fn determinant<N: Nat, Q: Dimension>(m: Matrix<N,N,Q>) -> Scalar<Q^N>
                                                  // any N via dense LA (nalgebra); singular → det ≈ 0
fn inverse<N: Nat, Q: Dimension>(m: Matrix<N,N,Q>) -> Matrix<N,N,Q^(-1)>
                                                  // any N via dense LA (nalgebra); singular → Undef
fn transpose<M: Nat, N: Nat, Q: Dimension>(m: Matrix<M,N,Q>) -> Matrix<N,M,Q>
fn outer<N: Nat, M: Nat, Q1: Dimension, Q2: Dimension>(a: Vector<N,Q1>, b: Vector<M,Q2>) -> Matrix<N,M,Q1*Q2>
fn trace<N: Nat, Q: Dimension>(m: Matrix<N,N,Q>) -> Scalar<Q>
fn eigenvalues<N: Nat, Q: Dimension>(m: Matrix<N,N,Q>) -> List<Scalar<Q>>
                                                  // real spectrum only; returns Undef when any eigenvalue is non-real (documented, not silent)

// Added in v0.6 (task γ)
fn complex_eigenvalues<N: Nat, Q: Dimension>(m: Matrix<N,N,Q>) -> List<Complex<Q>>
                                                  // general complex spectrum, any N (matrix.rs:248-287)

// Added in v0.6 (task α) — construction
fn vec<N: Nat, Q: Dimension>(list: List<Scalar<Q>>) -> Vector<N,Q>
                                                  // N inferred from list length
fn matrix<M: Nat, N: Nat, Q: Dimension>(rows: List<List<Scalar<Q>>>) -> Tensor<2,M,N,Q>
                                                  // rank-2 (M rows × N cols) only; construct.rs:40-43
fn diag<N: Nat, Q: Dimension>(list: List<Scalar<Q>>) -> Tensor<2,N,N,Q>
                                                  // N×N diagonal matrix; N inferred from list length
fn identity(n: Int) -> Tensor<2,N,N,Dimensionless>  // N = n (runtime value)
                                                  // N×N identity matrix

// Direction overloads (§3.1)
fn dot(a: Direction, b: Direction) -> Real        // the cosine of the angle between them
fn cross(a: Direction, b: Direction) -> Vector3<Dimensionless>
                                                  // not normalised; dir(cross(a, b)) for a unit normal
fn normalize(d: Direction) -> Direction           // identity: a Direction is already unit
```

Among the linalg functions, a `Direction` (§3.1) is accepted only by these three overloads and `vector(d)`. `magnitude(d)`, `d + x`, `d - x`, `d * d`, and `dot` / `cross` with one Direction and one vector operand are compile errors whose message ends `write vector(d)`: convert explicitly, then do vector algebra on the result.

`determinant` and `inverse` evaluate for any N via dense linear algebra (nalgebra, task β); they are not limited to 2×2 or 3×3. `eigenvalues` returns the real spectrum `List<Scalar<Q>>` for symmetric or near-real matrices; if any eigenvalue has a non-negligible imaginary part the function returns `Undef` (not a silent projection). Use `complex_eigenvalues` (v0.6) for the full complex spectrum.

`vec`, `matrix`, `diag`, and `identity` (v0.6, task α) build `Vector`/`Tensor` values from list literals (see `construct.rs`). `matrix` is rank-2 only (M×N); use `vec` for rank-1 vectors. Type signatures follow the frozen contract in PRD §3.

### 1.4 `std.math.complex`

```
Complex<Q: Dimension>:
    re : Scalar<Q>
    im : Scalar<Q>

fn complex<Q>(re: Scalar<Q>, im: Scalar<Q>) -> Complex<Q>
fn real<Q>(c: Complex<Q>) -> Scalar<Q>
fn imag<Q>(c: Complex<Q>) -> Scalar<Q>
fn conjugate<Q>(c: Complex<Q>) -> Complex<Q>
fn complex_magnitude<Q>(c: Complex<Q>) -> Scalar<Q>
fn phase<Q>(c: Complex<Q>) -> Angle

// Added in v0.6 (task ζ)
fn abs<Q>(c: Complex<Q>) -> Scalar<Q>           // modulus; alias of complex_magnitude
                                                  // returns Real when Q is Dimensionless
fn arg<Q>(c: Complex<Q>) -> Angle               // argument (phase angle); alias of phase
fn complex_div<Q1,Q2>(a: Complex<Q1>, b: Complex<Q2>) -> Complex<Q1/Q2>
                                                  // also the `/` operator on Complex values
fn complex_exp(c: Complex<Dimensionless>) -> Complex<Dimensionless>
                                                  // dimensionless only; returns Undef on dimensioned input
fn complex_sqrt(c: Complex<Dimensionless>) -> Complex<Dimensionless>
                                                  // principal root; dimensionless only
fn complex_pow<Q>(c: Complex<Q>, n: Int) -> Complex<Q^n>
                                                  // integer exponent; any dimension
```

**Imaginary-literal sugar.** `4.1j` and `3 + 4j` desugar to a DIMENSIONLESS `Complex`
(spec D2/D6). Dimensioned complex values are built via the `complex(re, im)` constructor,
e.g. `complex(50ohm, -30ohm)` → `Complex<Resistance>`.

The spec names for `abs` and `arg` are *modulus* and *argument* respectively.
`std.math.complex` is a documentation module — there is no `complex.ri` file to import.

---

## 2. `std.units`

### 2.1 `std.units.dimensions`

34 named dimension aliases (see Section 3.2).

### 2.2 `std.units.si`

Complete SI base units (`m`, `kg`, `s`, `A`, `K`, `rad`, `mol`, `cd`) with all SI prefixes (quecto through quetta). Derived units include: `N`, `J`, `W`, `Pa`, `V`, `ohm`, `S`, `F`, `H`, `Wb`, `T`, `Hz`, `rpm`, `rad_per_s`, `Pa_s`, `lm`, `lx`, `Bq`, `Gy`, `Sv`, `eV`, `bar`, `mbar`, with all common prefixes. The bare, un-prefixed `A`, `mol`, and `cd` resolve as unit literals (e.g. `1A`, `1mol`, `1cd`); previously only their prefixed forms (`mA`/`kA`, `mmol`, `mcd`) were available. They are declared in `std.units`, so they also compose in compound units (`1A^2`, `2mol/m^3`, `5cd/m^2`).

Temperature offset: `degC : Temperature offset 273.15K`

### 2.3 `std.units.imperial`

Minimal set: `in` (= 25.4mm), `ft`, `thou`, `yd`, `lb`, `oz`, `lbf`, `psi`, `ksi`, `degF`, `fl_oz`, `gal`.

### 2.4 `std.units.constants`

**Dimensionless math constants** — compiler builtins, bare identifiers of type `Real` (usable directly in expressions, e.g. `2 * pi`, `tau`, `e`):

```
pi  : Real  -- ≈ 3.141592653589793  (std::f64::consts::PI)
tau : Real  -- ≈ 6.283185307179586  (std::f64::consts::TAU; 2·π)
e   : Real  -- ≈ 2.718281828459045  (std::f64::consts::E; Euler's number)
```

**Dimensionful physical constants** — zero-arg functions; the return type carries the dimension:

```
fn STANDARD_GRAVITY()          -> Acceleration       -- 9.80665 m/s²             (BIPM/CGPM 1901)
fn SPEED_OF_LIGHT()            -> Velocity           -- 299792458 m/s             (SI exact, 1983)
fn BOLTZMANN_CONSTANT()        -> HeatCapacity       -- 1.380649e-23 J/K          (2019 SI exact)
fn AVOGADRO_CONSTANT()         -> InverseAmount      -- 6.02214076e23 mol⁻¹       (2019 SI exact)
fn PLANCK_CONSTANT()           -> Action             -- 6.62607015e-34 J·s        (2019 SI exact)
fn STEFAN_BOLTZMANN_CONSTANT() -> StefanBoltzmannDim -- 5.670374419e-8 W·m⁻²·K⁻⁴ (CODATA 2018)
fn VACUUM_PERMITTIVITY()       -> Permittivity       -- 8.8541878128e-12 F/m      (CODATA 2018)
fn VACUUM_PERMEABILITY()       -> Permeability       -- 1.25663706212e-6 H/m      (CODATA 2018)
fn MOLAR_GAS_CONSTANT()        -> MolarGasConstant   -- 8.314462618 J·mol⁻¹·K⁻¹  (2019 SI exact; R = N_A·k_B)
fn ELEMENTARY_CHARGE()         -> Charge             -- 1.602176634e-19 C         (2019 SI exact)
```

Reify has no top-level `const`; dimensionful values carry their dimension via the zero-arg function's return type, while dimensionless math constants (`pi`, `tau`, `e`) are bare compiler builtins.

**Pressure-power aliases.** `units.ri` declares two more `pub type` aliases in its physical-constants alias block, alongside the constants' return-type aliases. They name powers of pressure that have no standard named quantity, so the names are positional: the digit is the exponent. Both are usable from user code.

```
pub type Pressure2 = Pressure * Pressure     // Pa²  — StressInvariants.i2 (§15)
pub type Pressure3 = Pressure2 * Pressure    // Pa³  — StressInvariants.i3 (§15)
```

`Pressure3` chains through `Pressure2` because a type-alias right-hand side admits neither `^` nor parentheses (the same grammar limit that makes `StefanBoltzmannDim` spell T⁴ as four repeated factors).

---

## 3. `std.geometry`

### 3.1 `std.geometry.constructors` (in prelude)

```
fn point2<Q: Dimension>(x: Scalar<Q>, y: Scalar<Q>) -> Point2<Q>
fn point3<Q: Dimension>(x: Scalar<Q>, y: Scalar<Q>, z: Scalar<Q>) -> Point3<Q>
fn vec2<Q: Dimension>(x: Scalar<Q>, y: Scalar<Q>) -> Vector2<Q>
fn vec3<Q: Dimension>(x: Scalar<Q>, y: Scalar<Q>, z: Scalar<Q>) -> Vector3<Q>

fn orient_axis_angle(axis: Direction, angle: Angle) -> Orientation<3>
fn orient_quaternion(w: Real, x: Real, y: Real, z: Real) -> Orientation<3>
fn orient_euler(convention: EulerConvention, a: Angle, b: Angle, c: Angle) -> Orientation<3>
fn orient_basis(x_axis: Direction, y_axis: Direction, z_axis: Direction) -> Orientation<3>
fn orient_look_at(forward: Direction, up: Direction) -> Orientation<3>
let orient_identity : Orientation<3>

fn frame3(origin: Point3<Length>, basis: Orientation<3>) -> Frame<3>
let frame3_identity : Frame<3>
fn transform3(rotation: Orientation<3>, translation: Vector3<Length>) -> Transform<3>
let transform3_identity : Transform<3>

fn project(point: Point3<Length>, to: Frame<3>) -> Point3<Length>
fn project(vector: Vector3<Length>, to: Frame<3>) -> Vector3<Length>

enum EulerConvention { XYZ, XZY, YXZ, YZX, ZXY, ZYX,   // Tait-Bryan
                       XYX, XZX, YXY, YZY, ZXZ, ZYZ }  // proper / classic Euler
```

**Implementation status (2026-07, `docs/prds/geometry-transforms-frames-projection.md`):** `project` (both the point and vector overloads), `orient_look_at`, and the qualified-enum-value path for `EulerConvention` are implemented by this PRD.

**What a convention names:** the three angles rotate about the named **body** axes, in the named order, composed intrinsically as `q = q_a · q_b · q_c`. The twelve conventions fall into two families that differ in where they break. **Tait-Bryan** (three distinct axes, e.g. `XYZ`) is singular where the middle angle reaches ±90°; **proper/classic Euler** (first axis repeated as third, e.g. `ZXZ`) is singular where the middle angle reaches 0 or π. So the choice is not cosmetic: it places the gimbal-lock locus somewhere different, and the right convention is the one whose singularity your mechanism never visits.

**Qualified `EulerConvention` values only:** the convention argument must be a qualified enum value (`EulerConvention.XYZ`). A **bare** unqualified variant (`XYZ` alone) is not resolved and evaluates to `Undef`. A `String` is no longer accepted in any spelling — the lowercase-string path (`"xyz"`) and its case-sensitivity trap were removed in task #6082, and a String convention now raises a compile-time `ArgTypeMismatch` rather than silently evaluating to `Undef`.

**Argument-order asymmetry, deliberate:** `orient_euler` takes its convention FIRST, `orient_to_euler` takes it LAST. `orient_euler` is a *constructor* whose convention is a mode selector for the three angles that follow, matching `R_xyz(a, b, c)` notation. `orient_to_euler` is a *decomposer*, so it is subject-first like its siblings `orient_log(q)` / `orient_to_axis_angle(q)` / `orient_inverse(q)`. Please do not "fix" the asymmetry by aligning them.

#### Directions and construction datums

```
fn dir(x: Real, y: Real, z: Real) -> Direction    // each component an Int, a Real or a dimensionless Scalar
fn dir(v: Vector3<Dimensionless>) -> Direction    // a Direction argument is returned unchanged
fn vector(d: Direction) -> Vector3<Dimensionless> // the one conversion back

fn frame_at(origin: Point3<Length>, x: Direction, z: Direction) -> Frame
fn axis_through(a: Point3<Length>, b: Point3<Length>) -> Axis
                                                  // origin a, along b - a
fn plane_through(a: Point3<Length>, b: Point3<Length>, c: Point3<Length>) -> Plane
                                                  // origin a, normal along (b - a) × (c - a)
fn midplane(a: Plane, b: Plane) -> Plane          // origin halfway between the origins,
                                                  // normal along a.normal + b.normal
```

A `Direction` is a unit, dimensionless, signed 3-vector: a joint axis, a face normal, the way a load points. `dir` normalises its input, so `dir(0, 0, 2)` is `dir(0, 0, 1)`. A zero or non-finite input is an `E_DegenerateDirection` error, and a dimensioned component (`dir(1mm, 0, 0)`) is a `DimensionedArgRejected` error; either leaves the cell `undef` and `reify eval` exits non-zero. The datum projections `axis.dir`, `plane.normal` and `frame.x` / `.y` / `.z` are Directions too. Nothing converts between `Direction` and `Vector3<Dimensionless>` in either direction on its own: a `vec3(..)` at a Direction slot is a check error hinting `write dir(x, y, z)`, and `vector(d)` is the explicit way back. `-d` is a Direction, `5mm * d` a `Vector3<Length>`, and `d.x` a `Real`; §1.3 lists the rest of the algebra.

`frame_at` is Gram-Schmidt: it keeps `z`, takes `y` along `z × x` and re-derives `x` as `y × z`, so `x` need not be exactly perpendicular to `z`. A parallel `x` and `z` leave the frame `undef` with an `OpContractViolation` note, and so do coincident points for `axis_through`, collinear points for `plane_through` and opposed normals for `midplane`. The four constructors take their points as `Point3<Length>`; a bare point is a `DimensionedArgRejected` error. The contract these follow is `docs/prds/v0_6/direction-typing.md` §5.

#### SO(3) and SE(3) operations (v0.2)

Added to support the closed-chain kinematic loop-closure solver — see
[`v0_2/kinematic-constraints.md`](prds/v0_2/kinematic-constraints.md). All
operations validate inputs and return `Undef` on shape mismatch, wrong
argument count, dimensional mismatch, or non-finite components. Two of them —
`orient_exp` and `transform_exp` — additionally emit an **error** diagnostic
naming the offending dimension when the *rotation vector* they are handed
carries the wrong dimension, so `reify eval` exits non-zero rather than leaving
a bare `Undef` behind; see *Rotation-vector dimension convention* below. Every
other failure mode, on those two builtins and on all the others, stays a silent
`Undef`.

```
// SO(3) — quaternion algebra on Orientation<3>
fn orient_compose(a: Orientation<3>, b: Orientation<3>) -> Orientation<3>
fn orient_inverse(q: Orientation<3>) -> Orientation<3>
fn orient_log(q: Orientation<3>) -> Vector3<Angle>                   // axis * angle (rotation vector)
fn orient_exp(rot_vec: Vector3<Angle>) -> Orientation<3>             // inverse of orient_log
fn orient_slerp(a: Orientation<3>, b: Orientation<3>, t: Real) -> Orientation<3>
fn orient_to_axis_angle(q: Orientation<3>) -> Map { axis: Direction, angle: Angle }
fn orient_to_euler(q: Orientation<3>, convention: EulerConvention) -> List<Angle>  // 3 elements

// SE(3) — rigid-body transforms on Transform<3>
fn transform_compose(a: Transform<3>, b: Transform<3>) -> Transform<3>   // bit-equal to a * b
fn transform_inverse(t: Transform<3>) -> Transform<3>
fn transform_log(t: Transform<3>) -> Twist
fn transform_exp(twist: Twist) -> Transform<3>                            // inverse of transform_log
```

`orient_slerp` uses the canonical shortest-path slerp (antipodal flip if
`dot(a, b) < 0`) with a linear-interpolation fallback near `theta = 0`.
`orient_compose` and `transform_compose` are the named-function spellings of
the `Orientation * Orientation` and `Transform * Transform` operators
respectively, and produce bit-identical results to the operator path.

**Twist representation.** SE(3) twists are encoded as a `Map` keyed by
`"angular"` (a `Vector3<Angle>` holding `axis * angle`, i.e. radians) and
`"linear"` (a `Vector3<Length>` holding the translational component):

```
type Twist = Map { angular: Vector3<Angle>, linear: Vector3<Length> }
```

A `Map` shape (rather than a 6-component `Vector`) is required because
`Vector` enforces a single shared dimension across components; a twist mixes
`Angle` rotation and `Length` translation. `joint_jacobian` (§13.1) does
**not** return a `Twist`: its columns are partial derivatives of pose with
respect to a joint coordinate (dpose/dq), not spatial velocities (dpose/dt), and
they have their own type, `JacobianColumn`. The two happen to share the
`angular`/`linear` key names; they are not interchangeable, and a Jacobian column
must not be fed to `transform_exp`.

The two halves are governed by two **monomorphic** conventions, documented below
as siblings: `angular` is `Vector3<Angle>` and `linear` is `Vector3<Length>`.
Neither is a polymorphism table — each admits exactly one dimension and rejects
every other with an `Error` diagnostic and a non-zero `reify eval` exit.

**Rotation-vector dimension convention (`angular`).** A rotation vector is
`axis * angle` — a dimensionless unit axis scaled by an angle — so it carries
`Angle`:

| `angular` dimension      | accepted? | notes                                                                       |
|--------------------------|-----------|------------------------------------------------------------------------------|
| `Angle`                  | ✓         | canonical — matches the `Twist` type (SI unit: `rad`)                        |
| `Dimensionless`          | ✗         | rejected as `Undef`, with a dimension `Error` naming the offending dimension |
| `Length`, `Mass`, …      | ✗         | same rejection + `Error`                                                     |

Rejection is uniform: every non-`Angle` dimension takes the same branch.

This governs `orient_log` / `orient_exp` and the `angular` half of
`transform_log` / `transform_exp` alike: `orient_log` and `transform_log`
*emit* `Angle`-dimensioned components, and `orient_exp` and `transform_exp`
*accept* only those, so both ends of each seam gate identically and
`exp(log(x)) == x` stays well-typed. Identity and pure-rotation transforms are
unaffected: their rotation vector is an `Angle` zero.

> **RULING #6080** (Leo, 2026-08-17): a rotation vector carries `Angle` and only
> `Angle` — `orient_log` / `orient_exp` and a twist's `angular` half alike.
> Grounds: `log(q)` is `axis * angle`, so its magnitude *is* an angle in radians;
> that is what makes d/dt of one an angular velocity rather than a frequency, and
> what makes `orient_log(q)` agree with `orient_to_axis_angle(q).angle * .axis`,
> the sibling it previously contradicted.
>
> `Dimensionless` is rejected on purpose, and NOT tolerated for back-compat. It is
> a **specific** dimension — the zero exponent vector — not a wildcard, so
> admitting it as a tolerant alias would re-open the hole decision D11 of
> `docs/prds/v0_6/units-length-gate-completion.md` closed for this family: the
> same grounds on which #6126 narrowed the sibling `linear` half. Reify already
> spells a bare radian as `1.5708rad` / `90deg`.
>
> The "transcendentals need dimensionless arguments" objection does not apply:
> reify's own trig already accepts an `Angle` argument (`sin(90deg) ==
> sin(1.5707963267948966) == 1`), which establishes that `Angle` is acceptable —
> not that `Dimensionless` must remain so.
>
> The rejection is a `Severity::Error`, so `reify eval` exits 1 — the same
> severity the `linear` half reports at, so one fault class does not report two
> ways across one builtin family. The diagnostic carries an
> `E_RotationVectorDimension` token in its message text and
> `reify_core::DiagnosticCode::DimensionedArgRejected` as its code — the
> reused, pre-existing runtime dimension-rejection code, the same one the
> `linear` half carries. No `DiagnosticCode::ArgDimensionMismatch` is minted:
> under BINDING ruling A7 (Leo, 2026-08-30, esc-5791-3) one rejection *reason*
> gets one code, and this seam shares that reason with `bbox` and with
> `reify_eval::geometry_ops`' `arg_acceptance`-backed chokepoints. See
> `docs/prds/v0_6/dimension-checked-readers.md` §6 decision 1's RECONCILIATION
> block.

**Migration.** `Dimensionless` rotation vectors used to be the accepted
spelling, so this is a breaking change. Dimension **every** component of the
rotation vector, not just the non-zero ones — `vec3(0rad, 0rad, 1.5708rad)`, or
`vec3(0deg, 0deg, 90deg)`. Because the rejection is an error diagnostic that
names the offending dimension (rather than a silent `Undef`), an unmigrated call
site fails loudly and self-describes the fix.

Migrate a **whole** vector at a time: a partial migration is the one case that
does *not* fail loudly. `vec3(0, 0, 1.5708rad)` mixes `Dimensionless` and
`Angle` components, and a mixed-dimension `vec3` collapses to `undef` at its own
construction site — *before* `orient_exp` / `transform_exp` is ever called. The
rotation-vector diagnostic classifies that builtin's argument, so it never sees
the offending vector and cannot fire; the call fails the old silent way (a bare
`undef` plus an `OpContractViolation` note, `reify eval` exit 0). Diagnosing a
mixed-dimension container at its construction site is a separate, general
concern and is tracked as follow-up work.

**Linear-component dimension convention.** The sibling of the convention above,
with the same shape on the other half of the twist: `transform_log` requires the
input `Transform`'s translation to be `Vector3<Length>` and emits `linear` as
`Vector3<Length>`; `transform_exp` requires `linear` to be `Vector3<Length>`:

| `linear` dimension       | accepted? | notes                                                                            |
|--------------------------|-----------|----------------------------------------------------------------------------------|
| `Length`                 | ✓         | canonical — matches the `Twist` type                                             |
| `Dimensionless`          | ✗         | rejected as `Undef`, with a dimension `Error` naming the offending dimension      |
| `Angle`, `Mass`, …       | ✗         | same rejection + `Error`                                                          |

Rejection is uniform: every non-`Length` dimension takes the same branch.

There is now ONE policy — `Length` — and both ends of the seam gate identically,
so `transform_log` ↔ `transform_exp` round-trips exactly on `Length` and both
ends reject in lockstep otherwise. Identity and pure-rotation transforms are
unaffected: `transform3_identity` builds `Length` zeros.

> **RULING #6126** (Leo, 2026-08-07): a twist's `linear` half is
> `Vector3<Length>`, and mirrored, a `Transform`'s translation crossing this seam
> carries `Length` and only `Length`. Grounds: decision D11 of
> `docs/prds/v0_6/units-length-gate-completion.md` — after the `Real` →
> `Scalar{Dimensionless}` unification, "also admits `Dimensionless`" means "also
> admits bare numbers". This closes the last `Length | Dimensionless` disjunction
> **on this seam**, which is the whole of the ruling's scope.
>
> **Severity amendment** (Leo, 2026-08-19, via esc-6080-6): the rejection is a
> `Severity::Error`, so `reify eval` exits 1. A wrong dimension is a
> design-correctness fault rather than a degradation to tolerate, and the sibling
> angular half of the same builtin family reports its equivalent fault at the same
> severity (#6080, above — now landed) — so one fault class does not report two
> ways across one seam. The diagnostic carries
> `reify_core::DiagnosticCode::DimensionedArgRejected` — the reused, pre-existing
> runtime dimension-rejection code, attached by task 5791 under BINDING ruling A7
> (Leo, 2026-08-30, esc-5791-3). No `DiagnosticCode::ArgDimensionMismatch` is
> minted: one rejection *reason* gets one code, and this seam shares that reason
> with `bbox` and with `reify_eval::geometry_ops`' `arg_acceptance`-backed
> chokepoints. See `docs/prds/v0_6/dimension-checked-readers.md` §6 decision 1's
> RECONCILIATION block.

**Scope: this seam only.** The gate above is *not* evidence that the transform
family is uniformly `Length`-only. `transform3`'s signature above declares
`translation: Vector3<Length>`, but the evaluator applies no dimension check to
it — only a 3-component `Vector` shape check — and `transform_compose`
propagates whatever dimension it is handed. So
`transform3(orient_identity(), vec3(1.0, 2.0, 3.0))` still constructs and
composes without complaint; the rejection surfaces only downstream, at
`transform_log` or at the two consumers RULING #6089 gates: `transform_inverse`
and `affine_from_transform` reject a non-`Length` translation with a
`DimensionedArgRejected` Error naming `t.translation`. The constructor and
compose narrowing is owned by #7625, and #5747 (R12/R8) narrows the affine and
pose-decode readers.

By CONTRAST, `joint_jacobian` (§13.1) shares the `Map { angular, linear }` shape
but its columns are ∂pose/∂q, **not** twists — a revolute column's linear part is
m/rad — so they are governed by NEITHER convention above, angular or linear. The
shared shape lets solver code destructure both uniformly; it is not a type match,
and nothing feeds a Jacobian column to `transform_exp`. They keep emitting
`Dimensionless` on both halves because joint parameters are unit-less in the
joint's local frame. Giving those columns their own structure, and correcting
§13.1's `joint_jacobian -> Twist` rows accordingly, is tracked by `#6102`.

### 3.2 `std.geometry.primitive`

**Note on the signatures below:** these describe the target `std.geometry` stdlib
API — the structured/typed argument forms designers should expect. The
compiler's current lowering for a few of these constructors (`polygon`, `line_segment`,
`interp`, `bezier`, `nurbs`) accepts only flat
positional coordinate arguments rather than the structured types shown; each is annotated
below with a `// current compiler form:` comment giving the form that compiles
today.

The flat form is only a SHAPE divergence, not a units one: every argument the
structured signature types as a `Length` must still be written dimensioned in
the flat form (`0mm`, not `0`), and a bare number is rejected rather than read
as SI metres. Arguments the structured signature types as `Real` or `Int` —
weights, knots, degrees and counts — stay dimensionless. A direction is never a
group of flat components: it is one `Direction` argument, written `dir(x, y, z)`.

**3D solids:**

```
fn box(width: Length, depth: Length, height: Length) -> Solid
fn box_centered(width: Length, depth: Length, height: Length) -> Solid
fn cylinder(radius: Length, height: Length) -> Solid
fn cylinder_centered(radius: Length, height: Length) -> Solid
fn cone(bottom_radius: Length, top_radius: Length, height: Length) -> Solid
fn sphere(radius: Length) -> Solid
fn torus(major_radius: Length, minor_radius: Length) -> Solid
fn wedge(width: Length, depth: Length, height: Length, top_width: Length) -> Solid
fn rounded_box(width: Length, depth: Length, height: Length, corner_r: Length) -> Solid

fn half_space(origin: Point3<Length>, normal: Direction) -> Solid     // Unbounded — Bounded = false
// `origin` is a point ON the boundary plane and `normal` the OUTWARD normal
// toward the retained material. Being unbounded, it must be intersected with a
// finite solid before export or a mass-property query, e.g.
// intersection(half_space(point3(0mm, 0mm, 0mm), dir(0, 0, 1)), box(40mm, 40mm, 40mm))
// Worked example: examples/half_space.ri.

fn extrude_infinite(profile: Surface, direction: Direction) -> Solid             // Unbounded — Bounded = false
fn extrude_infinite_symmetric(profile: Surface, direction: Direction) -> Solid   // Unbounded — Bounded = false
// `extrude_infinite` sweeps the profile to infinity along `direction` only;
// `extrude_infinite_symmetric` sweeps it both ways. Being unbounded, either
// must be intersected with a finite solid before export or a mass-property
// query, e.g.
// intersection(extrude_infinite(circle(5mm), dir(0, 0, 1)), box(20mm, 20mm, 10mm))
// Worked example: examples/extrude_infinite.ri.
```

**Anchoring & orientation.** Three distinct anchor conventions coexist across the solids above —
deliberately not unified (redefining `box`'s corner-at-origin would break ~370 existing call sites
and their world positions; see `docs/prds/geometry-primitive-constructors.md`). This table is
mirrored — condensed, for MCP tool consumption — in
`crates/reify-mcp/src/tools/chunks/geometry.md`; keep both in sync when a primitive's anchor
convention changes:

| Primitive | Anchor | Notes |
|---|---|---|
| `box` | centred at origin, all 3 axes | corner at `(-width/2, -depth/2, -height/2)` — width/depth/height are the X/Y/Z extents, which diagnostics and completion name `size_x`/`size_y`/`size_z` |
| `box_centered` | centred at origin, all 3 axes | op-identical alias of `box`, for symmetry with `cylinder_centered` |
| `sphere` | centred at origin | |
| `torus` | centred at origin; axis is +Z | |
| `cylinder` | base at z=0, axis +Z, x/y centred | top face at `z = height`; NOT centred on z |
| `cylinder_centered` | z-centred at origin, axis +Z, x/y centred | `translate(cylinder(radius, height), 0mm, 0mm, -height/2)`, composed for you |
| `cone` | base at z=0, axis +Z, x/y centred | bottom radius at z=0, top radius at z=height |
| `tube` | base at z=0, axis +Z, x/y centred | outer `cylinder` minus inner `cylinder` (§3.3), so it inherits `cylinder`'s anchor |
| `wedge` | min-corner at origin, +X/+Y/+Z octant | the one primitive anchored at a corner |
| `rounded_box` | centred at origin, all 3 axes | same anchor as `box`; the 4 vertical (plan-view) edges are rounded to `corner_r` |
| `rounded_rect` (2D) | planar XY at z=0, centred at origin | same anchor as `rectangle`; all 4 corners rounded to `corner_r` |
| `polygon` (2D) | planar XY at z=0; positioned by its explicit vertices | not auto-centred, unlike the other 2D shapes |

`cylinder`/`cone` sit base-first on the origin along +Z; `box`/`sphere`/`torus` are centred;
`wedge` sits corner-first in the +octant. Prefer `cylinder_centered`/`box_centered` over a manual
`translate(primitive(...), 0mm, 0mm, -h/2)` workaround — note the dimensioned zeros: `translate`'s
components are length-semantic, so a bare `0` is rejected rather than read as 0 SI metres. (`-h/2`
needs no change; dividing a length by a bare number preserves the length.)

`rounded_box`/`rounded_rect` additionally require `corner_r > 0` and
`2*corner_r < min(width, depth)`; a statically-known violation (constant literal
arguments, including constant arithmetic like `10mm + 15mm`) is a compile-time
error. This check is best-effort: it only fires when `width`/`depth`/`corner_r`
all fold to constants. A param-driven value that violates the constraint at
runtime is **not** caught statically — it fails at evaluation with an opaque
kernel error instead of a diagnostic.

**2D shapes:**

```
fn rectangle(width: Length, height: Length) -> Surface
fn circle(radius: Length) -> Surface
fn polygon(vertices: List<Point2<Length>>) -> Surface
// current compiler form: polygon(x1, y1, x2, y2, ...) — variadic flat
// coordinate pairs, at least 6 args (3 points), even count; see geometry.rs:1570
// EVERY coordinate is a Length, at every arity, per the section note above:
// polygon(0mm, 0mm, 10mm, 0mm, 5mm, 10mm) — a bare number is rejected.
fn ellipse(semi_major: Length, semi_minor: Length) -> Surface
fn rounded_rect(width: Length, depth: Length, corner_r: Length) -> Surface
```

All 2D shapes are planar faces in the XY plane at z=0. `rectangle`/`circle`/`ellipse`/`rounded_rect`
are centred at origin (same centring as `box`); `polygon` is the exception — its position is set by
the caller's explicit vertex coordinates, not auto-centred.

**Curves:**

```
fn line_segment<N: Nat>(start: Point<N,Length>, end: Point<N,Length>) -> Curve
// current compiler form: line_segment(x1, y1, z1, x2, y2, z2) — 6 flat
// scalars; see geometry_curve.rs:22
fn arc(center: Point3<Length>, radius: Length, start_angle: Angle, end_angle: Angle, normal: Direction) -> Curve
fn helix(radius: Length, pitch: Length, height: Length) -> Curve
fn interp<N: Nat>(points: List<Point<N,Length>>) -> Curve
// current compiler form: same list -> flat-args divergence as `polygon` /
// `line_segment` above (flat coordinate args, not a structured List<Point<N,Length>>)
fn bezier<N: Nat>(control_points: List<Point<N,Length>>) -> Curve
// current compiler form: same list -> flat-args divergence as `interp` above
fn nurbs<N: Nat>(control_points: List<Point<N,Length>>, weights: List<Real>, knots: List<Real>, degree: Int) -> Curve
// current compiler form: nurbs(degree, n_points, coords…, weights…, knots…) —
// one flat positional stream, with degree FIRST (not last as above) and an
// explicit n_points that the structured form derives from the list. Only
// `coords…` is length-semantic and must be dimensioned; degree, n_points,
// weights and knots are the `Int`/`Real` above and stay dimensionless. Knot
// count is n_points + degree + 1. e.g.
// nurbs(1, 2, 0mm, 0mm, 0mm, 10mm, 0mm, 0mm, 1, 1, 0, 0, 1, 1)
```

**Free-form & implicit surfaces:**

```
fn nurbs_surface(control_points: List<List<Point3<Length>>>, weights: List<List<Real>>,
                 u_knots: List<Real>, v_knots: List<Real>, u_degree: Int, v_degree: Int) -> Surface
// The six arguments differ in SHAPE: control_points is a NESTED (u-major × v)
// grid of point3(...) and weights a matching nested grid of reals, but
// u_knots/v_knots are FLAT clamped knot vectors and the degrees are plain
// integers. A bilinear patch (degree 1 × 1):
// nurbs_surface([[point3(0mm,0mm,0mm),point3(0mm,10mm,0mm)],[point3(10mm,0mm,0mm),point3(10mm,10mm,5mm)]],
//               [[1.0,1.0],[1.0,1.0]], [0,0,1,1], [0,0,1,1], 1, 1)
fn isosurface(grid: Geometry) -> Solid
fn isosurface(grid: Geometry, iso: Length) -> Solid
fn isosurface(grid: Geometry, iso: Length, adaptive: Bool) -> Solid
// Marching cubes over a Voxel-repr grid; a BRep or Mesh operand is voxelized
// first. Omitted, iso resolves to 0.0 and adaptive to false at evaluation. The
// iso:/adaptive: labels are the recommended spelling but bind POSITIONALLY
// (2nd argument → iso, 3rd → adaptive), so adaptive cannot be passed without iso.
```

A NURBS patch is neither Closed nor Planar, so it is not a valid profile for
`extrude`/`revolve`/`sweep`/`loft`. `isosurface`'s result is a `Solid` (Bounded,
Watertight, Connected), not a bare mesh handle.

**GD&T tolerance zones:**

```
fn zone_slab(face: Surface, width: Length) -> Solid
fn zone_cylinder(axis: Curve, width: Length) -> Solid
fn zone_annulus(axis: Curve, nominal_radius: Length, width: Length, length: Length) -> Solid
fn zone_profile(solid: Solid, width: Length) -> Solid
```

Each builds a tolerance zone as a real `Solid` centred on its input (`±width/2`).
`zone_slab` takes a face or 2D profile, not a solid; `zone_profile` is its
solid-input sibling. `zone_cylinder`'s `width` is the zone DIAMETER, and its
extent is the axis wire's own length. `zone_annulus`' `length` is accepted and
validated but unused: the axis wire sets its extent too. Worked example of all
four: `examples/tolerancing/gdt_zones.ri`. The GD&T tolerance traits are
§7.2's.

### 3.3 `std.geometry.compound`

```
fn tube(outer_radius: Length, inner_radius: Length, height: Length) -> Solid
fn pipe(path: Curve, radius: Length) -> Solid
```

`tube` is composed from an outer `cylinder` minus an inner `cylinder`, so it inherits
`cylinder`'s anchor: base at z=0, axis +Z, x/y centred at origin — not z-centred (no
`tube_centered` variant exists yet).

### 3.4 `std.geometry.boolean`

```
fn union(a: Solid, b: Solid) -> Solid
fn union_all(solids: List<Solid>) -> Solid
fn intersection(a: Solid, b: Solid) -> Solid
fn intersection_all(solids: List<Solid>) -> Solid
fn difference(a: Solid, b: Solid) -> Solid
// Same for Surface (no _all variants)
fn union(a: Surface, b: Surface) -> Surface
fn intersection(a: Surface, b: Surface) -> Surface
fn difference(a: Surface, b: Surface) -> Surface
```

### 3.5 `std.geometry.modify`

```
fn fillet(solid: Solid, edges: List<Curve>, radius: Length) -> Solid
fn fillet_all(solid: Solid, radius: Length) -> Solid
fn chamfer(solid: Solid, edges: List<Curve>, distance: Length) -> Solid
fn chamfer_asymmetric(solid: Solid, edges: List<Curve>, distance1: Length, distance2: Length) -> Solid
fn shell(solid: Solid, thickness: Length) -> Solid
fn shell_open(solid: Solid, thickness: Length, open_faces: List<Surface>) -> Solid
fn offset_solid(solid: Solid, distance: Length) -> Solid
fn offset_surface(surface: Surface, distance: Length) -> Surface
fn offset_curve(curve: Curve, distance: Length) -> Curve             // 2D unambiguous
fn offset_curve(curve: Curve, distance: Length, reference: Surface) -> Curve  // 3D with reference
fn offset_curve(curve: Curve, distance: Length, direction: Direction) -> Curve  // 3D with direction
fn draft(solid: Solid, faces: List<Surface>, angle: Angle, neutral_plane: Plane) -> Solid
fn split(solid: Solid, tool: Plane) -> List<Solid>                   // + multiple overloads
fn thicken(surface: Surface, thickness: Length) -> Solid
fn thicken_asymmetric(surface: Surface, thickness_above: Length, thickness_below: Length) -> Solid
```

### 3.6 `std.geometry.sweep`

```
fn extrude(profile: Surface, distance: Length) -> Solid
fn extrude_to(profile: Surface, target: Surface) -> Solid
fn extrude_symmetric(profile: Surface, distance: Length) -> Solid
fn revolve(profile: Surface, axis: Axis, angle: Angle) -> Solid
fn revolve(profile: Surface, origin: Point3<Length>, direction: Direction, angle: Angle) -> Solid
fn revolve_full(profile: Surface, origin: Point3<Length>, direction: Direction) -> Solid   // a full 360deg turn
fn sweep(profile: Surface, path: Curve) -> Solid
fn sweep_guided(profile: Surface, path: Curve, guide: Curve) -> Solid
fn loft(profiles: List<Surface>) -> Solid
fn loft_guided(profiles: List<Surface>, guides: List<Curve>) -> Solid
```

The unbounded (Bounded = false) variant `extrude_infinite` is documented in §3.2, beside `half_space`, the other unbounded producer.

`sweep` transports the profile **exactly as posed**. It never re-orients the
profile onto the path's start frame, so the body encloses
`(profile area) x (spine displacement . profile normal)` — pose the profile
yourself, and a profile lying in the spine's own plane sweeps edge-on and
encloses nothing. `pipe` (§3.3) is the contrasting member: it *does* build its
circle on the path's start frame, which is why it needs no posing.

A profile posed so the path's start tangent sits less than **4 degrees** out of
the profile's plane is rejected with a typed error rather than silently
realizing a degenerate body. The error reports the path's measured start
tangent, and the rotation that aligns the profile with it follows from that
tangent; for a **+Y** one it is:

```
sweep(rotate(circle(3mm), dir(1, 0, 0), -90deg), path)
```

### 3.7 `std.geometry.transform`

```
fn translate<G: Transformable>(geometry: G, displacement: Vector3<Length>) -> G  // not implemented — see note below
fn rotate<G: Transformable>(geometry: G, axis: Direction, angle: Angle) -> G
fn rotate<G: Transformable>(geometry: G, orientation: Orientation<3>) -> G
fn rotate_around<G: Transformable>(geometry: G, pivot: Point3<Length>, axis: Direction, angle: Angle) -> G
fn scale<G: Transformable>(geometry: G, factor: Real) -> G              // Uniform
fn scale<G: Transformable>(geometry: G, factors: Vector3<Real>) -> G    // Per-axis (non-rigid)
fn apply_transform<G: Transformable>(geometry: G, transform: Transform<3>) -> G
```

Note: `scale` is non-rigid -- does not compose with `Transform<3>`.

**Implementation status (2026-07, `docs/prds/geometry-transforms-frames-projection.md`):** `apply_transform`, `rotate(geometry, orientation: Orientation<3>)`, and `scale(geometry, factors: Vector3<Real>)` are implemented by this PRD.

**Not implemented — the vector-argument `translate` (2026-12):** `translate(geometry, displacement)` takes its displacement as one `Vector3<Length>` value, and a call written in that form is rejected by the compiler's arity check. The shipped form takes scalar components: `translate(geometry, dx, dy, dz)`. `rotate` and `rotate_around` ship as listed: the axis is a `Direction`, written `dir(x, y, z)`, and `rotate_around`'s pivot a `Point3<Length>`. The accepted arities are owned by `compile_transform_op` in `crates/reify-compiler/src/geometry_transform.rs`; the agent-facing `stdlib` language-reference chunk (`crates/reify-mcp/src/tools/chunks/stdlib.md`) documents the shipped forms.

**LSP completion scope:** `apply_transform` is exposed as a named completion in the editor's completion catalog (`crates/reify-lsp/src/completion.rs`); `rotate` and `scale` are not. This mirrors the catalog's pre-existing convention of listing geometry constructors and generic single-purpose helpers by name while omitting multi-argument geometry-operation verbs (`translate`, `union`, `extrude`, etc.) — a completion-catalog scoping choice, not an implementation gap.

### 3.8 `std.geometry.pattern`

```
fn mirror<G: Transformable>(geometry: G, plane: Plane) -> G
fn mirror<G: Transformable>(geometry: G, origin: Point3<Length>, normal: Direction) -> G
fn linear_pattern<G: Transformable>(geometry: G, direction: Direction, count: Int, spacing: Length) -> List<G>
fn circular_pattern<G: Transformable>(geometry: G, axis: Axis, count: Int, angle: Angle) -> List<G>
fn linear_pattern_2d<G: Transformable>(geometry: G, direction1: Direction, count1: Int, spacing1: Length, direction2: Direction, count2: Int, spacing2: Length) -> List<G>
fn arbitrary_pattern<G: Transformable>(geometry: G, transforms: List<Transform<3>>) -> List<G>
```

Patterns return `List` for per-instance constraints; compose with `union_all` for merged solid.

**Performance — single-pass fuse (task 5213):** when a multi-instance pattern is realized as a merged solid on the OCCT kernel (`linear_pattern`, `linear_pattern_2d`, `circular_pattern`, `arbitrary_pattern`), all instances are fused in ONE n-ary boolean pass rather than one pairwise fuse per instance — turning the former O(N²) accumulation into a single OCCT arrangement pass, with identical union semantics (overlapping instances still merge; disjoint instances stay separate). This makes dense replicated workloads — perforated plates, sieves, vent grids — practical. See `examples/perforated_plate.ri` for a worked `difference(plate, union_all(linear_pattern_2d, linear_pattern_2d))` sieve.

**Implementation status (2026-07, `docs/prds/geometry-transforms-frames-projection.md`):** `mirror(geometry, plane: Plane)`, `circular_pattern(geometry, axis: Axis, ...)`, and `arbitrary_pattern(geometry, transforms: List<Transform<3>>)` are implemented by this PRD.

**LSP completion scope:** none of `mirror`, `circular_pattern`, or `arbitrary_pattern` are enumerated as named completions in the editor's completion catalog, following the same convention noted in §3.7 — the catalog intentionally omits multi-argument geometry-operation verbs rather than listing every stdlib function by name.

### 3.9 `std.geometry.query`

**Distance and containment:**

```
fn distance<G1: Geometry, G2: Geometry>(a: G1, b: G2) -> Scalar<Length>
fn closest_point<G: Geometry>(point: Point3<Length>, geometry: G) -> Point3<Length>
fn contains(solid: Solid, point: Point3<Length>) -> Bool
fn is_on<G: Geometry>(point: Point3<Length>, geometry: G) -> Bool
fn intersects(a: Geometry, b: Geometry) -> Bool
fn geo_equiv(a: Geometry, b: Geometry, tolerance: Length) -> Bool
```

**Angular:**

```
fn angle(a: Direction, b: Direction) -> Angle
fn angle_between_surfaces(a: Surface, b: Surface) -> Angle
```

**Measurement:**

```
fn area(surface: Surface) -> Scalar<Area>
fn area(solid: Solid) -> Scalar<Area>          // Surface area
fn volume(solid: Solid) -> Scalar<Volume>
fn length(curve: Curve) -> Scalar<Length>
fn perimeter(surface: Surface) -> Scalar<Length>
```

**Mass properties:**

```
fn centroid(solid: Solid) -> Point3<Length>
fn center_of_mass(solid: Solid, density: Scalar<Density>) -> Point3<Length>
fn moment_of_inertia(solid: Solid, density: Scalar<Density>) -> Tensor<2, 3, MomentOfInertia>
fn bounding_box<G: Geometry>(geometry: G) -> BoundingBox
```

**Surface/curve analysis:**

```
fn normal(surface: Surface, at: Point3<Length>) -> Direction
fn curvature(curve: Curve, at: Point3<Length>) -> Scalar<Length^(-1)>
fn curvature(surface: Surface, at: Point3<Length>) -> Matrix<2, 2, Length^(-1)>
```

**Topology selectors:**

```
fn edges(solid: Solid) -> List<Curve>
fn faces(solid: Solid) -> List<Surface>
fn adjacent_faces(solid: Solid, face: Surface) -> List<Surface>
fn shared_edges(face1: Surface, face2: Surface) -> List<Curve>
fn edges_by_length(solid: Solid, range: Range<Length>) -> List<Curve>
fn faces_by_area(solid: Solid, range: Range<Area>) -> List<Surface>
fn faces_by_normal(solid: Solid, dir: Direction, tol: Angle) -> List<Surface>
fn edges_parallel_to(solid: Solid, axis: Direction, tol: Angle) -> List<Curve>
fn faces_perpendicular_to(solid: Solid, axis: Direction, tol: Angle) -> List<Surface>
fn edges_perpendicular_to(solid: Solid, axis: Direction, tol: Angle) -> List<Curve>
fn edges_at_height(solid: Solid, height: Length, tolerance: Length) -> List<Curve>
fn top_edges(solid: Solid, tol: Angle = 1deg) -> List<Curve>
fn bottom_edges(solid: Solid, tol: Angle = 1deg) -> List<Curve>
fn vertical_edges(solid: Solid, tol: Angle = 1deg) -> List<Curve>
fn concave_edges(solid: Solid, tol: Angle = 1deg) -> List<Curve>
fn convex_edges(solid: Solid, tol: Angle = 1deg) -> List<Curve>
```

The edge-class selectors: `top_edges` / `bottom_edges` select the edges
bounding every face whose normal is within `tol` of +Z / −Z (a pocket floor
counts); `vertical_edges` is `edges_parallel_to(solid, dir(0, 0, 1), tol)`;
`concave_edges` / `convex_edges` select the edges whose two faces meet at a
reflex / salient angle, with an edge flatter than `tol` in neither class
(solid parents only).

**Feature provenance:**

```
fn feature<G: Geometry>(geometry: G) -> Feature
fn created_by_feature(solid: Solid, f: Feature) -> List<Surface>
fn split_by_feature(solid: Solid, f: Feature) -> List<Surface>
```

`feature(geometry)` is an **explicit projection** from `Geometry` to the
`Feature` that produced it — there is no implicit `Geometry → Feature`
coercion, so passing a `Geometry` where a `Feature` is expected is a
construct-time `reify check` error, not a solve-time surprise. A whole-body
handle resolves to its realization feature; a sub-shape handle (e.g. a
single face pulled out of a resolved selector, `single(faces(base))`)
resolves to that entry's recorded origin feature. `feature()` returns a
`Feature`, not a region — it is the *input* to the two selectors below, not
itself selectable geometry.

`created_by_feature(solid, f)` and `split_by_feature(solid, f)` are
provenance-addressed, Face-only selectors (edge/vertex provenance is a
deferred extension) built from a `Feature` rather than a geometric
predicate — pure-Rust readers over the engine's topology-attribute table,
kernel-free at construction, and composable with `union`/`intersect` like
the other selectors above:
- `created_by_feature(solid, f)` resolves to the faces whose recorded origin
  feature is `f` — the inverse of `feature()`: given a feature, surface the
  entities it produced (mirrors OnShape's `qCreatedBy`). Across a fillet,
  `created_by_feature(g, feature(base))` and `created_by_feature(g, feature(g))`
  give **disjoint, non-empty** face sets — the base's original faces vs. the
  faces the fillet generated.
- `split_by_feature(solid, f)` resolves to the faces whose modification
  history records a split by `f` at **any** position, not just the most
  recent entry (mirrors OnShape's `qSplitBy` / FreeCAD-RealThunder's `;:M2`
  postfix model) — a face split first by `f` and later by another feature
  still matches `split_by_feature(f)`.

The `solid` argument is retained for readability (and future per-body
correlation) but is not consulted by resolution — not even as a source of
candidate faces to filter: resolving `created_by_feature`/`split_by_feature`
is a kernel-free scan of the recorded `feature_id` over the whole
topology-attribute table. A feature identity is globally unique, so
`created_by_feature(solid, f)` returns exactly the faces `f` created
regardless of which realized body handle is passed.

**Fail-closed provenance.** `feature(geometry)` fails closed to
`Value::Undef` plus a diagnostic only when its argument does not resolve to
a realized geometry handle at all; any resolved handle — whole-body or
sub-shape — always projects to a `Feature`, so `feature()` itself never has
an empty outcome to fail closed from. `created_by_feature()` and
`split_by_feature()`, being `List`-valued and Face-only, can match zero
faces for two different reasons — the geometry carries no recorded
provenance at all (imported geometry), or the named feature legitimately
produced no faces (e.g. an edge/vertex-only op, which is empty precisely
because these selectors are Face-only) — but the contract does **not**
distinguish the two: either way the match emits a structured diagnostic and
yields `Value::Undef`, never a silent empty `List`, never a panic.

**Kernel note (mesh vs B-rep).** `faces()`/`edges()` cardinality and the
indices returned by `adjacent_faces()`/`shared_edges()` are **kernel-dependent**
(selected by the `#kernel(...)` pragma). On the **B-rep** kernel (OCCT) a face
is a smooth parametric surface patch, so a box has 6 faces; on the **mesh**
kernel (Manifold) a face is a mesh triangle, so the same box has 12 faces. Face
counts and the triangle-vs-patch indices the adjacency selectors return are
therefore **not comparable across kernels**. `edges_by_length` is **B-rep-only**
(the mesh kernel has no curves — querying it on a mesh solid is unsupported);
the other selectors and the mass properties (`center_of_mass`,
`moment_of_inertia`) have parity on both kernels.

**Eval status (2026-06, `docs/prds/v0_3/kernel-geometry-queries.md`):** every query and topology-selector helper in this section now dispatches to the geometry kernel and returns a typed value at eval time; prior to this PRD these helpers were registered/compile-typed but eval-returned `Undef`.

### 3.10 `std.geometry.traits`

```
trait Geometry                                    // Supertrait for all geometric entities
trait Transformable                               // Can be spatially transformed
trait Closed                                      // Boundary is closed
trait Manifold                                    // 2-manifold faces
trait Orientable                                  // Consistently orientable
trait Convex                                      // Convex geometry
trait Connected                                   // Single connected component
trait Bounded                                     // Finite extent
trait Watertight : Closed + Manifold              // Printable/meshable

structure def Plane {
    param origin : Point3<Length>
    param normal : Direction
}

structure def Axis {
    param origin : Point3<Length>
    param dir : Direction
}

structure def BoundingBox {
    param min : Point3<Length>
    param max : Point3<Length>
    let size = max - min
    let center = point3((min.x + max.x) / 2, (min.y + max.y) / 2, (min.z + max.z) / 2)
}

fn plane_xy(z: Length) -> Plane
fn plane_xz(y: Length) -> Plane
fn plane_yz(x: Length) -> Plane
fn axis_x(origin: Point3<Length>) -> Axis
fn axis_y(origin: Point3<Length>) -> Axis
fn axis_z(origin: Point3<Length>) -> Axis
```

**Implemented.** `plane_xy`/`plane_xz`/`plane_yz`/`axis_x`/`axis_y`/`axis_z` and the `Plane`/`Axis`/`BoundingBox` structure values they produce are live in the stdlib — see the constructor dispatch arms at `reify-stdlib/src/geometry.rs:818-825` and the `Value::Plane`/`Value::Axis`/`Value::BoundingBox` runtime variants backing the structure defs above. `bbox`/`bbox_size`/`bbox_center` (the `BoundingBox` constructor and accessors) ship alongside them and are wired into LSP completions.

#### Runtime conformance-query predicates

Six monomorphic helper functions query a body's runtime conformance. They are recognised by name — no `fn` declarations live in the `.ri` source; the compiler types each call site as `Bool` via `GEOMETRY_QUERY_HELPER_NAMES`.

```
is_watertight(g : Geometry) -> Bool  — body has no open edges and a 2-manifold boundary (Closed + Manifold)
is_manifold(g : Geometry)   -> Bool  — every edge is shared by exactly two faces
is_orientable(g : Geometry) -> Bool  — boundary admits a consistent global outward normal
is_closed(g : Geometry)     -> Bool  — boundary has no free edges (the weaker half of watertight; Closed only)
is_connected(g : Geometry)  -> Bool  — shape is a single connected component (no disjoint sub-bodies)
is_bounded(g : Geometry)    -> Bool  — shape has a finite bounding box (no infinite half-spaces)
```

**Implementation status (2026-07, `docs/prds/geometry-transforms-frames-projection.md`):** `is_closed`, `is_connected`, and `is_bounded` — along with the `Geometry`/`Transformable` supertraits — are implemented by this PRD; `is_watertight`, `is_manifold`, and `is_orientable` predate it.

**User-assertion escape hatch:** if the enclosing structure declares the matching marker trait, the helper short-circuits to `Bool(true)` before consulting the kernel — pairing is one-to-one (no trait-DAG propagation):

| helper | escape-hatch trait |
|---|---|
| `is_watertight` | `: Watertight` |
| `is_manifold` | `: Manifold` |
| `is_orientable` | `: Orientable` |
| `is_closed` | `: Closed` |
| `is_connected` | `: Connected` |
| `is_bounded` | `: Bounded` |

Note the asymmetry: declaring `: Closed + Manifold` separately does **not** short-circuit `is_watertight` (the runtime rule is per-bound, not trait-DAG-aware).

**`is_convex` is intentionally absent.** `BRepCheck_Analyzer` tests validity and closedness, not convexity. A correct convexity predicate requires convex-hull comparison — a separate numerically-fuzzy feature with its own accuracy bound. The `Convex` marker trait is declared (usable as a structure bound) but has no corresponding runtime helper in this release; `is_convex` is deferred to a future task.

---

## 4. `std.structural`

```
trait Physical {
    param geometry : Solid
    param material : Material
    pub let mass = volume(geometry) * material.density
    let centroid = centroid(geometry)
    constraint material.density > 0
}

trait Rigid : Physical {
    param moment_of_inertia : MomentOfInertia
    constraint moment_of_inertia > 0.0 * 1kg * 1m * 1m
}

trait Flexible {
    param stiffness : Stiffness
    param max_deflection : Length
    constraint stiffness > 0.0 * 1N / 1m
    constraint max_deflection > 0.0 * 1m
}

trait ElasticallyDeformable : Flexible {
    param max_elastic_strain : Real
    constraint max_elastic_strain > 0
}

trait Plastic : Flexible {
    param plastic_strain : Real
    param hardening_modulus : Pressure
    constraint hardening_modulus > 0.0 * 1Pa
    constraint plastic_strain >= 0
}

trait ThermallyConductive : Physical {
    param thermal_conductivity : ThermalConductivity
    param max_service_temp : Temperature
    constraint thermal_conductivity > 0W/(m*K)
    constraint max_service_temp > 0.0 * 1K
}

trait ElectricallyConductive : Physical {
    param electrical_conductivity : ElectricalConductivity
    param resistivity : ElectricResistivity
    constraint electrical_conductivity > 0.0 * 1S / 1m
}

trait Sealed {
    param seal_pressure_rating : Pressure
    constraint seal_pressure_rating > 0.0 * 1Pa
}
```

`Flexible` ships the lumped `stiffness` + `max_deflection` contract. A continuum spatially-varying stiffness field — `Field<Point3<Length>, Tensor<2,3,Pressure>>` — is deferred future work (PRD γ); no consumer today.

Geometry-derived moment of inertia via the `moment_of_inertia(solid, density)` query builtin is a separate facility (returns a Tensor; auto-binding it into a `let` on `Rigid` is deferred — PRD δ).

Yield strength is a material property, not a body member — see `materials_mechanical.Strong.yield_strength` / `Analysis.yield_strength`; that is why `Plastic` carries `plastic_strain` + `hardening_modulus` and `yield_point` is gone.

---

## 5. `std.ports`

### 5.1 Base Ports

```
trait Port {
    param direction : Directionality = Directionality.Bidi
}

enum Directionality { In, Out, Bidi }

trait LocatedPort : Port {
    param frame : Frame
}

trait RegionPort : LocatedPort {
    param region : Geometry
}
```

Compatibility rules: `In` <-> `Out` (valid), `Bidi` <-> anything (valid), `In` <-> `In` (type error), `Out` <-> `Out` (type error).

### 5.2 `std.ports.mechanical`

```
trait MechanicalPort : LocatedPort {
    param max_load : Option<Force> = none
    param max_torque : Option<Torque> = none
}

// MatingFace + parameterized Bore/Shaft (diameter/depth/fit:FitType) not yet shipped — bare markers today
trait Bore : MechanicalPort {}
trait Shaft : MechanicalPort {}
trait StructurePort : MechanicalPort {}

trait ThreadedPort : MechanicalPort {
    param thread_spec : ThreadSpec
}

structure def ThreadSpec {
    param system : ThreadSystem
    param nominal_diameter : Length
    param pitch : Length
    param thread_class : ThreadClass
    param tightening : ThreadTighteningDirection = ThreadTighteningDirection.Clockwise
    param thread_form : Option<Geometry> = none

    let minor_diameter = nominal_diameter - pitch * 1.0825
    let pitch_diameter = nominal_diameter - pitch * 0.6495
    pub let tap_drill = nominal_diameter - pitch
    let clearance_hole = nominal_diameter + pitch * 0.5
}

enum ThreadSystem { ISO_Metric, ISO_Metric_Fine, UNC, UNF }
enum ThreadClass { Class_6g6H, Class_4g6H }
enum ThreadTighteningDirection { Clockwise, Counterclockwise }

trait MotivePort : MechanicalPort
trait RotaryPort : MotivePort {
    param max_speed : AngularVelocity
    param max_torque : Torque
    param axis : Direction
}
trait LinearPort : MotivePort {
    param max_speed : Velocity
    param max_force : Force
    param stroke : Length
    param axis : Direction
}
trait GuidePort : MechanicalPort {
    param degrees_of_freedom : Int
}
trait LinearGuidePort : GuidePort {
    constraint degrees_of_freedom == 1
}
trait RotaryGuidePort : GuidePort {
    constraint degrees_of_freedom == 1
    param max_radial_load : Force
    param max_axial_load : Force
}
```

### 5.3 `std.ports.electrical`

```
trait ElectricalPort : Port {
    param voltage_rating : Voltage
    param current_rating : Current
}
trait PowerPort : ElectricalPort {
    param power_rating : Power
}
trait SignalPort : ElectricalPort {
    param signal_kind : SignalKind
    param impedance : Option<Resistance> = none
}
enum SignalKind { Analog, Digital, PWM, Differential }
trait PinPort : ElectricalPort + LocatedPort {
    param pin_id : String
}
```

### 5.4 `std.ports.thermal`

```
pub type HeatFlux = Power / Area
pub type ThermalResistance = Temperature / Power

trait ThermalPort : Port {
    param temperature : Option<Temperature> = none
    param heat_flow : Power
    param heat_flux : Option<HeatFlux> = none
    param thermal_resistance : Option<ThermalResistance> = none
}
trait ThermalContactPort : ThermalPort + RegionPort {
    param contact_area : Area
    param contact_conductance : Option<ThermalConductivity> = none
}
```

### 5.5 `std.ports.fluid`

```
pub type VolumetricFlowRate = Volume / Time

trait FluidPort : Port {
    param pressure : Pressure
    param flow_rate : VolumetricFlowRate
    param medium : String
    param fluid_type : FluidType
}
enum FluidType { Liquid, Gas, TwoPhase }
enum FittingStandard { NPT, BSP, JIC, ORFS }
trait PipedFluidPort : FluidPort + LocatedPort {
    param inner_diameter : Length
    param connection_type : PipeConnectionType
}
enum PipeConnectionType { Threaded, Flanged, Compression, PushFit, Welded }
```

### 5.6 Multi-Domain Ports

Interfaces (port bundles) are simply traits that require multiple ports with geometric constraints. No new concept is needed. Multi-domain ports compose via trait inheritance:

```
trait HydraulicPort : FluidPort + MechanicalPort {
    param fitting_type : FittingStandard
}
```

---

## 6. `std.materials`

### 6.1 Base

> **Breaking change (task #1876 / #2411):** The identifier `Material` is now a canonical
> first-class **struct** (see below); the base trait has been renamed to `MaterialSpec`.
> Consumers referencing `: Material` as a trait base must use `: MaterialSpec`; consumers
> referencing `param m : Material` as a trait-typed param must use `: MaterialSpec`; concrete
> value slots (`param m : Material`) resolve to the struct unchanged.
> No deprecation alias is provided (a trait and a struct cannot share the same identifier).

```
// Base trait — every material-conforming structure satisfies this contract.
// Note: density : Density is SHIPPED, not aspirational — the dimensional-type
// tightening has landed. Every param declaration below — name, type, default and
// trait base — matches materials_mechanical.ri; comments here are editorial.
trait MaterialSpec {
    param density : Density
    param name : String
}

// Canonical first-class material value type (shipped in materials_mechanical.ri,
// task #1876 / #2411). Use MaterialSpec above for trait-typed params; use this struct
// when you want a concrete material value (e.g. Material(name: "steel", ...)).
// The `: Visual` base and the additive `appearance` param (neutral-grey default)
// arrived with task β #4761; existing no-appearance constructors remain valid.
structure def Material : Visual {
    param name : String
    param density : Density
    param youngs_modulus : Pressure
    param appearance : Appearance = Appearance()
}

trait TemperatureDependent {
    param reference_temperature : Temperature = 293.15K
}
```

### 6.2 `std.materials.mechanical`

```
// Dimensioned-type note: the Pressure/Energy param types shown below (youngs_modulus,
// yield_strength, ultimate_tensile_strength, compressive_strength, shear_modulus,
// fatigue_limit, fatigue_strength_at, charpy_impact, izod_impact) are SHIPPED, not
// aspirational — the dimensional tightening has landed. Every param declaration in this
// fence — name, type, default and trait base — matches materials_mechanical.ri. Inline
// comments are editorial and are NOT pinned to the .ri text: some are condensed from a
// block comment above the trait there (e.g. fracture_toughness, damping_ratio,
// loss_factor), so a "verbatim" audit should compare declarations, not comments.
// The thermal/electrical/optical/fracture
// dimensioned types shown in §6.3–§6.5 have been realized by tasks #3112/#3113/#3115
// (ThermalExpansion, ElectricResistivity, DielectricStrength, AbsorptionCoeff,
// FractureToughness). Do not downgrade the Pressure/Energy types shown here.
//
// The params still typed Real in this section — poissons_ratio, hardness_value,
// elongation_at_break, reduction_of_area, damping_ratio, loss_factor — are GENUINELY
// dimensionless (ratios, fractions, and scale-dependent instrument readings) and are
// correct as written. Do not "fix" them to a dimensioned type; each carries its
// rationale inline below.
//
// Being declared with a dimensioned type does not imply anything reads it: see
// "Declared-only material properties" immediately after §6.3 for the register.

// Elastic, Strong, Hard, Ductile are free-standing (no MaterialSpec base) — deliberate
// design drift #3487. Conformers carry density/name via a separate `material : MaterialSpec`
// slot rather than inheriting from the base trait directly.
trait Elastic {
    param youngs_modulus : Pressure
    param poissons_ratio : Real // dimensionless
    param shear_modulus : Pressure = undef // optional — omit when not independently measured
    constraint 0 < poissons_ratio < 0.5
}
trait Strong {
    param yield_strength : Pressure
    param ultimate_tensile_strength : Pressure
    param compressive_strength : Pressure = undef // optional — omit when not reported
    constraint ultimate_tensile_strength >= yield_strength
}
trait Hard {
    param hardness_value : Real // dimensionless — scale-dependent (Rockwell/Brinell/Vickers/Shore)
    param hardness_scale : HardnessScale
}
enum HardnessScale { Rockwell_A, Rockwell_B, Rockwell_C, Brinell, Vickers, Shore_A, Shore_D }
trait FatigueRated : MaterialSpec {
    param fatigue_limit : Pressure = undef        // optional — stress amplitude for unlimited cycles
    param fatigue_strength_at : Pressure = undef  // optional — stress amplitude at fatigue_cycles
    param fatigue_cycles : Int = undef            // optional — cycle count for fatigue_strength_at
}
trait FractureTough : MaterialSpec {
    param fracture_toughness : FractureToughness  // Pa·√m — tightened from Scalar<> by task #3115
}
trait Ductile {
    param elongation_at_break : Real // dimensionless
    param reduction_of_area : Real = undef // optional — omit when not reported
}
trait ImpactResistant : MaterialSpec {
    param charpy_impact : Energy = undef  // optional — energy absorbed in Charpy test (J)
    param izod_impact : Energy = undef    // optional — energy absorbed in Izod test (J)
}
trait Damping : MaterialSpec {
    param damping_ratio : Real  // fraction of critical damping (dimensionless)
    param loss_factor : Real    // ratio of dissipated to stored energy per cycle (dimensionless)
}
```

### 6.3 `std.materials.thermal`

```
trait ThermallyCharacterized : MaterialSpec {
    param thermal_conductivity : ThermalConductivity
    param specific_heat : SpecificHeat
    param thermal_expansion : ThermalExpansion       // 1/K — tightened by task #3112/#3115
    param melting_point : Temperature = undef
    param max_service_temperature : Temperature = undef
    param glass_transition : Temperature = undef
}
// Refractory threshold: 1500.0 K (≈ 1226.85 °C). This is a substantive threshold
// lowering from the former `>= 1500degC` aspiration — 1500 K is approximately 273 K
// (≈ 273 °C) below 1500 °C, a significant relaxation of the physical refractory
// criterion. The threshold was intentionally redefined at 1500 K in task #3112 (not a
// neutral K-typed re-expression of 1500 °C; 1500 °C ≈ 1773 K).
trait Refractory : ThermallyCharacterized {
    constraint max_service_temperature >= 1500.0K
}
```

#### Declared-only material properties (no production readers)

Some material params above are *declared* with a dimensioned type but are never
*read*. A dimensioned type is evidence of intent, not of consumption, so the gap is
registered here rather than left for a reader to infer. See
`INV-SF-3 declared-intent-consumed-or-diagnosed` in
`docs/legibility/design-invariants.md` — that file is the single normative copy of
the rule, cited here by slug and deliberately not restated.

"Reader" below means a **production** reader: a Rust/host consumer, or a live DSL
`constraint`/expression that uses the value. The sweep rule is stated generically
rather than as a path list, so it does not drift as files move — **a hit is not a
reader if it is** a declaration (including a re-declaration with a default), a
comment, an identifier appearing only in a name (a test fn name, a diagnostic
string), anything under `examples/**`, or anything inside a `tests/` tree or a
`#[cfg(test)]` body — including test fixtures such as
`reify-test-support/src/fixtures.rs`, which declares these params in fixture DSL
rather than reading them. Re-running the sweep therefore yields many hits for both
properties below; none of them is a reader.

| Property | Declared at | Production readers | Ruling |
|---|---|---|---|
| `shear_modulus` | `materials_mechanical.ri:100` | none repo-wide | **kept, deliberately inert** — ratified #5801; retirement rejected |
| `thermal_expansion` | `materials_thermal.ri:41` | none repo-wide | **kept, deliberately inert** — ratified #5801; retirement rejected |

Both rows record a CLOSED decision (#5801), not an open tracking cite. This
subsection is the single home for that ruling and its rationale; each declaration
site carries only a pointer back here.

- **No consumer is landed.** Nothing consumes either value: there is no thermal
  solver to read `thermal_expansion`, and no orthotropic-shear path that would read
  `shear_modulus` on its own. Building either is out of scope for
  `docs/prds/v0_6/dimension-checked-readers.md` §10.
- **Neither is retired.** `thermal_expansion` is a *required* member of
  `ThermallyCharacterized`, so deleting it would break every conformer and drop the
  trait contract shown above. `shear_modulus` is optional (`= undef`), so keeping
  it inert costs conformers nothing, and the conformers that do supply it keep a
  real datasheet value.
- **Neither is an INV-SF-5 placeholder.** Each is fully typed, dimensioned and
  *data-carrying*. That is a runtime claim, so it is pinned in code rather than
  only here: `crates/reify-eval/tests/stdlib_prelude_tests.rs` asserts that
  `shear_modulus` reaches eval in SI (`eval_with_prelude_trait_conformance`), and
  that all three required `ThermallyCharacterized` scalars do
  (`eval_carries_thermally_characterized_scalars_in_si`). With no reader to notice
  a value going missing, that suite is what goes red if one stops arriving, so the
  ruling must then be revisited rather than quietly becoming false.

**`thermal_conductivity` is deliberately absent from that table.** The name is
declared at two independent sites, and they differ:

- `ThermallyConductive.thermal_conductivity` (`structural_physical.ri`) is
  **not** declared-only — the `ThermallyConductive` trait body carries
  `constraint thermal_conductivity > 0W/(m*K)`, a live DSL reader. For this site
  the zero-reader claim holds only when scoped to **Rust/host** readers.
- `ThermallyCharacterized.thermal_conductivity` (`materials_thermal.ri:39`) is a
  *separate* param that merely shares the name, and it has no reader of its own:
  no constraint in `materials_thermal.ri`, and its only non-test Rust hit is
  inside a `#[cfg(test)]` body.

The second site is nonetheless **not** registered above. The ratified ruling in
**#5801** names both declaration sites and treats `thermal_conductivity` as one
property that it explicitly does not own, so adding a row against #5801 would
assign it an ownership it declines.

#5801 has since answered the split question this reference left to it: **no
separate owner is needed, because the ruling is trait-scoped.** Inertness at
`ThermallyCharacterized` follows from what the trait *is* — a material-datasheet
characterization surface with no thermal solver behind it — and not from any one
param. The measurement behind that: the trait's **entire** required scalar triple
is reader-free — `thermal_conductivity` (`:39`), `specific_heat` (`:40`) and
`thermal_expansion` (`:41`) — where `specific_heat`'s only non-declaration hit
repo-wide is a test fn name below the `#[cfg(test)]` boundary in
`crates/reify-core/src/dimension.rs`. Registering one of the three while leaving
two unmentioned is what made this table look arbitrary and invited re-filing; a
trait-scoped ruling removes that without minting a speculative new owner, and
without the ownership #5801 declines. The distinction between the two
`thermal_conductivity` sites stays recorded above so it is not silently lost.

This supersedes correction 2 of `docs/prds/v0_6/dimension-checked-readers.md` §2.4
and the matching §10 out-of-scope entry, both of which listed `thermal_conductivity`
among the properties with "zero production readers repo-wide". That PRD's §2.4
correction 2, its ο signal and its §10 entry were amended to match in the same
change as this register, so no superseded claim is left standing there.

### 6.4 `std.materials.electrical`

```
trait ElectricallyCharacterized : MaterialSpec {
    param resistivity : ElectricResistivity         // Ω·m — tightened by task #3115
    param dielectric_constant : Real = undef        // dimensionless
    param dielectric_strength : DielectricStrength = undef  // V/m — tightened by task #3115
    param magnetic_permeability : Real = undef      // dimensionless
}
trait Conductive : ElectricallyCharacterized {
    constraint resistivity < 0.0001ohm*m
}
// Insulating: dielectric_strength constraint replaced by a positivity bound (task #2484).
// When a conformer omits dielectric_strength (optional), `> 0.0V/m` evaluates as
// `Undef > 0.0V/m → Undef` (Kleene, arch §2.5), producing Satisfaction::Indeterminate
// + a ConstraintIndeterminate Warning rather than a hard error.
trait Insulating : ElectricallyCharacterized {
    constraint resistivity > 1000000ohm*m
    constraint dielectric_strength > 0.0V/m
}
```

### 6.5 `std.materials.optical`

```
trait OpticallyCharacterized : MaterialSpec {
    param refractive_index : Real
    param absorption_coefficient : AbsorptionCoeff = undef  // 1/m — tightened by task #3115
    param transmittance : Real = undef
    param reference_thickness : Length = undef
}
```

### 6.6 `std.materials.chemical`

```
trait CorrosionResistant : MaterialSpec {
    param corrosion_class : CorrosionClass
}
enum CorrosionClass { C1, C2, C3, C4, C5 }
trait Biocompatible : MaterialSpec {
    param biocompatibility_class : BiocompatibilityClass
}
enum BiocompatibilityClass { USP_Class_I, USP_Class_VI, ISO_10993 }
```

---

## 7. `std.tolerancing`

### 7.1 `std.tolerancing.dimensional`

```
structure def DimensionalTolerance {
    param nominal : Length
    param upper_deviation : Length
    param lower_deviation : Length
    let upper_limit = nominal + upper_deviation
    let lower_limit = nominal + lower_deviation
    let tolerance_band = upper_deviation - lower_deviation
    constraint upper_deviation >= lower_deviation
}

fn symmetric_tolerance(nominal: Length, deviation: Length) -> DimensionalTolerance
fn limit_tolerance(upper: Length, lower: Length) -> DimensionalTolerance

structure def Fit {
    param hole_tolerance : DimensionalTolerance
    param shaft_tolerance : DimensionalTolerance
    param fit_type : FitCategory
    pub let max_clearance = hole_tolerance.upper_limit - shaft_tolerance.lower_limit
    pub let min_clearance = hole_tolerance.lower_limit - shaft_tolerance.upper_limit
}
enum FitCategory { Clearance, Transition, Interference }

structure def ISOToleranceGrade {
    param grade : Int
    param nominal_min : Length
    param nominal_max : Length
    pub let tolerance_value = iso_it_tolerance(nominal_min, nominal_max, grade)  // ISO 286-1 IT5–IT18, nominal ≤500mm
}
```

### 7.2 `std.tolerancing.geometric`

```
trait GeometricTolerance {
    param tolerance_value : Length
    param feature : Geometry
    param material_condition : MaterialCondition = MaterialCondition.RFS
    pub let nominal_zone = ...  // scalar effective zone SIZE (Length) = effective_tolerance_zone(tolerance_value, material_condition, departure); geometric-region form deferred (needs zone-construction kernel op — out of scope)
}
enum MaterialCondition { MMC, LMC, RFS }

structure def Datum {
    param label : String
    param feature : Geometry
}

// Form tolerances (no datum)
trait FormTolerance : GeometricTolerance
structure def Flatness : FormTolerance { ... }
structure def Straightness : FormTolerance { ... }
structure def Circularity : FormTolerance { ... }
structure def Cylindricity : FormTolerance { ... }

// Orientation tolerances (require datums)
trait OrientationTolerance : GeometricTolerance { ... }
structure def Parallelism : OrientationTolerance { ... }
structure def Perpendicularity : OrientationTolerance { ... }
structure def Angularity : OrientationTolerance {
    param nominal_angle : Angle
}

// Location tolerances
trait LocationTolerance : GeometricTolerance { ... }
structure def Position : LocationTolerance { ... }
structure def Concentricity : LocationTolerance { ... }
structure def Symmetry : LocationTolerance { ... }

// Runout
structure def CircularRunout : GeometricTolerance { ... }
structure def TotalRunout : GeometricTolerance { ... }

// Profile
structure def ProfileOfSurface : GeometricTolerance { ... }
structure def ProfileOfLine : GeometricTolerance { ... }

// Universal conformance
constraint def Conforms {
    param tolerance : GeometricTolerance
    // Handles MMC/LMC/RFS material condition expansion
}
```

A tolerance zone as a real `Solid` — `zone_slab`, `zone_cylinder`, `zone_annulus`,
`zone_profile` — is built by §3.2's GD&T tolerance-zone constructors.

### 7.3 `std.tolerancing.surface`

```
structure def SurfaceFinish {
    param parameter : SurfaceParameter
    param value : Length
    param direction : SurfaceDirection = SurfaceDirection.Multidirectional
    param process : String = ""
}
enum SurfaceParameter { Ra, Rz, Rq, Rt, Rp, Rv, Rsk, Rku }
enum SurfaceDirection { Parallel, Perpendicular, Crossed, Multidirectional, Circular, Radial }

fn require_finish(feature: Geometry, finish: SurfaceFinish) -> Bool
```

---

## 8. `std.process`

```
trait Process {
    param duration : Time = undef
    param cost : Scalar<Money> = undef
}
```

**Process categories (gerund-form traits):**

```
trait Subtracting : Process {
    param tool_access : Solid
    param min_feature_size : Length
    param achievable_finish : Length
}
trait Adding : Process {
    param layer_thickness : Length
    param min_feature_size : Length
    param build_volume : Solid
    param max_overhang_angle : Angle
}
trait Forming : Process {
    param min_bend_radius : Length
    param max_draw_depth : Length
    param draft_angle : Angle
}
trait Joining : Process {
    param joint_strength : Pressure
    param reversible : Bool
}
trait Parting : Process {
    param kerf_width : Length
    param min_feature_size : Length
}
trait SurfaceTreating : Process {
    param coating_thickness : Length = undef
    param achievable_finish : Length
}
trait HeatTreating : Process {
    param treatment_temperature : Temperature
    param hold_duration : Time
}
```

**DFM framework:**

```
enum DFMSeverity { Info, Warning, Error }

trait DFMRule {
    param rule_name  : String
    param severity   : DFMSeverity
    param applies_to : Process
    param subject    : Solid
}
```

At `reify check` time (with a geometry kernel), the engine realizes each
`DFMRule.subject : Solid` and auto-measures it against the bound process
capability — no hand-declared measured feature:

- **`Adding.max_overhang_angle`** → emits `{I,W,E}_DFM_OVERHANG` at the
  rule's declared `severity` when the solid has unsupported faces dipping
  beyond the threshold. Default build direction: +Z.
- **`Forming.draft_angle`** → emits `{I,W,E}_DFM_DRAFT` at the rule's
  declared `severity` when wall-face draft is insufficient. Also emits
  `E_DFM_UNDERCUT` (always `Error`, regardless of rule severity) when a
  re-entrant wall is detected. Default pull direction: +Z.
- **`Subtracting/Adding/Parting.min_feature_size`** → emits
  `{I,W,E}_DFM_MIN_WALL` (thinnest wall, measured as the medial-axis
  d⁺+d⁻ sum) and `{I,W,E}_DFM_MIN_FEATURE` (thinnest solid cross-section,
  measured as the ridge 2|ϕ| from the SDF) at the rule's declared `severity`
  when either measured thickness is below `min_feature_size`. Both values are
  conservative sampled lower bounds (voxel resolution); features below the
  resolution floor are reported Indeterminate, never a false violation. No
  hand-declared measured thickness is needed — the engine measures. This arm
  requires **both** a BRep kernel (OCCT, for mesh tessellation) and an
  OpenVDB voxel kernel (for Mesh→Voxel conversion and medial-axis extraction);
  with only one kernel present, the measurements degrade to Indeterminate.

When no geometry kernel is present, the pass is a safe no-op — Indeterminate,
never a false violation.

See `examples/process/std_process_dfm_metrology.ri` for a complete worked
example covering overhang, draft, undercut, and a conforming rule that emits
nothing.

See `examples/process/std_process_dfm_thickness.ri` for a worked example of
the min-feature-size thickness arm (Subtracting process, three violating rules
at Info/Warning/Error severity with distinct thin subjects, and a conforming
thick rule that emits nothing).

**DFM constraint defs:**

Alongside the auto-measurement pass above, `std.process` ships a **declarative
DFM engine**: `pub constraint def`s over declared process-capability params and
cheaply-measured design values, backed by the `fits_build_volume` bbox
comparator (§3.10).

```
// Universal scalar manufacturability check: measured >= capability.
pub constraint def Manufacturable {
    param measured   : Length
    param capability : Length
    measured >= capability
}

// Subtracting — geometry-backed (requires OCCT kernel for bounding_box).
pub constraint def FeatureManufacturable {
    param proc    : Subtracting
    param feature : Length
    feature >= proc.min_feature_size
}

// Forming — pure-scalar; evaluates to Satisfied/Violated without a kernel.
pub constraint def BendManufacturable {
    param proc        : Forming
    param bend_radius : Length
    bend_radius >= proc.min_bend_radius
}
pub constraint def DrawManufacturable {
    param proc       : Forming
    param draw_depth : Length
    draw_depth <= proc.max_draw_depth
}
pub constraint def DraftManufacturable {
    param proc  : Forming
    param draft : Angle
    draft >= proc.draft_angle
}

// Adding — geometry-backed (requires OCCT kernel for bounding_box).
pub constraint def FitsBuildVolume {
    param proc : Adding
    param part : Solid
    fits_build_volume(bounding_box(part), bounding_box(proc.build_volume))
}
```

The scalar defs (`Manufacturable`, `BendManufacturable`, `DrawManufacturable`,
`DraftManufacturable`) evaluate to definite Satisfied/Violated under plain
`reify check` (no geometry kernel required). The geometry-backed defs
(`FeatureManufacturable`, `FitsBuildVolume`) require the OCCT kernel to resolve
`bounding_box(solid)`; without one they are Indeterminate. `fits_build_volume`
emits a build-volume DFM diagnostic (`{I,W,E}_DFM_BUILD_VOLUME`) at the severity
named by its optional third `DFMSeverity` argument (default `Warning`).
See `examples/process/std_process_dfm.ri` for a worked example of the
declarative scalar + build-volume surface.

---

## 9. `std.io`

**Boundary abstractions:**

```
trait Source                  // Something enters design scope
trait Sink                   // Something leaves design scope

trait Input : Source {
    param source : String
    param provenance : Provenance = undef
}

trait Buy : Source {
    param supplier : String
    param part_number : String
    param unit_cost : Scalar<Money>
    param lead_time : Time = undef
}

trait Output : Sink {
    param format : OutputFormat = undef
}

trait Discard : Sink {
    param reason : DiscardReason
    param disposal_method : DisposalMethod
}

enum DiscardReason { Offcut, Scrap, FailedInspection, Waste }
enum DisposalMethod { Recycle, Landfill, Reprocess }

structure def Provenance {
    param source_tool : String
    param source_version : String = undef
    param timestamp : String = undef        // ISO 8601 string; no Date type in v0.1
    param tolerance_guarantee : Length = undef
}

enum OutputFormat { STEP, STL, ThreeMF, Display }
```

**Format occurrences (`std.io.formats`):**

```
occurrence def STEPOutput : Output {
    param subject : Structure
    param version : STEPVersion = STEPVersion.AP214
    constraint determined(subject.geometry)
}
enum STEPVersion { AP203, AP214, AP242 }

occurrence def STLOutput : Output {
    param subject : Solid
    param resolution : Length
}

occurrence def ThreeMFOutput : Output {
    param subject : Structure
    param include_materials : Bool = true
    param include_colors : Bool = true
}

occurrence def DisplayOutput : Output {
    param subject : Geometry
    param pane : Int = 0
    param style : DisplayStyle = undef
}

structure def DisplayStyle {
    param color : Vector3<Dimensionless> = vec3(0.7, 0.7, 0.7)
    param opacity : Real = 1.0
    param wireframe : Bool = false
}

occurrence def STEPInput : Input {
    param result : Structure
    param version : STEPVersion = undef
}

occurrence def PointCloudInput : Input {
    param result : PointCloud
    param format : PointCloudFormat = undef
}
enum PointCloudFormat { PLY, PCD, XYZ, LAS }
```

---

## 10. `std.analysis`

**Type aliases.** `Stress` (= `Pressure`) and `Strain` (= `Dimensionless`) are user-facing spelling aliases — both resolve to the same `Type::Scalar` dimension as their base and are interchangeable in dimensional algebra.

```
trait Analysis {
    // yield_strength deliberately stays `Real`: it belongs to task 5807, not to
    // RULING Q7 posture 2 (#6165), which scoped itself to AnalysisResult.
    param yield_strength : Real        // material yield strength for safety-factor (Pa; Real placeholder)
    constraint yield_strength > 0
}

trait AnalysisResult {
    param von_mises_stress    : Stress
    param principal_stress_1  : Stress
    param principal_stress_2  : Stress
    param principal_stress_3  : Stress
    param max_shear_stress    : Stress
    param safety_factor_value : Real
    constraint von_mises_stress >= 0
    constraint max_shear_stress >= 0
    constraint safety_factor_value > 0
}
```

`AnalysisResult` **participates in dimension checking**. Its five stress params
— `von_mises_stress`, `principal_stress_1/2/3`, `max_shear_stress` — are
dimension-checked `Scalar<Pressure>`, spelled via the `Stress` alias documented
above; they were tightened from `Real` by RULING Q7 posture 2 (task #6165) so
that a trait member's declared type matches the `Scalar<Pressure>` the producing
builtins under "Stress post-processing" below already yield. `safety_factor_value`
stays `Real` because it is genuinely dimensionless. The user-visible consequence:
a conformer that declares any of the five stress params `: Real` is **rejected at
compile time** (`TypeMismatchForTraitMember`, one diagnostic per member) — declare
them `: Stress` (equivalently `: Pressure`) with Pa-valued defaults. The bare `0`
in the positivity constraints above is correct as written: a syntactic zero
comparison operand is coerced to its sibling operand's dimension, so do **not**
spell it `0Pa`. `Analysis.yield_strength` deliberately remains `Real`, pending
task 5807. (The v0.1 doc's `mesh_resolution`/`convergence_target` on `Analysis`
and `source`/`mesh` on `AnalysisResult` were never shipped — task 341.)

**Stress post-processing (`std.analysis.stress`):**

```
// Pointwise — a concrete 3×3 stress tensor (e.g. 100MPa * outer(e1, e1))
fn von_mises(stress: Tensor<2, 3, Pressure>) -> Pressure
fn principal_stresses(stress: Tensor<2, 3, Pressure>) -> List<Pressure>
fn safety_factor(stress: Tensor<2, 3, Pressure>, yield_strength: Pressure) -> Real
fn max_shear(stress: Tensor<2, 3, Pressure>) -> Pressure

// Field-lifted — the same reduction at every sample point (e.g. ElasticResult.stress, §16)
fn von_mises(stress: Field<Point3<Length>, Tensor<2, 3, Pressure>>) -> Field<Point3<Length>, Scalar<Pressure>>
fn principal_stresses(stress: Field<Point3<Length>, Tensor<2, 3, Pressure>>) -> Field<Point3<Length>, List<Scalar<Pressure>>>
fn safety_factor(stress: Field<Point3<Length>, Tensor<2, 3, Pressure>>, yield_strength: Pressure) -> Field<Point3<Length>, Scalar<Dimensionless>>
fn max_shear(stress: Field<Point3<Length>, Tensor<2, 3, Pressure>>) -> Field<Point3<Length>, Scalar<Pressure>>
```

The argument's shape picks the form: a `Field` argument takes the field-lifted
path, a concrete tensor the pointwise one. The pointwise form is the one PRD
v0_3/structural-analysis-fea.md task 5 specifies, ruled by #2884:
`von_mises(stress: Tensor<2,3,Pressure>) -> Pressure`. Each field-lifted form is
that reduction applied at every sample point. `principal_stresses` yields the
three principal stresses in ascending order — over a field, every sample is
that three-element list. The tensor argument is not dimension-checked today, so
`von_mises`, `max_shear` and `principal_stresses` carry the tensor's own
quantity: a dimensionless tensor yields `Real` (the same rule §15 states for
`stress_invariants`).

`stress_invariants`, the fifth stress-tensor reduction, is documented with its result structure in §15 (`std.fea`). Unlike the four above, it takes a concrete 3×3 tensor only and has no `Field` form.

---

## 11. `std.fields`

**Interpolation (`std.fields.interpolation`):**

```
enum InterpolationMethod { Linear, NearestNeighbor, Cubic, RBF, Kriging }
// Linear, NearestNeighbor, and Cubic are supported by from_samples.
// RBF and Kriging emit E_INTERP_METHOD_UNSUPPORTED (hard error at eval time).

fn constant_field<D, C>(value: C) -> Field<D, C>
fn fn_field<D, C>(f: fn(D) -> C) -> Field<D, C>
fn from_samples<D, C>(points: List<D>, values: List<C>, method: InterpolationMethod = InterpolationMethod.Linear) -> Field<D, C>
```

**Spatial operations (`std.fields.spatial`):**

```
fn compose<A, B, C>(f: Field<B, C>, g: Field<A, B>) -> Field<A, C>
// compose(f, g)(p) = f(g(p))  — applies g first, then f.
fn sample<D, C>(field: Field<D, C>, at: D) -> C
fn restrict<D, C, G: Geometry>(field: Field<D, C>, region: G) -> Field<D, C>
fn clamp_field<D, Q: Dimension>(field: Field<D, Scalar<Q>>, lo: Scalar<Q>, hi: Scalar<Q>) -> Field<D, Scalar<Q>>
fn remap_field<D, Q: Dimension>(field: Field<D, Scalar<Q>>, from_range: Range<Scalar<Q>>, to_range: Range<Scalar<Q>>) -> Field<D, Scalar<Q>>
fn threshold<D, Q: Dimension>(field: Field<D, Scalar<Q>>, value: Scalar<Q>) -> Field<D, Bool>
```

**Differential operators** — prelude builtins implemented natively in
`reify-expr` (`calculus.rs`) / `reify-stdlib`, **not** `.ri` `fn` declarations.
The `@optimized` annotation attaches only to `.ri` `fn` / `constraint def`
bodies (e.g. the solver/modal/dynamics fns), so it does **not** apply to these
built-in operators:

```
fn gradient<N: Nat, Q: Dimension>(field: Field<Point<N,Length>, Scalar<Q>>) -> Field<Point<N,Length>, Vector<N, Q/Length>>
fn divergence<N: Nat, Q: Dimension>(field: Field<Point<N,Length>, Vector<N,Q>>) -> Field<Point<N,Length>, Scalar<Q/Length>>
fn curl<Q: Dimension>(field: Field<Point3<Length>, Vector3<Q>>) -> Field<Point3<Length>, Vector3<Q/Length>>
fn laplacian<N: Nat, Q: Dimension>(field: Field<Point<N,Length>, Scalar<Q>>) -> Field<Point<N,Length>, Scalar<Q/Length^2>>
```

**`ElasticResult` derivative channels.** Distinct from the operators above:
these are *result channels* populated by `solve_elastic_static`, not operators
you apply. They are documented here so the operator `curl` and the result
channel `curl` sit adjacent and cannot be confused. The full `ElasticResult`
declaration, and which channels each solve route fills, is in §16.3.

```
ElasticResult.curl         : Field<Point3<Length>, Vector3<Real>>    // ∇×u
ElasticResult.rotation     : Field<Point3<Length>, Vector3<Angle>>   // ∇×u / 2
ElasticResult.shear_angles : Field<Point3<Length>, Vector3<Angle>>   // (γ_yz, γ_zx, γ_xy)
```

(`stdlib/solver_elastic.ri` spells curl's quantity `Dimensionless`; `Real` is
the dimension-position synonym for it, so the two declarations are the same
type.)

`curl` is **dimensionless by decision, not by default** (ruling task #6164).
∇×u is Length/Length, so the derivative algebra stays quotient-pure, and
`result.curl` is type-identical to `curl(result.displacement)` — the operator
row above. An angle is an arc measure, and ANGLE is introduced only at named
primitives that assert one (`asin`, `orient_log`), never by differentiation.

`rotation` is that named primitive here: the infinitesimal rotation vector
ω = ∇×u / 2, and the designated crossing where the radian enters explicitly.
The two channels are exactly related by `curl = 2 * rotation`, componentwise
and bit-exactly. `rotation` is valid as an angle only in the small-deformation
regime (‖∇u‖ ≪ 1); the exact finite-rotation extraction is the polar
decomposition F = RU of the deformation gradient, which is future work — hence
a new channel rather than a retype of `curl`.

Both are populated on the tet/solid path and are `undef` on the shell path
(honest absence, as for `divergence` / `gradient`).

Having `rotation` carry a real ANGLE unlocks three things that
`Vector3<Real>` cannot express:

- `rotational_stiffness * rotation` reduces to a **torque** — N·m/rad² × rad
  = N·m/rad — instead of collapsing to a dimensionless product;
- `deg` / `rad` literals become usable in assertions and constraints against
  the channel — worked example: `examples/differential_field_ops.ri` carries
  `constraint rot_probe > 0.001deg` / `constraint rot_probe < 0.5deg`, gated
  in CI by `differential_field_ops_e2e`. One limitation: the comparison is
  against an ANGLE **scalar** (there, `magnitude` of a sampled
  `Vector3<Angle>`), because no in-language Vector3 component access exists
  yet — a per-component `deg` comparison is still out of reach;
- a future `d/dt` of `rotation` yields **angular velocity** (rad/s) rather
  than a bare frequency (1/s).

`shear_angles` (task #6183) is the second named crossing, built the same way
from `gradient`. Its components are the Voigt-order **engineering** shear
strains (γ_yz, γ_zx, γ_xy), with γ_ij = ∂u_i/∂x_j + ∂u_j/∂x_i = 2·ε_ij — the
doubled symmetric off-diagonals of `gradient`, read as angles (× η = 1 rad).
`gradient` itself stays `Tensor<2,3,Real>`: a tensor has one quantity slot, so
an angle reading of it is extracted by a named channel, never by retyping it.
The same small-deformation proviso applies (‖∇u‖ ≪ 1). It is populated on the
tet/solid path and `undef` on the shell path.

Worked example: `examples/differential_field_ops.ri` carries
`constraint shear_probe < shear_allowable`, where `shear_probe` is `magnitude`
of the sampled `Vector3<Angle>`, gated in CI by `differential_field_ops_e2e`.
Bounding the magnitude is conservative, since ‖γ‖₂ ≥ max_i |γ_i|.
Per-component `deg` comparisons stay in the Rust harness until in-language
Vector3 component access exists.

See `docs/prds/v0_6/differential-field-operators.md` for the decision table
and the full channel specification.

---

## 12. `std.determinacy`

**Predicates (compiler intrinsics, in prelude):**

```
fn determined(param_ref) -> Bool
fn constrained(param_ref) -> Bool
fn undetermined(param_ref) -> Bool
fn partially_determined(param_ref) -> Bool    // constrained && !determined
```

**Why vs. whether:** these predicates answer *whether* a param is determined,
constrained, undetermined, or partially determined -- they say nothing about
*why* an undetermined value is `undef`. A separate read-only undef-cause
tracer answers that: it reconstructs the complete set of root causes for an
`undef` cell and surfaces them in `reify eval` output, GUI hover/parameter-panel,
and LSP hover, e.g.:

```
wall_thickness = undef  (because: outer_diameter unbound, wall_ratio unbound)
```

The tracer is tooling, not a `std.determinacy` intrinsic -- an in-language
`why()`/`explain()` intrinsic was considered and explicitly rejected, since it
would leak implementation-defined reason text into language semantics. See
spec §9.2.9 for the tracer's cause set and its three surfaces.

**Purpose-body intrinsics (compiler-recognized, valid ONLY inside a `purpose` body):**

```
AllParamsDetermined(subject : Structure)
// Compiler intrinsic — desugars at compile time to:
//   forall __p in subject.params: determined(__p)
// Valid ONLY inside a purpose body; used elsewhere → E_DETERMINACY_INTRINSIC_SCOPE.

AllGeometryDetermined(subject : Structure)
// Compiler intrinsic — desugars at compile time to:
//   forall __p in subject.geometric_params: determined(__p)
// Valid ONLY inside a purpose body; used elsewhere → E_DETERMINACY_INTRINSIC_SCOPE.
```

Both intrinsics are recognized by the compiler and transformed into reflective `forall`
quantifiers over the subject's param set at compile time (PRD §8.1).  They are **not**
ordinary `constraint def` declarations — a `constraint def` cannot take a `Structure`
entity-ref, and `.params` / `.geometric_params` reflective queries are valid only in
purpose bodies.

**`RepresentationWithin` — post-realization assertion:**

`RepresentationWithin(subject, bound)` is a structural constraint placed directly in a
structure body.  It asserts that the **sampled facet-chord deviation** of the realized
mesh for `subject` does not exceed `bound` (a `Length` value).

Semantics (three-valued, evaluated after `tessellate_realizations`):

- **Satisfied** — maximum sampled facet-chord deviation ≤ `bound`.
- **Violated** — at least one sampled facet-chord deviation > `bound`.
- **Indeterminate** — `subject` was not realized (stub build without OCCT, or
  realization not requested) → never a false `Violated` (C1 graceful degradation).

> **PRD §8.3 caveat — sampled lower bound:** the metric is a sampled lower bound on the
> true Hausdorff chord error (4 interior sample points per facet).  `Satisfied` means
> "no sampled point exceeded the bound" — it is **not** an everywhere-within-tolerance
> guarantee.  Use a finer `#precision` directive to reduce the measurement gap.

```
structure CheckSpec {
    param subject : MyGeom
    constraint RepresentationWithin(subject, 1mm)  // Violated if sampled deviation > 1mm
}
```

**Example purposes (`std.determinacy.purposes`):**

```
purpose design_review(subject : Structure) {
    constraint AllParamsDetermined(subject)
}

purpose simulation_ready(subject : Physical) {
    constraint AllGeometryDetermined(subject)
    constraint determined(subject.material)
}
```

---

## 13. `std.mechanism`

The `std.mechanism` library adds stdlib-level kinematic mechanism modelling. v0.1 ships **forward kinematics over open chains** with **prismatic, revolute, and position-coupling** joints, a **batch-sweep** API, and an **interference/clearance query**. Closed chains — bodies reachable via two distinct joint paths — are detected as a build-time error in v0.1 and deferred to v0.2 (see `v0_2/kinematic-constraints.md`). No new core syntax or IR is introduced: joints, mechanisms, and motion variables are pure stdlib values. This honours the language spec rationale (spec line 36): "Domain complexity (GD&T, DFM rules, kinematic joints, material databases) belongs in community-driven libraries."

### 13.1 `std.mechanism.joints`

Joint primitives are first-class stdlib values. Each joint type internally exposes `transform_at`, which returns a `Transform<3>` for a given motion-variable value. User code reaches it through the mechanism builder and snapshot APIs rather than calling `transform_at` directly.

**Joint types and traits:**

```
trait Joint          // root marker — every joint kind conforms (Prismatic, Revolute, Coupling, Fixed, ...)
trait HasMotion {    // joint kinds with a concrete-dimension motion variable (Prismatic, Revolute, Coupling)
    type MotionValue  // required associated type; no default
}
trait DrivingJoint: Joint {}   // Prismatic and Revolute only; may be bound or swept directly
                               // Coupling<P> and Fixed do NOT implement DrivingJoint: Coupling derives
                               // its motion from a parent joint, Fixed has no motion variable at all

structure def Prismatic : DrivingJoint + HasMotion {  // 1-DOF translation; Prismatic::MotionValue ⇒ Length
    type MotionValue = Length
}
structure def Revolute : DrivingJoint + HasMotion {   // 1-DOF rotation;    Revolute::MotionValue ⇒ Angle
    type MotionValue = Angle
}
structure def Coupling<P: DrivingJoint + HasMotion> : Joint + HasMotion {  // derives motion from joint P
    type MotionValue = P::MotionValue  // Coupling<P>::MotionValue ⇒ P::MotionValue; not a DrivingJoint
}
structure def Fixed : Joint {}  // 0-DOF rigid sub-assembly grouping; no motion variable, not a DrivingJoint
```

This hierarchy is enforced via nominal conformance, not merely declared: `bind`/`sweep`/`dim` (§13.3–§13.4) carry a `DrivingJoint` bound checked at both the runtime (L1) and compile-time (L2) layers and reject `Coupling`/`Fixed` arguments with `error[E_MECHANISM_NONDRIVING_JOINT]`.

`JointBinding` (the `bind()` return type, §13.3) and `JacobianColumn` (the `joint_jacobian` return type, below) are likewise declared structures — `bind(joint, value)` and `joint_jacobian(joint)` return typed `JointBinding`/`JacobianColumn` values rather than bare `Map`s. `JointBinding` is still a field-less marker (its field layout is a follow-on, not part of this reconciliation); `JacobianColumn` does declare its members, `angular` and `linear`, so a column's parts are readable from user code.

The parametric spelling `Coupling<P>` and the projected associated type `P::MotionValue` above are the stdlib's own internal nominal-generic declarations, which the compiler resolves and enforces today. Writing a *user*-authored generic function or structure parameterized over an arbitrary joint kind (`fn foo<J: DrivingJoint>(j: J) -> ...` in user code) requires general user-defined generics, a separate, broader language feature that has not shipped — tracked by the generics PRD (tasks 4232/4235); `Coupling<P>` should be read as a forward-reference to that surface, not as evidence it already exists for user code. At runtime every joint kind, `Coupling<P>` included, is still represented as an untyped `Value::Map` — the nominal types above are compile-time-only tags.

A joint axis is a `Direction` (§3.1), written `dir(x, y, z)`, for every joint kind: `prismatic`, `revolute` and `cylindrical` take it as their first argument, `planar` takes two, the joint structures declare `axis : Direction`, and `joint_axis` returns it as stored. A `vec3(..)` there is a check error hinting `write dir(x, y, z)`. It is a direction only, not the `Axis` datum of §3.10: where the joint sits is the optional pivot argument.

**Joint compliance — free vs constrained DOFs.** Each joint structure splits its six relative DOFs into *free* DOFs, which are its motion, and *constrained* DOFs. A free DOF may carry a spring (`spring_rate`; `none` means genuinely free, not rigid). Each symmetry group of constrained DOFs has one optional, isotropic compliance field, such as `radial_stiffness` or `tilt_stiffness`. Its default, `none`, is an ideal-rigid constraint. A free DOF has no compliance field, so `Prismatic(…, axial_stiffness: …)` is rejected with `E_CTOR_UNKNOWN_FIELD`. Only assembly modal analysis reads these fields, and kinematics ignores them. Joints built by the lowercase constructors below carry none and are ideal-rigid. A kind's groups are its declared `*_stiffness` params in `crates/reify-compiler/stdlib/kinematic.ri`, and the "Constrained-DOF compliance" block there gives each group's DOF directions.

```
let bearing = Prismatic(axis: dir(1, 0, 0), radial_stiffness: some(200N/um), tilt_stiffness: some(5000N*m/rad^2))
```

**Constructors:**

```
fn prismatic(axis: Direction, range: Range<Length>) -> Prismatic
fn revolute(axis: Direction, range: Range<Angle>) -> Revolute
fn couple<P: DrivingJoint + HasMotion>(other: P, ratio: Real, offset: P::MotionValue = zero) -> Coupling<P>
fn fixed() -> Fixed
```

`Prismatic` models 1-DOF translation along a fixed axis with motion-range bounds. `Revolute` models 1-DOF rotation about a fixed axis with angle-range bounds. `Coupling` derives its motion variable from another joint: `value = ratio * other.value + offset`. It re-drives that joint's whole geometry at the derived value — the parent's axis *and* its mount (the optional pivot third argument of `prismatic`/`revolute`, a `point3` or `frame3`) — so `transform_at(couple(p, r, o), v)` equals `transform_at(p, r * v + o)`: a lead-screw follower on a corner-pivoted lift travels at that corner, not at the world origin. The coupling captures its parent by value when it is built, so only a mount the parent already carries at that point is inherited: a `relate`-solved mount (a `sub … at auto` placement), which the engine writes into the parent joint's cell after evaluation, does not reach a coupling of that joint (task #7194). A negative ratio produces the counter-mass direction reversal shown in the worked examples (§13.6). `Fixed` (`fixed()`) is a 0-DOF rigid joint used to attach an immovable body — such as a stationary dock or parked tool — to `world` or to another body without introducing a motion variable; see the dock-pickup example in §13.6.

**`joint_axis`, `joint_range`, `joint_ratio`, and `joint_offset` accessors:**

```
fn joint_axis(j: Prismatic) -> Direction
fn joint_range(j: Prismatic) -> Range<Length>
fn joint_axis(j: Revolute) -> Direction
fn joint_range(j: Revolute) -> Range<Angle>
fn joint_ratio(j: Coupling<P>) -> Real
fn joint_offset(j: Coupling<P>) -> P::MotionValue
fn transform_at(j: Prismatic, v: Length) -> Transform<3>
fn transform_at(j: Revolute, v: Angle) -> Transform<3>
fn transform_at(j: Coupling<P>, v: P::MotionValue) -> Transform<3>
```

These are the registered builtin names (the `"joint_axis"`, `"joint_range"`, `"joint_ratio"`, and `"joint_offset"` arms of `eval_joints` in `crates/reify-stdlib/src/joints.rs`). Earlier drafts of this section used bare `axis`/`range`/`ratio`/`offset`, which return `Undef` — those names are not registered. No bare aliases are provided: Reify's builtin namespace is flat and global, so an unqualified `axis`/`range` would collide across unrelated stdlib modules; the `joint_`-prefixed spelling is the collision-safe, self-documenting form and is the only one that ships.

**Jacobian.** `joint_jacobian` is a live builtin (the `"joint_jacobian"` arm of `eval_joints` in
`crates/reify-stdlib/src/joints.rs`, delegating to `joint_jacobian_value`) that returns the analytic Jacobian column
for a single joint, used by the closed-chain loop-closure solver — see
[`v0_2/kinematic-constraints.md`](prds/v0_2/kinematic-constraints.md). The
returned type is `JacobianColumn`: the partial derivative of pose with respect
to the joint's own coordinate, dpose/dq, whose `angular`/`linear` components
carry per-joint-kind *rates* — for a revolute joint `linear` is m/rad, for a
prismatic joint `angular` is rad/m. That is why a column is deliberately **not**
a `Twist` (§3.1), which is a spatial velocity, dpose/dt, and why a column must
not be fed to `transform_exp`. The two types share the `angular`/`linear` key
names and nothing else; multiplying a column by a joint rate is the consumer's
job.

```
fn joint_jacobian(j: Prismatic) -> JacobianColumn    // angular = 0,        linear  = unit(axis)
fn joint_jacobian(j: Revolute)  -> JacobianColumn    // angular = unit(axis), linear = 0
fn joint_jacobian(j: Coupling<P>) -> JacobianColumn  // ratio * joint_jacobian(parent)
```

The axis is unit-normalized in the return value (matching `transform_at`'s
normalization). For `Coupling<P>`, the result is the parent's Jacobian
componentwise multiplied by the coupling ratio. Finite-difference Jacobians
for new joint types (cylindrical, planar, spherical) are deferred to v0.2's
joint-type-expansion task and are not part of this stdlib surface.

**Motion-variable units.** Each joint type has an associated motion-variable unit, exposed as the associated type `MotionValue` (declared by `trait HasMotion`), projected as `J::MotionValue`:

```
Prismatic::MotionValue           ⇒ Length
Revolute::MotionValue            ⇒ Angle
Coupling<Prismatic>::MotionValue ⇒ Length   // worked applied-base reduction: P::MotionValue[P:=Prismatic]
Coupling<P>::MotionValue         ⇒ P::MotionValue  // symbolic until P is substituted at a call site
```

`J::MotionValue` parameterises the binding and range types in §13.3–§13.4 so that `0mm .. 500mm` (a `Range<Length>`) is the natural sweep range for a `Prismatic` joint, `0deg .. 90deg` (a `Range<Angle>`) for a `Revolute`, and so on. For a `Coupling<Prismatic>` (such as the counter-mass in the worked example) the motion variable is also a `Length`, preserving dimensional coherence in the formula `value = ratio * other.value + offset`. The full projection-reduction algorithm (applied-base and type-param-base cases) is documented in PRD §4.3 (`docs/prds/type-args-and-assoc-type-projection.md`) and the as-built design note (`docs/design/assoc-type-projection-type-variants.md` §3).

#### Flexure constructors (pseudo-rigid-body)

The thirteen `prb_*` builtins build a compliant joint from a flexure's geometry and material: a closed-form spring on the joint's motion (Howell's pseudo-rigid-body model; `docs/prds/v0_3/compliant-joints-flexures.md`). The result plugs into `body`, `bind`, `sweep` and `snapshot` like a plain joint, and its compile-time type is `FlexureJoint`, a `DrivingJoint`. `flexure_compliance(j)` (in `std.flexures`) reads the stiffness and stress record a constructor caches on the joint.

```
// Revolute joints: neutral and declared_range are Angles
fn prb_cantilever_beam(length: Length, width: Length, thickness: Length, material, pivot: Point3<Length>,
                       axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_notch_circular(notch_radius: Length, web_thickness: Length, width: Length, material, pivot: Point3<Length>,
                      axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_notch_elliptical(notch_radius: Length, web_thickness: Length, width: Length, material, pivot: Point3<Length>,
                        axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_notch_right_circular(notch_radius: Length, web_thickness: Length, width: Length, material, pivot: Point3<Length>,
                            axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_living_hinge(length: Length, width: Length, thickness: Length, material, pivot: Point3<Length>,
                    axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_cross_spring_pivot(length: Length, width: Length, thickness: Length, material, pivot: Point3<Length>,
                          axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_let_joint(length: Length, width: Length, thickness: Length, n_blades: Int, material, pivot: Point3<Length>,
                 axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
fn prb_cartwheel_flexure(blade_count: Int, blade_length: Length, blade_width: Length, blade_thickness: Length,
                         material, pivot: Point3<Length>,
                         axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint

// Prismatic joints: neutral and declared_range are Lengths
fn prb_fixed_fixed_beam(length: Length, width: Length, thickness: Length, material, pivot: Point3<Length>,
                        axis: Direction[, neutral: Length[, declared_range: Length]]) -> FlexureJoint
fn prb_prismatic_blade(length: Length, width: Length, thickness: Length, material, pivot: Point3<Length>,
                       axis: Direction[, neutral: Length[, declared_range: Length]]) -> FlexureJoint
fn prb_parallelogram_flexure(length: Length, width: Length, thickness: Length, blade_spacing: Length, material,
                             motion_axis: Direction, pivot: Point3<Length>[, declared_range: Length]) -> FlexureJoint
fn prb_double_parallelogram_flexure(length: Length, width: Length, thickness: Length, blade_spacing: Length, material,
                                    motion_axis: Direction, pivot: Point3<Length>[, declared_range: Length]) -> FlexureJoint

// Spherical joint: neutral and declared_range are Angles
fn prb_two_axis_pivot(length: Length, width: Length, thickness: Length, material, pivot: Point3<Length>,
                      axis: Direction[, neutral: Angle[, declared_range: Angle]]) -> FlexureJoint
```

The arguments are positional; the bracketed trailing ones are optional. `material` is a material structure carrying `youngs_modulus`, such as `Steel_AISI_1045()` from `std.materials.fea`; its optional `yield_stress` sets the safe range, and `prb_let_joint` also reads `poisson_ratio`. The axis is a `Direction`, written `dir(x, y, z)`, at every constructor: the sixth argument for most, the seventh for `prb_let_joint` and `prb_cartwheel_flexure` (after the pivot), and the sixth, before the pivot, for the two parallelogram stages, where it is named `motion_axis`. A `vec3(..)` there is a check error hinting `write dir(x, y, z)`. `prb_two_axis_pivot` checks its axis but does not store it, because its spherical joint has no axis. `neutral` is the joint's rest offset (default zero). `declared_range` is the half-width `h` of a symmetric operating range `±h`: it replaces the auto-computed safe range for the joint's range and the stress check, and the record keeps the safe range as `prb_validity_range`. A bad argument leaves the joint `undef`: a wrongly dimensioned argument or material field is a `DimensionedArgRejected` error, and a thickness that leaves no slender beam or notch ligament is an `E_FLEXURE_GEOMETRY_INVALID` error.

### 13.2 `std.mechanism.builder`

`mechanism()` returns an empty `Mechanism`. Bodies are attached with `.body()` chaining; each call returns a fresh `Mechanism`. `world()` is the ground-frame sentinel builtin — it returns a `Joint` value with no motion variable that serves as the fixed root anchor of every mechanism DAG. Reify has no top-level `const`/`let` bindings, so the ground frame is reached by calling `world()`, not by referencing a bare `world` identifier — the same reason `g`/`c`/`boltzmann` are zero-arg functions (`STANDARD_GRAVITY()`/`SPEED_OF_LIGHT()`/`BOLTZMANN_CONSTANT()`, §2) rather than pre-declared constants:

```
fn world() -> Joint   // ground/world frame; the implicit fixed root of every mechanism DAG
```

```
fn mechanism() -> Mechanism
fn body(m: Mechanism, solid: Solid, at: Joint, parent: Joint = world(), pose: Transform<3> = transform3_identity) -> Mechanism
fn body_id_of(m: Mechanism, solid: Solid) -> BodyId
```

`at` is the joint that positions the body; `parent` is the upstream joint (default `world()` for bodies attached to the ground frame). `pose` is an additional static offset applied after the joint's own transform. On a **closing** `body()` call whose `at` already carries a *different* recorded `parent`, `pose` has a different, single meaning: that closing edge is a **rigid 0-DOF tie from `parent` to `at` whose transform is `pose`**. The closure enforces `T_tree(at) == T(parent) ∘ pose`, and the closing body's own `world_transform` is that same frame — the pose is consumed by the tie and is **not** additionally applied on top of `at`. That is what makes a rigid platform carried by several joints at *different* pivots expressible; without it the closure would demand that the two pivots coincide. A loop closed the **other** way — an edge whose `parent` already reaches `at` by walking upward, including the self-loop `at == parent` — records its closure but leaves `pose` **out** of the residual, and its body keeps the ordinary `T(at) ∘ pose` placement. Such a closure is not solver-feedable anyway (its recorded pair carries the closing joint on both sides, so one joint would have to hold two independent values), so there is nothing for the tie to constrain — a rigid multi-pivot offset belongs on a closing edge of the first kind. A closing edge whose `parent` is `world()` is rejected at build time with `error = "world_parented_closure"`: such a closure has no joint on the closing side, so the loop-closure solver has no free variable to satisfy it — parent the closing edge to a joint on the other branch of the loop instead. That rejection currently surfaces only as the `error` key on the `Mechanism` value and the resulting `undef` in `snapshot()` and every cell downstream of it; unlike `error[E_MECHANISM_DUPLICATE_SOLID]` it has no typed diagnostic yet, so nothing names the cause in a `reify check` report (#7354). (A plain **open** edge parented to `world()` is the ordinary ground-frame attachment and is unaffected.) `BodyId` is a stable, opaque identifier used later by snapshot accessors and query functions (see §13.3 and §13.5). To recover the `BodyId` of a particular `solid` after building, call `body_id_of(m, solid)` against the final `Mechanism` (it returns the id assigned when that `solid` was added, or raises if the solid is not in the mechanism). The builder is immutable: each `.body()` call returns a fresh `Mechanism` value. Each `solid` value must be unique within a given `Mechanism` (by referential identity); inserting the same `solid` value twice raises `error[E_MECHANISM_DUPLICATE_SOLID]` at build time, keeping `body_id_of` unambiguous even when two bodies have identical geometry — use distinct constructor calls to create distinct solids before passing them to `.body()`.

**Closed chains (reserved diagnostic, not emitted).** `mechanism()` builds a directed graph of bodies connected through joints. An earlier draft of this section documented closed chains — bodies reachable via two distinct joint paths — as a build-time error:

```
error[E_KINEMATIC_CLOSED_CHAIN]: body is reachable via two distinct joint paths
  --> mechanism build site
  |
  | path 1: world -> joint_a -> joint_b -> body
  | path 2: world -> joint_c -> body
```

That rejection was retired by task 2671: closed chains are valid v0.2 mechanisms. Each closing edge is instead recorded as a loop-closure constraint on the `Mechanism` value and construction proceeds normally (with the single exception noted above: a closing edge parented to `world()` is rejected, because it leaves the solver no free variable on the closing side) — see [`v0_2/kinematic-constraints.md`](prds/v0_2/kinematic-constraints.md) for the loop-closure solver. `E_KINEMATIC_CLOSED_CHAIN` remains declared in the diagnostics registry, reserved for a possible future opt-in strict mode, but no path on main emits it today.

### 13.3 `std.mechanism.snapshot`

`snapshot` evaluates forward kinematics for a set of joint-value bindings, producing a concrete configuration with world-frame transforms for every body.

```
fn snapshot(m: Mechanism, bindings: List<JointBinding>) -> Snapshot
fn bind<J: DrivingJoint + HasMotion>(joint: J, value: J::MotionValue) -> JointBinding
```

Each entry binds a driving joint to a typed motion-variable value via `bind(joint, value)`: `Length` for `Prismatic`, `Angle` for `Revolute`. `Coupling` and `Fixed` joints are rejected — neither implements `DrivingJoint` (§13.1: `Coupling`'s motion is derived from its parent, `Fixed` has no motion variable at all), so passing either to `bind` raises `error[E_MECHANISM_NONDRIVING_JOINT]`. The rejection is enforced at both the runtime layer (`bind`'s own guard) and the compile-time layer (the `DrivingJoint` conformance check on `bind`'s type parameter), so it holds whether or not the build reaches the kernel. `JointBinding` (§13.1) is the typed marker structure `bind` returns; its concrete forms are conceptually `bind(j: Prismatic, v: Length) -> JointBinding` and `bind(j: Revolute, v: Angle) -> JointBinding`. A single bindings list can mix the two driving-joint kinds while remaining type-safe (see `J::MotionValue` in §13.1). Joints absent from `bindings` take their range midpoint.

**Snapshot accessors:**

```
fn bodies(s: Snapshot) -> List<BodyId>
fn transform_of(s: Snapshot, body: BodyId) -> Transform<3>
fn center_of_mass(s: Snapshot, densities: Map<BodyId, Density> = undef) -> Point3<Length>
fn bounding_box(s: Snapshot) -> BoundingBox
```

`center_of_mass` with `densities = undef` (the default) uses uniform density across all bodies; an empty map (`{}`) is treated identically to `undef`. A partial map uses the specified density for each listed body and falls back to uniform density for any body absent from the map. `bounding_box` returns the axis-aligned bounding box of all body geometry in the snapshot, expressed in world coordinates. `BoundingBox` is defined in §3.10. `BodyId` is the opaque identifier returned by `.body()` (§13.2).

**Point-mass approximation.** `bounding_box` always computes the axis-aligned envelope of each body's *origin point* (the translation component of its world-frame transform), not the true geometric extent of its solid; a volumetric upgrade (the real BREP bounding box via `BRepBndLib::Add`) is tracked separately (task #2530) and is out of scope here. `center_of_mass` falls back to that same origin-point, density-weighted approximation only when at least one body in the snapshot lacks resolvable mass data; when every body carries resolvable mass (an explicitly attached mass-properties structure, or mass properties baked in by the build), it instead returns the mass-weighted centroid using each body's resolved mass-properties center, posed by its `world_transform` (rotation and translation), and the `densities` argument is ignored — this mass-weights each body's stored `MassProperties` center, not a recomputed volumetric centroid of the solid's BREP (that upgrade is the same task #2530 as `bounding_box` above).

### 13.4 `std.mechanism.sweep`

`sweep` and `sweep_grid` produce lists of snapshots by varying one or more joints over a range.

```
fn sweep<J: DrivingJoint + HasMotion>(m: Mechanism, joint: J, range: Range<J::MotionValue>, steps: Int) -> List<Snapshot>
fn sweep_grid(m: Mechanism, dims: List<SweepDim>) -> List<Snapshot>
fn dim<J: DrivingJoint + HasMotion>(joint: J, range: Range<J::MotionValue>, steps: Int) -> SweepDim
```

`sweep` produces `steps` snapshots evenly spaced over `range` (the range carries the joint's motion-variable unit per `J::MotionValue` in §13.1, so `0mm .. 500mm` for a `Prismatic` and `0deg .. 90deg` for a `Revolute` are both well-typed). The first snapshot matches `snapshot(m, [bind(joint, range.start)])` and the last matches `snapshot(m, [bind(joint, range.end)])`. All joints not mentioned take their range midpoint.

`sweep_grid` computes the cross-product of the joint ranges (each constructed via `dim(joint, range, steps)`) in lexicographic order: the last dimension varies fastest. The total snapshot count is the product of all `steps` values. `SweepDim` is the sum type analogous to `JointBinding` that lets a grid mix driving-joint kinds (e.g. a prismatic `Range<Length>` alongside a revolute `Range<Angle>`). Its concrete variants are `dim(j: Prismatic, range: Range<Length>, steps: Int) -> SweepDim` and `dim(j: Revolute, range: Range<Angle>, steps: Int) -> SweepDim`. Couplings cannot appear in sweep dims for the same reason as in §13.3 — their motion is derived from the driving joint that is already being swept.

### 13.5 `std.mechanism.query`

Interference and clearance queries operate on a `Snapshot`, testing OCCT BREP geometry of placed bodies.

```
fn interferes(s: Snapshot) -> List<(BodyId, BodyId)>
fn interferes_with(s: Snapshot, a: BodyId, b: BodyId) -> Bool
fn min_clearance(s: Snapshot, a: BodyId, b: BodyId) -> Length
```

`interferes` returns all body pairs whose OCCT BREP intersection is non-empty, subject to a configurable tolerance. Excluded by default: pairs where one body is the immediate joint-frame parent of the other (they share an edge by construction), and self-pairs.

`interferes_with` is the targeted scalar form — returns `true` iff the BREP intersection of `a` and `b` is non-empty.

`min_clearance` computes the minimum separation distance between `a` and `b` using OCCT's `BRepExtrema_DistShapeShape`. Returns `0mm` when the bodies intersect.

**FK-aware.** All three queries test each body's *posed* geometry, not its source-authored geometry: the build path applies each body's forward-kinematics `world_transform` (via the same `ApplyTransform` mechanism as `apply_transform()`, §3.7) before running the OCCT BREP test, so a body mounted on a non-identity joint is correctly repositioned first. This is proven by the `fk_posed_cubes_no_interference_and_correct_clearance` smoke test (`crates/reify-eval/tests/harness_mechanism/mechanism_interference_smoke.rs`): two 20mm cubes whose source-authored geometry fully overlaps at the origin are correctly reported clear (20mm apart, non-zero `min_clearance`) once one of them is mounted on a prismatic joint bound to +40mm.

### 13.6 Worked examples

The two examples below are adapted from `docs/prds/kinematic-constraints.md`. The PRD prose uses method-call forms — `.map(|s| ...)`, `.windows(2)`, `.norm()` — that Reify's grammar does not support: member access is zero-arg only and a function call requires a bare identifier, so a lambda is passed to a free function (`flat_map(list, |x| [f(x)])`) rather than to a method. The snippets below use that free-function form instead. `examples/kinematic/counter_mass_balance.ri` (exercised by `crates/reify-eval/tests/harness_fea_solver_e2e/kinematic_examples_e2e.rs`) is the landed, compiling, end-to-end-tested version of the counter-mass scenario that the second snippet below follows exactly. `examples/kinematic/dock_pickup.ri` (same test file) is a landed, e2e-tested example of the same swept-interference-query *shape* as the toolchanger scenario, not an identical match — see the note after each snippet for exactly what its landed test covers.

**Toolchanger dock-approach clearance check.** A toolhead riding on a gantry that itself rides on a Y-rail sweeps its dock-approach path; the interference query asserts no collision with the parked tool anywhere along the path except at the final dock pose.

```reify
fn toolchanger_dock_check() -> Bool {
    // Two prismatic joints, declared as stdlib values.
    let y_axis = prismatic(axis: Y_HAT, range: 0mm .. 800mm);
    let x_axis = prismatic(axis: X_HAT, range: 0mm .. 500mm);

    // Mechanism assembly: bodies bound to joint frames.
    let m = mechanism()
        .body(frame_solid(), at: world)
        .body(gantry_solid(), at: y_axis)
        .body(toolhead_solid(), at: x_axis, parent: y_axis)
        .body(parked_tool_solid(), at: world, pose: dock_pose);

    // Sweep the head over its dock-approach path.
    let snapshots = sweep(m, x_axis, 0mm .. 500mm, steps: 50);

    // Interference query — toolhead must not collide with parked tool
    // anywhere along the path except at the final dock pose.
    let collisions = flat_map(snapshots, |s| [interferes(s)]);
    forall i in 0..50 - 1: collisions[i].count == 0
}
```

The swept `flat_map(snapshots, |s| [interferes(s)])` call above is illustrative, not itself e2e-tested: no landed example runs `interferes` inside a sweep. The landed, compiling, e2e-tested `examples/kinematic/dock_pickup.ri` covers the same swept-interference-query shape (one prismatic joint, a fixed dock) but its swept cell drives `min_clearance`, not `interferes` — `let clearances = flat_map(snaps, |s| [min_clearance(s, id_head, id_park)])`; `interferes(s)` is exercised there only once, on a single home-position snapshot, outside any sweep. Treat `dock_pickup.ri`'s `min_clearance` sweep as the canonical, proven form of this pattern, and the `interferes`-in-`flat_map` snippet above as an unverified variant that follows the identical shape.

**Counter-mass COM stationarity check.** A coupled counter-mass (ratio −1.0) keeps the system centre of mass stationary — at the origin, for this symmetric equal-mass pair — as the toolhead traverses its range.

```reify
fn counter_mass_balance() -> Bool {
    let x_axis = prismatic(axis: X_HAT, range: 0mm .. 500mm);
    // Counter-mass tracks -1× the head along the same X.
    let cm_axis = couple(x_axis, ratio: -1.0);

    let m = mechanism()
        .body(toolhead_solid(), at: x_axis)
        .body(counter_mass_solid(), at: cm_axis);

    // At every position along the sweep, the system COM must stay at the
    // origin: distance-from-origin is the invariant, not a pairwise diff.
    let snapshots = sweep(m, x_axis, 0mm .. 500mm, steps: 11);
    let com_magnitudes = flat_map(snapshots, |s| [magnitude(center_of_mass(s))]);
    forall d in com_magnitudes: d < 1um
}
```

This mirrors the landed `examples/kinematic/counter_mass_balance.ri`, whose e2e-proven invariant is `magnitude(center_of_mass(s)) < 1um` for every swept snapshot (a generous bound relative to the 1e-9m tolerance `center_of_mass_counter_mass_balance_stationarity` proves at the Rust level) — rather than the PRD prose's unsupported pairwise `coms.windows(2)` / `.norm()` adjacent-difference form.

See `docs/prds/kinematic-constraints.md` for the full specification, acceptance criteria, and task breakdown.

---

## 14. `std.result` — recovery combinators

`Result<T, E>` is a prelude generic data-carrying enum — `Ok { value: T }` / `Err { error: E }` — callable with no `import`, exactly like `Option<T>`. `std.result` layers six recovery combinators on top, declared alongside the enum:

```
fn unwrap_or<T, E>(r: Result<T, E>, dflt: T) -> T
fn is_ok<T, E>(r: Result<T, E>) -> Bool
fn is_err<T, E>(r: Result<T, E>) -> Bool
fn or_else<T, E>(r: Result<T, E>, alt: Result<T, E>) -> Result<T, E>
fn map_err<T, E, F>(r: Result<T, E>, f: (E) -> F) -> Result<T, F>
fn ok_or<T, E>(o: Option<T>, err: E) -> Result<T, E>
```

`unwrap_or` and `or_else` overload the `std.option_recovery` combinators of the same name — the compiler resolves the `Option` or `Result` signature per call site from the subject's constructor head (`some`/`none` vs. `Ok`/`Err`), and evaluation dispatches on the runtime subject's tag.

Recovery is driven by the subject (first argument): an `Ok` yields its carried value (or is passed through unchanged, for `or_else`/`map_err`), an `Err` yields the recovery (the default, the alternative, or the payload mapped through `f`), and an **undef-of-`Result`** subject always yields `undef` — only a *determined* `Err` recovers, never an undetermined one.

| combinator | `Ok { value: x }` | `Err { error: e }` | `undef` |
|---|---|---|---|
| `unwrap_or(r, dflt)` | `x` | `dflt` | `undef` |
| `is_ok(r)` | `true` | `false` | `undef` |
| `is_err(r)` | `false` | `true` | `undef` |
| `or_else(r, alt)` | `r` unchanged | `alt` | `undef` |
| `map_err(r, f)` | `r` unchanged (`f` not applied) | `Err { error: f(e) }` | `undef` |

`ok_or(o, err)` is the `Option` → `Result` bridge: `some(x) -> Ok { value: x }`, `none -> Err { error: err }`, `undef -> undef`.

---

## 15. `std.fea` — stress-invariant result structure

`std.fea` (`crates/reify-compiler/stdlib/fea.ri`) declares the named structure the `stress_invariants` builtin returns.

```
structure def StressInvariants {
    param i1 : Pressure     // I1 = tr(σ)                                                 (Pa)
    param i2 : Pressure2    // I2 = (tr(σ)² − tr(σ²)) / 2  — sum of principal 2×2 minors  (Pa²)
    param i3 : Pressure3    // I3 = det(σ)                                                (Pa³)
}

fn stress_invariants(stress: Tensor<2, 3, Pressure>) -> StressInvariants
```

The fields hold the three classical scalar invariants of a symmetric 3×3 Cauchy stress tensor. They are unchanged by a rotation of the coordinate frame. Expanded, I2 = σxx·σyy + σyy·σzz + σzz·σxx − σxy² − σyz² − σzx². Each field carries the matching power of the tensor's dimension (Pressure, Pressure², Pressure³; see §2.4 for the `Pressure2`/`Pressure3` aliases).

The fields are dimension-checked: `inv.i1` passes where a `Pressure` is demanded, `inv.i2` where a `Pressure2` is demanded, and `inv.i3` where a `Pressure3` is demanded.

`stress_invariants` takes exactly one argument, a concrete 3×3 tensor such as `matrix([[...]])` of Pa values. The tensor must be symmetric: asymmetric input is a precondition violation, asserted in debug builds; release builds read only the upper triangle. Any other argument evaluates to `undef`: a non-tensor, a non-3×3 matrix, or a `Field`. The result type stays `StressInvariants` even for a `Field` argument, because evaluation has no `Field` form for this reduction (contrast the reductions in §10). A dimensionless input tensor yields plain `Real` values in all three fields.

Worked example — the `INVARIANT_POWERS_FIXTURE` in `crates/reify-eval/tests/harness_fea_solver_e2e/fea_stress_reductions_smoke.rs`, whose values are asserted there:

```
let stress = matrix([[2.0e6Pa, 0.0Pa,   0.0Pa],
                     [0.0Pa,   3.0e6Pa, 0.0Pa],
                     [0.0Pa,   0.0Pa,   5.0e6Pa]])

let inv = stress_invariants(stress)
// inv.i1 = 10 MPa   (1.0e7 Pa)    — I1 = 2 + 3 + 5
// inv.i2 = 31 MPa²  (3.1e13 Pa²)  — I2 = 2·3 + 3·5 + 2·5
// inv.i3 = 30 MPa³  (3.0e19 Pa³)  — I3 = 2·3·5
```

---

## 16. `std.solver.elastic` — linear-elastic static FEA

`std.solver.elastic` (`crates/reify-compiler/stdlib/solver_elastic.ri`) declares the option and result types of the linear-elastic static solver and its entry point, `solve_elastic_static`. The types it consumes come from other modules, not covered in this section — read their source files: the material traits `ConstitutiveLaw` and `ElasticMaterial` from `std.materials.fea` (`crates/reify-compiler/stdlib/materials_fea.ri`), the orthotropic, transverse-isotropic and anisotropic materials from `std.constitutive` (`crates/reify-compiler/stdlib/constitutive.ri`), and the `Load` / `Support` marker traits of its load and support lists from `std.fea.types` (`crates/reify-compiler/stdlib/fea_types.ri`). The shapes, defaults and constraints of the declarations below are pinned by `crates/reify-compiler/tests/harness_geometry_solver/solver_elastic_tests.rs`.

### 16.1 Option and status enums

```
enum ElementOrder { P1, P2 }          // linear (4-node) or quadratic (10-node) tetrahedra
enum ShellForce { Off, Auto, On }     // shell routing: never / classify by shell_threshold / always
enum BudgetReason { TargetMissed, MaxIterations, MaxDofs, Stalled }
enum ConvergenceStatus {
    Converged { final_indicator: Real },    // final global relative energy-norm error
    NotConverged { reason: BudgetReason }   // adaptive loop stopped short of target_accuracy
}
enum QoIDescriptor {}                 // empty stub — accepted and ignored
```

`BudgetReason` names what stopped the adaptive refinement loop: its budget ran out with the error estimate still above `target_accuracy` (`TargetMissed`), it hit the `max_refinement_iterations` cap (`MaxIterations`), the next refinement would exceed `max_dofs` (`MaxDofs`), or the error estimate stopped improving (`Stalled`). `QoIDescriptor` reserves a type for future goal-oriented error estimation; it has no variants yet.

### 16.2 `ElasticOptions`

```
// Every param and constraint declaration in this fence — name, type and default —
// matches solver_elastic.ri; comments here are editorial. Which knobs the solver
// reads today is stated in the table below, not in these comments.
structure def ElasticOptions {
    param element_order : ElementOrder = ElementOrder.P1
    param mesh_size : Option<Length> = none
    param max_iter : Int = 1000
    param cg_tolerance : Real = 0.000001         // = 1e-6, dimensionless
    param threads : Option<Int> = none
    param shell_threshold : Real = 0.2           // dimensionless
    param shell_voxel_size : Option<Length> = none
    param shell_branch_prune_ratio : Real = 1.0  // dimensionless
    param shell_force : ShellForce = ShellForce.Auto
    param force_tet : Bool = false
    param require_hex_wedge : Bool = false
    param deterministic : Bool = false
    param target_accuracy : Real = 0.05          // dimensionless
    param max_refinement_iterations : Int = 5
    param max_dofs : Int = 5000000
    param target_quantity_of_interest : Option<QoIDescriptor> = none
    param adaptive : Bool = false

    constraint max_iter > 0
    constraint cg_tolerance > 0
    constraint cg_tolerance < 1
    constraint shell_threshold > 0
    constraint shell_threshold < 1
    constraint shell_branch_prune_ratio > 0
    constraint !(force_tet && require_hex_wedge)
    constraint target_accuracy > 0
    constraint target_accuracy < 1
    constraint max_refinement_iterations >= 0
    constraint max_dofs > 0
}
```

Every param has a default, so a bare `ElasticOptions()` is the standard setup; override knobs by name, e.g. `ElasticOptions(adaptive: true, target_accuracy: 0.02)`. The constraints cover every knob, including the ones `solve_elastic_static` does not read today:

| Knob | Meaning | Read by `solve_elastic_static` today? |
|---|---|---|
| `element_order` | P1 or P2 tetrahedra | **No** — the static solve always assembles P1. `BucklingOptions` and `ModalOptions` declare their own `element_order`, which those solvers honour. |
| `mesh_size` | target mesh edge length; `none` = solver's choice | **No** |
| `max_iter` | conjugate-gradient (CG) iteration cap | **No** — the static solve uses its own fixed CG tolerance and iteration cap |
| `cg_tolerance` | CG relative-residual convergence threshold | **No** — see `max_iter` |
| `threads` | worker-thread count; `none` = host CPU count | **Yes**; small problems run single-threaded whatever the value |
| `shell_threshold` | thickness/extent ratio below which `Auto` picks the shell route | **Yes**, on the box-dimension overloads; the `body : Solid` overload always solves as a solid |
| `shell_voxel_size` | voxel size for medial-axis extraction; `none` = solver's choice | **No** — any value is discarded |
| `shell_branch_prune_ratio` | medial-axis branch-pruning threshold | **No effect on the result** — read only by the shell route's medial-axis extraction step, which today runs on a stand-in slab rather than the body |
| `shell_force` | shell routing: `Off` solid, `Auto` classify by `shell_threshold`, `On` shell | **Yes**, as `shell_threshold` |
| `force_tet` | disable hex/wedge promotion | **No** — the static solve meshes tetrahedra only |
| `require_hex_wedge` | make a fall-back to tetrahedra an error | **No** — see `force_tet` |
| `deterministic` | single-threaded, fixed-order reductions: bit-identical results across runs and machines | **Yes** |
| `target_accuracy` | relative energy-norm error target of the adaptive loop | **Yes**, with `adaptive: true`; a non-default value without it draws a warning |
| `max_refinement_iterations` | refinement-iteration cap; `0` = coarse pass only | **Yes**, as `target_accuracy` |
| `max_dofs` | degrees-of-freedom cap on a refined mesh | **Yes**, as `target_accuracy` |
| `target_quantity_of_interest` | goal-oriented error-estimation hook | **No**, by design — `QoIDescriptor` is an empty stub |
| `adaptive` | opt into a-posteriori adaptive refinement | **Yes**, on the solid route with an isotropic material; any other material draws a warning and gets a single solve. The shell route ignores it. |

The declarations depart from PRD `docs/prds/v0_3/structural-analysis-fea.md` in two ways. The PRD's `Integer` (e.g. `iterations : Integer`) is spelled `Int`, Reify's builtin name. And the PRD's defaults for `mesh_size` (an automatic size) and `threads` (`num_cpus::get()`, every hardware thread) cannot be written as `.ri` defaults, so both ship as `Option<T> = none`, meaning "no preference": the solver picks the value (for `threads`, the host CPU count).

### 16.3 `ElasticResult` and `ShellStress`

```
// Every param and constraint declaration in this fence — name, type and default —
// matches solver_elastic.ri; comments here are editorial.
structure def ElasticResult {
    param displacement : Field<Point3<Length>, Vector3<Length>>
    param stress : Field<Point3<Length>, Tensor<2, 3, Pressure>>
    param divergence : Field<Point3<Length>, Real>                  // tr(ε), volumetric strain
    param gradient : Field<Point3<Length>, Tensor<2, 3, Real>>      // ∇u
    param curl : Field<Point3<Length>, Vector3<Dimensionless>>      // ∇×u
    param rotation : Field<Point3<Length>, Vector3<Angle>>          // ∇×u / 2
    param shear_angles : Field<Point3<Length>, Vector3<Angle>>      // (γ_yz, γ_zx, γ_xy)
    param frame : Field<Point3<Length>, Matrix<3, 3, Real>>
    param shell_channels : ShellStress
    param max_von_mises : Pressure
    param converged : Bool
    param iterations : Int
    param error_indicator : Option<Field<Point3<Length>, Pressure>> = none
    param global_relative_energy_error : Option<Real> = none
    param convergence_status : ConvergenceStatus = Converged { final_indicator: 0.0 }

    constraint iterations >= 0
    constraint max_von_mises >= 0
}

structure def ShellStress {
    param top : Field<Point3<Length>, Tensor<2, 3, Pressure>>
    param mid : Field<Point3<Length>, Tensor<2, 3, Pressure>>
    param bottom : Field<Point3<Length>, Tensor<2, 3, Pressure>>
}
```

`solve_elastic_static` builds the result; constructing one yourself is not meaningful. Which fields it fills depends on the route the solve took (§16.2's `shell_force`):

| Field | Solid (tetrahedral) result | Shell result |
|---|---|---|
| `displacement` | sampled field | `undef` |
| `stress` | sampled field | mid-surface stress |
| `divergence`, `gradient`, `curl`, `rotation`, `shear_angles` | sampled fields | `undef` |
| `frame` | `undef` | `undef` |
| `shell_channels` | `undef` | `ShellStress`; `mid` equals `stress` |
| `max_von_mises`, `converged`, `iterations` | set | set |
| `error_indicator`, `global_relative_energy_error`, `convergence_status` | the adaptive loop's values when it ran (§16.2's `adaptive`), else the defaults | the defaults |

`max_von_mises` is the peak von Mises stress over the mesh's elements — on a shell result, over the top, mid and bottom layers. It is not the same number as `max(von_mises(result.stress))` (§10): `stress` is resampled from the element values onto a sample grid, and on a solid result that field reduction is never higher, so `max_von_mises` is the more conservative yield check. `converged` and `iterations` report the conjugate-gradient solve against the solver's own iteration cap, not `ElasticOptions.max_iter` (§16.2), so `iterations` can exceed `max_iter`. The defaults of the three a-posteriori fields — `none`, `none` and `Converged { final_indicator: 0.0 }` — are what a single-shot, non-adaptive solve reports. For what the derivative channels mean — why `curl` is dimensionless and `rotation` / `shear_angles` carry `Angle` — see §11's "`ElasticResult` derivative channels".

### 16.4 `solve_elastic_static`

```
@optimized("solver::elastic_static")
pub fn solve_elastic_static(
    material  : ConstitutiveLaw,
    length    : Length,
    width     : Length,
    height    : Length,
    loads     : List<Load>,
    supports  : List<Support>,
    options   : ElasticOptions = ElasticOptions()
) -> ElasticResult

@optimized("solver::elastic_static")
pub fn solve_elastic_static(
    material  : Field<Point3<Length>, AnisotropicMaterial>,
    length    : Length,
    width     : Length,
    height    : Length,
    loads     : List<Load>,
    supports  : List<Support>
) -> ElasticResult

@optimized("solver::elastic_static")
pub fn solve_elastic_static(
    material  : ConstitutiveLaw,
    body      : Solid,
    loads     : List<Load>,
    supports  : List<Support>,
    options   : ElasticOptions = ElasticOptions()
) -> ElasticResult

pub structure def FEAMaterialInput {
    param material : ElasticMaterial
}
```

All three overloads dispatch to the same solver; their `.ri` bodies are fallbacks that never run.

- **Homogeneous box** (first overload): solves a `length` × `width` × `height` box of one material. `material` accepts any `ConstitutiveLaw` conformer directly — an `ElasticMaterial` such as `Steel_AISI_1045()`, or an `OrthotropicMaterial` / `TransverseIsotropicMaterial`. `options` may be omitted.
- **Heterogeneous box** (second overload): the same box, with a spatially varying `Field<Point3<Length>, AnisotropicMaterial>` such as `as_printed_material` produces. It has no `options` parameter, so every knob takes its default.
- **Body** (third overload): realizes `body` to a tetrahedral mesh and solves on that mesh, always as a solid — the shell route is box-only. `options` may be omitted.

`loads` and `supports` take list literals of conformers, e.g. `[PointLoad(...)]` and `[FixedSupport(...)]`. The conformers — `PointLoad`, `PressureLoad`, `TractionLoad`, `BodyForce` and `Gravity` for loads, `FixedSupport` and `PinnedSupport` for supports — are declared in `crates/reify-compiler/stdlib/fea_multi_case.ri`. `docs/stdlib/multi-load-fea.md` shows them in use and covers solving several load cases at once.

`FEAMaterialInput` wraps a material — `FEAMaterialInput(material: mat)` — so that its `.material` is typed `ElasticMaterial`. It was introduced so a concrete material could reach `solve_buckling`'s `material : ElasticMaterial` parameter, and the buckling examples still use it that way. Neither solver needs it today: `solve_elastic_static` and `solve_buckling` both accept a conformer such as `Steel_AISI_1045()` directly, and the wrapped and direct forms give the same result.

Worked example — `examples/fea_cantilever_smoke.ri`, built by `crates/reify-cli/tests/harness_cli/cli_build_fea.rs`, solves a clamped steel cantilever under a tip load:

```
let material = Steel_AISI_1045()
let body = box(length, width, height)
let tip_load = PointLoad(point: vertex(body, "tip"), force: 1000.0N)
let mount = FixedSupport(target: face(body, "root"))
let result = solve_elastic_static(
    material, length, width, height, [tip_load], [mount], ElasticOptions()
)
```
