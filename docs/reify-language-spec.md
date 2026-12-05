# Reify Language Specification

**Language version:** 0.6 -- the version of the LANGUAGE this document specifies. (Not the toolchain crate version, which is versioned separately and independently.)
**Scope:** A living specification tracking the current language version, not a dated snapshot -- so there is deliberately no date pin here. See §14 (Language Versioning and Stability) for the versioning scheme and its terminology.
**Status:** Draft -- synthesized from 16 design decision documents and design review resolutions. Clauses remain subject to change and carry no backwards-compatibility guarantee (§14.3).
**Anchor contract:** Paragraph-level cite targets for the conformance suite are defined in [docs/notes/spec-anchor-contract.md](notes/spec-anchor-contract.md). Resolve one only by grepping its literal id -- never by parsing a section number.

---

## 1. Introduction

### 1.1 Language Name and Purpose

**Reify** is a text-based domain-specific language for engineering design. The name means "to make real," describing the language's central activity: a design begins as an undetermined specification and is progressively reified into a fully determined, manufacturable artifact. Source files use the `.ri` extension.

### 1.2 Target Domains

Reify targets mechanical and mechatronic design, simulation, and manufacturing -- including assembly, additive manufacturing, and CAM. It is designed to serve as the single unified framework from abstract sketch through to manufacturing-ready specification.

### 1.3 Design Philosophy

**Core principles (priority-ordered for syntax):**

1. **Regularity** -- every entity type follows the same declaration shape; every member kind uses the same syntax pattern; minimize special forms.
2. **Concision** -- common things short, rare things can be longer, no ceremony for simple cases.
3. **Explicitness** -- structure visible in text, no significant whitespace, no implicit scoping rules requiring indentation counting.
4. **Readability at a glance** -- scanning a file immediately reveals entities, types, connections. Keywords over symbols for semantically important constructs.
5. **Parseability** -- LL(k) with small k. No ambiguities requiring unbounded lookahead. LLMs generate more reliably when grammar is predictable.

**Broader principles:**

- **Elegance:** Fundamental simplicity, orthogonality, composability, modularity.
- **Expressive power:** Simple things are simple; complex things are no harder than necessary.
- **Fluidity:** Full spectrum from abstract sketch to manufacturing-ready spec in one unified framework.
- **Human-LLM co-authoring:** Primary authoring mode. Syntax must be concise, unambiguous, and structurally regular for reliable LLM generation while remaining natural for human engineers.
- **Clean-slate design:** Not built on existing standards, but designed to bridge to them (STEP, FMI, 3MF, etc.).
- **Minimal core, rich libraries:** Core is small, powerful, and general. Domain complexity (GD&T, DFM rules, kinematic joints, material databases) belongs in community-driven libraries.

**Style family:** Curly-brace, declarative, Modelica-meets-USD. Rust-influenced expression syntax. Explicitly not C++, not Python, not Lisp.

---

## 2. Lexical Structure

### 2.1 Identifiers

- `snake_case` -- values, parameters, ports, sub-structures, fields, modules
- `PascalCase` -- types, traits, entity definitions
- `SCREAMING_SNAKE` -- compile-time constants (convention only, not enforced by grammar)
- Start with a letter or underscore, followed by letters, digits, underscores.
- Unicode letters permitted (for internationalization of parameter names, material names, etc.).
- Keywords are ASCII-only.

```
IDENT       ::= [a-zA-Z_][a-zA-Z0-9_]*
TYPE_IDENT  ::= [A-Z][a-zA-Z0-9_]*
```

### 2.2 Comments

```
// Line comment -- to end of line
/* Block comment -- nests correctly */
/// Doc comment -- attached to the following declaration
```

Block comments nest, unlike C. `/* outer /* inner */ still in outer */` is valid. Rationale: small implementation cost for significant usability gain (commenting out code that already contains comments).

Doc comments (`///`) are for tooling-generated documentation -- API docs, hover text, inline help. They are distinct from `meta` blocks (see Section 4.8).

### 2.3 Numeric Literals

```
42              // Int
3.14            // Real
1.5e-3          // Real, scientific notation
1_000_000       // Underscores as visual separators (Int or Real)
0xFF            // Hex integer
0b1010          // Binary integer
```

No implicit coercion from `Real` to `Int`. `Int` promotes to `Real` implicitly (see Section 3.1).

### 2.4 String Literals

```
"hello world"           // Standard string
"line one\nline two"    // Escape sequences: \n \t \\ \" \uXXXX
"thickness is {t}"      // Interpolation: { expr } hole splices rendered text
"doubled is {2 * t}"    // Holes accept full expressions, not just identifiers
"{{braces}}"            // Literal-brace escapes: {{ → {, }} → }
```

**String interpolation:** a `{ expr }` hole evaluates the embedded Reify expression and splices its rendered text into the surrounding string. Holes may contain any Reify expression (`{2 * t}`, `{cos(theta)}`, `{a.b}`), not just simple identifiers.

**Brace escapes:** `{{` and `}}` produce the literal characters `{` and `}` without opening an interpolation hole. These are distinct from the backslash escapes listed above; `\{` is **not** a valid escape.

**Render rules (value → text):** hole contents are rendered via the `__interp_render` builtin (`interp_render` in `crates/reify-expr/src/lib.rs`), not raw `format_display` (which discards units and renders `Undef` as `"undefined"`):
- Plain strings render bare with no surrounding quotes: `"hi"` → `hi`
- Dimensioned scalars render as `value unit` in engineering form: `5mm` → `5 mm`
- `undef` renders as the literal text `undef` and does not poison the rest of the string

An **empty hole `{}`** is a parse error.

See `examples/interpolation.ri` for worked examples (`"thickness is 5 mm, doubled is 10 mm"`, `"x=2"`, `"{braces}"`, `"gap is undef"`).

### 2.5 Boolean Literals

```
true    false
```

### 2.6 Quantity Literals

A physical quantity is a numeric literal immediately followed by a unit expression, with **no space** between number and unit.

```
5mm                 // Length: 5 millimetres
3.2kN               // Force: 3.2 kilonewtons
45deg               // Angle: 45 degrees
293.15K             // Temperature: 293.15 kelvin
2.5e-3m             // Length: 0.0025 metres (scientific notation)
25USD               // Money: 25 US dollars
```

`5mm` is a quantity literal. `5 mm` is the integer `5` followed by the identifier `mm` -- a syntax error or misinterpretation. Bare numbers are dimensionless: `3.14` is `Real` (dimensionless). To get a dimensioned quantity, a unit must be written. There is no "default unit system."

### 2.7 Unit Expressions

Units compose with `*`, `/`, and `^` in postfix position after a number:

```
5kN*m               // Torque: kilonewton-metres
2.1kg/m^3           // Density
9.81m/s^2           // Acceleration
1.2e-6m^2/s         // Kinematic viscosity
25USD/kg            // Cost per unit mass
```

**Precedence within unit expressions:** `^` binds tightest, then `*` and `/` left-to-right. Parentheses available for disambiguation:

```
5kg*m/s^2           // = kg . m . s^-2  (Force) -- ^ binds to s only
5kg*m/(s^2)         // Same thing, explicit
5(kg*m/s)^2         // = kg^2 . m^2 . s^-2 -- parenthesized unit raised to power
```

The full unit table is defined in the standard library (`std.units`), not the grammar. The grammar defines the syntax for unit expressions; the standard library populates the unit namespace.

### 2.8 Range Literals

```
2mm..5mm            // Range<Length>: closed interval [2mm, 5mm]
0deg..<360deg       // Half-open: [0 deg, 360 deg)
>2mm                // Open lower bound: (2mm, infinity)
<=100MPa            // Closed upper bound: (-infinity, 100MPa]
```

Range syntax uses `..` (inclusive) and `..<` (exclusive upper bound). Single-sided ranges use comparison operators as prefixes.

### 2.9 Special Values

```
undef               // "Not yet decided" -- default state of unassigned parameters
auto                // "System, figure this out" -- delegation to constraint solver
some(value)         // Option<T>: present value
none                // Option<T>: absent value
```

`undef`, `auto`, `some`, `none` are keywords, not identifiers (§2.10). `undef` can appear anywhere a value expression is expected. `some(value)` and `none` are the constructors for `Option<T>`.

`auto` and `auto(free)` are valid only where an `auto` is the whole value of something the source declares:

- a `param` default (`param wall_thickness : Length = auto`),
- an argument of a sub, in its braces (`sub b : Bearing { bore = auto }`) or in its call form,
- a typed `let` (`let m : Length = auto`); the annotation is required (§4.7),
- a placement (`at auto`),
- an argument of a keyed entry, and an argument written for a collection's elements,
- a connect-parameter assignment (`connect a -> b { gain = auto }`),
- a constructor argument (`Bolt(length: auto)`), but only where the call is evaluated exactly once: not inside a lambda, a function body or a quantifier's body, and not in an arm of an `if` or a `match`. `let d = Plate(t: auto)` means `let u : Length = auto` followed by `let d = Plate(t: u)`.

Each such `auto` is one unknown per instance of the declaration, and it belongs to the instance of the definition whose text contains it. An `auto` cannot sit where evaluation may skip it or repeat it an undeclared number of times, so an `auto` in an arm of an `if` or a `match`, in a lambda, in a function body or in a quantifier's body is a compile error. The fix is to put the member under `where`, to use a collection, or to write a typed `let` outside and pass it in.

Two more placements are compile errors:

- An `auto` at any binding site in a purpose's body, because a purpose decides nothing (§4.4).
- In a sub's braces, `let x : T = auto`, and an `auto` as a constructor argument inside a member written there. The `auto` would be in the parent's text while the member is the sub's, so it would have no single owner. Write the `let` in the parent and pass it in. An assignment `bore = auto` in the braces stays valid: it is an argument written by the parent (§8.7).

`auto` is **not** a general expression operand. It may not appear as a function-call argument, inside an arithmetic or logical expression, in a `constraint`/`minimize`/`maximize` body, in a field `source`, or in a collection literal. These are parse errors, except a named function-call argument (`clamp(x: auto)`), which parses and is a compile error (`E_AUTO_NOT_AT_BINDING_SITE`). To bound a solver-delegated value, attach a constraint to the binding rather than embedding `auto` in an expression: write `length = auto, length > 2mm`, not `length = auto + 2mm`. (Reconciled 2026-05-26 with the grammar, which admits `auto` only at binding sites; see `docs/prds/auto-binding-site-positions.md`. The prior "anywhere a value expression is expected" wording over-promised relative to the parser.)

**`auto` modes:**

- **Strict `auto` (default):** Resolution requires the resolved value is well-determined -- either uniquely determined by constraints or uniquely optimal under the applicable objective. If the system cannot determine a unique best resolution, strict `auto` is an error.
- **Free `auto`:** Explicit opt-in for exploration. Returns a feasible solution and triggers a warning that the result is not uniquely determined.

```
param wall_thickness : Length = auto           // Strict (default)
param wall_thickness : Length = auto(free)     // Free -- exploration mode
```

### 2.10 Keywords (Complete Post-Review List)

**Entity kinds:** `structure`, `occurrence`, `constraint`, `field`

**Declaration keywords:** `def`, `param`, `port`, `sub`, `let`, `type`, `fn`, `pub`, `module`, `import`, `trait`, `purpose`, `enum`, `unit`

**Connection keywords:** `connect`, `chain`

**Control/guard keywords:** `where`, `match`, `if`, `then`, `else`

**Logical keywords:** `and`, `or`, `not`, `implies`, `forall`, `exists`

**Direction keywords:** `in`, `out`

> **Disambiguation: `in` as keyword vs unit.** `in` is both a direction keyword and the imperial unit for inches (= 25.4mm). Since quantity literals require no space between number and unit, the lexer distinguishes them: `5in` is a quantity literal (5 inches), while bare `in` is always the keyword. The sequence `5 in` (with space) is the integer `5` followed by the keyword `in`.

**Value literals/keywords:** `true`, `false`, `undef`, `auto`, `some`, `none`

**Optimization keywords:** `minimize`, `maximize`

**Metadata:** `meta`

**Self-reference:** `self`

**Collection literal prefixes:** `set`, `map`

**Module/import-related:** `as`

**Removed keywords (not part of v0.1):** `derived` (replaced by `let`), `require` (replaced by `constraint` + determinacy predicates), `dimension` (replaced by `type` for type aliases)

**Not keywords (standard library functions):** `determined`, `constrained`, `undetermined`, `partially_determined`, `point3`, `vec3`, `point2`, `vec2`, `project`, `geo_equiv`

---

## 3. Types

### 3.1 Primitive Types

| Type     | Description |
|----------|-------------|
| `Bool`   | Predicates, flags, gating of optional sub-structures |
| `Int`    | Counts, indices, discrete quantities. Promotes to `Real` implicitly but not reverse |
| `Real`   | Dimensionless real number. Alias for `Scalar<Dimensionless>` (Section 3.3.1). Precision is an implementation concern |
| `String` | Names, labels, identifiers, human-readable descriptions |

`Int` and `Real` are separate types. A bolt count is categorically different from a wall thickness. The type system catches continuous/discrete confusion. Precision (float32/float64/arbitrary) is abstracted away -- the toolchain decides based on context.

**Subtyping rule:** `Int` promotes to `Real` implicitly, but `Real` does NOT promote to `Int`.

**`Real` and the dimensional type system:** `Real` is identical to `Scalar<Dimensionless>` -- they are the same type. At the type layer there is only one type: `Scalar<Dimensionless>`; `Real` is the name the resolver binds that type to. `Dimensionless` is the dimension whose exponent vector is all zeros. Bare real numbers participate in dimensional arithmetic naturally: `3.14 * 5mm` produces `Scalar<Length>` because `Scalar<Dimensionless> * Scalar<Length> = Scalar<Length>` (dimension exponent vectors add). `Real` is also accepted wherever `Dimensionless` appears, including in dimension position: `Vector3<Real>` is valid and identical to `Vector3<Dimensionless>`.

**`Int` in dimensional arithmetic:** When `Int` appears in arithmetic with a dimensioned quantity, it promotes to `Real` (= `Scalar<Dimensionless>`) first. Thus `3 * 5mm` evaluates as `Scalar<Dimensionless> * Scalar<Length>` = `15mm`. When both operands are `Int`, no promotion occurs -- `Int` arithmetic stays `Int` (except division; see Section 5.1). An `Int` literal immediately followed by a unit (`5mm`) is a quantity literal (Section 2.6), not a promotion -- it directly produces a `Scalar<Length>`.

### 3.2 Physical Quantity Types and Dimensional Analysis

**Core model:** Dimensions are part of the type. Units are part of the literal syntax and value representation. Two quantities with the same dimension and different units are the SAME type. The type checker operates on dimensions; unit conversion is automatic.

**Dimension representation:** A vector of rational exponents over 10 base dimensions (7 SI + Angle + SolidAngle + Money):

```
[Length, Mass, Time, Current, Temperature, Amount, Luminosity, Angle, SolidAngle, Money]

Length       = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0]
Force        = [1, 1, -2, 0, 0, 0, 0, 0, 0, 0]   // M*L*T^-2
Pressure     = [-1, 1, -2, 0, 0, 0, 0, 0, 0, 0]  // M*L^-1*T^-2
Torque       = [1, 1, -2, 0, 0, 0, 0, -1, 0, 0]  // M*L*T^-2*Angle^-1 (distinct from Energy)
CostPerMass  = [0, -1, 0, 0, 0, 0, 0, 0, 0, 1]   // Money*Mass^-1
```

Multiplication adds exponent vectors. Division subtracts. Checked at compile time with zero runtime cost.

**Angle as 8th base dimension:** Angles are dimensionless in SI (radians = m/m), but treating them as dimensionless is a known error source. Torque/energy confusion (both `N*m`) is the canonical example. Adding Angle as a base dimension catches `torque + energy` as a type error. Cost: trig functions need explicit typing (`sin : Angle -> Real`).

**SolidAngle as 9th base dimension:** Solid angles are dimensionless in SI (steradians = m²/m²), but tracking them separately prevents confusion between planar-angle and solid-angle quantities. Enables correct typing of luminous intensity (`cd = lm/sr`), beam-pattern calculations, and radiation-pattern integrals. Cost: spherical functions need explicit typing (`steradians -> Dimensionless` — a physical ratio; `Dimensionless` is used here rather than `Real` because steradians is a derived ratio, not a plain number; see the `Real`/`Dimensionless` connotation note in `std.math.trig`).

**Money as 10th base dimension:** Monetary units (`USD`, `GBP`, `EUR`, etc.) are declared with the `unit` keyword. All monetary values within a project use constant conversion factors. Time-varying exchange rates are out of scope. Enables expressions like `25USD/kg` for cost estimation. Money composes with physical dimensions via multiplication/division like any other dimension.

**Named dimension aliases:** Type aliases, not new types -- `Force` and `Mass * Length / Time^2` are the same type.

```
type Force    = Mass * Length / Time^2
type Pressure = Force / Length^2
type Density  = Mass / Length^3
```

**Temperature offsets:** `degC` and `degF` are offset units. The distinction between absolute temperature and temperature difference matters:

```
param max_temp : Temperature = 150degC       // Absolute: 423.15 K
param delta_t  : TemperatureDiff = 20degC     // Difference: 20 K
```

Type system distinguishes:
- `Temperature + TemperatureDiff -> Temperature` (valid)
- `Temperature - Temperature -> TemperatureDiff` (valid)
- `Temperature + Temperature -> type error` (invalid)

**Standard named dimension aliases (35 in `std.units.dimensions`):**

`Dimensionless` (all-zero exponent vector, identical to `Real`), `Area`, `Volume`, `Velocity`, `Acceleration`, `AngularVelocity`, `AngularAcceleration`, `Frequency`, `Force`, `Torque`, `Energy`, `Power`, `Pressure`, `Stress` (= `Pressure`), `Strain` (= `Dimensionless`), `Density`, `MomentOfInertia`, `SectionModulus`, `SecondMomentOfArea`, `Stiffness`, `RotationalStiffness`, `Viscosity`, `KinematicViscosity`, `Voltage`, `Resistance`, `Capacitance`, `Inductance`, `Charge`, `MagneticFlux`, `MagneticFluxDensity`, `ElectricField`, `ThermalConductivity`, `SpecificHeat`, `HeatFlux`, `TemperatureDiff`, `Luminance`, `LuminousFlux`, `Illuminance`

### 3.3 Geometric Types

#### 3.3.1 Algebraic Geometric Types

**Point/Vector distinction (affine space):** Points and vectors are different types. Points are positions (affine space elements). Vectors are displacements (vector space elements).

Algebraic rules enforced by the type system:
- `Point - Point -> Vector` (valid)
- `Point + Vector -> Point` (valid)
- `Vector + Vector -> Vector` (valid)
- `Point + Point` -> type error

**Parameterization:** Geometric types are parameterized by spatial dimensionality and quantity:

```
Point<N: Nat, Q: Dimension>    // Position. Q typically Length.
Vector<N: Nat, Q: Dimension>   // Displacement / physical vector.
```

Type aliases for common cases:
```
type Point2<Q> = Point<2, Q>
type Point3<Q> = Point<3, Q>
type Vector2<Q> = Vector<2, Q>
type Vector3<Q> = Vector<3, Q>
```

Geometric types carry physical dimensions. `Point3<Length>` = position in physical space. `Vector3<Force>` = force vector. Unifies dimensional analysis with geometry.

**Scalar type:**

```
Scalar<Q: Dimension>           // Dimensioned number -- independent type
```

`Scalar<Q>` is an independent type representing a single dimensioned value. Unlike `Vector` and higher-rank tensors, `Scalar` does not carry a spatial dimensionality parameter -- a rank-0 tensor has no spatial indices, so `N` is meaningless.

`Scalar<Dimensionless>` is identical to `Real` (see Section 3.1). `Real` is accepted wherever `Dimensionless` is, including in dimension position (e.g. `Vector3<Real>`).

**Bare `Scalar` is rejected:** bare `Scalar` without a dimension parameter (i.e., no `<Q>`) is not a usable type. The type resolver recognises the name and emits `E_BARE_SCALAR` ("write `Scalar<Q>` or a named dimension like `Length`"). Only `Scalar<Q>` (or the `Real`/`Dimensionless` aliases for the all-zero case) is valid in type-annotation position.

**Tensor conversion:** `Scalar<Q>` converts implicitly to `Tensor<0, N, Q>` for any `N`, and vice versa. This allows scalars to participate seamlessly in generic tensor expressions.

**Tensor type:**

```
Tensor<Rank: Nat, N: Nat, Q: Dimension>
```

All indices range over the same spatial dimension N. Transforms covariantly/contravariantly under coordinate changes.

Subtype/alias relationships:
- `Vector<N, Q> = Tensor<1, N, Q>` (rank-1 alias)
- `Scalar<Q>` is an independent type; converts to/from `Tensor<0, N, Q>` for any `N`
- `Real = Scalar<Dimensionless>` (convenience alias; see Section 3.1)
- `Point<N, Q>` is NOT a tensor -- separate affine-space type

Tensor symmetry is expressed via trait (`Symmetric`), not type parameter. Allows implementation to optimize storage (6 vs. 9 components for symmetric 3x3) based on trait satisfaction.

**Matrix type:**

```
Matrix<M: Nat, N: Nat, Q: Dimension>
```

Separate type for general M x N rectangular arrays. `Tensor<2, N, Q>` implicitly converts to `Matrix<N, N, Q>` but NOT the reverse (an arbitrary square matrix is not necessarily a physics tensor with correct transformation properties).

**Direction:**

`Direction` is a finite, dimensionless, unit, signed 3-vector: a joint axis, a face normal, the way a load points. It is a type of its own, distinct from every `Vector3<Q>`, from `Orientation` and from the `Axis`, `Plane` and `Frame` datums. Unit length is an invariant of the value, enforced where a Direction is made, and it is a different property from being dimensionless.

Construction:
- `dir(x, y, z)` from three dimensionless components (`Int`, `Real` or a dimensionless `Scalar`), normalised;
- `dir(v)` from a `Vector3<Dimensionless>`, normalised;
- the projections `axis.dir`, `plane.normal` and `frame.x` / `.y` / `.z`.

A zero or non-finite input to `dir` is an `E_DegenerateDirection` error, and a dimensioned component (`dir(1mm, 0, 0)`) is a `DimensionedArgRejected` error. `vector(d)` is the named conversion from a Direction to a `Vector3<Dimensionless>`. No acceptance site coerces in either direction: a `vec3(..)` where a Direction is expected is an error hinting `write dir(x, y, z)`.

Operators:
- `-d` is a `Direction`;
- `s * d` is a `Vector3<Q>` for a `Scalar<Q>` `s` (`Vector3<Dimensionless>` for a bare number);
- `dot(d1, d2)` is a `Real`, `cross(d1, d2)` a `Vector3<Dimensionless>` (not normalised), and `angle(d1, d2)` an `Angle`;
- `d.x`, `d.y` and `d.z` are `Real`, and `normalize(d)` is the identity.

Every other operation on a Direction, such as `d + x`, `d * d`, `magnitude(d)`, or `dot` with a vector operand, is an error whose message ends `write vector(d)`. `d == d` is an error too: a Direction is not an equatable kind.

`Vector3<Dimensionless>` stays the type of a dimensionless vector that is not a direction, such as a mode shape or a Jacobian column. The contract is `docs/prds/v0_6/direction-typing.md` §5.

**Orientation:**

Opaque type representing rotation in N-dimensional space. Language does NOT commit to a representation. Construction from any common representation:

```
Orientation.from_quaternion(w, x, y, z)
Orientation.from_axis_angle(axis, angle)
Orientation.from_euler(convention, a, b, c)
Orientation.from_basis(x_axis, y_axis, z_axis)
Orientation.identity
```

**Frame and Transform:**

```
Frame<N>:
    origin : Point<N, Length>
    basis  : Orientation<N>

Transform<N>:
    rotation    : Orientation<N>
    translation : Vector<N, Length>
```

Key semantics:
- `Transform` is always rigid (rotation + translation). Non-rigid maps (scaling, shearing) are a separate type.
- Sub-structure placement is a `Transform` from child frame to parent frame.
- Global position is computed by composing Transforms up the containment tree.
- No implicit global frame. All coordinates relative to parent.
- Ports expose Frames (when geometrically located). Connections constrain Transforms between Frames.

