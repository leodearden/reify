# Type System

## Primitive Types

| Type | Description |
|------|-------------|
| `Bool` | Predicates, flags, gating |
| `Int` | Counts, indices, discrete quantities |
| `Real` | Dimensionless real number (= `Scalar<Dimensionless>`) |
| `String` | Names, labels, descriptions |

`Int` promotes to `Real` implicitly. `Real` does NOT promote to `Int`.

## Type Parameters

```reify-fragment
structure def FlexibleCoupling<DriverPort: RotaryPort, DrivenPort: RotaryPort> {
    param max_torque : Torque
}
```

Bounds: trait bounds (`T: SomeTrait`), kind bounds (`N: Nat`), composite (`T: TraitA + TraitB`).

Defaults: `structure def Fastener<HeadStyle: HeadType = Hex> { ... }`

`auto` for type parameters: `sub bearing1 : Bearing<auto: Seal> { bore_diameter = 25mm }`

## Type Inference

Conservative — infer type parameters when unambiguous. Never infer value parameters (determinacy model handles that).

## Function Types

```reify-schematic
Point3<Length> -> Scalar<Temperature>    // Spatial temperature field
(Length, Length) -> Bool                  // Binary predicate
```

## Type Aliases

```reify-fragment
type Pressure = Force / Area
type StressTensor = Tensor<2, 3, Pressure>
type Point3<Q> = Point<3, Q>
```

Transparent — `Pressure` and `Force / Area` are the same type.

## Directions

A joint axis, a face normal, the way to point a load: each is a direction, and `Direction` is
THE direction type. A `Direction` is unit, dimensionless and signed by construction, and it is
distinct from every `Vector3<Q>`.

- **Making one.** `dir(x, y, z)` from bare components, normalised for you; `dir(v)` from a
  `Vector3<Dimensionless>`; or a datum projection: `axis.dir`, `plane.normal`, `frame.x` /
  `frame.y` / `frame.z`.
- **Converting back.** `vector(d)` is the one explicit conversion to `Vector3<Dimensionless>`.
  Nothing coerces in either direction. `Vector3<Dimensionless>` is the type of dimensionless
  values that are NOT directions, such as a mode shape.
- **Operations that need no conversion.** `-d` is a `Direction`; `s * d` is a `Vector3<Q>` for a
  scalar `s` of quantity `Q`, so `5mm * d` is a `Vector3<Length>`; `dot(a, b)` is a `Real`;
  `cross(a, b)` is a `Vector3<Dimensionless>`, and `dir(cross(a, b))` is a unit normal; `d.x`,
  `d.y` and `d.z` are its components; `normalize(d)` returns `d` unchanged.
- **What is an error.** `d + d`, `d * d`, `magnitude(d)` and a `Direction` mixed with a vector
  operand are compile errors hinting `write vector(d)`. `d == d` is one too: a `Direction` is
  not equatable, so compare components or `dot` products. A `vec3(..)` at an axis, normal or
  direction slot is a compile error hinting `write dir(x, y, z)`. At eval, `dir(0, 0, 0)` (or a
  non-finite component) is `E_DegenerateDirection`, and a dimensioned component, as in
  `dir(1mm, 0, 0)`, is `DimensionedArgRejected`.

```reify
import std.fea.multi_case
import std.si_units

structure def PointedBlock {
    let body = box(40mm, 40mm, 40mm)

    // Name each direction once.
    let up     = dir(0, 0, 1)
    let across = dir(1, 0, 0)

    let slide  = prismatic(across, 0mm .. 50mm)    // a joint axis
    let top    = faces_by_normal(body, up, 1deg)   // faces by their normal
    let turned = rotate(body, up, 90deg)           // rotation about a direction

    // Pointing a load: this one presses straight down.
    let press = PointLoad(point: vertex(body, "load_point"), force: 100N, direction: -up)

    let lift = 5mm * up                // a Vector3<Length>
    let side = dir(cross(across, up))  // a unit normal to both
    let raw  = vector(up)              // a Vector3<Dimensionless>, explicitly
}
```

Worked, compile-gated exemplar: `examples/best_practices/directions.ri`. The contract is
`docs/prds/v0_6/direction-typing.md` §5.

## Determinacy and Types

Determinacy is tracked orthogonally, not baked into types. Parameter types are plain `Length`, `Force`, etc. Determinacy (`undef`/constrained/`auto`/determined) is a separate property tracked by the design system.

An `auto` value ends a solve in one of two observable states. RESOLVED: it holds a concrete value of its declared type. UNRESOLVED: it stays `undef` and the cause is reported, either W_UNDERDETERMINED (no constraint touches it) or a failed solve (an error such as `proven infeasible`). See the `solving` chunk — topic `solving` of `reify_language_reference`.

## Limited Dependent Typing

`Int` and `Bool` value parameters can appear in type-level positions (collection sizes, conditional presence gating, array dimensions).