**Realized (v0.6).** The non-rigid maps this section defers ("a separate type") are realized as the `AffineMap` type: general affine maps (non-uniform scale, shear, reflection) coexisting with the rigid `Transform`. Constructors `affine_scale`, `affine_shear_xy` (+ five siblings), `affine_map`, `affine_from_transform`, `affine_translate`, `affine_identity`; algebra `affine_compose`, `affine_inverse`, `determinant`; kernel application via `affine_apply`. `Transform` widens into `AffineMap` (`affine_from_transform`); the reverse narrowing is not provided.

```
let z_stretch = affine_scale(1.0, 1.0, 1.5)
let body = affine_apply(box(20mm, 20mm, 10mm), z_stretch)
```

See also [docs/prds/v0_6/affine-map-type.md](docs/prds/v0_6/affine-map-type.md).

**Realized (v0.6).** Declarative `at` placement and compose-up-the-tree auto-surfacing are implemented at the geometry level. Sub-placement syntax (`at` pose clause, `aux` modifier) is documented in §4.7; the auto-surfacing idiom and when to retain a manual lift are in §8.3. See also [docs/prds/v0_6/sub-placement-and-surfacing.md](docs/prds/v0_6/sub-placement-and-surfacing.md).

**Geometric values carry their frame:** Geometric values (`Point3`, `Vector3`, etc.) carry their coordinate frame as part of their runtime representation. Frame is not part of the type but tracked by the runtime. When defined within a structure, the frame is the structure's local coordinate frame.

**Geometric collections share frames efficiently:** Geometric collections (point clouds, meshes) store coordinates relative to a single frame -- the containing structure's local coordinate frame. One frame per collection, not per element. When an individual point is extracted, it acquires the collection's frame.

#### 3.3.2 Opaque Geometry Types

Core geometric entity types are opaque handles -- designers cannot inspect vertices or control points. They work through operations: `union(a,b)`, `fillet(solid, edge, radius)`, `distance(p, surface)`.

| Type         | Description |
|--------------|-------------|
| `Solid`      | Closed region of 3D space (closed, not necessarily bounded) |
| `Shell`      | Connected set of faces bounding a region |
| `Surface`    | 2D manifold in 3D space |
| `Curve`      | 1D manifold in 2D/3D space |
| `Point`      | 0-dimensional position (as a geometric entity) |
| `PointCloud`  | Unordered point collection |

Geometric property traits: `Closed`, `Manifold`, `Orientable`, `Convex`, `Connected`, `Bounded`, `Watertight` (= `Closed + Manifold`). `Solid` no longer implies `Bounded` -- operations requiring bounded inputs require the `Bounded` trait explicitly.

The `Geometry` supertrait is the parent of all geometric entity types. `Transformable` trait marks types that can be spatially transformed.

#### 3.3.3 Values Read from Realized Geometry

Some members are read from the solid an operation builds rather than computed from parameters: a feature's datums, and the geometry a selector selects. Written inline, such a member has the value it has let-bound, provided its geometry receiver is a cell: a let-bound geometry, or a selector over one. So these two build the same solid:

```
let ring = circular_pattern(peg, hub.axis, 6, 360deg)

let a : Axis = hub.axis
let ring = circular_pattern(peg, a, 6, 360deg)
```

What the guarantee covers today:

- **Kinds.** The feature datums `.axis`, `.plane`, `.point` and `.dir` of a geometry or of a selector. A selector's geometry where it is consumed as geometry: bound to a `List<Geometry>` fn parameter (§4.9), `single(selector)`, `selector[i]`, and the selector argument of `fillet`, `chamfer` and `chamfer_asymmetric` (`edges`), `draft` (`faces`) and `shell_open` (`open_faces`).
- **Positions.** Operation arguments at any depth, nested calls, user-function bodies and lambda bodies included; and `let`s, lets derived from such lets included.

Where no realization ran, a feature datum (`.axis`, `.plane`, `.point`, `.dir`) is `undef` with cause `AwaitingRealization` (§9.2.9). A selector consumed as geometry there records no such cause: bound to a `List<Geometry>` fn parameter it holds the selector itself (§4.9), `single(selector)` is `undef` with cause `OpContractFailed`, and `selector[i]` is `undef` and records no cause. So a datum read through `single(selector)`, such as `single(sel).plane`, is `undef` through propagation (§9.2.1) and carries `single`'s `OpContractFailed`. A datum with several candidates is an error: a box's `.plane` could be any of its six faces.

Not yet covered:

- geometry queries: `volume`, `area`, `centroid`, `bounding_box`, `max_deviation`; and a `param` default that reads realized geometry (#10156);
- topology helpers that need the kernel (`adjacent_faces`, `shared_edges`, `closest_point`, …), `feature(g)`, and ad-hoc selectors such as `g @ face("top")` (#10157);
- conformance predicates, kinematic queries and mass properties (#10158);
- the positions: a constraint, a compute argument, and the members of `where`-guarded groups and match-declaration arms (#10160). An inline datum in a constraint is indeterminate today, so let-bind it first;
- an overridden sub-instance: an inline member there is an error naming the instance, and a let-bound one holds the default instance's value (#10136).

A member over an inline receiver, such as `revolve(..).axis`, is outside the guarantee.

### 3.4 Collection Types

| Type          | Purpose |
|---------------|---------|
| `List<T>`     | Ordered sequence (bolt patterns, process step lists, point clouds) |
| `Set<T>`      | Unordered unique collection (material options, feature sets) |
| `Map<K, V>`   | Key-value mapping (material property tables, parameter lookups) |
| `Range<T>`    | Bounded interval -- `Range<Length>` for `2mm..5mm` tolerance ranges |
| `Option<T>`   | Explicit optionality (present or absent). Distinct from `undef` |

**`Option<T>` vs `undef`:** `Option` is a type-level statement about existence (the value may or may not be present); `undef` is a determinacy state (the value has not been decided yet). A parameter is always present -- it may just be `undef`. See Section 9.2.8 for the four-way distinction between `some(value)`, `some(undef)`, `none`, and `undef` of type `Option<T>`.

**`Option<Option<T>>`** is a valid type. `some(some(x))`, `some(none)`, and `none` are all distinguishable via pattern matching.

**Collection operations (v0.1):**

- **`List<T>`:** `count`, `sum` (numeric T), `map`, `filter`, `fold`, `all`, `any`, `contains`, `[i]` indexing, `generate(n, fn)`, `concat`.
- **`Set<T>`:** `count`, `contains`, `union`, `intersection`, `difference`. Iteration via `forall`/`exists`.
- **`Map<K,V>`:** `[key]` lookup, `keys`, `values`, `count`, `contains_key`. Iteration via `forall`/`exists` over entries.
- **`Range<T>`:** `contains`, `lower`, `upper`, `span` (upper - lower).

**Out of bounds:** An index out of range reads something that is not there and gives `undef` (§6.3), so `i < xs.count and xs[i].area > 0mm^2` does not depend on which operand is written first.

**Missing key:** Evaluation-graph-level failure (see Section 9), not a language-level exception.

**Empty collections:**

- `List.generate(0, fn)` is valid and returns `[]` (empty list of the appropriate element type).
- `[].sum` requires element type context. When the element type is known (e.g., the list is typed as `List<Length>`), the result is the additive identity for that dimension (`0mm` for `Length`, `0N` for `Force`, etc.). Without type context, it is a type error.
- `[].count` is `0`. `set{}.count` is `0`. `map{}.count` is `0`.
- `forall x in []: P(x)` evaluates to `true` (vacuous truth -- standard mathematical convention).
- `exists x in []: P(x)` evaluates to `false` (vacuous falsity -- standard mathematical convention).
- Empty set literal `set{}` and empty map literal `map{}` require type context (e.g., `let s : Set<Material> = set{}`).

**Counted sub-structures use `List<T>` uniformly.** The `[n]` syntax for counted sub-structure arrays is removed. Declaration: `sub vents : List<Vent>` plus `constraint vents.count == vent_count`. A `count == N` constraint on a `List<Structure>` sub is the source of its count and gives no verdict. The count is read in dependency order like any other value, with no phases, so a count a solve decides is read after that solve. A count that reads its own elements is a compile error. v0.1 uses positional indexing (`vents[0]`, `vents[1]`, ...).

**Collection literals:**

```
[1, 2, 3]                       // List literal
set{a, b, c}                    // Set literal -- prefix avoids block ambiguity
map{"key" => value, "k2" => v2} // Map literal -- prefix avoids paren ambiguity
```

### 3.5 Field Type

```
Field<D, C>
```

`D` = domain type, `C` = codomain type. Fields are compiler-intrinsic opaque mathematical objects (like geometry). Examples:

```
Field<Point3<Length>, Scalar<Temperature>>         // Temperature distribution
Field<Point3<Length>, Vector3<Force>>               // Force field
Field<Real, Scalar<Length>>                         // 1D profile
Field<Point3<Length>, Tensor<2, 3, Pressure>>      // Stress tensor field
```

Composition is type-safe: composing `Field<A,B>` with `Field<B,C>` yields `Field<A,C>`.

### 3.6 Complex Numbers

`Complex<Q>` is a standard library type (not a core primitive). Structured type (pair of Q values) with arithmetic defined over it. Dimensional system composes naturally: `Complex<Impedance>` has real and imaginary parts both in impedance units.

```
Complex<Q>:
    re : Scalar<Q>
    im : Scalar<Q>
```

### 3.7 Function Types

```
Point3<Length> -> Scalar<Temperature>       // Spatial temperature field
(Length, Length) -> Bool                     // Binary predicate
```

Arrow `->` for function types. Tuple types with `(A, B, C)` for multi-parameter domains.

### 3.8 Enum Types

Enums are tagged-union types. Each variant is either **bare** (no payload) or carries a **named-field payload** enclosed in braces. Payloads are named-field only — no positional or tuple forms.

```
enum Directionality { In, Out, Bidi }              // bare variants only

enum Shape {
    Point,                                          // bare variant
    Circle { radius: Length },                      // named-field payload
    Rect { width: Length, height: Length },         // named-field payload
}
```

(See fixture `dce-2-nameddecl.ri` for the canonical bare + named-field declaration.)

`Option<T>` with `some(value)` / `none` remains compiler-intrinsic, not an enum.

**Exhaustiveness:** `match` on an enum must cover all variants or use `_` wildcard.

**Type parameters:** An enum declaration may carry a **type-parameter list** `<P₁, P₂, …>` in angle brackets after the enum name, naming the type parameters that are in scope for every variant's payload field types.

```
enum Result<T, E> {
    Ok { value: T },
    Err { error: E },
}

enum Tree<T> {
    Leaf { value: T },
    Node { left: Tree<T>, right: Tree<T> },
}
```

`Tree<T>`'s `Node` variant payload references `Tree<T>` itself — a payload field type may name the enclosing generic enum applied to its own type parameters, the same as any other generic-enum reference. See fixtures `gde-1-genenumdecl.ri` (`Result<T, E>`, named-field payload) and `gde-6-genbarevariants.ri` (`Maybe<T>`, bare variants only) for the canonical parse forms, and `examples/m6_generic_enum.ri` for a runnable end-to-end example combining both. See §3.9.2 for type-argument inference, erasure, match-binder typing, and the out-of-scope-payload-type diagnostic over generic enums.

### 3.9 Type Parameters and Inference

**Two kinds of parameters:**

- **Type parameters** -- parameterize over types. Resolved at definition time (compile time). Written in angle brackets.
- **Value parameters** -- parameterize over values. Resolved at instantiation time. Exist along the determinacy spectrum. Written in the body.

```
structure def FlexibleCoupling<DriverPort: RotaryPort, DrivenPort: RotaryPort> {
    param max_torque : Torque
    param max_misalignment : Angle
}
```

**Type parameter bounds (three kinds):**

- **Trait bound:** `T: SomeTrait` -- T must implement SomeTrait
- **Kind bound:** `N: Nat`, `Q: Dimension` -- T must be a member of a built-in kind
- **Composite bound:** `T: TraitA + TraitB` -- multiple trait requirements

**Type parameter defaults:**

```
structure def Fastener<HeadStyle: HeadType = Hex> { ... }
```

**`auto` for type parameters:** Valid. Meaning: "I want this to be some specific type; system, figure out which one."

```
sub bearing1 : Bearing<auto: Seal> { bore_diameter = 25mm }
```

**Type parameter `auto` resolution:** The search space is all concrete types visible at the instantiation site that satisfy the bound. Resolution proceeds as follows:

1. **Enumerate candidates** -- all types satisfying the trait/kind bound that are in scope (imported or fully qualified).
2. **Filter by feasibility** -- instantiate with each candidate and check whether the resulting constraints are satisfiable (using the same mechanism as value `auto`).
3. **Select** -- if exactly one candidate is feasible, use it (strict `auto`). If multiple are feasible, strict `auto` is an error; `auto(free)` selects one deterministically (lexicographic by fully qualified name).

Type parameter `auto` is resolved at elaboration time, before value parameter resolution begins. If resolution fails, the diagnostic reports the bound, the candidates considered, and why each was rejected or why selection was ambiguous.

The candidate pool is capped at **10**. If more than 10 in-scope types satisfy the bound, resolution errors with `E_AUTO_TYPE_PARAM_POOL_OVERFLOW` listing the alphabetically-first 10 and asks the user to disambiguate. Lexicographic tiebreak by fully qualified name (FQN) applies both to candidate ordering and to `auto(free)` selection. Multiple `auto:` type-params in one definition resolve in declared order; no cross-parameter backtracking in v0.1.

See `docs/auto-type-param-resolution.md` for the complete algorithm, diagnostic codes, and worked example. Cross-parameter backtracking is deferred to v0.2 per `docs/prds/v0_2/auto-resolution-backtracking.md`.

**Type inference:** Conservative. Infer type parameters when context unambiguously determines them. Never infer value parameters -- the determinacy model handles "not yet specified" via `undef`/`auto`/constrained/determined.

**Limited dependent typing:** Value parameters of type `Int` and `Bool` can appear in type-level positions (collection sizes, conditional presence gating, array dimensions). This is a targeted set of rules, not a general dependent type theory.

#### 3.9.1 Generic functions

A function declaration may carry a **type-parameter list** `<P₁, P₂, …>` in angle brackets after the function name. Type parameters declared here may appear in the function's parameter types and return type, including at any depth inside built-in parameterized types such as `List<T>`, `Set<T>`, and `Field<D, C>`. A name referenced in the signature that is neither a known concrete type nor a declared type parameter is an error (`E_FN_UNKNOWN_TYPE_PARAM`).

```
fn id<T>(x: T) -> T { x }                          // T in param and return
fn single<T>(x: T) -> List<T> { [x] }              // T threaded inside List<…>
fn constant_field<D, C>(value: C) -> Field<D, C>   // two params; D only in return
    { fn_field(|p| value) }
```

**Call-site inference:** Type arguments are inferred at call sites by conservative, payload-driven, single-pass unification of the declared parameter types (with `Type::TypeParam` leaves) against the concrete argument types. Binding the same type parameter to two different concrete types across two arguments is a conflict (`E_FN_TYPE_ARG_CONFLICT`). This is the *function* analog of enum construction-inference; it is distinct from the structure-side `auto` candidate-enumeration -- no candidate pool, no BFS, no backtracking.

```
id(5mm)       // infers T = Length; result type Length
single(5mm)   // infers T = Length; result type List<Length>
```

**Return-type substitution:** After unification, the inferred substitution `{P₁ → C₁, …}` is applied to the declared return type to yield the call's result type (replacing each `Type::TypeParam` leaf with its bound concrete type).

**Unbound type parameters:** A type parameter not mentioned by any argument type stays unbound after unification. A *nested* unbound parameter (for example, `D` inside `Field<D, C>` when only `C` is pinned by an argument) is **tolerated** -- an enclosing call may still pin it. A *bare top-level* unbound result type (for example, `fn make<T>() -> T` called with no arguments) is an error (`E_FN_TYPE_ARG_UNRESOLVED`).

**Type-erasure:** Type arguments are resolved and checked at compile time and erased before evaluation. Evaluating a call to a generic function is indistinguishable from evaluating its monomorphic equivalent -- the evaluator is type-arg-agnostic. One compiled function definition exists per generic function; no per-call monomorphization occurs.

```
id(5mm)     // evaluates to 5 mm -- identical to the monomorphic twin id_length(5mm)
single(5mm) // evaluates to [5 mm] (a one-element List<Length>)
```

**Trait bounds on function type parameters:** A function type parameter may carry a trait bound `T: Trait`. At each call site the inferred concrete argument for `T` is validated against the bound using the same bound-checking machinery as structure type parameters (`satisfies_trait_bound` / `check_type_param_bounds`). A non-conforming argument emits the existing bound diagnostic.

```
fn keep<T: Solid>(x: T) -> T { x }   // concrete arg must satisfy Solid
```

**Permissive generic body checking:** Inside a generic function body, a value whose type is a type parameter (`Type::TypeParam`) acts as a **resolution wildcard** -- builtin and operator calls on it are not eagerly rejected at compile time, mirroring how trait-object-typed values are handled. This is necessary for field-compositing generics such as `constant_field` (where `fn_field(|p| value)` is called with `value : C`, a type-param-typed value). Full bounded-operation licensing (where-clauses that license specific operations on a bounded type parameter) is out of scope (§11).

**Dimension-kinded type parameters:** The identifier `Dimension` may appear as a **built-in kind-bound** on a function type parameter: `Q: Dimension`. This is not a user trait (it does not live in the trait registry); it marks `Q` as *dimension-kinded*, meaning `Q` may appear in a **dimension slot** -- `Scalar<Q>`, `Vector3<Q>`, or `Point3<Q>`. Call-site inference binds `Q` to the concrete dimension of the supplied scalar argument's quantity and substitutes it into the return type, so the same generic function applies at any dimension.

```
fn scale_q<Q: Dimension>(x: Scalar<Q>, k: Real) -> Scalar<Q> { x * k }

scale_q(10mm, 3.0)   // infers Q = LENGTH;   result type Scalar<LENGTH>   →  30 mm
scale_q(5MPa, 2.0)   // infers Q = PRESSURE; result type Scalar<PRESSURE>  →  10 MPa
```

Ordinary type params and dimension-kinded params may appear together:

```
// D is an ordinary type param; Q is dimension-kinded
fn clamp_field<D, Q: Dimension>(f: Field<D, Scalar<Q>>, lo: Scalar<Q>, hi: Scalar<Q>)
    -> Field<D, Scalar<Q>>
{
    fn_field(|p| clamp(sample(f, p), lo, hi))
}
```

Using a non-dimension-kinded type parameter in a dimension slot (`Scalar<T>` where `T` has no `Dimension` bound), or using a dimension-kinded parameter as an ordinary type (bare `Q` in a non-dimension position), is a kind misuse and emits `E_DIM_PARAM_KIND`. Dimension-param type arguments are resolved at compile time and erased before evaluation, following the same erasure rule as ordinary type parameters.

**Inference-only call sites (v1):** There is no turbofish syntax (`f<Length>(x)`) for explicit type arguments at call sites. All type arguments are inferred solely from the value arguments (D9). Explicit call-site type arguments are a future addition.

**`auto` deferral for function type parameters:** The `auto`-on-type-parameter form (`fn f<auto T: Trait>(…)`) described for *structure* type parameters earlier in §3.9 is **not** available for function type parameters in v0.6. Both `auto` type-params on functions and explicit call-site type arguments are deferred out of scope.

**Fixtures and examples:** The committed grammar parse fixtures for generic functions (0 ERROR/MISSING under tree-sitter-reify) are:

- `tree-sitter-reify/test/fixtures/guf-3-simple.ri` -- `id<T>` (simplest identity generic)
- `tree-sitter-reify/test/fixtures/guf-1-generic-fn.ri` -- `constant_field<D, C>` (two ordinary params, `Field` return)
- `tree-sitter-reify/test/fixtures/guf-2-bounded.ri` -- `clamp_field<D, Q: Dimension>` (mixed ordinary + dimension-kinded)
- `tree-sitter-reify/test/fixtures/guf-4-compose.ri` -- `compose<A, B, C>` (three-param field composition)

End-to-end runnable examples:

- `examples/generics/identity.ri` -- `id(5mm)` → 5 mm; erasure parity with monomorphic twin
- `examples/generics/container.ri` -- `single(5mm)` → `[5 mm]`, typed `List<Length>`
- `examples/generics/unbound_param.ri` -- `constant_field(42.5)`: `C`=Real, `D` nested-unbound (tolerated, no `E_FN_TYPE_ARG_UNRESOLVED`)
- `examples/generics/dim_param.ri` -- `scale_q` at two dimensions (`Q`=LENGTH and `Q`=PRESSURE)

See also the `fn gap<Q: Dimension>(…)` example in §4.3 (function declarations) for the canonical dimension-generic function form.

#### 3.9.2 Generic enums

An enum declaration may carry a **type-parameter list** `<P₁, P₂, …>` in angle brackets after the enum name (§3.8). Type parameters declared here are resolved at definition time (compile time — see the "Two kinds of parameters" summary at the top of §3.9) and may appear in any variant's named-field payload types, including at any depth inside built-in parameterized types or inside a self-/sibling-referential generic enum, as `Tree<T>`'s `Node { left: Tree<T>, right: Tree<T> }` references `Tree<T>` itself.

**Type-erasure:** Type arguments are resolved and checked at compile time and erased before evaluation — the same erasure rule §3.9.1 states for generic functions. A `Value::Enum` carries a type name, a variant name, and a payload; it has no type-argument tag, so a generic enum's runtime value is indistinguishable from a non-generic enum value with the same concrete payload. One `EnumDef` exists per generic enum; there is no per-instantiation monomorphization.

**Construction inference:** Brace-form construction (`Ok { value: 5mm }`) infers each type parameter conservatively from the supplied payload, using the same conservative, single-pass unification that generic-function call-site inference uses (§3.9.1 calls that inference "the function analog of enum construction-inference"). Each supplied field whose declared type is (or contains) a type parameter `P` binds `P` to that field's concrete value type. Two fields binding the same `P` to two different concrete types is a conflict (`E_ENUM_TYPE_ARG_CONFLICT`), e.g. `enum Pair<T> { Both { a: T, b: T } }` constructed as `Both { a: 1mm, b: 1kg }`. A type parameter mentioned by no constructed field stays unbound — inference never guesses.

A type annotation pins every type argument positionally and overrides payload-driven inference entirely:

```
param r : Result<Length, String> = Ok { value: 5mm }
```

An annotation must supply every type argument: a bare generic enum name such as `param r : Result` is the arity error "enum `Result` expects 2 type arguments, found 0", the same diagnostic a wrong-length argument list gets. The one exception is an enum whose every declared type parameter has a default (`enum Wrapper<T = Length>`): there the bare name means the defaults, so `param w : Wrapper` is `Wrapper<Length>`. A default may name an earlier type parameter: for `enum Pair<A = Length, B = A>`, bare `Pair` is `Pair<Length, Length>`. A partially defaulted enum written bare is still an arity error. Defaults fill annotations only; construction inference never consults them. **Known limitation (#9358).** Enum variant payload fields and `let` annotations do not yet apply this rule: a bare generic enum there is accepted with its type arguments erased. **Known limitation (#5994).** A default written with type arguments, such as `B = Option<A>`, currently loses them, so it does not yet fill as `Option<Length>`.

Once type arguments are known (pinned or inferred), each supplied field's value is checked against its declared field type with the type parameters substituted; a mismatch is an error (`E_VARIANT_PAYLOAD_TYPE`, the same payload-type check §4.5 describes for non-generic enums), e.g. constructing `Ok { value: "x" }` against `Result<Length, String>` expects `Length`, not `String`.

**Match binders:** A `match` arm's field binder over a resolved generic-enum discriminant (`Type::Applied`) is typed at the corresponding payload field type with the enum's type arguments substituted in, not at the bare type parameter. `match r { Ok { value: v } => v + 1mm, Err { error: m } => 0mm }` over `r : Result<Length, String>` types `v` as `Length`, so `v + 1mm` is clean and `v + 1N` is a dimension-mismatch error. Exhaustiveness (§3.8) is unaffected by genericity — a non-exhaustive match over a `Type::Applied` discriminant still requires all variants or `_`.

**`auto` is not available for enum type arguments** in v0.6 — `Result<auto, String>` is a parse error, unlike the `auto` type-parameter form §3.9 describes for structure instantiation. An enum's type arguments are established solely by construction inference or by a full pinning annotation.

**Out-of-scope payload field types:** A payload field type naming an identifier that is not a builtin, an alias, a structure, a trait, another in-scope enum, or one of the enclosing enum's own declared type parameters does not name a valid type and is a compile error (`E_ENUM_UNKNOWN_TYPE_PARAM`), reported at the enum's declaration site — the enum-declaration analog of `E_FN_UNKNOWN_TYPE_PARAM` (§3.9.1), which covers the equivalent case for function signatures. The diagnostic is emitted where the field's type would otherwise resolve to the internal anti-cascade error sentinel, so the case is reported at the declaration rather than being silently swallowed by downstream construction and match-binder checks.

```
enum E<T> {
    V { x: U },   // error: U is neither a known type nor a declared type
}                 // parameter of E -- E_ENUM_UNKNOWN_TYPE_PARAM
```

**Fixtures and examples:** `tree-sitter-reify/test/fixtures/gde-1-genenumdecl.ri` (`Result<T, E>`, named-field payload) and `gde-6-genbarevariants.ri` (`Maybe<T>`, bare variants) are the committed grammar parse fixtures (0 ERROR/MISSING). `examples/m6_generic_enum.ri` is the end-to-end runnable example: `Ok { value: 5mm }` construction-infers `Result<Length, String>`'s `T = Length`; a match arm binds `value` at `Length`; and a recursive `Tree<Length>` (`Node { left: Leaf { value: 1mm }, right: Leaf { value: 2mm } }`) sums its two leaves to `3mm` via nested matches.

### 3.10 Determinacy and Types

Determinacy is tracked orthogonally, not baked into types. Parameter types are written as plain `Length`, `Force`, etc. Determinacy (`undef` / constrained / `auto` / determined) is a property of the parameter tracked by the design system, not part of the type.

---

## 4. Declarations

### 4.1 Entity Declarations (Uniform Shape)

All entity declarations follow:

```
<entity_kind> def <Name><TypeParams>? <TraitList>? <WhereClause>? {
    <members>
}
```

Where `<entity_kind>` is one of: `structure`, `occurrence`, `constraint`, `field`.

The four entity types have identity, determinacy state, and evaluation graph presence.

#### 4.1.1 Structure Declarations

```
structure def Bracket<M: Material> : Rigid {
    param thickness : Length
    param width : Length = 50mm
    param material : M

    port mount_face : MechanicalPort {
        direction = in
        frame = frame_at(point3(0mm, 0mm, 0mm), dir(1, 0, 0), dir(0, 0, 1))
    }

    port load_face : MechanicalPort {
        direction = out
        frame = frame_at(point3(0mm, width, 0mm), dir(1, 0, 0), dir(0, 0, 1))
    }

    sub rib : Rib { height = thickness * 0.8 }

    let volume = thickness * width * width
    let mass = volume * material.density

    constraint thickness > 1mm
    constraint thickness < width / 2
}
```

Structures compose spatially (containment of sub-structures). They are immutable within the design system. No Part/Assembly distinction -- a structure containing sub-structures is simply a composite structure.

#### 4.1.2 Occurrence Declarations

```
occurrence def Welding : Joining {
    param method : WeldMethod
    param filler : Material = auto

    port workpiece_a : in StructurePort
    port workpiece_b : in StructurePort
    port result : out StructurePort

    param current : Current
    param voltage : Voltage
    param travel_speed : Velocity

    let heat_input : Energy / Length = (current * voltage) / travel_speed

    constraint heat_input < workpiece_a.material.max_heat_input
}
```

Occurrences transform structures: consume input structures and produce output structures. They compose sequentially via `connect` on occurrence ports. `in`/`out` on ports express flow direction.

#### 4.1.3 Constraint Declarations

```
constraint def MinWallThickness {
    param wall : Length
    param process : ManufacturingProcess

    wall >= process.min_wall_thickness
}

constraint def Coaxial {
    param a : CylindricalFeature
    param b : CylindricalFeature

    distance(a.axis, b.axis) == 0mm
    angle(a.axis.direction, b.axis.direction) == 0deg
}
```

Bare expressions in a constraint body are assertions (predicate lines). Default connective between predicate lines is `and` (conjunction). Constraints are first-class entities: named, parameterized, composed, inherited, collected into libraries.

#### 4.1.4 Field Declarations

```
field def temperature_distribution : Point3<Length> -> Scalar<Temperature> {
    source = analytical {
        |p| 300K + 50K * exp(-distance(p, heat_source) / 10mm)
    }
}

field def material_density : Point3<Length> -> Scalar<Density> {
    source = sampled {
        grid = RegularGrid3 { spacing = 0.5mm, bounds = part.bounding_box }
        interpolation = trilinear
        data = import("density_field.vdb")
    }
}

field def composite_stiffness : Point3<Length> -> Tensor<2, 3, Pressure> {
    source = composed {
        |p| if region_a.contains(p) then stiffness_a(p)
            else if region_b.contains(p) then stiffness_b(p)
            else base_stiffness
    }
}
```

Fields have a domain -> codomain type signature and a source.

| Source kind  | Meaning |
|-------------|---------|
| `analytical` | Closed-form expression, given as a lambda |
| `sampled`    | Discrete samples on a grid/mesh, with interpolation |
| `composed`   | Combination of other fields via arithmetic, logic, or conditional |
| `imported`   | External data file (OpenVDB, CSV, HDF5, etc.) |

### 4.2 Trait Declarations

Traits are non-entity declarations: no identity, no determinacy state, no evaluation graph presence. They are named, composable bundles of requirements.

```
trait_decl ::= 'pub'? 'trait' TYPE_IDENT type_params? (':' trait_ref ('+' trait_ref)*)? where_clause? '{' trait_member* '}'
```

Example:

```
pub trait Rigid : Physical {
    let moment_of_inertia = compute_moi(geometry, material.density)
}
```

**What a trait contains:**

| Member kind       | Description |
|-------------------|-------------|
| Parameters        | Required named parameters with types |
| Ports *(deferred)* | Required interaction points. **Not implemented:** a `port` line in a trait body is not a trait member today. Trait-required ports are deferred to the generic-assemblies programme; see [generic-assemblies-interface-traits.md](prds/v0_6/generic-assemblies-interface-traits.md) (tracker #7882). Ports *typed by* a trait (`port x : RotaryPort` in a structure) are unaffected. |
| Sub-structure slots | Required contained sub-structures satisfying a trait |
| Associated types  | Type-level members that implementing types must bind |
| Constraints       | Logical requirements on relationships between members |
| `let` bindings    | Values computed from other members -- both a requirement and a default definition, overridable |

**What traits do NOT contain:**
- Geometry -- traits can require geometric parameters and constrain geometry, but geometric bodies belong to implementing structures.
- Identity or state -- traits are stateless bundles of requirements, never directly instantiated.
- Implementation logic -- no procedural code, no method bodies. `let` bindings have declarative expressions (formulas), not procedures.
  *(Amendment, §18 deferred-item #5 reversal):* associated `fn` members — default-providing instance fns, required bodyless fns, and trait-static fns — are now permitted in traits. Procedural code IS allowed via associated functions. See [docs/prds/v0_6/trait-associated-functions.md](prds/v0_6/trait-associated-functions.md) for the machinery.

**Trait composition -- conflict resolution:**
- Same name, same type -> merge silently. A single member satisfies both trait requirements.
- Same name, different type -> error. v0.1 requires exact type match, not subtype compatibility.
- Constraint composition -> conjunction. All constraints from all composed traits must hold simultaneously.

**Trait refinement:** Additive requirements only. Can tighten parent constraints, narrow associated types, override defaults. Multiple refinement: `trait MechatronicActuator : MechanicalActuator + ElectricalDevice + Controllable`.

**Default values in traits:**

```
trait StandardThread {
    param handedness : Handedness = Handedness.Right
}

trait Cylindrical {
    param diameter : Length
    param length : Length
    let volume = pi * (diameter/2)^2 * length
}
```

**Conformance checking:** Nominal + structural hybrid. Explicit trait declaration (`: BoltShaped`) is the primary mode. Structural conformance is available as a query/analysis tool but doesn't change the type.

**Conformance interleaving with determinacy:** Conformance is interleaved with determinacy. A fully `undef` structure trivially conforms (constraints vacuously satisfiable). Constraints are checked as parameters become determined. Full conformance is only verifiable when all relevant parameters are determined.

### 4.2.1 Overloading Rules

**Entity definition overloading is not supported.** Two entity definitions (structures, occurrences, constraints, fields) with the same name but different parameter types are an error. Overloading entity definitions interacts badly with the determinacy spectrum -- when a parameter is `auto` or partially constrained, the compiler may not know which definition to select. Use traits instead.

**Function (`fn`) overloading by parameter types is permitted.** Functions are pure computations with no determinacy state. At every call site, argument types are statically known (even when values are `undef` or `auto`), so dispatch is unambiguous. Resolution rule: the compiler matches argument types against all candidates with the same name; exactly one candidate must match. If zero or more than one match, the call is an error. Implicit `Int` -> `Real` promotion is NOT considered during overload resolution.

```
// Valid: same name, different parameter types
fn footprint(surface: Surface) -> Scalar<Area> { ... }
fn footprint(solid: Solid) -> Scalar<Area> { ... }

// Valid: same name, different arity
fn align<G: Transformable>(geometry: G, axis: Direction, angle: Angle) -> G { ... }
fn align<G: Transformable>(geometry: G, orientation: Orientation<3>) -> G { ... }
```

### 4.3 Function Declarations (`fn`)

Functions are non-entity declarations: no identity, no determinacy state, no evaluation graph presence. They are pure computations.

```
fn hoop_stress(p : Scalar<Pressure>, r : Length, t : Length) -> Scalar<Pressure> {
    let ratio = r / t;
    p * ratio
}

fn friction_factor(re : Real) -> Real {
    if re < 2300 then 64 / re else 0.316 / re^0.25
}

fn as_percent(fraction : Real) -> Real = fraction * 100
```

Semantics:
- **Pure** -- no side effects, no state.
- **Block body** -- `{ }` block containing `let` bindings, each terminated by `;`, and a final expression (the return value). No `return` keyword. A body with no bindings may instead be written `= expr` (as `as_percent` shows).
- **Type annotations mandatory** on parameters and return type.
- **Parameter defaults** -- a parameter may declare a default, `name : Type = expr`. A call may leave off trailing arguments when every parameter left off has a default, and each takes its default (subject to **Declaration order** below). A default sees module-level names (other functions, and structures as **Declaration order** below allows) but no parameter of the same `fn`, so `fn f(a : Real, b : Real = a)` is an unresolved-name error. The default's type must equal the parameter's declared type exactly: `x : Real = 1` is `FnParamDefaultTypeMismatch` (`E_FN_PARAM_DEFAULT_TYPE_MISMATCH`).
- **Declaration order** -- a free `fn`'s body and its parameter defaults compile in source order, interleaved with the module's `structure def`s, so they may construct a same-module structure only if its `structure def` is declared above the `fn`. A body likewise may not read a member of any value (a parameter, a `let` binding or a call result) typed as a structure declared below. Either use is `StructureDeclaredAfterFunction`, and the fix is to move the `structure def` above the `fn`. A default that uses a same-module structure, directly or by leaving off another `fn`'s such default, exists only from its `fn`'s place in that order, so only a free function or a structure declared below the `fn` may leave that argument off; a structure declared above the `fn` must pass it explicitly (`FnDefaultNotYetAvailable`). A default that uses a same-module structure in neither way is not affected and may be left off from any site. **Known limitation (#9942).** A `field def`, a trait-static `fn` and an ambient `default` declaration must pass such an argument too, wherever they sit.
- **Can be `pub`** for cross-module reuse.
- **Supports type parameters:** `fn gap<Q: Dimension>(a : Point3<Q>, b : Point3<Q>) -> Scalar<Q> { ... }`
- **`@optimized` hook available** for built-in fast paths.
- **Recursion permitted.** Self-recursion and mutual recursion are both permitted. Infinite recursion is a runtime error (stack overflow), not a compile-time error. The compiler does not attempt termination checking.

`fn` body's `{ }` block is a lexical scope -- `let` bindings inside are local. Not an entity scope -- no `self`, no determinacy tracking.

### 4.4 Purpose Declarations

Purposes are named, parameterized declaration kinds with AST identity. A purpose body may contain `constraint` declarations, applied constraint definitions (`constraint Name(args)`), `let` bindings, and guarded (`where`) blocks, as well as `Output` occurrence instantiations. An objective (`minimize`/`maximize`) in a purpose's body is a compile error whose message says to write it in the definition; an `auto` there is an error too (§2.9).

```
purpose_decl ::= 'pub'? 'purpose' IDENT type_params? '(' purpose_params ')' '{' purpose_member* '}'
```

Example:

```
purpose fits_within(part : Structure, envelope : Structure) {
    let clearance = envelope.min_wall - part.max_extent
    constraint clearance > 0mm
    constraint forall p in part.geometric_params: determined(p)
    where exists p in part.material_params: constrained(p) {
        constraint forall p in part.material_params: determined(p)
    }
}
```

A purpose is declared, then **applied in source** by the member line `purpose Name(args)` in a definition's body. Arguments are written as in a constructor call, with an optional `where` guard.

- It may be applied any number of times, one line per application. Removing the line is the same as never writing it.
- An applied purpose is a member of the definition it is written in. Its constraints are verdicts counted in the applying instance's summary.
- A purpose only checks: its constraints never bear on an `auto` and never enter a solve. A requirement that should shape the design is a `constraint`, which a purpose can also check by applying the same `constraint def`.
- A purpose line in a purpose's body, in a trait or in a sub's braces is a compile error. In the braces the message says to write the line in the parent with the sub as subject, because there `self` is the parent (§8.6).

```
purpose robust(subject : Structure) { constraint subject.t >= 3mm }

structure def Rig {
    sub bracket : Bracket
    purpose robust(self.bracket)
}
```

**A purpose's parameters are subjects or values.** A parameter whose declared type is a structure definition, a trait or `Structure` is a **subject**: it binds to an instance in the evaluation graph, not to a value on the determinacy spectrum. `Structure` is a built-in keyword in purpose parameter position, not a value type -- `param x : Structure` inside a structure body is not valid.

- The argument of a subject names an instance: `self`, or a sub or element below it at any depth (`self.frame.bracket`, `self.vents[2]`), with an element's index or key written as a literal.
- A value held in a cell is refused as a subject, and so is a whole collection; both are compile errors. A purpose over every element takes the container and uses `forall`.
- Every other parameter is a value, written as an expression.
- A parameter of kind `Constraint` or `Field` is refused at the declaration.
- A purpose with no parameter is applied as `purpose name()`.

A subject provides **compiler-generated reflective access** over the bound instance's schema:

| Reflective member | Returns | Meaning |
|-------------------|---------|---------|
| `.params` | `List<ParamRef>` | All `param` declarations on the entity |
| `.geometric_params` | `List<ParamRef>` | Parameters whose type has nonzero geometric dimension exponents (Length, Area, Angle, etc.) |
| `.material_params` | `List<ParamRef>` | Parameters whose type is a material trait or contains material properties |
| `.sub_entities` | `List<EntityRef>` | All `sub` declarations |
| `.ports` | `List<PortRef>` | All `port` declarations |
| `.constraints` | `List<ConstraintRef>` | All constraint declarations |

These are schema queries resolved at elaboration time. Named members on the bound entity (e.g., `subject.cost`) resolve to the entity's ValueCells through the entity binding, and participate in the evaluation graph normally.

A purpose's body reads only what is visible from outside its subject: parameters, subs, ports and `pub let`s (§7.4). Where the subject's type is a definition, a read of a private `let` is a compile error at the purpose's declaration. Where the type is `Structure` or a trait, the error is at the application line. A subject under a guard compiles. Where the subject is absent, the purpose's verdicts are undetermined (§6.3).

Purposes are graph-level constructs. They express requirements over the *shape and state* of a design, not computations over values. This is what makes them universally applicable -- `manufacturing_ready` works on any structure without per-structure opt-in.

### 4.5 Enum Declarations

Enum declarations list comma-separated variants. Each variant is either bare or carries a **named-field payload** in braces. Bare variants remain fully supported alongside payload variants in the same enum (backward-compatible — see dce-2-nameddecl.ri):

```
enum Directionality { In, Out, Bidi }              // all bare variants
enum FitType { Clearance, Transition, Interference }
enum ThreadSystem { ISO_Metric, ISO_Metric_Fine, UNC, UNF }

enum Shape {
    Point,                                          // bare variant
    Circle { radius: Length },                      // named-field payload
    Rect { width: Length, height: Length },         // named-field payload
}
```

Payload variants are **named-field only** — no positional or tuple syntax.

**Construction (brace form, F2-a):** A payload variant is constructed as a brace expression supplying all declared fields by name (see dce-construction-expr.ri, examples/m6_data_carrying_enum.ri):

```
param outline : Shape = Rect { width: 20mm, height: 10mm }
```

All declared fields must be supplied. Field names must be unique within a variant. Declaration order is canonical for pattern matching.

Field values are arbitrary expressions of the declared field type: param references, arithmetic, function calls and negated literals, e.g. `Rect { width: w, height: w * 2.0 }`. A construction whose field values are all literals is a constant; any other construction is evaluated with the design, so its payload tracks the values it reads. An undef field value leaves the tag determined: `match` selects that variant's arm and the binder for that field is undef.

### 4.6 Unit Declarations

Units are declared with the `unit` keyword, populating the unit namespace:

```
unit mm : Length = 0.001m
unit USD : Money
unit degC : Temperature offset 273.15K
```

The compiler reads unit declarations from `std.units` at a bootstrap stage before parsing user code.

### 4.7 Member Declarations

#### `param` -- Value Parameters

```
param thickness : Length
param width : Length = 50mm
param material : M
param coating : Option<CoatingSpec> = none
```

Parameters are the public interface of a structure. Type annotation is mandatory. Default value optional (if absent, parameter is `undef`). Three-way distinction for unspecified parameters:
1. No default, not specified -> `undef`
2. Has default, not specified -> default value
3. Explicitly `undef` -> `undef` even if default exists

#### `port` -- Interaction Points

```
port mount_face : MechanicalPort { direction = in }
port shaft : RotaryPort
port workpiece_a : in StructurePort
```

Ports are typed scopes with members, uniform across structure ports and occurrence ports. Access via dot notation.

**Port type requirement:** A port's type annotation must be a trait that refines `Port` (defined in `std.ports`, re-exported in the prelude). The `Port` trait provides the `direction` parameter; domain-specific port traits (`MechanicalPort`, `RotaryPort`, etc.) refine it with additional interface parameters. A declaration `port x : T` where `T` does not refine `Port` is a compile error.

- **Structure ports** contain interface parameters defined by the port's trait.
- **Occurrence ports** contain a primary payload plus port-level parameters.

**Implicit deref for single-payload ports:** If a port type has exactly one member of a "transportable" type, that member is the port's primary payload. In expression contexts where the expected type matches, the port reference implicitly resolves to the payload. In `connect` statements, port references always mean the port itself.

#### `sub` -- Contained Sub-entities

```
sub motor : ElectricMotor { shaft_diameter = 8mm }
sub vents : List<Vent>
sub rib : Rib { height = thickness * 0.8 }

// Placement: `at` pose clause (v0.6)
sub bolt : Bolt at transform3(orient_identity(), vec3(30mm, 0mm, 0mm))
sub gear : Gear { teeth = 24 } at mount_frame

// Construction placement: `aux` modifier (v0.6)
aux sub jig : Jig at tool_frame
```

`sub` is the keyword for instantiating a contained sub-entity within a parent body. Sub-entities are named children in the containment tree.

**Instantiation syntax:** `sub name : Type { param = value, ... }`. Curly-brace block optional if no parameters overridden.

**`at` placement clause (v0.6).** An optional trailing `at <pose>` expression specifies the child's placement relative to the parent frame. The pose expression must evaluate to a `Transform` (child-frame → parent-frame) or a `Frame` (lowered to the equivalent `Transform`). The pose is an ordinary expression: `transform3(…)`, `frame3(…)`, a `let`-bound or port-supplied frame, or a bare identifier. When `at` is absent the child is authored directly in the parent frame (identity placement).

**`aux` modifier (v0.6).** Prefixing `aux` marks the sub-entity as structure-local (construction) geometry. An `aux sub` is still realized, tessellated, and shipped to the GUI (hidden-by-default, toggleable) but is excluded from product surfacing, STEP export, FEA mesh generation, and mass-property accumulation. Use `aux` to mark boolean-input operands so they do not appear both standalone and inside a composed result (see §8.3 for the boolean-composition idiom and §15 for the grammar production).

**Derived sub (v0.6).** A sub-entity may be *derived* from a sibling sub rather than instantiated, in one of two surface forms:

```
sub unit_b = mirror of unit_a across plane_yz { z = 55mm  keep capstan }
sub rail_l = image of rail_r under c2_z      { span_bu = default  exclude web.hub }
```

The *prototype* (`unit_a`, `rail_r`) is a bare identifier naming a **sibling sub** of the same structure -- not a dotted path, and not a structure name. `mirror of ... across <plane>` reflects the prototype across a plane; `image of ... under <transform>` maps it through an arbitrary transform.

The block is **required** (an empty `{ }` is legal -- the derivation alone is a complete specification). Its items are:

- **parameter overrides** -- `z = 55mm`, and `<param> = default` to *reset* an inherited value back to the prototype's declared default. Overrides accept the same values a specialization body does, including `auto` and `auto(free)`, and each may carry a `where` guard.
- **`keep <path>`** -- retain the named feature of the prototype unreflected. This is the explicit **chirality break**: the default policy is reflect-all (always geometrically correct; achiral children come out identical), and `keep` opts a feature out of it. The default compensation `M_c` is the derivation plane conjugated into the child's local frame through the child origin.
- **`exclude <path>`** -- omit the named feature from the derived copy. Paths are dotted (`web.hub`).
- local **`let`** and **`constraint`** members.

Placement of a derived sub is *derived* from its prototype, so an `at` clause on a derived sub is a **compile error** (`E_DERIVED_SUB_EXPLICIT_AT`), not a parse error -- the grammar accepts it so the compiler can reject it with a good message, the same division of labour `at` on a collection-form sub already uses.

**Reserved, with no v0.6 meaning:** `keep <path> using <plane>` parses (a CATIA-style declared equivalence plane) but carries no semantics; `symmetry` is reserved as a future contextual keyword; and `xs[<element>]` element addressing inside a disposition path is reserved. None of the three is implemented. See [docs/prds/v0_6/assembly-derivation-toolbox.md](docs/prds/v0_6/assembly-derivation-toolbox.md) and §15 for the grammar production.

#### `let` -- Computed Bindings

```
let volume = thickness * width * height                    // Type inferred
let mass : Mass = volume * material.density                // Type annotated
pub let torque_constant : Torque/Current = back_emf / rated_speed
```

Named, typed, computed value with mandatory initialiser expression. Cannot be set from outside -- not a configurable parameter. Private by default; `pub let` to expose. Type annotation optional (type always inferrable from expression via dimensional analysis). The one exception is `let x : T = auto`, where the annotation is required, because an `auto` has no expression to infer a type from (§2.9).

`aux let` marks construction geometry (intermediate solids, reference sketches) that is realized and shipped to the GUI but excluded from product surfacing, export, and analysis; see §8.3 (boolean-composition idiom) and §15 (grammar).

#### `type` -- Type Aliases

```
type Pressure = Force / Area
type StressTensor = Tensor<2, 3, Pressure>
type Point3<Q> = Point<3, Q>
```

Named type alias. The RHS is a type expression. Type aliases are transparent -- `Pressure` and `Force / Area` are the same type. Can be parameterized with type parameters. Can be `pub` for cross-module reuse.

#### `constraint` -- Inline Constraints

```
constraint thickness > 1mm
constraint head_diameter > shank_diameter
constraint forall f in faces: f.flatness < 0.01mm
```

Anonymous predicate that must hold. Can reference determinacy predicates:

```
constraint forall p in geometric_params: determined(p)
```

### 4.8 `meta` Blocks

```
structure def Bracket : Rigid {
    meta {
        description = "L-shaped mounting bracket for sensor array"
        part_number = "BRK-2024-001"
        revision = "C"
        compliance = "ISO 9001"
    }

    param thickness : Length
    param width : Length = 50mm
}
```

Semantics:
- Keys are identifiers (same lexical rules as other identifiers).
- Values are string literals.
- No types, no determinacy tracking, no constraint participation.
- Purely informational -- metadata is opaque to the evaluation graph.
- At most one `meta` block per entity body or module. Duplicates are a compile error.
- No duplicate keys within a `meta` block.
- Not inherited through traits or specialization.
- Accessible via `entity.meta.key_name`.

`meta` blocks can appear in any entity body and at the module level.

### 4.9 Constructor Argument Conformance

Every argument of a structure construction is checked at compile time against the declared type of the `param` it binds to. Positional arguments are checked exactly like named ones. Every user path (`reify check`, eval, the GUI, the LSP) compiles first, so the check runs on all of them. The covered construction forms are:

- `T(field: v)` and `T(v1, v2)` in any expression position: a `let`, a `constraint`, a `forall` body, a free `fn` body, or a nested argument;
- `sub x = T(...)`;
- `sub x : T { field = v }`.

Parameter defaults obey the same rule (`param label : String = 42` is an error). A non-conforming argument is an Error, so `reify check` exits non-zero. Evaluation does not re-check: compilation is the single enforcement point.

```reify
structure def Clamp {
    param face : FaceSelector = undef
    param preload : Force = 0N
    param label : Option<String> = none
}

structure def Fixture {
    let body = box(100mm, 50mm, 5mm)

    let ok    = Clamp(face: face(body, "z_max"), preload: 2kN)   // legal
    let named = Clamp(face: face(body, "z_max"), label: "A")     // legal: implicit-Some
    let bad1  = Clamp(face: edges(body))       // error: selector kind 'EdgeSelector', requires 'FaceSelector'
    let bad2  = Clamp(face: "z_max")           // error: a String is not a selector
    let bad3  = Clamp(face: face(body, "z_max"), preload: 5)   // error: pass a dimensioned Force literal
}
```

**Legality.**

| Field declares | Argument supplies | Verdict |
|---|---|---|
| `T` | a value of `T` | legal |
| `Real` (dimensionless scalar) | `Int` | legal |
| dimensioned scalar, e.g. `Length` | a quantity of the same dimension (`5mm`) | legal |
| dimensioned scalar | a bare `Int`/`Real`, or a quantity of another dimension | illegal; the message adds a hint such as "pass a dimensioned Length literal such as `1m`" |
| `VectorN<Q>` | a vector of arity `N`, or a rank-1 tensor | legal when its quantity matches `Q`: `vec3(1kg, 2kg, 3kg)` at `Vector3<Length>` is illegal. A dimensionless vector (`vec3(0, 1, 0)`, `vec3(0.0, 1.0, 0.0)`) is legal only at `Q = Dimensionless` / `Real`; at `Vector3<Length>` it is illegal: write dimensioned components (`vec3(0mm, 1mm, 0mm)`) for a position or displacement, or declare a `Direction` field and pass `dir(x, y, z)` |
| `VectorN<Q>` | another arity, or a non-vector | illegal |
| `PointN<Q>` | a point | same arity and quantity rule as `VectorN<Q>`: a `point2(...)` at `Point3<Length>` is illegal |
| `PointN<Q>` | another arity, a scalar (a bare number, a quantity of any dimension, or a dimension-generic `Scalar<Q>`, including a scalar-returning call), or any other non-point | illegal: `5`, `3mm` and `5kg` at `Point3<Length>` are illegal |
| `Matrix<M, N, Q>` / `Tensor<R, N, Q>` | a matrix, a tensor, a vector, or a numeric nested list literal (`[[1, 0], [0, 1]]`) | legal; element counts are not checked. A matrix, tensor or vector argument's quantity must match `Q` as for `VectorN<Q>`: `matrix([[1.0, 0.0], [0.0, 1.0]])` at `Matrix<2, 2, Length>` is illegal |
| `Matrix<M, N, Q>`, or `Tensor<R, N, Q>` with `R ≥ 1` | a scalar: a bare number, a quantity of any dimension, or a dimension-generic `Scalar<Q>` | illegal: a scalar is a rank-0 value. `5kg` at `Matrix<3, 3, MomentOfInertia>` and `5Pa` at `Tensor<2, 3, Pressure>` are illegal |
| `Tensor<0, N, Q>` | a scalar | legal when its quantity matches `Q`, since a rank-0 tensor is a single scalar value (§3.3.1 "Tensor conversion"): `5m` at `Tensor<0, 3, Length>` is legal and `5kg` is illegal; a bare number is legal only at a dimensionless `Q`; a dimension-generic `Scalar<Q>` is legal, since its dimension is decided only at instantiation |
| `Field<D, C>` | a field value or a lambda | legal; anything else is illegal |
| enum `E` | a value of `E` (generic arguments are not compared) | legal |
| enum `E` | a value of another enum, or a non-enum | illegal |
| `Selector` (kind-agnostic, §8.12) | a `FaceSelector`, `EdgeSelector`, `VertexSelector` or `BodySelector` | legal (one-way) |
| `FaceSelector` (or any single-kind selector) | a selector of another kind, or a kind-agnostic `Selector` value | illegal |
| selector-typed (bare or inside `Option`) | a pose: a `Frame`, `Transform3` or `Point` value such as `frame3(...)` | illegal, with the pose hint |
| selector-typed (bare or inside `Option`) | a `String` (the legacy `"x_max"` form) | illegal; write `face(body, "x_max")` instead |
| `Option<T>` | `none` | legal |
| `Option<T>` | a bare argument that is legal for `T` | legal: the implicit-Some rule. An illegal bare argument is reported against `T` |
| `List<T>` / `Set<T>` / `Map<K, V>` | a collection of the same kind | checked element by element |
| `List<T>` / `Set<T>` / `Map<K, V>` | an empty `[]` | legal: its element type is unresolved and skipped. Typed enforcement belongs to [the expected-type pushdown stub](prds/expected-type-pushdown-return-field.md) |
| `List<T>` / `Set<T>` / `Map<K, V>` | a non-collection value | illegal (wrapper shape) |
| `List<Geometry>` | a single selector such as `face(body, "y_max")` | **illegal at construction sites** today, though legal as a `fn` argument, where the callee receives the geometry it selects once it is realized and the selector itself where no realization ran (§3.3.3; see Known limitations) |
| `List<Tr>` / `Set<Tr>` / `Option<Tr>`, `Tr` a trait | a structure conforming to `Tr`, directly or through refinement | legal |
| `List<Tr>` / `Set<Tr>` / `Option<Tr>`, `Tr` a trait | a non-conforming structure | illegal |
| bare trait `Tr` | anything | **not checked** in expression-position constructors (`let`, `fn` body, ...), a deliberate escape hatch; **checked** in both `sub` forms |
| structure `S` | another structure, or a primitive | illegal |
| `String` / `Int` / `Bool` | any type not compatible with it | illegal |
| `Direction` / `Axis` / `Plane` / `Frame` | any other type, a `Vector3` and another datum type included | illegal: only the same datum type is accepted; a `Vector3` at a `Direction` field is written `dir(x, y, z)` |
| any field | an argument whose type is unknown at compile time: the result of an earlier error, an unresolved generic `T`, a geometry value, or a trait-typed value | **skipped**, never rejected. The collection-shape check still applies: such a value at a `List`/`Set`/`Map` field is illegal |

The bare-trait row in practice:

```reify
trait Law { param stiffness : Pressure }
structure def Linear : Law { param stiffness : Pressure = 200GPa }
structure def Rubber { param shore : Real = 60 }
structure def Mount { param law : Law = undef }

structure def Assembly {
    let loose = Mount(law: Rubber())   // not checked: bare trait field, expression position
    sub tight = Mount(law: Rubber())   // error: type 'Rubber' does not conform to trait 'Law' required by param 'law'
    sub fine  = Mount(law: Linear())   // legal
}
```

**Diagnostics.** All are Error severity.

| LSP code | Mnemonic | Raised when | Message shape |
|---|---|---|---|
| `ArgTypeMismatch` | `E_ARG_TYPE_MISMATCH` | a concrete type mismatch | `argument 'f' has type 'A' but param 'f' requires type 'B'`. A selector field reads `requires selector type 'B'`; a pose adds `; a coordinate pose is not a region target; select a face/edge/vertex instead`; a dimensioned scalar adds the literal hint; a `Vector3` at a `Direction` field adds `; write dir(x, y, z)`; a vector whose quantity alone disagrees, or a scalar at a `Tensor<0, N, Q>` field whose quantity disagrees, reads `argument 'f' has quantity 'A' but param 'f' requires quantity 'B' (...)`; at a `Tensor<0, N, Q>` field with a dimensioned `Q` it adds the literal hint |
| `SelectorKindMismatch` | `E_SELECTOR_KIND_MISMATCH` | a wrong-kind selector | `argument 'f' has selector kind 'EdgeSelector' but param 'f' requires selector kind 'FaceSelector'` |
| `TypeNotConformingToTrait` | — | trait non-conformance, or a collection-shape mismatch | `type 'X' does not conform to trait 'Tr' required by param 'f'`, or `type 'X' does not match wrapper shape required by param 'f' (expected 'List<T>')` |
| `TypeNotConformingToStructureRef` | — | a structure-typed field given another type | `argument 'f' has type 'A' but param 'f' requires structure type 'S'` |
| `TypeNotConformingToVector` | — | a vector field given another arity or a non-vector | `argument 'f' has type 'A' but param 'f' requires vector type 'B'` |
| `CtorUnknownField` | `E_CTOR_UNKNOWN_FIELD` | a named argument that matches no `param` | `E_CTOR_UNKNOWN_FIELD: unknown named argument 'labl' in call to 'K'; 'K' has no parameter with that name` |
| `CtorArity` | `E_CTOR_ARITY` | more positional arguments than `param`s (one per call) | `E_CTOR_ARITY: K() expects at most N arguments, got M` |

`reify check` prints `error: <message>`. The LSP `code` field carries the first column. Only the two `E_CTOR_*` mnemonics appear inside the message text. Each offending argument yields one diagnostic, and so does each offending element of a collection argument. A named argument supplied twice in an expression-position constructor is a separate error that carries no code. In the block form `sub x : T { ... }`, assigning a field twice is a warning, and the first assignment wins.

**Known limitations.** Each of these is a gap, not a rule:

- **Known limitation (#7956).** A single selector given to a `List<Geometry>` field is rejected at construction sites, though the same argument to a `fn` parameter is accepted. At a `fn` parameter the selector resolves to the geometry it selects wherever the call is evaluated against realized geometry (§3.3.3); with no realization the parameter holds the selector itself.
- **Known limitation (#7958).** These field types are not yet checked and accept any argument: `Transform3`, `Orientation`, `Complex`, `Range`, `BoundingBox`, function types, and generic structure types.
- **Known limitation (#8101).** A `Geometry`-typed field accepts any argument, though a `Geometry` parameter default is checked.
- **Known limitation (#8100).** Constructors inside associated-function bodies (structure-body and trait default `fn`s) are not checked.
- **Known limitation (#7874).** Omitting a field that has no default is not diagnosed; the field is simply absent.
- **Known limitation (#6946).** In the `sub x = T(...)` form, neither an unknown named field nor a named argument supplied twice is diagnosed. The block form `sub x : T { ... }` reports the unknown field and warns on the repeated assignment.

Design record and rationale: [struct-ctor-field-type-conformance.md](prds/struct-ctor-field-type-conformance.md).

---

## 5. Expressions and Operators

### 5.1 Arithmetic Operators

```
a + b       a - b       a * b       a / b
a ^ n       -a          a % b       // modulo (integers only)
```

All arithmetic is dimensionally checked. `5mm + 3mm` = `8mm`. `5mm + 3kg` = type error. `5mm * 3mm` = `15mm^2`.

**Operator type rules:**

`Int` promotes to `Real` (= `Scalar<Dimensionless>`) when the other operand is a dimensioned type. When both operands are `Int`, no promotion occurs (except `/`). Operations not listed are type errors.

**Addition / subtraction (`+`, `-`):**

| Left | Op | Right | Result |
|------|----|-------|--------|
| `Int` | +, - | `Int` | `Int` |
| `Scalar<Q>` | +, - | `Scalar<Q>` | `Scalar<Q>` (same `Q` required) |
| `Vector<N,Q>` | +, - | `Vector<N,Q>` | `Vector<N,Q>` |
| `Point<N,Q>` | + | `Vector<N,Q>` | `Point<N,Q>` |
| `Vector<N,Q>` | + | `Point<N,Q>` | `Point<N,Q>` |
| `Point<N,Q>` | - | `Point<N,Q>` | `Vector<N,Q>` |
| `Matrix<M,N,Q>` | +, - | `Matrix<M,N,Q>` | `Matrix<M,N,Q>` |
| `Tensor<R,N,Q>` | +, - | `Tensor<R,N,Q>` | `Tensor<R,N,Q>` |

`Point + Point` is a type error. Temperature addition follows Section 3.2 rules.

**Multiplication (`*`):**

| Left | Right | Result |
|------|-------|--------|
| `Int` | `Int` | `Int` |
| `Scalar<Q1>` | `Scalar<Q2>` | `Scalar<Q1*Q2>` |
| `Scalar<Q>` | `Vector<N,Q2>` | `Vector<N, Q*Q2>` |
| `Scalar<Q>` | `Matrix<M,N,Q2>` | `Matrix<M,N, Q*Q2>` |
| `Scalar<Q>` | `Tensor<R,N,Q2>` | `Tensor<R,N, Q*Q2>` |
| `Matrix<M,K,Q1>` | `Matrix<K,N,Q2>` | `Matrix<M,N, Q1*Q2>` |
| `Matrix<M,K,Q1>` | `Vector<K,Q2>` | `Vector<M, Q1*Q2>` |

Scalar-multiply is commutative (right-operand forms omitted). `Q1*Q2` means element-wise addition of dimension exponent vectors. `Vector * Vector` is not defined -- use `dot()` or `cross()`.

**Division (`/`):**

| Left | Right | Result |
|------|-------|--------|
| `Int` | `Int` | `Real` |
| `Scalar<Q1>` | `Scalar<Q2>` | `Scalar<Q1/Q2>` |
| `Vector<N,Q>` | `Scalar<Q2>` | `Vector<N, Q/Q2>` |
| `Matrix<M,N,Q>` | `Scalar<Q2>` | `Matrix<M,N, Q/Q2>` |
| `Tensor<R,N,Q>` | `Scalar<Q2>` | `Tensor<R,N, Q/Q2>` |

`Int / Int` produces `Real` -- no silent truncation. Use `floor(a / b)` for truncating integer division. Division by a non-scalar is not defined; use `inverse()` for matrices.

**Exponentiation (`^`):**

| Base | Exponent | Result |
|------|----------|--------|
| `Int` | `Int` (>= 0) | `Int` |
| `Real` | `Real` | `Real` |
| `Scalar<Q>` | integer literal `n` | `Scalar<Q^n>` |

`Scalar<Q> ^ n` scales the dimension exponent vector by `n`. Non-integer exponents on dimensioned quantities are type errors in v0.1 (use `sqrt` for half-integer exponents).

**Unary negation (`-`) and modulo (`%`):**

Negation is defined for `Int`, `Scalar<Q>`, `Vector<N,Q>`, `Matrix<M,N,Q>`, `Tensor<R,N,Q>` -- returns the same type. Modulo is `Int % Int -> Int` only.

### 5.2 Comparison Operators

```
a == b      a != b
a < b       a > b       a <= b      a >= b
```

Equality is structural for value types, and structure values are equal by content. Their content is their type, the value of every parameter that is present, and every value decided inside them, and nothing about how a value was reached: `Plate(t: 3mm)` equals a `Plate()` whose `t` was solved to 3 mm. This is the equality sets use, where two equal values are one member.

`==` and `!=` on `Scalar<Q>` and `Real` operands are toleranced, not bit-exact: two values are equal when they differ by no more than the larger of a relative tolerance of the larger magnitude and an absolute floor chosen per dimension. The DimensionalSolver accepts equality constraints by the same rule, so a solved model never reports its own equalities violated. `Int`-to-`Int`, `Bool`, `String` and enum equality stay exact. An `Int` compared with a `Real` or dimensionless `Scalar` is promoted and compared by the toleranced rule, so `1000000001 == 1.0e9` holds while `1000000001 == 1000000000` does not. Toleranced equality is not transitive: `a == b` and `b == c` do not imply `a == c`. Ordering comparisons are never toleranced. The tolerance constants live in `crates/reify-core/src/scalar_tolerance.rs`.

**Chained comparisons:** `a < b < c` desugars to `a < b and b < c`. Any comparison operators may chain.

```
2mm < thickness < 10mm       // desugars to: 2mm < thickness and thickness < 10mm
0 < poissons_ratio < 0.5
```

**Geometric equality:** Two distinct operations:
- **Identity equality (`==` on geometry):** Compares specification identity (same evaluation graph node). Cheap, exact, deterministic.
- **Geometric equivalence (`geo_equiv`):** `fn geo_equiv(a: Geometry, b: Geometry, tolerance: Length) -> Bool`. Expensive, approximate, explicitly requested.

**Comparison type rules:**

| Type | `==` `!=` | `<` `>` `<=` `>=` |
|------|-----------|---------------------|
| `Bool` | yes | no |
| `Int` | yes | yes |
| `Scalar<Q>` | yes (same `Q`) | yes (same `Q`) |
| `String` | yes | no |
| `Vector<N,Q>`, `Point<N,Q>` | yes (same `N`, `Q`) | no |
| `Matrix`, `Tensor` | yes (same shape, `Q`) | no |
| `Option<T>` | yes (if `T` supports `==`) | no |
| Enum variants | yes (same enum) | no |
| Geometry types | identity only (see above) | no |

All comparisons return `Bool`. `Int` promotes to `Real` when compared with `Scalar<Q>`. Ordering (`<`, `>`, `<=`, `>=`) is defined only for scalar numeric types.

### 5.3 Logical Operators

```
a and b     a or b      not a
a implies b
```

Keywords, not symbols. `and` and `or` are used instead of `&&` and `||`.

**Logical type rules:** All logical operators (`and`, `or`, `not`, `implies`) take `Bool` operands and return `Bool`. No truthy/falsy coercion -- `0`, `none`, empty collections, and `""` are not implicitly boolean. When operands are `undef`, logical operators follow Kleene three-valued logic (see Section 9.2.3).

### 5.4 Quantifiers (`forall`, `exists`)

Generalized to both expressions and statements:

```
// Expression form (produces Bool)
forall v in vents: v.spacing > 10mm
exists b in bolts: b.grade >= 10.9

// Statement form (per-element connect or constraint)
forall v in vents: connect v.inlet -> housing.air_channel
forall v in vents: constraint v.mass < 50g
```

Disambiguation is by the token after the colon: `connect` or `constraint` for statements, otherwise expression.

v0.1 statement scope: `connect` and `constraint` only.

**Empty collections:** `forall` over an empty collection is `true` (vacuous truth). `exists` over an empty collection is `false` (vacuous falsity). See Section 3.4.

**`undef` propagation:** Quantifiers follow Kleene semantics (iterated `and` / `or`). See Section 9.2.6 for the full truth table.

**Guarded collections:** A quantifier over a `where`-guarded collection compiles wherever it is written (§6.3). Where the guard holds, it operates on the collection's current contents. Where the collection is absent, it reads `undef`, not vacuously true. A quantifier that is itself under the collection's guard is absent with it.

### 5.5 Conditional Expressions

```
if condition then expr_a else expr_b
```

Expression-level conditional (always has both branches, always produces a value). Not a statement-level `if`. When the condition is determined, only the selected branch contributes, and only that branch is evaluated; the unselected branch's determinacy is irrelevant. When the condition is `undef`, the result is `undef`. See Section 9.2.4.

### 5.6 Lambda Expressions

```
|x| x * 2
|p : Point3<Length>| distance(p, origin)
|a, b| a.thickness + b.thickness
```

Parameter types inferred where possible, annotatable where needed. Primary use: analytical field definitions, inline predicates, higher-order constraint helpers. Follows Rust syntax convention.

### 5.7 Member Access

```
bracket.thickness               // Parameter access
bracket.mount_face              // Port access
bracket.mount_face.frame        // Nested access
bracket.rib.height              // Sub-structure member access
bracket.meta.part_number        // Metadata access
```

Dot-notation. Chained access resolves through the containment tree. Unlimited dot-chain depth permitted; compiler warns on deep chains (threshold configurable, suggested default: 3-4 levels).

### 5.8 Qualified Trait Access

```
Fastener::rated_load                      // Disambiguate when two traits define same name
bracket.(Rigid::max_temperature)          // Instance-level qualified access
```

### 5.9 Collection Expressions

```
[1, 2, 3]                       // List literal
set{a, b, c}                    // Set literal
map{"key" => value, "k2" => v2} // Map literal

list.map(|x| x * 2)             // Map over collection
list.filter(|x| x > 5mm)        // Filter
list.fold(0mm, |acc, x| acc + x)  // Fold/reduce
list.all(|x| x > 0mm)           // Universal quantifier (returns Bool)
list.any(|x| x > 100mm)         // Existential quantifier (returns Bool)
list.count                       // Size
list.sum                         // Sum (for numeric collections)
```

**`List.generate` combinator:**

```
let bolt_positions = List.generate(bolt_count, |i|
    point3(radius * cos(i * 2 * pi / bolt_count), radius * sin(i * 2 * pi / bolt_count), 0mm)
)
```

### 5.10 `match` Expressions

```
let drive_size = match head_type {
    Hex => across_flats * 0.9
    Socket => socket_diameter
    Button => socket_diameter
    Flat => none
}

let total = match coating {
    some(c) => base + c.thickness
    none => base
}
```

**Named-field payload binding:** When matching a data-carrying enum, use a brace pattern to bind payload fields to fresh names in scope for that arm's body only (INV-2). Arm selection is by tag only — the payload field values are irrelevant to which arm is chosen (INV-3):

```
let area = match outline {
    Circle { radius: r } => 3.14159 * r * r,
    Rect { width: w, height: h } => w * h,
    Point => 0mm * 0mm
}
```

(See dce-4-namedbind and examples/m6_data_carrying_enum.ri for the canonical payload-binding shape.)

A bare variant name (`Point`) or wildcard `_` that ignores the payload remains legal in any arm position.

Exhaustiveness enforced. Wildcard `_` catches remaining cases. Multiple variants with `|`: `Socket | Button => recessed_drive`. No fall-through, and only the selected arm is evaluated. When the discriminant is `undef`, the result is `undef` (see Section 9.2.5).

### 5.11 Indexing

```
vents[0]            // List indexing
params["key"]       // Map lookup
```

Grammar: `expr ::= ... | expr '[' expr ']'`

### 5.12 `undef` and `auto` in Expressions

```
param thickness : Length = undef     // Explicit undef (overrides default)
param width : Length = auto          // Delegated to solver

let area = thickness * width         // area is undef if either input is undef
```

`undef` is valid in any expression position where a value is expected; `auto` is valid only at the binding sites listed in §2.9, never as an expression operand. Detailed propagation rules for `undef` through all operator and expression types are specified in Section 9.2.

---

## 6. Statements

### 6.1 `connect`

```
connect motor.shaft -> coupling.driver
connect coupling.driven -> gearbox.input : SplineConnection { tooth_count = 24 }
connect plate_a.face <-> plate_b.face : ButtWeld
```

`connect` is a statement-level construct. `->` indicates connection direction. `<->` for explicitly bidirectional connections.

**Semantic decomposition.** A `connect` statement is not a primitive -- it desugars into concrete artifacts that participate in the evaluation graph:

1. **Connector structure instance** -- if a connector type is specified (e.g., `: ShrinkFit`), an instance of that type is created as a sub-structure. If no connector type is given, only constraints are generated (no connector instance). The connector instance is a normal structure with parameters, ports, and constraints; it can be referenced by name for inspection or further constraining.
2. **Port compatibility constraints** -- type-checked assertions that the connected ports are compatible (matching or complementary traits, `In` <-> `Out` directionality).
3. **Connector-port binding constraints** -- constraints from the connector type's trait definition that relate connector parameters to port parameters on both sides.
4. **Frame alignment constraints** -- when both ports are geometrically located (`LocatedPort`), the compiler generates constraints that align the port frames according to the connector type's alignment semantics (e.g., coincident origins, matching orientations). When no connector type is given, default frame coincidence is assumed.
5. **Topology edge** -- a directed (or bidirectional) edge in the assembly topology graph, used for traversal, visualization, and connectivity queries.

All generated artifacts are accessible via the containing scope. The connector instance (if any) can be referenced by an auto-generated name derived from the connected ports, or explicitly named via `let`:

```
connect motor.shaft -> coupling.driver : SplineConnection { tooth_count = 24 }
// The connector instance is accessible as motor_shaft__coupling_driver (auto-named)
// or explicitly: let shaft_spline = connect motor.shaft -> coupling.driver : SplineConnection { ... }
```

**Connector ownership:** The connector structure instance is owned by the nearest common ancestor of the connected ports by default. An end of a `connect` is a port of the declaring instance, or of one of its subs or elements. For ends on different subs, or on the declaring instance's own ports, this ancestor is the declaring instance. An end that is a value held in a cell (a `let` bound to a structure value) is a compile error, whose message says to write a sub. A designer override is available to place it elsewhere.

**Cyclic connection topology:** Cyclic connection graphs are supported (e.g., four-bar linkages, closed kinematic chains).

**Concision trade-off:** A single `connect` statement can generate multiple structures and constraints that are not visible in the source text. This favors concision over explicitness. The tooling must make generated artifacts inspectable -- a "connection inspector" showing all generated constraints and the connector instance is expected in the IDE.

#### 6.1.1 Connector Parameterization

```
connect housing.bore -> shaft.journal : ShrinkFit {
    interference = 0.02mm
    assembly_temperature_delta = 150degC
}

connect flange_a.face -> flange_b.face : M8Bolt {
    grade = 10.9
    count = 6
    pattern = BoltCircle { diameter = 80mm }
}
```

#### 6.1.2 Port Mapping

**Same-interface automatic matching:** When both sides implement the same interface trait, ports are matched by name:

```
connect motor.nema17 -> mount_plate.nema17 : NEMA17BoltSet { grade = 8.8 }
```

**Explicit mapping for different interfaces (all-or-nothing):**

```
connect motor.nema17 -> adapter.side_a {
    shaft -> input_bore
    bolt_hole_1 -> mounting_a
    bolt_hole_2 -> mounting_b
}
```

Every port on both sides must appear. Partial mappings not permitted. If a mapping block is provided where automatic matching would otherwise apply, the mapping block takes precedence.

**Mixing port mappings and connector parameters:**

```
connect motor.nema17 -> adapter.side_a : AdapterPlate {
    thickness = 5mm          // Connector parameter (= operator)
    shaft -> input_bore      // Port mapping (-> operator)
    bolt_hole_1 -> mounting_a
    bolt_hole_2 -> mounting_b
}
```

#### 6.1.3 Ad-hoc Connections

```
connect phone_case -> nut                                       // Minimal
connect phone_case -> nut : Adhesive { type = JBWeld }          // With connector
connect bracket@face(top_surface) -> plate@face(bottom_surface) : Adhesive  // Ad-hoc geometry
connect pipe@region(outer_surface, z = 0mm..50mm) -> clamp@region(inner_surface)
```

The `@` operator creates an ad-hoc port on a structure by designating a geometric region. Syntax: `structure@selector(arguments)`. The selector `@` must be on the same line as the expression it selects from; an `@` that begins a line always begins an annotation (§12.1).

**Canonical region-reference model (P0 D1/D3).** A region reference is a `Selector` value — representation-aware, content-hash-stable, and a deferred query spec resolved per-kernel at solve time. Topology selection is *one* resolution strategy, not the model's foundation: a region is named by *intent* (a predicate, a role, or a provenance feature) and resolved against whatever representation the body is realized as. Resolution is **fail-closed**: when the realized representation cannot answer the intent, `reify eval`/`check` emits `E_QUERY_NOT_SUPPORTED_ON_REPR` and the cell stays `Value::Undef` — never a silent fake. See `docs/prds/naming-convergence/P0-region-reference-layer-model.md` §3 D1/D3/D5.

Standard library selectors:

| Selector      | Meaning |
|--------------|---------|
| `@face(name_or_expr)` | A named or computed surface *(string-key form deprecated — see below)* |
| `@region(surface, constraints...)` | A sub-region of a surface |
| `@point(coordinates)` | A specific point |
| `@edge(name_or_expr)` | A named or computed edge |
| `@body(name_or_expr)` | A named or computed volume region |

**Preferred selector form.** Use function-call predicate/role selectors (`faces_by_normal(body, +Z)`, `face(body, …)`, `created_by_feature(…)`) or the already-spec'd `@region(surface, predicate)` ad-hoc form (see the `@region` example in the code block above and the table row). A `let`-bound selector content-hashes its query tree (excluding ephemeral kernel handles) and is therefore re-eval-stable — this is the language's naming mechanism; no new string namespace is introduced. *(The `faces_by_normal(body, +Z)` two-arg form is the **P0 target surface** using direction-literal sugar; it is not yet shipping. The compiling form today is the three-arg `faces_by_normal(solid, dir(0, 0, 1), 1deg)` — see the v0.1 compatibility note below.)*

> **`@face("string")` deprecated (D5).** The string-key form `@face("top")` (and analogously `@edge("name")`, `@body("name")`) is **deprecated** — it contradicts spec §1.3 #1 (Regularity) / #4 (keywords over symbols) and the first-class-identifier convention, and is currently non-functional on every kernel (the role dict resolves via `LeafQuery::Named`, whose resolver arm returns empty + `TopologyTagStale`). Replace with function-call selectors or `@region(surface, predicate)`.

**Geometry selector stability.** Predicate selectors (`faces_by_normal(body, +Z)` *(P0 target; shipping form: `faces_by_normal(solid, dir(0, 0, 1), tol)`)*, `face(body, …)`) resolve on any kernel that can answer the geometric predicate. Provenance/role selectors (`created_by_feature(…)`) resolve only where a construction-history attribute table exists; they are fail-closed on raw mesh, SDF, and voxel representations with no history.

v0.1 compatibility:
- **Computed features:** Selectors using geometric queries (e.g., `faces_by_normal(solid, dir(0, 0, 1), 1deg)`) are the stable, preferred form.
- **Failure behavior:** When a selector cannot resolve, the ad-hoc port's frame becomes `Value::Undef`, and any constraints referencing it propagate `undef` or become `indeterminate`. A diagnostic is emitted identifying the broken selector and the parameter change that caused the failure.

Strengthened persistent naming and advanced topological queries are deferred to v0.2 (see Section 18 and `docs/prds/naming-convergence/P0-region-reference-layer-model.md`).

### 6.2 `chain`

```
chain casting -> machining -> heat_treat -> finishing
```

`chain` is sugar for connecting each occurrence's output port to the next's input port, so the designer writes N occurrence names instead of 2N port names. The port each element contributes is inferred from the element alone; anything else requires naming the port explicitly, on that element or with `connect`.

**Desugaring:** `chain` is expanded to a sequence of `connect` statements before evaluation graph construction. Each element is resolved once **per role** — as a hop's source it contributes a port usable as `out`, as that hop's destination one usable as `in` — and exactly one of its ports must be usable in that role. Candidates are **tiered**, not pooled: the element's ports declared in the needed direction are the candidates, and only when it declares *none* in that direction do its `bidi` ports become the candidates (a `bidi` port is direction-valid in either role). So the common element declaring one `in`, one `out` and some `bidi` ports resolves to its `in`/`out` pair, while an element whose only port is `bidi` resolves to that port in both roles. Given

```
occurrence def Step {
    port stock : in Workpiece
    port part : out Workpiece
}
```

the desugaring is:

```
chain casting -> machining -> heat_treat -> finishing
// Desugars to:
connect casting.part -> machining.stock
connect machining.part -> heat_treat.stock
connect heat_treat.part -> finishing.stock
```

Resolving per role is what makes a chain longer than two elements direction-valid: `machining` means `machining.stock` as the first hop arrives and `machining.part` as the second leaves, so every hop is `out -> in`.

If an element offers several candidate ports for the role it plays — or none at all — `chain` is a compile error for that element, naming what was found. The designer disambiguates by naming the port on that element (`chain casting.part -> machining`), which the grammar accepts for any element. A named port is taken verbatim in **both** the element's roles, so naming one on an *interior* element pins the same port for the hop arriving and the hop leaving: that resolves an element carrying *several* `bidi` ports, and otherwise the chain is split into explicit `connect` statements. An element naming one of the *enclosing* entity's own ports is likewise taken as that port and never re-inferred, which is what lets `chain` compose an enclosing structure's own `out` → `bidi` → `in` ports.

**A chain element must denote exactly one occurrence.** Inference is per-instance, so naming a `List<T>` or `Keyed<T>` sub *without* an indexer is a compile error: such a name denotes N occurrences, and the port that would be inferred belongs to none of them. An indexer selects an occurrence only of a `List<T>` or `Keyed<T>` sub (on any other sub it selects nothing, and the element is an undefined port). Index the element (`chain vents[0] -> hub`), or chain the collection's occurrences with `forall`:

```
forall v in vents: chain v -> hub
```

The same inference applies inside a `forall … : chain …` body, after the bound variable is substituted for each element of the collection — the substituted variable denotes one occurrence, which is what makes it a valid chain element.

### 6.3 `where` Guards and Blocks

**`where` has uniform semantics across all entity types:** it controls structural presence. When false, the entity does not exist in the evaluation graph.

**Per-declaration guard (post-name for bodies, post-expression for bodyless):**

```
sub fan_mount : FanMount where needs_cooling { ... }
constraint vent_count >= 2 where needs_cooling
```

Rule: `where` comes after the "what" and before the body (if any).

**Block-level `where`:**

```
where needs_cooling {
    constraint vent_count >= 2
    sub fan_mount : FanMount { ... }
    sub vents : List<Vent> { ... }
}
```

Desugars to per-declaration guards. `where` blocks do NOT introduce a new lexical scope.

**Objectives take no guard, in either form.** `minimize`/`maximize` accept no
`where_guard?` suffix and may not appear inside a `where` block. Because `where`
controls structural *presence*, `minimize E where C` would mean "this objective
exists only when C holds" -- and C invariably reads the very `auto` parameters the
objective drives, so the objective's presence would depend on the solution it
determines. The predicate an author wants there is a *constraint*, already
spelled as a separate member:

```
constraint peak_stress < material.yield_stress
minimize mass
```

The tree-sitter grammar does still *parse* a `where` suffix on `minimize`/`maximize`
-- an artefact of the March-2026 six-way guard sweep (commit `66866d6311`) that this
spec never authorised. The compiler MUST reject it with an error; until that lands
(task 6575) it silently DISCARDS the guard -- the objective then runs unopposed with
no diagnostic, so do not use the form. (Contrast `sub`,
`forall connect` and `forall constraint` inside a `where` block: those are "not yet
supported" -- deferred implementation, not excluded by design -- and they stay in the
§15 productions.)

**`else` clause (v0.1):**

```
where needs_cooling {
    sub fan_mount : FanMount { ... }
} else {
    sub passive_vents : List<PassiveVent> { ... }
}
```

Members inside the `else` block desugar to individual `where !condition` guards.

**Nesting:** `where` blocks nest, with guards composing conjunctively:

```
where needs_cooling {
    sub fan_mount : FanMount { ... }
    where high_airflow {
        sub secondary_fan : Fan { ... }
        // Present only when needs_cooling AND high_airflow
    }
}
```

**Mixing per-declaration and block guards:** Compose conjunctively:

```
where needs_cooling {
    sub fan_mount : FanMount { ... }
    sub backup_fan : Fan where redundancy_required { ... }
    // backup_fan present when needs_cooling AND redundancy_required
}
```

**Reading what may be absent.**

- A member under a false guard is absent: no value, no verdict, and `self.children` and the like skip it. A guard that fails blocks the member it guards.
- An undefined guard is not false. The member's presence is then undetermined, and it is counted with the undetermined verdicts.
- A read of a member that may be absent compiles wherever it is written: in the member's own definition, under any guard or none, from another instance, in a guard's condition, and as a purpose's subject. Where the member is absent, or its presence is undetermined, the read gives `undef` (§9.2).
- This composes with three-valued logic (§9.2.3): `constraint not needs_fan or self.fan.flow > 5` is satisfied where there is no fan.
- A guard's condition is under the guards that enclose it, not under the guard it states. A nested guard is read only where the outer one holds.
- A guard that reads the member it guards (`sub fan : Fan where self.fan.flow > 5`) is a compile error.
- A name that no configuration declares is a compile error, like any unknown name.
- To test presence alone, use `present(x)` (§9.4).

```
structure def Case {
    param needs_fan : Bool = false
    sub fan : Fan where needs_fan

    // In a Case with no fan:
    let f = self.fan.flow                              // undefined
    constraint not needs_fan or self.fan.flow > 5      // satisfied
    constraint self.fan.flow > 5 where needs_fan       // absent
}
```

### 6.4 `match` Blocks (Declaration-Level)

```
match head_type {
    Hex => sub head : HexHead { ... }
    Socket => sub head : SocketHead { ... }
    Button => sub head : ButtonHead { ... }
    Flat => sub head : FlatHead { ... }
}
```

Desugars to `where` guards with exhaustiveness checking:

```
sub head : HexHead where head_type == HeadType.Hex { ... }
sub head : SocketHead where head_type == HeadType.Socket { ... }
// ...
```

**Same-name guarded declarations:** The desugaring produces multiple declarations with the same name (`head`) but different types. The declarations are treated as a single logical entity -- external references use the shared name (`self.head`), and the type at any reference site is the union of the possible types, narrowed by the active guard. This exception to the normal "one name per scope" rule does not depend on the guards being provably exclusive (an exhaustive `match` guarantees it, but nothing requires it): one name may be declared under guards the compiler cannot prove exclusive, and it compiles. At run time the name is present, as the declaration whose guard is true, when every other guard is false. Two present at once is a failure that names both. If all are false it is absent. An undefined guard leaves its presence undetermined.

Two declarations of one name that give different kinds of member (a collection and a single sub) are a compile error. A read of a member that only some arms' definitions have compiles, and gives `undef` where the chosen arm lacks it (§6.3).

Multiple variants with `|`: `Socket | Button => sub head : RecessedHead { ... }`.

**Named-field payload-binding patterns at declaration level:** The `pattern` production is shared between expression `match` and declaration-level `match`, so the brace pattern syntax `Variant { field: binder } =>` is grammatically available in declaration-level arms. However, wiring payload binders into sub-producing arm bodies (e.g. using `r` from `Circle { radius: r }` in a sub-declaration body) is deferred — see `docs/prds/match-block-decls.md`. For the binding semantics that did land, see §5.10.

---

## 7. Module System

### 7.1 File/Module Mapping

- Every `.ri` file is exactly one module. A file cannot contain multiple module declarations, and a module cannot span multiple files.
- Every `.ri` file must begin with a `module` declaration specifying its full path.
- The declared path must match the file's location in the source tree (enforced by tooling).

```
module std.mechanical.fasteners.bolt
// This file must be located at std/mechanical/fasteners/bolt.ri
```

- Directories are namespaces, not modules. A directory may contain a `mod.ri` file serving as the directory-level module, primarily for curating the public API via re-exports.

```
// std/mechanical/fasteners/mod.ri
module std.mechanical.fasteners

pub import std.mechanical.fasteners.bolt.Bolt
pub import std.mechanical.fasteners.nut.Nut
pub import std.mechanical.fasteners.washer.Washer
```

### 7.2 Module Declaration

```
module company.products.actuators
```

One per file, at the top. Module path corresponds to file location.

### 7.3 Import Forms

| Form | Syntax | Effect |
|------|--------|--------|
| Module import | `import std.mechanical.fasteners` | Qualified access via module name |
| Entity import | `import std.mechanical.fasteners.Bolt` | Unqualified access to `Bolt` |
| Destructured import | `import std.mechanical.fasteners.{Bolt, Nut}` | Multiple entities unqualified |
| Module alias | `import std.mechanical.fasteners as f` | Alias for qualified access |
| Entity rename | `import std.mechanical.fasteners.Bolt as StdBolt` | Renamed unqualified access |

**What is importable:** Anything marked `pub` at the top level of a module: structure definitions, occurrence definitions, constraint definitions, field definitions, trait definitions, and `pub let` bindings.

**Full qualified paths always work:** A fully qualified path resolves regardless of whether the module has been imported. Imports introduce shorter names -- they do not gate access.

```
// No import needed:
sub my_bolt : std.mechanical.fasteners.Bolt { ... }
```

**Aliases are additive:** An alias introduces an additional name; it does not replace the original.

**No wildcard imports:** `import std.mechanical.fasteners.*` is not supported. Single exception: the prelude.

### 7.4 Visibility (`pub`)

```
pub structure def Bracket { ... }           // Public -- visible outside module
structure def InternalHelper { ... }        // Module-private (default)
```

Default visibility is private. `pub` applies to definitions and to members within definitions:

```
pub structure def Motor : Rigid {
    param rated_torque : Torque                // Visible (param default)
    port shaft : RotaryPort                    // Visible (named occurrence default)
    let winding_resistance = ...               // Private (local default)
    pub let torque_constant = ...              // Visible (pub override)
}
```

Member-level visibility rules:
- **Parameters** and **named sub-entities** (including ports) are visible from outside.
- **`let` bindings** and **constraints** are private by default.
- `pub let` exposes a computed value without promoting it to a parameter.
- No `priv` modifier in v0.1.

What the rules mean for a reader:
- A read of a `let` that is not `pub`, from another definition's text, is a compile error.
- The braces of a sub and the body of a purpose are another definition's text. They read only what is visible from outside the instance they concern: its parameters, subs, ports and `pub let`s.
- A path is not source: a host or tool that reads a cell by path may read a private `let`, and a structure value carries it.

### 7.5 Re-exports

```
pub import internal.helper.UsefulTrait
```

Re-exports are transparent -- the entity appears as if defined in the re-exporting module.

### 7.6 Prelude

Every module implicitly imports `std.prelude`. The user never writes this import.

**Prelude contents (v0.1):**

- **Primitive types:** `Bool`, `Int`, `Real`, `String`
- **Physical quantity dimension aliases:** All 35 named dimensions (including `Dimensionless`)
- **Unit literals:** All SI units with prefixes, core imperial units, `pi`
- **Core math:** `abs`, `min`, `max`, `clamp`, `sqrt`, `lerp`, `remap`, `pow`, `log`, `log10`, `exp`, `sign`, `floor`, `ceil`, `round`, `mod`
- **Trigonometry:** `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sinh`, `cosh`, `tanh`
- **Linear algebra:** `dot`, `cross`, `normalize`, `magnitude`
- **Geometry constructors:** `point2`, `point3`, `vec2`, `vec3`, `orient_axis_angle`, `orient_quaternion`, `orient_euler`, `orient_basis`, `orient_look_at`, `orient_identity`, `frame3`, `frame3_identity`, `transform3`, `transform3_identity`, `project`
- **Ports:** `Port`, `Directionality`
- **Determinacy predicates:** `determined()`, `constrained()`, `undetermined()`, `partially_determined()`, `present()`

**Suppression:** The pragma `#no_prelude` suppresses the implicit prelude import.

### 7.7 No Circular Dependencies

The module dependency graph must be a directed acyclic graph (DAG). If module A imports module B (directly or transitively), module B cannot import module A. If two definitions genuinely need mutual references, they belong in the same module.

---

## 8. Name Resolution and Scoping

### 8.1 Lexical Scoping

All name resolution is lexical. A name reference resolves to the lexically enclosing declaration. There is no dynamic scoping.

### 8.2 Order-Independence

All declarations within a body are mutually visible regardless of textual order. A constraint may reference a parameter declared below it. The language is declarative. Import statements are conventionally placed at the top but need not precede the declarations that use them. Two source-order rules apply to a free `fn`, and §4.3 **Declaration order** states both: its body and parameter defaults may not construct, or read a member of, a same-module `structure def` declared below the `fn` (`StructureDeclaredAfterFunction`), and a structure declared above the `fn` must pass any of the `fn`'s defaults that use a same-module structure (`FnDefaultNotYetAvailable`).

### 8.3 Downward Visibility

A parent scope accesses a child's declarations via dot notation: `motor.shaft_diameter`. Dot chains compose: `assembly.bracket.hole.diameter`.

**Visibility boundary:** Only **parameters** and **named sub-entities** (ports, sub-structures) are accessible from outside a scope. **`let` bindings** and **constraints** are private (unless marked `pub`).

**Auto-surfacing (v0.6 — recommended idiom).** Any `sub` that carries an `at`
pose clause — or any plain containment sub whose child declares a geometry body
— auto-surfaces at its composed world pose.  The parent need not re-express
descendant bodies: the surfacing walk composes transforms up the containment
tree and emits each child's mesh at its computed world position automatically.
Use `at` for placement and let auto-surfacing do the rest:

```reify
pub structure Bolt { let body = cylinder(5mm, 20mm) }
pub structure Gear { let body = cylinder(40mm, 15mm) }

pub structure Assembly {
    sub bolt : Bolt at transform3(orient_identity(), vec3(30mm, 0mm, 0mm))
    sub gear : Gear { teeth = 24 } at mount_frame
    // No manual lift needed — bolt and gear surface at their composed world poses.
}
```

**Cross-sub geometry composition (boolean idiom).** Geometry-typed members on
a non-collection sub — whether declared as `param body : Solid = box(...)` or
as `pub let body = box(...)` on the child — are accessible from the parent via
`self.<sub>.<member>` dot notation. A `let` that is not `pub` is private and
cannot be read from the parent (§7.4). The access lowers to a stable reference to
the child's realization handle, so transforms and boolean ops in the parent
compose directly over the child's body.  Use this idiom when a child body must
be cut into or unioned with a parent solid:

```reify
pub structure Inner {
    pub let body = box(10mm, 20mm, 30mm)
}
pub structure Outer {
    sub inner = Inner()
    let placed = translate(self.inner.body, 10mm, 0mm, 0mm)
}

pub structure A { pub let body = box(10mm, 10mm, 10mm) }
pub structure B { pub let body = cylinder(5mm, 10mm) }
pub structure C {
    sub a = A()
    sub b = B()
    let combined = union(self.a.body, self.b.body)
}
```

**Avoiding double-surfacing.** When a child body is used as a boolean operand
(cut/union into a parent solid), mark the sub `aux` so the child's geometry
does not appear both as a standalone surface and inside the composed result
(PRD §3 rule 3 / §11.5):

```reify
pub structure Housing {
    aux let blank = box(50mm, 30mm, 20mm)   // operand — not surfaced standalone
    aux let bore  = cylinder(8mm, 25mm)     // operand — not surfaced standalone
    let body = cut(self.blank, self.bore)   // only this surfaces
}
```

Implemented in task 3441 (cross-sub access); `at` placement and `aux` suppression in task 3903.

**v0.1 limitations — remaining scope gaps:**

1. **Collection-sub geometry is deferred.** Cross-sub geometry access on a
   collection sub (e.g. `bolts[0].body` or bare `self.bolts.body`) is not yet
   supported and continues to emit an actionable diagnostic. Per-element
   realization handles require per-instance realization, which is out of
   scope for v0.1.

### 8.4 Upward Visibility

A lexical scope has access to the bound names in the parent lexical scope, transitively. Children see parents implicitly; parents see children explicitly (via dot notation).

**Asymmetry rule:** A child's declarations do not enter the parent namespace.

### 8.5 Shadowing

Warn, not forbid. When a declaration in a child scope uses the same name as a declaration visible from a parent scope, the compiler emits a warning. The shadowing is permitted -- the child's declaration takes precedence within the child scope.

### 8.6 `self`

`self` is the instance of the enclosing definition. `self.x` equals a bare `x` for locally declared names. Required when the instance itself (rather than one of its members) is the referent. The equivalence extends to all locally-scoped names:

- A bare single-instance sub (`bolt`) resolves to `self.bolt`. Read as a value, it is that sub's structure value (§5.2), taken after its solves, and not a `StructureRef`.
- A bare collection sub (`bolts`) resolves to `self.bolts`, a `List<T>` of its present elements as values.
- `self.children`, `self.members` and `self.descendants` list the values of present members only, and are `undef` while a member's presence is undetermined.

In a sub's braces (§8.7), `self` is the parent, meaning the instance whose definition declares the sub. A bare name in the braces resolves, in this order, to:

1. a `let` written in the same braces;
2. a member the sub's definition declares, present or not;
3. a name of the declaring definition.

```
structure def Plate { param t : Length = 3mm }

structure def Asm {
    param t : Length = 10mm
    sub p : Plate {
        t = self.t / 2          // the parent's t: p.t is 5mm
        constraint t >= 4mm     // the plate's own t
    }
}
```

`t = t / 2` in the braces would read the plate's own `t`, which is a cycle, reported when the design is evaluated. A bare name that resolves to a non-`pub` `let` of the sub's definition is a compile error (§7.4), and it does not fall through to the declaring definition's member of that name.

`self` never refers to the module. The module is not an entity.

### 8.7 Specialization Scopes

When a sub-entity is instantiated within a parent body, its braces are a specialization scope:
- Sees the instance's own members first, then the parent scope (§8.6) and transitively all ancestor scopes
- Can set parameters and add constraints on the instance
- Does not modify the underlying definition

**Permitted in a specialization body:**

| Member kind | Meaning |
|-------------|---------|
| Parameter assignments | `thickness = 3mm`, optionally guarded: `t = 6mm where thick`. An argument written by the parent; under a false guard the parameter takes its default. `bore = auto` gives the parent an unknown (§2.9) |
| `constraint` | An applied constraint definition and a `forall` block of constraints included. A member of the sub's instance; it bears on that instance's own `auto`, as a constraint of its definition does |
| `let` without `auto` | A member of the sub's instance, read only by members in the same braces. A name that repeats a member of the sub's definition is a compile error |
| `connect` | Connect the instance's ports |
| `where` guards | A guard on the members inside the block |
| `minimize` / `maximize` | Recorded as objectives of the instance. What they do is the solve design's (§10.5–10.8) |

**Not permitted** (each is a compile error):
- `let x : T = auto`: write the `let` in the parent and pass it in.
- An `auto` as a constructor argument inside a member written in the braces.
- A purpose line: write it in the parent, with the sub as subject.
- `param`, `port`, `sub`, `sketch`, `fn`, `meta`, and a `match` with declarations.

A specialization configures an existing definition; it does not extend its schema. To add members, define a new structure that inherits via trait or composition.

```
structure def Assembly {
    param clearance : Length
    sub motor : ElectricMotor {
        shaft_diameter = 8mm
    }
    sub coupling : ShaftCoupling {
        bore = motor.shaft_diameter
        constraint bore - motor.shaft_diameter >= clearance
    }
}
```

In the call form, `sub p = Plate(t: t / 2)`, an argument is the caller's expression, as in every constructor call, so it reads the declaring definition's `t`. In the braces, `sub p : Plate { t = t / 2 }`, the bare name reads the plate's own `t` (§8.6).

When a list sub gains braces (task 5482), a constraint written there is a member of every element.

### 8.8 Trait Member Merging

When a structure implements a trait, the trait's declared members become part of the structure's body. They are accessed without qualification -- as if declared directly in the structure.

Conflict resolution:

| Case | Result |
|------|--------|
| Same name, same type | No conflict. Single declaration satisfies both. |
| Same name, different type | Error (exact type match required in v0.1). |
| Same name, same type, different constraints | Both constraints apply (conjunction). |

### 8.9 Recursive Structures

Recursive structure definitions are permitted. Recursion is a guarded sub whose guard is read per level (§6.3), with no phases. Each level's guard reads that level's own arguments, and an undefined guard leaves that level's presence undetermined.

```
structure def TreeBracket {
    param depth : Int

    sub left : TreeBracket where depth > 0 {
        depth = self.depth - 1
    }
    sub right : TreeBracket where depth > 0 {
        depth = self.depth - 1
    }
}
```

**Termination requirement:** A recursive structure definition must have a termination condition (`where` guard, `Option` type, or variant type base case). A recursive definition with no reachable termination condition is a static error.

**Recursive generic enums:** A recursive enum such as `enum Tree<T> { Leaf { value: T }, Node { left: Tree<T>, right: Tree<T> } }` (§3.9.2) needs no separate termination check. A `Value::Enum` is a finite value built bottom-up — leaves constructed first, then each `Node` built from already-constructed children — so no single construction expression can build an unbounded value. The non-recursive variant (`Leaf`) is exactly the "variant type base case" named in the termination requirement above. This is consistent with §4.3's note that the compiler does not attempt termination checking: infinite recursion in a value-building function is a runtime stack overflow, as today, not a compile error. Contrast recursive *structures* (this section), whose recursion is stopped by a `where`-guarded `sub` read per level (§6.3) — a recursive enum value has no analogous guarded member.

**`undef` is NOT a valid termination mechanism.** `undef` means "not yet decided," not "structurally absent."

**Resolution order:** Resolution does not cross recursive instance boundaries. Each instance resolves its own `auto` parameters independently. The evaluation graph resolves in dependency order (typically leaves first).

**Candidate evaluation errors for `auto` resolution (three-category taxonomy):**

1. **Candidate violates a constraint:** Normal solver operation. The candidate is pruned silently.
2. **All candidates exhausted / no feasible region:** Resolution failure. Propagates as indeterminate with a diagnostic explaining which constraints could not be jointly satisfied.
3. **Candidate triggers structural or type error:** Propagates as an error. This is a definition error, not a bad candidate -- it indicates a problem in the design itself rather than an infeasible parameter value.

### 8.10 Guarded Declaration Reference Safety

The rule that a reference to a guarded declaration must sit under a guard implying that declaration's guard was removed (ruling of 2026-11-26). Presence, and what a read of a member that may be absent gives, are defined in §6.3; one name under several guards is in §6.4.

### 8.11 Imports and Scoping

Imported names enter the module's top-level namespace. They do not participate in upward visibility -- imported names are not lexical parents. They are simply available as names in the module scope.

### 8.12 Reserved Builtin Type Names

The following names are reserved by the type resolver and take precedence over user declarations in type-annotation position:

- **Datum types:** `Direction`, `Axis`, `Plane`, `Frame`
- **Scalar primitives:** `Bool`, `Int`, `Real`, `String`, `Dimensionless`
- **Reserved-but-rejected scalar:** `Scalar` (bare, without `<Q>`) — reserved so the type resolver can emit `E_BARE_SCALAR`; it is **not** a usable type. Write `Scalar<Q>` for a parameterized dimensioned number, or a named dimension like `Length`.
- **Selector family (P0 D2).** Region-reference types, each typed by **manifold dimensionality** — not B-rep topology nouns (the B-rep `TopExp`/`TopAbs` mapping lives in the kernel layer): `VertexSelector` (0-manifold), `EdgeSelector` (1-manifold), `FaceSelector` (2-manifold), `BodySelector` (3-manifold). Bare `Selector` resolves to the kind-agnostic `AnySelector` (all-dimensionality region reference). See `docs/prds/naming-convergence/P0-region-reference-layer-model.md` §3 D2.
- **Geometry / solid types:** `Geometry`, `Solid`, `DatumRef`
- **Named physical dimensions:** `Length`, `Mass`, `Time`, `Force`, `Pressure`, `Energy`, `Power`, `Torque`, `Density`, `Area`, `Volume`, `Angle`, `Temperature`, `Velocity`, `Acceleration`, and all other named physical-quantity singletons in the standard dimension table.

Declaring a user `enum`, `structure`, `occurrence`, or `trait` whose name matches one of these builtin names causes the user declaration to be silently shadowed in type-annotation position — the builtin type always wins when resolving a type annotation.

**Diagnostic:** The compiler emits a `W_RESERVED_TYPE_NAME` Warning at the user declaration's span to alert the author. The program still compiles; the builtin still resolves. Rename the user declaration to avoid the ambiguity.

```reify
// WARNING: `enum Direction` shadows the builtin Direction datum type.
// Rename to e.g. `enum Polarity` to eliminate the warning.
enum Direction { In, Out }   // W_RESERVED_TYPE_NAME
```

---

## 9. Determinacy Model

### 9.1 The Determinacy Spectrum

Every parameter sits on a determinacy spectrum:

1. **`undef`** -- Nothing said. Default state. Epistemic honesty: "we don't know yet."
2. **Constrained but not determined** -- Constraints narrow domain but no single value (`wall_thickness > 2mm`).
3. **`auto`** -- Delegated to the system. A decision, not an absence. "I want this to have a value; figure it out for me."
4. **Determined** -- Specific value or fully resolved expression (`wall_thickness = 3mm`).

<!-- sc-anchor: sc-f31e89 -->
### 9.2 `undef` Semantics

`undef` means "not yet decided." It is the default state of every unassigned parameter without a default value. `undef` is always valid syntactically and semantically -- a design with `undef` parameters is a legitimate, partially-specified design.

<!-- sc-anchor: sc-dc50ac -->
**Core propagation principle:** `undef` propagates strictly through computations, except where the result is provably independent of the unknown operand under the semantics of the operator. The rules below are exhaustive for v0.1.

<!-- sc-anchor: sc-da4bd2 -->
#### 9.2.1 Arithmetic Operators

`undef` propagates strictly through all arithmetic. No algebraic identities are exploited.

| Expression | Result | Rationale |
|------------|--------|-----------|
| `undef + 5mm` | `undef` | Result depends on unknown operand |
| `5mm - undef` | `undef` | Result depends on unknown operand |
| `0 * undef` | `undef` | Strict; `0 * x = 0` not exploited |
| `undef * undef` | `undef` | Even for the same parameter |
| `undef ^ 0` | `undef` | Strict; `x^0 = 1` not exploited |
| `-undef` | `undef` | Unary negation propagates |
| `undef % 5` | `undef` | Modulo propagates |

<!-- sc-anchor: sc-a88f22 -->
**Rationale for strict arithmetic:** Exploiting algebraic identities (like `0 * x = 0`) would require the compiler to reason about mathematical properties of operators, creating implementation complexity and surprising edge cases (e.g., `0 / 0`, overflow). Strict propagation is simpler, predictable, and sufficient -- expressions like `0 * param` with a literal zero are vanishingly rare in engineering designs.

<!-- sc-anchor: sc-f3d1cd -->
#### 9.2.2 Comparison Operators

Comparisons with any `undef` operand produce `undef` (of type `Bool`).

| Expression | Result |
|------------|--------|
| `undef < 5mm` | `undef` |
| `5mm == undef` | `undef` |
| `undef == undef` | `undef` |
| `2mm < undef < 10mm` | `undef` (desugars to `2mm < undef and undef < 10mm`) |

<!-- sc-anchor: sc-7879c0 -->
An `undef`-valued `Bool` in a constraint context makes the constraint **indeterminate** -- neither satisfied nor violated.

<!-- sc-anchor: sc-4b453f -->
#### 9.2.3 Logical Operators (Kleene Three-Valued Logic)

Logical operators follow **Kleene's strong three-valued logic**, where `undef` acts as "unknown." A logical operator absorbs `undef` only when the result is determined regardless of the unknown operand's value.

| `a` | `b` | `a and b` | `a or b` | `not a` | `a implies b` |
|---------|---------|-----------|----------|---------|---------------|
| `true`  | `true`  | `true`    | `true`   | `false` | `true`        |
| `true`  | `false` | `false`   | `true`   |         | `false`       |
| `true`  | `undef` | `undef`   | `true`   |         | `undef`       |
| `false` | `true`  | `false`   | `true`   | `true`  | `true`        |
| `false` | `false` | `false`   | `false`  |         | `true`        |
| `false` | `undef` | `false`   | `undef`  |         | `true`        |
| `undef` | `true`  | `undef`   | `true`   | `undef` | `true`        |
| `undef` | `false` | `false`   | `undef`  |         | `undef`       |
| `undef` | `undef` | `undef`   | `undef`  |         | `undef`       |

<!-- sc-anchor: sc-b99f58 -->
Logical operators are **commutative with respect to `undef`** -- operand order does not affect propagation. This is consistent with Reify's declarative semantics (not imperative short-circuit evaluation).

<!-- sc-anchor: sc-d40fab -->
**Rationale for Kleene but not algebraic identities in arithmetic:** Boolean absorption is cheap to verify (two rules per operator, finite truth table). Arithmetic identity exploitation opens unbounded complexity (must reason about `0 * infinity`, dimensional edge cases, etc.). The asymmetry is deliberate.

<!-- sc-anchor: sc-7d950c -->
#### 9.2.4 Conditional Expressions

```
if condition then expr_a else expr_b
```

| `condition` | Result |
|-------------|--------|
| `true`      | `expr_a` (evaluated; `expr_b` does not contribute) |
| `false`     | `expr_b` (evaluated; `expr_a` does not contribute) |
| `undef`     | `undef` (neither branch can be selected) |

<!-- sc-anchor: sc-29c0df -->
When the condition is determined, only the selected branch's determinacy matters. `if true then 5mm else undef` evaluates to `5mm`. The compiler does not attempt to prove branch equivalence when the condition is `undef` -- even `if undef then 5mm else 5mm` evaluates to `undef`.

<!-- sc-anchor: sc-aea083 -->
**Effects:** Only the selected branch is evaluated. The unselected branch raises no evaluation-time diagnostic and makes no kernel query, and a condition that is `undef` evaluates neither branch. This is language semantics, not an optimisation.

<!-- sc-anchor: sc-ce53a8 -->
Scheduling is not lazy. Every value either branch reads, a geometry cell included, is still realized and ordered before the conditional, whichever branch is selected. What the unselected branch skips is the evaluation of its own expression, not the computation of the values it reads.

<!-- sc-anchor: sc-8f38e3 -->
So a conditional can guard a branch that would fail when evaluated, with an evaluation error or an operation-contract failure, where the tested predicate fails. With `n = 0`, `if n > 0 then len / n else 0mm` is `0mm` and has no `undef` cause, where a bare `len / n` is `undef` with cause `OpContractFailed` (§9.2.9). With `slab` a box, whose `.plane` is ambiguous among its six faces, `if use_side then slab.plane else plane_yz(0mm)` raises no ambiguity error when `use_side` is `false`.

<!-- sc-anchor: sc-b12fec -->
The logical operators are not guards. For `and` and `or` the result does not depend on operand order (§9.2.3), and the language makes no promise about which operand of `and`, `or` or `implies` is evaluated. With `use_side` false, `use_side and slab.plane.normal.z == 1` and `slab.plane.normal.z == 1 and use_side` are both `false`, but either may still report the ambiguous `.plane`. Write a guard as a conditional: `if use_side then slab.plane.normal.z == 1 else false`.

<!-- sc-anchor: sc-2d7b07 -->
#### 9.2.5 `match` Expressions

| Discriminant state | Result |
|--------------------|--------|
| Determined (tag + all fields determined) | Result of the matching branch |
| `undef` (tag undetermined — no variant selectable) | `undef` (no branch can be selected) |
| Tag determined, payload field `undef` (e.g. `Circle { radius: undef }`) | Tagged arm IS selected; field binder receives `undef`; body propagates per §9.2.7 |

<!-- sc-anchor: sc-81a5d5 -->
**D2/INV-4 note:** A discriminant whose variant tag is determined always selects that arm, even when a payload field is `undef`. The `undef` payload is bound to the field binder and propagates through the arm body per the normal `undef`-propagation rules (§9.2.7). This is distinct from a wholly-`undef` discriminant (second row above, D3), where no arm can be selected. See `examples/m6_data_carrying_enum_undef.ri` for an observable example (`Circle { radius: undef }` selects the `Circle` arm; `area` evaluates to `undef`).

<!-- sc-anchor: sc-1c448a -->
**Effects:** Arms follow the rule of §9.2.4. Only the selected arm is evaluated: an arm that is not selected raises no evaluation-time diagnostic and makes no kernel query, and an `undef` discriminant evaluates no arm. Scheduling is not lazy here either: every value any arm reads is still realized and ordered before the `match`, whichever arm is selected.

<!-- sc-anchor: sc-e56c05 -->
#### 9.2.6 Collection Operations

<!-- sc-anchor: sc-ed61c2 -->
**Collection structure vs element values:** A collection's structure (count, keys) is independent of its element values. When the collection structure is determined but elements contain `undef`, structural operations produce determined results.

| Expression | Collection state | Result |
|------------|-----------------|--------|
| `list.count` | Structure determined (3 elements) | `3` (even if elements are `undef`) |
| `list.count` | List itself `undef` | `undef` |
| `list.sum` | Structure determined | `undef` if any element is `undef` |
| `list[i]` | Structure determined, valid index | Element value (may be `undef`) |
| `list[i]` | Structure determined, index out of range | `undef` (§3.4) |
| `list[i]` | List itself `undef` | `undef` |
| `map[key]` | Structure determined, key present | Value (may be `undef`) |
| `map[key]` | Structure determined, key absent | Evaluation failure (not `undef`) |
| `map[key]` | Map itself `undef` | `undef` |

<!-- sc-anchor: sc-7fb580 -->
**`forall` and `exists`:** Quantifiers follow Kleene semantics, consistent with their interpretation as iterated `and` / `or`:

| Quantifier | Predicate results across elements | Result |
|------------|----------------------------------|--------|
| `forall` | All `true` | `true` |
| `forall` | Any `false` | `false` |
| `forall` | No `false`, some `undef` | `undef` |
| `forall` | Empty collection | `true` (vacuous truth) |
| `exists` | Any `true` | `true` |
| `exists` | All `false` | `false` |
| `exists` | No `true`, some `undef` | `undef` |
| `exists` | Empty collection | `false` (vacuous falsity) |

<!-- sc-anchor: sc-17ef2f -->
When the collection itself is `undef`, quantifiers produce `undef`.

<!-- sc-anchor: sc-677679 -->
#### 9.2.7 Function Application

A user function is entered whatever its arguments. Its parameters are bound to the arguments, undefined ones included, and each operation inside propagates `undef` by the rules above. So `fn five(x : Length) -> Length { 5mm }` gives `5mm` for an undefined `x`, and `fn mk(t : Length) -> Plate { Plate(t: t) }` called with an undefined argument `u` makes the same plate as `Plate(t: u)` written inline. A built-in function called with an undefined argument is not run, and its result is `undef`. Functions are pure and cannot inspect the determinacy state of their arguments.

<!-- sc-anchor: sc-46bce6 -->
**Exception:** Determinacy predicates (`determined()`, `constrained()`, `undetermined()`, `partially_determined()`) operate on the determinacy state itself, not the value. `determined(undef_param)` returns `false`, not `undef`.

<!-- sc-anchor: sc-da611a -->
#### 9.2.8 `Option` Constructors

`some(undef)` is valid and distinct from both `none` and `undef`:

| Expression | Meaning |
|------------|---------|
| `some(5mm)` | Value present, determined |
| `some(undef)` | Value present, content not yet decided |
| `none` | Value absent |
| `undef` (of type `Option<T>`) | Existence itself not yet decided |

<!-- sc-anchor: sc-e0bc61 -->
`Option<Option<T>>` is a valid type. `some(none)`, `some(some(x))`, `none`, and `undef` are all distinguishable states. Pattern matching on `Option<Option<T>>`:

```
match outer {
    some(some(x)) => ...    // Inner value present
    some(none) => ...       // Outer present, inner absent
    none => ...             // Outer absent
}
```

<!-- sc-anchor: sc-b6ef4d -->
#### 9.2.9 Tracing

An undefined value carries no cause. A cell's or a constraint's result that is undefined or undetermined names, by ref, the undefined things it read. The reason for an undefined value is found by following those reads back to what was not there. The tracer below is that walk.

A read-only undef-cause tracer reconstructs the complete, deduplicated set of root causes for an `undef` cell: `Unbound` (a required param with no value), `AwaitingSolve` (an `auto` param not yet resolved by the constraint solver), `SolveFailed` (the solve was infeasible or made no progress), `OpContractFailed` (an operation returned `undef` although every input was determined -- a type or contract violation), `UserUndef` (an explicit `undef` literal), or `AwaitingRealization` (a feature datum read where no realization ran). The tracer walks forward dependencies through undef cells only, so a value made `undef` by propagation (§9.2.1) reports its upstream roots, not itself.

These causes classify as **expected** or **unexpected** (INV-SF-4, `docs/legibility/design-invariants.md`). `Unbound` and `UserUndef` are expected: the design is declaredly unfinished at that point. The rest are unexpected, because a mechanism failed to deliver a value: `SolveFailed`, `OpContractFailed`, and `AwaitingSolve` on a driver that resolves `auto` (§9.3, §10.2). What gates today: `reify check --strict` fails on every indeterminate constraint, whatever its cause. Plain `reify check` exits 0 for an indeterminate constraint and fails on errors, such as an infeasible solve or a strict `auto` missing a bound. Plain `check` does not yet fail on every unexpected cause: a constraint that reads a sub-instance member as `x.length` instead of `self.x.length` is reported INDETERMINATE (`operator undefined for these operand kinds: StructureInstance`), and `check` still exits 0.

<!-- sc-anchor: sc-6f3e1d -->
`AwaitingRealization` is the cause of a feature datum, such as `hub.axis` or `side.plane`, evaluated where no realization ran (§3.3.3). A selector consumed as geometry there does not record it; §3.3.3 states what each such coercion yields. It classifies as `AwaitingSolve` does: it is unexpected on a surface that realizes geometry, where the member is read from the built solid. `reify eval` renders it `awaiting realization`.

<!-- sc-anchor: sc-66993d -->
Three tooling surfaces expose the tracer: the CLI's `reify eval` (a `note: <cell> is undef (because: <causes>)` line per printed undef cell, widened to every undef cell with `--explain-undef`), the GUI parameter panel and hover (via the `reify-debug` MCP server), and the LSP hover. All three report the same underlying cause set for a given cell but apply surface-appropriate framing -- e.g. the CLI qualifies each cause by entity (`Tube.outer_diameter unbound`) where the GUI/LSP hover already has the entity in view (`outer_diameter unbound`). `reify check` and `reify build` do not run the tracer: they print each indeterminate constraint's direct reason, such as `undefined inputs: Plate.b`, where `reify eval` traces that cell to its root (`Plate.b is undef (because: Plate.a unbound)`).

<!-- sc-anchor: sc-1a4c93 -->
This is a tooling/implementation concern, not a language semantics concern: the tracer is purely additive and read-only, with no effect on `undef` value identity, content-hash, or the propagation rules above. See §9.4 for the complementary determinacy predicates, which answer *whether* a param is determined -- the tracer answers *why* it is not.

### 9.3 `auto` Resolution

- A decision, not an absence.
- **Strict `auto` (default):** Resolved value must be uniquely determined or uniquely optimal. If not, resolution failure with diagnostic.
- **Free `auto`:** Returns a feasible solution, warns about non-uniqueness.

**Which commands resolve `auto`:** every CLI subcommand that evaluates a model (`reify check` with or without `--strict`, `test`, `build`, `eval` / `run`, `report` and `explain`) and the GUI viewport; the other drivers are covered in §10.2. A driver that does not resolve shows the value as `undef` (`AwaitingSolve`, §9.2.9). A strict `auto` that its constraints bound on one side only is a compile-time error naming the missing bound (e.g. ``no constraint bounds `Flange.radius` above``): the solve could only return the edge of the solver's internal default domain.

**`auto` for type parameters:** Valid -- means "pick a type that satisfies the bounds." See §3.9 and `docs/auto-type-param-resolution.md` for the resolution algorithm (per-parameter BFS, cap of 10, lexicographic tiebreak by FQN).

**Interaction with `undef`:** If some parameters are `undef` (not `auto`), the optimizer's result for `auto` parameters is conditional on the `undef` parameters. When `undef` parameters later become determined, dependent `auto` resolutions are invalidated and re-resolved.

**Tiebreaking rule:** When multiple values are equally optimal, a deterministic tiebreaking rule applies (e.g., lexicographic ordering, closest to conventional default). The specific rule matters less than it being deterministic and documented.

### 9.4 Determinacy Predicates

Boolean predicate functions (compiler intrinsics, in prelude):

- `determined(param)` -- the parameter has a specific value
- `constrained(param)` -- true when some constraint that is present, written in the text of the definition of the instance that holds the parameter or of a definition below it, can read the parameter according to the source:
  - "Can read" means directly, through a `let`, or through an argument into a sub or a constructor call whose own constraints can read that parameter, a call reached through a function's body included.
  - A constraint the definition writes in the braces of its own sub counts. One written in the braces where this instance is declared does not, and neither does a purpose's.
  - It is `undef` when the guard on the only such constraint is undefined.
  - It does not depend on how the parameter got its value: `param x : Length = auto` with no constraint is not constrained, and `param y : Length = 5mm` with `constraint y > 3mm` is.
- `undetermined(param)` -- the parameter is `undef` with no constraints
- `partially_determined(param)` -- constrained and not determined
- `present(x)` -- `true` when `x` is present, `false` when it is absent (§6.3), and `undef` when its presence is undetermined. Its argument is an instance or a member (`present(self.c.fan)`), not a value. It tests presence alone, so a fan that is there with an undefined `flow` is present, where `determined(self.c.fan.flow)` is false. Like the determinacy predicates, it is an exception to §9.2.7's built-in rule.

These compose with `forall`, `exists`, `and`, `or`, participate in `where` guards.

### 9.5 Purposes

A purpose is a named determinacy predicate -- requirements specifying which parameters must be determined for a particular downstream use to be viable. A purpose is applied by the member line `purpose Name(args)` (§4.4) and only checks. A purpose body may contain constraints, applied constraint definitions, `let` bindings, and guarded (`where`) blocks, with no objective and no `auto`.

```
purpose fits_within(part : Structure, envelope : Structure) {
    let clearance = envelope.min_wall - part.max_extent
    constraint clearance > 0mm
    constraint forall p in part.geometric_params: determined(p)
    where exists p in part.material_params: constrained(p) {
        constraint forall p in part.material_params: determined(p)
    }
}
```

### 9.6 Computation Failures

For v0.1, computation failures are evaluation-graph-level events, NOT language-level values.

When a computation fails:
1. The node's result is marked `Failed` (variant of `Freshness` enum).
2. A realization event with `EventKind::error` is emitted.
3. Downstream nodes become `Pending` with a diagnostic chain.
4. The UI surfaces failures through existing diagnostics.

**Graph-vs-language orthogonality (D1).** Graph-level `Freshness::Failed` and language-level `Option` recovery are DISTINCT, ORTHOGONAL layers, not one mechanism. Graph-`Failed` is an evaluation-graph *lifecycle* state — a kernel panic, hard solver error, or cancellation — and is uncatchable from `.ri`: no expression can observe or recover from it, and it is surfaced only through diagnostics (the four-step list above). Language-level `Option` values (`some` / `none` / `undef`, §9.2.8) are, by contrast, things an author constructs and branches on: fallible *language* operations — a may-fail parse, or the §9.2.6 `map[key]`-absent case (recovered via `get_or`) — surface an `Option` or a recovered default instead of tripping a graph failure. A graph-`Failed` node is never implicitly reified as a language `none`, and a determined `none` never marks a node `Failed`; crossing the two layers is opt-in only and not provided by default. Genuine computation failures always stay graph-`Failed`.

**Layer A landed (v0.6): `Option` recovery via `unwrap_or` / `or_else` / `or_default` / `map_or` / `is_some` / `is_none` / `get_or` (`fallback` is an alias of `unwrap_or`) — see `examples/m6_fallback_recovery.ri` for a runnable end-to-end example. Layer B landed (v0.6): `Result<T, E>` error-handling as a generic data-carrying prelude enum (`Ok { value: T }` / `Err { error: E }`) with match-on-`Result` payload binding and the Result-specialized recovery combinators `unwrap_or` / `or_else` / `fallback` / `is_ok` / `is_err` / `map_err` / `ok_or` — see `examples/m6_result_recovery.ri` for a runnable end-to-end example. Both layers are orthogonal to graph-`Failed` (D1, above). `try`/`catch` and the postfix `?`-propagation operator (fork F-Question) remain deferred — see §18 item 4 and `docs/prds/v0_6/result-and-fallback.md`.**

**Freshness enum (4 variants):**

```
Freshness:
    | Final
    | Intermediate { generation: u64 }
    | Pending { last_substantive: ResultRef }
    | Failed { error: ErrorRef }
```

---

## 10. Constraint System

### 10.1 First-Class Constraints

Constraints are first-class entities: named, parameterized, composed, inherited, collected into libraries. They are predicates -- they assert truth.

The `@optimized` hook indicates a definition has a semantically equivalent optimized implementation. Language-level definition is in terms of language primitives; the optimized implementation may use a specialized solver.

```
@optimized("geo_kernel::coincidence_solver")
constraint def Coincident(a : Point3<Length>, b : Point3<Length>) {
    distance(a, b) == 0mm
}
```

### 10.2 The Checking -> Solving -> Proposing Spectrum

1. **Checking:** Given a fully determined design, verify all constraints hold.
2. **Solving:** Given a partially determined design with `auto` parameters, find values satisfying all constraints.
3. **Proposing:** Given a highly underdetermined design, provide useful feedback about what is constrainable, what is in conflict, and what would need to be determined to make progress.

These are three capabilities of one resolution, not three modes a tool chooses between: resolving a model solves its `auto` parameters (§9.3), checks every constraint against the result, and reports what is still undetermined, unbounded or in conflict.

A **driver** is a tool that evaluates a model: a CLI subcommand, the language server, or the GUI. Drivers are not the sub-solvers of §10.3, which the engine dispatches to inside a single resolution. Two drivers may differ only in iteration budget and in staleness (whether they may serve a previously computed result); no driver may skip the solve (`docs/prds/v0_6/solver-driver-parity.md`, invariant I5). Every CLI subcommand that evaluates a model already resolves, and so does the GUI viewport. Whether the language server and the GUI definition preview do yet is recorded in one place, the `solving` chunk of the language reference (`crates/reify-mcp/src/tools/chunks/solving.md`).

### 10.3 Constraint Domains

| Domain | Description |
|--------|-------------|
| Dimensional/parametric | Numeric relationships between typed, dimensioned scalar parameters |
| Geometric | Spatial relationships (coincidence, parallelism, tangency) |
| Logical/combinatorial | Discrete choices, boolean gating, type selection |
| Cross-domain | Span multiple domains simultaneously (e.g., DFM rules) |

The constraint engine is an orchestrator dispatching to specialized sub-solvers, not a monolithic solver.

### 10.4 Optimization

Optimization is unified with constraint solving. `minimize`/`maximize` are syntactic sugar:

```
structure def LightweightBracket : Rigid {
    param thickness : Length = auto
    param material : Material = auto
    constraint thickness >= 2mm
    minimize mass
}
```

**Multi-objective:** Weighted sum is the default. Lexicographic ordering is an explicit extension. Pareto exploration is a tooling concern, not a language-level construct.

**Discrete, continuous, and mixed problems:** All supported. `auto` may search continuous (wall thickness), discrete (bolt selection), or both. Solver orchestrator dispatches based on parameter types.

### 10.5 Scope-Level Objectives

Optimization objectives are scoped to the containing entity. Narrowest scope wins.

```
structure def System {
    minimize total_cost                      // System-level
    sub bracket : Bracket {
        minimize mass                        // Subsystem-level
    }
    sub housing : Housing {
        // No local objective -- inherits system-level
    }
}
```

### 10.6 Bottom-Up Resolution

Default resolution strategy:

1. Resolve `auto` parameters in leaf scopes using local objectives.
2. Treat resolved leaf scopes as fixed.
3. Resolve `auto` parameters in parent scopes using parent's objectives.
4. Continue upward to root.

Bottom-up is an approximation when scopes are coupled. Implementation should detect coupling and surface diagnostics.

### 10.7 Default Objectives

If no objective is specified, the default objective applies (provided by the standard library); a purpose never supplies one, since it only checks (§4.4). Expected default: robustness-oriented -- among feasible values, prefer those maximizing distance from constraint boundaries (centrality in the feasible region).

**Legibility:** Designer can always query what objective governs a given `auto` resolution.
**Override:** Any scope can override with a local `minimize`/`maximize`.

**Domain library smart defaults via `@solver_hint`:** Domain libraries can register smarter defaults for specific parameter types via the `@solver_hint` annotation (e.g., bolt length snaps to next standard size, sheet thickness snaps to available stock). Unlike `@optimized` (which provides a semantically equivalent fast path), `@solver_hint` changes solver behavior -- it provides domain-specific guidance about feasible values, preferred search strategies, or discrete candidate sets. See Section 12.1.

**Conflicting objectives:** Two objectives in the same scope that conflict without weighting = error. Designer must combine into weighted objective or establish lexicographic priority.

**See also:** a `Money`-dimensioned objective gets a dedicated robustness floor by default, plus the `cost_robustness_tradeoff` dial to override it -- see §10.8.

### 10.8 Cost Objectives and the Robustness Floor

**Cost-as-objective.** Cost introduces no new aggregation construct: it is an ordinary `Money`-dimensioned `minimize` objective over the scope's own continuous auto parameters (and constants / material-property literals), e.g.:

```
minimize price_per_kg * density * volume_expr(self.thickness)
```

`cost(<collection-expr>)` is the cost-aggregation builtin (M-WHOLE γ): it sums the `line_cost` of every `Costed`-conforming element of a collection expression -- typically `self.descendants` -- into a single `Scalar<Money>`. Non-`Costed` elements are filtered out before any `line_cost` lookup happens, so they are safely excluded rather than erroring on an absent `line_cost`. `cost(...)` reaches DEPTH-1 descendants only: direct `sub`s and top-level collection elements. A `Costed` cell nested a further level down is a different, v1-boundary case, not a silent exclusion: it still passes the conformance filter, but its `line_cost` does not resolve at that nested instance path, so the unresolved reference is `Undef` and poisons the whole aggregate to `Undef` rather than just omitting that one line -- keep `Costed` cells at depth-1 when using `cost(...)` in this slice. `cost(filter(self.descendants, Costed))` is an equivalent explicit passthrough. See `examples/cost_subtree_aggregate.ri`, covered end-to-end by `crates/reify-eval/tests/cost_subtree_aggregate_eval.rs`. Bound to a plain expression (e.g. via `let`), `cost(...)` is purely observational: it is intended to read already-resolved child cost (subject to the resolution boundary below) and does not by itself put a parent objective in joint control of child `auto` parameters -- that distinct, separately-gated capability is described under "Subtree / whole-model cost" below.

**Known limitation (#5835).** One boundary applies to that observational form regardless of coupling: when the aggregated child cell is itself resolved by the solver in a cross-sub scope (a child `auto` feeding `line_cost`), a parent-scope `let` reading that cost stays `Undef` post-solve today -- in BOTH the merged and the no-cluster frozen-cascade shapes -- so read the child's own cells instead. That is an engine gap, not a language rule. See the known-limitation pin `crates/reify-eval/tests/joint_drive_expansion_boundary.rs::parent_let_total_cost_is_declared_but_stays_unresolved_in_both_halves`, which asserts exactly that in both halves, and the "Reading the result" section of `examples/whole_model_joint_drive.ri`. A `let` over children whose `line_cost` folds from constants alone is unaffected -- `examples/cost_subtree_aggregate.ri` resolves its `subtree_cost` to 42.64 USD.

A scope that is itself `Costed` (the BOM cost-rollup trait -- see `docs/prds/v0_6/io-lifecycle-bom-cost.md`) may instead write `minimize self.line_cost` whenever `line_cost` is closed-form in the scope's own auto parameters. See `examples/continuous_cost_min.ri` for a runnable end-to-end example.

**Subtree / whole-model cost.** A parent's `minimize cost(self.descendants)`, written INLINED in the `minimize` -- never behind a `let` -- forms a merged solve cluster spanning parent and child, so the child's `auto` parameters are jointly resolved under the parent's cost objective rather than treated as frozen constants read bottom-up (M-WHOLE β/δ + the joint-drive seam). See `docs/prds/v0_6/whole-model-objective-coupling.md` (M-WHOLE) and `docs/prds/v0_6/whole-model-joint-drive-seam.md` for the coupling mechanism. Worked example: `examples/whole_model_joint_drive.ri`, asserted end-to-end by `crates/reify-eval/tests/joint_drive_expansion_boundary.rs::bt5_parent_objective_drives_child_auto_strictly_below_the_frozen_cascade` (the child auto resolves strictly below its frozen-cascade freeze; the merged whole-assembly cost strictly below the frozen baseline). This is a v1 slice with real boundaries, not an aspirational note: the aggregate must stay inlined in the `minimize` to couple -- an unexpanded `let subtree = cost(...)` followed by `minimize subtree` forms no cluster at all (the example file's header works this boundary case in detail); only depth-1 `Costed` descendants participate (as above); the coupled structure must be reachable by exactly one non-collection instance path for the parent-side surfacing to resolve; and a cluster wider than a fixed auto-dimension cap degrades to the ordinary bottom-up frozen-approximate solve plus a `W_COUPLING_APPROXIMATED` diagnostic instead of failing outright.

**The robustness floor.** When a scope's resolved objective is `Money`-dimensioned and the scope has at least one inequality constraint, the solver synthesizes a **robustness floor**: every inequality's signed slack must be at least a margin `m` (`slack_i >= m`), and cost is minimized subject to that floor. This holds the resolved value strictly off the binding constraint -- pure cost-minimization would otherwise park the value exactly on the boundary, a fragile, zero-margin design. Non-`Money` objectives are unchanged by this default: the dimension trigger confines the new behavior to cost objectives, so existing objectives (e.g. a mass/stiffness weighted sum) produce byte-for-byte the same problem as before.

Applying the floor is loud, not silent: it emits a `RobustnessFloorApplied` Info diagnostic naming `cost_robustness_tradeoff(cost_expr, lambda)` (below) as the override. When the floor cannot be satisfied -- no point in the feasible region has slack >= `m` -- the solver reports the distinct `E_ROBUSTNESS_FLOOR_INFEASIBLE` diagnostic ("infeasible under robustness floor ...; relax opposing constraints or widen the tolerance margin") instead of the ordinary "constraints could not be satisfied" diagnostic every other infeasible solve reports. The margin `m` is a configurable default today; deriving it from the per-purpose tolerance scope is a deferred enhancement. See `examples/continuous_cost_min.ri`: a wall-thickness parameter is held off its 2mm stress/clearance boundary, with exactly one `RobustnessFloorApplied` Info diagnostic.

**The `cost_robustness_tradeoff` override.** `minimize cost_robustness_tradeoff(<money-expr>, <lambda>)` is recognized by the compiler as a special objective form, where `lambda` must be a compile-time-known `Real` in `[0, 1]`. Its semantics are a normalized two-anchor blend: the solver solves the two anchor points (minimum cost, maximum robustness), normalizes each term to `[0, 1]` over its own anchor range, and minimizes `lambda * cost_hat + (1 - lambda) * (-robustness_hat)`. `lambda = 1` resolves to pure cost -- the argmin of the cost expression, which is the constraint boundary only when the cost is MONOTONE; `lambda = 0` resolves to the robustness-oriented centrality default (§10.7) -- the max-min-slack point, which is the *geometric* Chebyshev centre only when every constraint has unit gradient. Both qualifications are spelled out two paragraphs below. Intermediate values resolve to a normalized blend between the two. Normalization keeps `lambda` a true dimensionless dial and avoids the `USD + length` incoherence a naive weighted sum would have. When `cost_robustness_tradeoff` is present in a scope's objective, it replaces that scope's robustness-floor default above -- the user has taken explicit control.

Malformed calls report a diagnostic, never a panic: `E_COST_TRADEOFF_NON_MONEY` when the first argument is not `Money`-dimensioned, `E_COST_TRADEOFF_INVALID_LAMBDA` when `lambda` is outside `[0, 1]` or not compile-time-known, and `E_COST_TRADEOFF_ARITY` for the wrong number of arguments. See `examples/cost_robustness_tradeoff.ri`: one `Money` cost and one constraint set swept across `lambda = 1`, `lambda = 0.5`, and `lambda = 0`. Two features of that example are deliberate, and each pins one anchor to an independently-derived target. Its cost has a closed-form INTERIOR optimum (`5USD * (t/1mm + 25mm/t)`, minimised at `sqrt(1mm * 25mm) = 5mm`), so `lambda = 1` resolves there; and its constraints are ASYMMETRIC (`t > 1mm`, `t < 25mm`, `t * 2 < 30mm`), so the centrality default's argmax `31/3 mm` is a different point from the solver's constraint-derived starting midpoint -- and `lambda = 0` resolves there, matched by an objectiveless `CentralityReference` structure in the same file. `lambda = 0.5` lands strictly between, and all three are separated from the seed.

Two qualifications on those anchor names. **(1) Naming.** The `lambda = 0` target is the max-min-SLACK point, not the *geometric* Chebyshev centre of the feasible region (the largest ball inscribed in `(1mm, 15mm)` is centred at `8mm`): `collect_slack_terms` folds each inequality's signed slack un-normalised by that constraint's gradient, so a scaled constraint such as `t * 2 < 30mm` weighs double its geometric distance. The two coincide when every constraint has unit gradient -- the usual case, and the reason "Chebyshev centre" is the customary shorthand for the §10.7 default -- but `lambda = 0` is defined to reduce to the ENGINE's centrality objective, so the max-min-slack point is contract-correct whenever they differ. **(2) Layer.** BOTH `lambda = 1` forms are observable at today's eval layer -- the general one (the argmin of the cost) and the zero-margin *boundary* special case. `.ri`-compiled `auto` params still get `bounds: None`, so `effective_bounds` supplies only the wide `Length` default `[1um, 10m]`; the tradeoff form therefore derives its clamp box from the constraints themselves, strict bounds included, because the boundary is precisely this form's contracted `lambda = 1` answer. A floor-free monotone `lambda = 1` consequently reaches that boundary instead of drifting infeasible into the solver's seed-reporting safety net (task #6465). Measured at the eval layer, monotone `5USD * (t / 1mm)` under `1mm < t < 4mm`: `lambda = 1` resolves the nearest representable value above `1mm` regardless of seed, so the strict `t > 1mm` holds and `reify check` passes; `lambda = 0` resolves the `2.5mm` centre. The example nonetheless uses an interior optimum, for an independent reason: an interior `lambda = 1` target is a *different point* from the `lambda = 0` centrality argmax, which is what makes the sweep's two anchors distinguishable. Both forms are also verified at the solver layer (`crates/reify-constraints/tests/cost_robustness_tradeoff_blend.rs`).

The derivations behind both qualifications -- and the measured values -- are OWNED by that example file's header, not restated here or in the PRD (`docs/prds/v0_6/continuous-cost-minimisation.md` §2.4 carries the PRD-side citation).

**Deferred capabilities -- where the rest lives.** This section covers only single-aspect, closed-form, in-scope cost objectives. Three extensions are named successors to the owning PRD, `docs/prds/v0_6/continuous-cost-minimisation.md`, and remain deferred. (A fourth, subtree/whole-model cost, was originally scoped here too; it has since landed -- see "Subtree / whole-model cost" above.)

- **Discrete / mixed cost.** Supplier, stock-size, or count selection needs an enumeration/decomposition harness and a ranked-result carrier, `docs/prds/v0_6/ranked-solve-result.md` (F-result). The discrete cost-selection PRD itself, `docs/prds/v0_6/discrete-cost-minimisation.md` (PRD 2), is queued and not yet authored.
- **Geometry-dependent (material / waste) cost.** Cost that depends on realized kernel geometry (volume times density, offcut/nesting) can't be evaluated in the solver's inner loop, which sees only the parameter value map, never kernel output. Tracked at `docs/prds/v0_6/material-waste-cost-minimisation.md` (M-WASTE).
- **Multi-aspect objective coherence.** This section stays single-aspect (`Money`-only); combining cost with mass, count, etc. in one objective is a dimensional-coherence hazard tracked at `docs/prds/v0_6/multi-aspect-objective-units-coherence.md` (M-UNITS).

---

## 11. Standard Library Overview

### 11.1 Module Tree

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
```

### 11.2 Prelude Contents

See Section 7.6 for full listing.

### 11.3 Module Summaries

The complete API reference for all `std.*` modules is in the [Standard Library Reference](reify-stdlib-reference.md). Brief summaries:

| Module | Purpose |
|--------|---------|
| `std.math` | Numeric functions (`abs`, `sqrt`, `clamp`), trigonometry (`sin`, `cos` -- take `Angle`), linear algebra (`dot`, `cross`, `normalize`), complex numbers |
| `std.units` | 34 named dimension aliases, SI units with prefixes, imperial units, physical constants (`pi`, `g`, `c`, `boltzmann`) |
| `std.geometry` | Primitive constructors (box, cylinder, sphere), boolean operations, sweeps, transforms, patterns, spatial queries, topology selectors, geometric traits (`Geometry`, `Transformable`, `Bounded`, `Watertight`) |
| `std.structural` | Physical structure traits (`Physical`, `Rigid`, `Flexible`, `ElasticallyDeformable`) |
| `std.ports` | Port trait hierarchy: mechanical (`Bore`, `Shaft`, `RotaryPort`), electrical (`PowerPort`, `SignalPort`), thermal, fluid. Directionality and compatibility rules |
| `std.materials` | Material trait hierarchy: mechanical (`Elastic`, `Strong`, `Ductile`), thermal, electrical, optical, chemical properties |
| `std.tolerancing` | Dimensional tolerances, geometric tolerances (GD&T: flatness, position, runout, etc.), surface finish |
| `std.process` | Manufacturing process traits (`Subtracting`, `Adding`, `Forming`, `Joining`), DFM rule framework |
| `std.io` | Boundary abstractions (`Source`, `Sink`, `Input`, `Buy`, `Output`, `Discard`), format occurrences (STEP, STL, 3MF) |
| `std.analysis` | Analysis trait, stress post-processing (`von_mises`, `safety_factor`) |
| `std.fields` | Field interpolation, spatial operations (`compose`, `sample`, `restrict`), differential operators (`gradient`, `divergence`, `curl`, `laplacian`) |
| `std.determinacy` | Determinacy predicates (in prelude), utility constraints (`AllParamsDetermined`), example purposes (`design_review`, `simulation_ready`) |

**Language-semantic notes** (details that affect type system or compilation, retained here):

- **Dimensional `sqrt`:** `sqrt` is a compiler intrinsic that halves even exponents. `pow` with non-integer exponents is restricted to dimensionless in v0.1. `pow` with integer literal exponents on dimensioned quantities works through repeated multiplication.
- **Trig functions take `Angle`** (not `Real`), enforcing the 8th-dimension distinction.
- **Port compatibility rules:** `In` <-> `Out` (valid), `Bidi` <-> anything (valid), `In` <-> `In` (type error), `Out` <-> `Out` (type error).
- **Patterns return `List`** for per-instance constraints; compose with `union_all` for merged solid.
- **`scale` is non-rigid** -- does not compose with `Transform<3>`.

---

## 12. Annotations and Pragmas

### 12.1 Annotations

Annotations use `@name` or `@name(arguments)`. They provide hints to the toolchain. An annotation on its own line attaches to the following member or declaration, whatever the preceding member ends with.

**`@optimized`** -- registers that a language-level definition has a semantically equivalent optimized implementation in the runtime. The optimized implementation must produce identical results; it is a pure performance optimization:

```
@optimized("geo_kernel::coincidence_solver")
constraint def Coincident(a : Point3<Length>, b : Point3<Length>) {
    distance(a, b) == 0mm
}
```

**`@solver_hint`** -- provides domain-specific guidance to the constraint solver. Unlike `@optimized`, this *may change solver behavior* -- it narrows search spaces, provides discrete candidate sets, or suggests preferred strategies:

```
@solver_hint("discrete_set", standard_bolt_lengths)
param length : Length = auto

@solver_hint("prefer_stock", sheet_stock_thicknesses)
param thickness : Length = auto
```

The language-level definition remains the specification of correctness; the solver hint influences *how* the solver searches, not *what* constitutes a valid solution. Solver hints are advisory -- the solver may ignore them if they conflict with constraints.

**`@deprecated`** -- marks a definition as deprecated with a message:

```
@deprecated("Use RevisedBracket instead")
structure def OldBracket { ... }
```

**`@test`** -- marks a constraint definition or structure definition as a test case. Tests are the mechanism for regression testing of engineering designs: verifying that safety factors hold, tolerances are met, and design intent is preserved across changes.

**Test declarations:**

```
@test
constraint def TestBoltStrength {
    sub bolt : M8Bolt { grade = 10.9, length = 25mm }
    bolt.proof_load >= 40kN
    bolt.yield_strength >= 900MPa
}

@test
constraint def TestBracketSafetyFactor {
    sub bracket : Bracket { thickness = 3mm, width = 50mm, material = Steel_1045 }
    safety_factor(bracket.stress_field, bracket.material.yield_strength).min >= 2.0
}

@test
structure def TestAssemblyFit {
    sub housing : Housing { bore_diameter = 25mm }
    sub shaft : Shaft { diameter = 24.98mm }
    connect housing.bore -> shaft.journal : ClearanceFit
    constraint housing.bore.diameter > shaft.diameter
    constraint housing.bore.diameter - shaft.diameter < 0.1mm
}
```

**Test semantics:**
- A test is a self-contained scope. Sub-structures instantiated in a test are local fixtures -- they do not affect the containing module's design.
- Bare constraint expressions in a `@test constraint def` body are assertions. All must hold for the test to pass.
- A `@test structure def` passes if all its constraints are satisfied and no computation failures occur.
- Tests are never part of the evaluation graph during normal design use. They are evaluated on demand by the test runner.

**Test discovery and execution:**
- The test runner discovers all `@test`-annotated declarations in the specified modules.
- Tests are independent and may run in parallel.
- A test passes if all constraints are `satisfied`. A test fails if any constraint is `violated`. A test is `indeterminate` if any required parameter is `undef` (missing fixture data).
- Test output reports pass/fail with constraint diagnostics for failures.

**What can be asserted in tests:**
- Parameter values and relationships (`bolt.length == 25mm`)
- Constraint satisfaction (`safety_factor(...) >= 2.0`)
- Determinacy state (`determined(bracket.thickness)`)
- Geometric properties (`volume(part.geometry) < 100cm^3`)
- Connection compatibility (via test structures with `connect` statements)

### 12.2 Pragmas

Pragmas use `#name(arguments)` and are scoped to the enclosing block. They are toolchain directives, not part of the semantic model. Pragmas never change the meaning of a program -- only its implementation characteristics.

**`#precision`** -- hint to toolchain about numeric precision:

```
#precision(float64)
```

**`#solver`** -- solver preference for constraints in scope:

```
#solver(nlopt, algorithm = LD_SLSQP)
```

**`#no_prelude`** -- suppress the implicit prelude import:

```
#no_prelude
```

**`#kernel`** -- override implicit kernel dispatch:

```
#kernel(occt)
```

**`#version`** -- declare the target language version (see Section 14.2):

```
#version(0.1)
```

---

## 13. Documentation Generation

Reify source files produce structured documentation from two mechanisms: **doc comments** (`///`) and **`meta` blocks**.

### 13.1 Doc Comments

Doc comments (`///`) are attached to the immediately following declaration. They produce API documentation -- hover text, reference pages, inline help.

```
/// A standard hex-head bolt per ISO 4014.
///
/// The bolt length includes the head. Thread length is computed
/// from the nominal length per ISO 888 Table 3.
pub structure def HexBolt : Fastener {
    /// Nominal bolt diameter (shank diameter).
    param diameter : Length
    /// Total bolt length including head.
    param length : Length
}
```

Doc comments support a minimal markup:
- Blank `///` lines separate paragraphs.
- Inline code uses backticks: `` `parameter_name` ``.
- No other formatting in v0.1.

### 13.2 `meta` Blocks in Documentation

`meta` block entries (Section 4.8) are included in generated documentation as structured metadata -- part numbers, revision codes, compliance references. They are displayed separately from the prose description.

### 13.3 Generated Output

The documentation tool generates structured output (format implementation-defined) containing:
- Declaration name, kind, type parameters, trait list
- Doc comment prose
- Parameter table (name, type, default, doc comment)
- Port table (name, type, direction, doc comment)
- Constraint summaries
- `meta` block entries
- Module hierarchy and cross-references

Documentation generation is a toolchain feature, not a language semantic. The language defines the source annotations; the toolchain defines the output format.

---

## 14. Language Versioning and Stability

### 14.1 Version Scheme

Reify uses semantic versioning for the language specification: `MAJOR.MINOR.PATCH`.

- **MAJOR** (0 -> 1): Language stabilization. Breaking changes are expected during the 0.x series.
- **MINOR** (0.1 -> 0.2): New features, possible breaking changes to unstable features.
- **PATCH** (0.1.0 -> 0.1.1): Bug fixes, clarifications, non-breaking additions.

### 14.2 Source File Versioning

Every `.ri` file may declare the language version it targets:

```
#version(0.1)
module my_project.bracket
```

If omitted, the file is assumed to target the toolchain's current version. The `#version` pragma is advisory in v0.1 -- full version-gated parsing is deferred.

### 14.3 Stability Guarantees (v0.1)

v0.1 is a **draft specification**. No backwards compatibility guarantees are made between v0.1 and any future version. Users should expect breaking changes.

The following are expected to be stable across the 0.x series:
- Core syntax shape (curly-brace declarations, `param`/`port`/`sub`/`let`/`constraint` member kinds)
- Dimensional analysis model (10 base dimensions, quantity literals with units)
- Determinacy spectrum (`undef`/constrained/`auto`/determined)
- Module system structure (one file = one module, `pub`/private visibility)

The following may change:
- Standard library API surface (trait hierarchies, function signatures)
- Keyword set (additions likely, removals possible)
- Grammar details (operator precedence, syntactic sugar)
- Annotation and pragma set

### 14.4 Standard Library Versioning

The standard library evolves independently of the language specification. Its API surface is documented in the [Standard Library Reference](reify-stdlib-reference.md).

Policy for `std.prelude`: Additions are acceptable; removals and semantic changes are breaking. All other `std.*` modules may evolve freely during the 0.x series.

### 14.5 Migration

When a breaking change is introduced, the toolchain should provide:
1. A diagnostic identifying the affected construct and the migration path.
2. Where feasible, an automated migration tool (`reify migrate --from 0.1 --to 0.2`).

Detailed migration guides are published with each minor version release.

---

## 15. Grammar Summary

Complete EBNF grammar incorporating all updates from all documents and design review resolutions.

```ebnf
(* === Top-level === *)
file            ::= module_decl? import* declaration*

module_decl     ::= 'module' module_path

import          ::= 'pub'? 'import' import_path ('as' IDENT)?
import_path     ::= module_path ('.' '{' IDENT (',' IDENT)* '}')?
                   | module_path '.' TYPE_IDENT

module_path     ::= IDENT ('.' IDENT)*

(* === Declarations === *)
declaration     ::= visibility? (entity_decl | trait_decl | fn_decl | purpose_decl
                                | enum_decl | unit_decl | let_decl | type_alias_decl)
                   | connect_stmt | chain_stmt | meta_block

visibility      ::= 'pub'

(* --- Entity declarations --- *)
entity_decl     ::= entity_kind 'def' TYPE_IDENT type_params? trait_list?
                     where_clause? '{' member* '}'

entity_kind     ::= 'structure' | 'occurrence' | 'constraint' | 'field'

(* --- Trait declarations --- *)
trait_decl      ::= 'pub'? 'trait' TYPE_IDENT type_params?
                     (':' trait_ref ('+' trait_ref)*)? where_clause?
                     '{' trait_member* '}'

trait_member    ::= param_decl | sub_decl | let_decl | constraint_line
                   | assoc_type_decl | purpose_application
                   (* port_decl: deferred -- see section 4.2 and
                      prds/v0_6/generic-assemblies-interface-traits.md *)

assoc_type_decl ::= 'type' TYPE_IDENT (':' trait_bound)?         (* associated type *)

(* --- Function declarations --- *)
fn_decl         ::= 'pub'? 'fn' IDENT type_params? '(' fn_params? ')' '->' type_expr
                     fn_body

fn_params       ::= fn_param (',' fn_param)*
fn_param        ::= IDENT ':' type_expr ('=' expr)?

fn_body         ::= '{' fn_let_decl* expr '}' | '=' expr
fn_let_decl     ::= 'let' IDENT (':' type_expr)? '=' expr ';'

(* --- Type alias declarations --- *)
type_alias_decl ::= 'pub'? 'type' TYPE_IDENT type_params? '=' type_expr

(* --- Purpose declarations --- *)
purpose_decl    ::= 'pub'? 'purpose' IDENT type_params?
                     '(' purpose_params? ')' '{' purpose_member* '}'

purpose_params  ::= purpose_param (',' purpose_param)*
purpose_param   ::= IDENT ':' type_expr

purpose_member  ::= constraint_line | sub_decl | let_decl
                  | guarded_block | purpose_application

(* A purpose takes no objective, guarded or not (§4.4): minimize_decl and
   maximize_decl are members of definitions, not of purposes, and they carry no
   where_guard? suffix (§6.3). *)
guarded_purpose_member
                ::= constraint_line | sub_decl | let_decl | guarded_block
                  | purpose_application

guarded_block   ::= 'where' expr '{' guarded_purpose_member* '}'
                    ('else' '{' guarded_purpose_member* '}')?

minimize_decl   ::= 'minimize' expr                      (* no where_guard? -- §6.3 *)
maximize_decl   ::= 'maximize' expr                      (* no where_guard? -- §6.3 *)

(* --- Enum declarations --- *)
enum_decl       ::= 'pub'? 'enum' TYPE_IDENT type_params? '{' enum_variant (',' enum_variant)* '}'
enum_variant    ::= TYPE_IDENT ('{' variant_field (',' variant_field)* ','? '}')?
variant_field   ::= IDENT ':' type_expr

(* --- Unit declarations --- *)
unit_decl       ::= 'unit' IDENT ':' type_expr ('=' expr)? ('offset' expr)? ('scale' expr)?

(* === Type expressions === *)
type_params     ::= '<' type_param (',' type_param)* '>'
type_param      ::= TYPE_IDENT (':' trait_bound)? ('=' type_expr)?
                   (* A kind bound (§3.9) is an ordinary bound, written `N: Nat`
                      or `Q: Dimension`; there is no separate kind production. The
                      compiler gives `Dimension` its kind meaning on function type
                      parameters (§3.9.1). *)

trait_bound     ::= trait_ref ('+' trait_ref)*
trait_list      ::= ':' trait_ref ('+' trait_ref)*
trait_ref       ::= type_expr

type_expr       ::= TYPE_IDENT type_args?
                   | type_expr '*' type_expr
                   | type_expr '/' type_expr
                   | type_expr '^' expr
                   | '(' type_expr (',' type_expr)+ ')'
                   | type_expr '->' type_expr
                   | module_path '.' TYPE_IDENT type_args?

type_args       ::= '<' type_arg (',' type_arg)* '>'
type_arg        ::= type_expr | expr

where_clause    ::= 'where' expr (',' expr)*            (* boolean expressions *)

(* === Members === *)
member          ::= param_decl | port_decl | sub_decl | let_decl | type_alias_decl
                   | constraint_line | connect_stmt | chain_stmt
                   | entity_decl | field_body | fn_decl
                   | where_block | match_block | meta_block
                   | minimize_decl | maximize_decl | purpose_application

(* Objectives take no guard, in either form (§6.3): excluded from guarded bodies.
   sub_decl/forall statements ARE admitted here -- the compiler's "not yet
   supported" on those is deferred implementation, not a design exclusion. *)
guarded_member  ::= param_decl | port_decl | sub_decl | let_decl | type_alias_decl
                   | constraint_line | connect_stmt | chain_stmt
                   | entity_decl | field_body | fn_decl
                   | where_block | match_block | meta_block | purpose_application

where_guard     ::= 'where' expr                         (* per-declaration guard *)

param_decl      ::= 'param' IDENT ':' type_expr ('=' expr)? where_guard?
port_decl       ::= 'port' IDENT ':' dir? type_expr ('{' member* '}')? where_guard?
sub_decl        ::= 'aux'? 'sub' IDENT ':' type_expr where_guard? ('{' member* '}')? ('at' expr)?
                  | 'aux'? 'sub' IDENT '=' sub_constructor where_guard? ('at' expr)?   (* constructor form, §4.9 *)
                  | 'aux'? 'sub' IDENT '=' sub_derivation derived_body ('at' expr)?   (* v0.6 derived sub *)

(* The constructor form takes named arguments only (`T(field: v)`, §4.9):
   positional arguments are a parse error here, unlike the general call
   'args' below. *)
sub_constructor ::= (module_path '.')? TYPE_IDENT type_args? '(' named_args? ')'
named_args      ::= named_arg (',' named_arg)* ','?
named_arg       ::= IDENT ':' expr

(* The derived alternative's 'at' tail is deliberate: an explicit 'at' on a
   derived sub PARSES, and is rejected at COMPILE time as
   E_DERIVED_SUB_EXPLICIT_AT (§4.7) -- the same division of labour 'at' on a
   collection-form sub already uses.  Dropping it from this production would
   invite a "fix" to the grammar that pre-empts the diagnostic. *)

sub_derivation  ::= 'mirror' 'of' IDENT 'across' expr
                  | 'image'  'of' IDENT 'under'  expr
derived_body    ::= '{' (derived_override | disposition | let_decl | constraint_line)* '}'
derived_override ::= IDENT '=' ('default' | expr) where_guard?
disposition     ::= 'keep' disposition_path ('using' expr)?   (* 'using' RESERVED, no v0.6 meaning *)
                  | 'exclude' disposition_path
disposition_path ::= IDENT ('.' IDENT)*
let_decl        ::= 'pub'? 'aux'? 'let' IDENT (':' type_expr)? '=' expr where_guard?
constraint_line ::= 'constraint' (constraint_ref | expr) where_guard?
(* §4.4: a compile error in a purpose's body, a trait or a sub's braces. It
   parses there (purpose_member, guarded_purpose_member, trait_member) so the
   compiler can reject it with a message. *)
purpose_application ::= 'purpose' IDENT '(' args? ')' where_guard?

constraint_ref  ::= TYPE_IDENT type_args? '(' args? ')'

dir             ::= 'in' | 'out'

field_body      ::= 'source' '=' field_source '{' field_content '}'
field_source    ::= 'analytical' | 'sampled' | 'composed' | 'imported'
field_content   ::= (param_assign | lambda)*

(* === Statements === *)
connect_stmt    ::= 'connect' port_ref connect_op port_ref
                     (':' type_expr)? connect_block?
connect_op      ::= '->' | '<->'
connect_block   ::= '{' (param_assign | port_mapping)* '}'
param_assign    ::= IDENT '=' expr
port_mapping    ::= IDENT '->' IDENT

chain_stmt      ::= 'chain' chain_elem ('->' chain_elem)+
chain_elem      ::= IDENT chain_index? ('.' IDENT)* ('@' IDENT ('(' args ')')? )?
chain_index     ::= '[' (INT_LIT | STRING_LIT) ']'

(* A chain element is a port_ref whose head may carry one indexer. Naming the
   port on an element (a.p, vents[0].inlet) is how §6.2 inference is
   disambiguated, so the dotted form is load-bearing rather than merely
   tolerated; the indexer (vents[0], vents["intake"]) is how an element of a
   collection or keyed sub is named as the one occurrence §6.2 requires. *)

port_ref        ::= path ('@' IDENT ('(' args ')')? )?

where_block     ::= 'where' expr '{' guarded_member* '}' ('else' '{' guarded_member* '}')?

match_block     ::= 'match' expr '{' match_arm* '}'
match_arm       ::= pattern '=>' (member+ | expr)
pattern         ::= variant_binding_pattern
                   | TYPE_IDENT ('|' TYPE_IDENT)*
                   | 'some' '(' IDENT ')'
                   | 'none'
                   | '_'
variant_binding_pattern ::= TYPE_IDENT '{' field_binding (',' field_binding)* ','? '}'
field_binding   ::= IDENT ':' IDENT

meta_block      ::= 'meta' '{' meta_entry* '}'
meta_entry      ::= IDENT '=' STRING_LIT

(* === Expressions === *)
expr            ::= literal
                   | IDENT
                   | path
                   | expr binop expr
                   | unop expr
                   | expr '(' args? ')'
                   | expr '[' expr ']'
                   | expr '.' IDENT
                   | expr '.' '(' trait_ref '::' IDENT ')'
                   | TYPE_IDENT '::' IDENT
                   | variant_construction
                   | lambda
                   | conditional
                   | quantifier
                   | match_expr
                   | 'undef'
                   | 'auto' ('(' 'free' ')')?
                   | 'some' '(' expr ')'
                   | 'none'
                   | 'self'
                   | '(' expr ')'

(* Named-field variant construction (≥1 field; no empty-brace form) *)
variant_construction      ::= TYPE_IDENT '{' variant_field_init (',' variant_field_init)* ','? '}'
variant_field_init        ::= IDENT ':' expr

quantifier      ::= ('forall' | 'exists') IDENT 'in' expr ':' (expr | connect_stmt | constraint_line)

lambda          ::= '|' lambda_params? '|' expr
lambda_params   ::= lambda_param (',' lambda_param)*
lambda_param    ::= IDENT (':' type_expr)?

conditional     ::= 'if' expr 'then' expr 'else' expr

match_expr      ::= 'match' expr '{' match_expr_arm* '}'
match_expr_arm  ::= pattern '=>' expr

path            ::= IDENT ('.' IDENT)*

args            ::= arg (',' arg)*
arg             ::= (IDENT '=')? expr

binop           ::= '+' | '-' | '*' | '/' | '%' | '^'
                   | '==' | '!=' | '<' | '>' | '<=' | '>='
                   | 'and' | 'or' | 'implies'
                   | '..' | '..<'

unop            ::= '-' | 'not'

(* === Literals === *)
literal         ::= INT_LIT
                   | REAL_LIT
                   | BOOL_LIT
                   | STRING_LIT
                   | quantity
                   | range_lit
                   | list_lit
                   | set_lit
                   | map_lit

quantity        ::= (INT_LIT | REAL_LIT) unit_expr
unit_expr       ::= IDENT (('*' | '/') IDENT)* ('^' INT_LIT)?
                   | '(' unit_expr ')' ('^' INT_LIT)?

range_lit       ::= expr '..' expr
                   | expr '..<' expr
                   | ('<' | '<=' | '>' | '>=') expr

list_lit        ::= '[' (expr (',' expr)*)? ']'
set_lit         ::= 'set' '{' (expr (',' expr)*)? '}'
map_lit         ::= 'map' '{' (map_entry (',' map_entry)*)? '}'
map_entry       ::= expr '=>' expr

BOOL_LIT        ::= 'true' | 'false'
```

### 15.1 Newline and Continuation Rules

Reify is newline-significant: newlines terminate declarations and statements within `{ }` blocks.

**Continuation inside `()` and `[]`:** Newlines are whitespace. Free continuation.

**Inside `{}`:** Newlines separate declarations and statements.

**Trailing continuation:** A line ending with any of the following continues to the next line:
- Binary operators: `+`, `-`, `*`, `/`, `%`, `==`, `!=`, `>=`, `<=`, `>`, `<`, `and`, `or`, `implies`
- Connection operators: `->`, `<->`
- Comma: `,`
- Opening delimiters: `(`, `[`, `{`

**Leading continuation:** A line beginning with any of the following continues the previous line:
- Logical operators: `and`, `or`, `implies`

Other leading operators do NOT continue the previous line. Use parentheses or trailing-operator style.

**No backslash continuation.** The combination of free continuation inside `()`/`[]` and trailing-operator continuation covers all practical cases.

---

## 16. Appendix: Operator Precedence Table

From highest to lowest precedence:

| Precedence | Operator(s) | Associativity | Description |
|------------|-------------|---------------|-------------|
| 1 (highest) | `.` | Left | Member access |
| 2 | `::` | Left | Qualified trait access |
| 3 | `@` | Left | Ad-hoc port selector |
| 4 | `[i]` | Left | Indexing |
| 5 | `f(x)` | Left | Function call |
| 6 | `^` | Right | Exponentiation |
| 7 | `-` (unary) | Prefix | Negation |
| 8 | `*` `/` `%` | Left | Multiplication, division, modulo |
| 9 | `+` `-` | Left | Addition, subtraction |
| 10 | `..` `..<` | Non-assoc | Range |
| 11 | `==` `!=` `<` `>` `<=` `>=` | Left (chainable) | Comparison |
| 12 | `not` | Prefix | Logical negation |
| 13 | `and` | Left | Logical conjunction |
| 14 | `or` | Left | Logical disjunction |
| 15 (lowest) | `implies` | Right | Logical implication |

Chained comparisons: `a < b < c` desugars to `a < b and b < c`.

Binder bodies have no row because they are not operators. That covers a quantifier predicate (the expression after `forall`/`exists` … `:`), a conditional's `else` branch and a lambda body. Each body extends as far right as possible, past every operator in the table, `implies` included. So `forall v in xs: v > 0 and v < 3` means `forall v in xs: (v > 0 and v < 3)`, and `if c then a else b and d` means `if c then a else (b and d)`. To end a body early, parenthesise the binder: `(forall v in xs: p) and q`.

---

## 17. Appendix: Complete Keyword List

Alphabetical listing of all v0.1 keywords:

```
and          as           auto         chain        connect
constraint   def          else         enum         exists
false        field        fn           forall       if
implies      import       in           let          map
match        maximize     meta         minimize     module
none         not          occurrence   or           out
param        port         pub          purpose      self
set          some         structure    sub          then
trait        true         type         undef        unit
where
```

**Total: 46 keywords.**

---

## 18. Appendix: Items Deferred to v0.2+

| # | Item | Target | Notes |
|---|------|--------|-------|
| 1 | Default robustness objective | v0.1.1 | Mechanism depends on constraint solver internals |
| 2 | Rich structural query/traversal | Realized (instances on the core) | `self.children`, `self.members` and `self.descendants` exist as lists of the values of present members (§8.6). Filtering one by trait is written with `filter`, as in `filter(self.descendants, Costed)`. See docs/prds/v0_6/structural-query-traversal.md. |
| 3 | Geometry selector strengthening | v0.2 | Persistent naming, advanced topological queries |
| 4 | `Result<T>` or `fallback` expressions | Realized (v0.6) | Layer A — `Option` recovery combinators (`unwrap_or`/`or_else`/`or_default`/`map_or`/`is_some`/`is_none`/`get_or`, plus the `fallback` alias of `unwrap_or`) shipped in v0.6, orthogonal to graph-`Failed` (§9.6 D1). Layer B — `Result<T,E>` error-handling shipped in v0.6 as a generic data-carrying prelude enum (`enum Result<T, E> { Ok { value: T }, Err { error: E } }`) with `Ok`/`Err` construction, match-on-`Result` payload binding, and the Result-specialized recovery combinators `unwrap_or`/`or_else`/`fallback`/`is_ok`/`is_err`/`map_err`/`ok_or` (the `Option`→`Result` bridge), built on the generic-data-carrying-enums substrate. `try`/`catch` and the postfix `?`-propagation operator (fork F-Question) remain deferred. See docs/prds/v0_6/result-and-fallback.md, docs/prds/v0_6/data-carrying-enums.md, and docs/prds/v0_6/generic-data-carrying-enums.md; runnable example `examples/m6_result_recovery.ri`. |
| 5 | Associated `fn` in traits | v0.2+ | Procedural code in traits |
| 6 | Data-carrying enums | Realized (v0.6) | Algebraic data types with named-field payload variants (named-field only; no positional/tuple) shipped in v0.6. See docs/prds/v0_6/data-carrying-enums.md. |
| 7 | Tolerance stack-up analysis | Realized (v0.6) | `stackup_worst_case` / `stackup_rss` / `monte_carlo_stackup` eval builtins; v1 is explicit-chain only (assembly-graph auto-derivation deferred). See docs/prds/v0_6/tolerance-stackup-analysis.md. |
| 8 | Keyed collection identity | Realized (instances on the core) | Keyed collections exist. An element is addressed by its key (`vents["intake"]`, the index expression `expr '[' expr ']'` of §15), and its key is its identity: elements keep their identity across an insertion, where a list's elements are identified by position (§3.4). |
| 9 | Field-valued material properties | v0.2 | `Field<Temperature, Pressure>` for temperature-dependent properties |
| 10 | Expression-body sugar for `fn` | Realized (v0.6) | `fn f(x: T) -> T = expr` shorthand; §4.3/§15 `fn_body`; see docs/prds/v0_6/expression-operator-completion.md |
| 11 | No `Date` type | v0.1 | ISO 8601 strings used for timestamps |
| 12 | No `priv` modifier | Deferred | Hidden parameters on public definitions not yet justified |
| 13 | Conditional compilation | Deferred | Conditional imports, platform-specific module variants |
| 14 | String interpolation | Realized (v0.6) | `{ expr }` holes, `{{`/`}}` literal-brace escapes, and `format_display` render rules (bare strings, engineering-unit scalars, `undef`→`"undef"`) shipped in v0.6. See docs/prds/v0_6/string-interpolation.md. |
| 15 | Complex number literal syntax | Deferred | `3.2 + 4.1j` sugar |
| 16 | `AffineMap` type for non-rigid transforms | Realized (v0.6) | Non-rigid affine maps (non-uniform scale, shear, reflection): `affine_scale` / `affine_shear_*` / `affine_map` / `affine_from_transform` constructors, `affine_compose` / `affine_inverse` / `determinant` algebra, `affine_apply` kernel application (`gp_GTrsf`). See docs/prds/v0_6/affine-map-type.md. |
| 17 | Differential operators full implementation | v0.1+ | `@optimized`; may be partial in early versions |
| 18 | Continuous closed-form cost minimization | Realized (v0.6) | `Money`-dimensioned objectives get a robustness-floor default plus the `cost_robustness_tradeoff(cost_expr, lambda)` override (§10.8); subtree/whole-model cost (joint parent/child coupling) has since landed too (§10.8), leaving discrete, geometry-dependent, and multi-aspect cost deferred to named successors. See docs/prds/v0_6/continuous-cost-minimisation.md. |
