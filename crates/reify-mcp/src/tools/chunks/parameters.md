# Parameters

Parameters (`param`) are the public interface of a structure. They represent configurable values that exist on the determinacy spectrum.

## Syntax

```reify-fragment
param thickness : Length                        // No default, starts as undef
param width : Length = 50mm                     // Has default value
param material : M                              // Type parameter
param coating : Option<CoatingSpec> = none      // Optional parameter
param wall_thickness : Length = auto            // Solver decides; see the solving chunk
param wall_thickness : Length = auto(free)      // Free exploration mode
```

## Determinacy States

Parameters exist on a determinacy spectrum:
1. **`undef`** — not yet decided (no default, not specified)
2. **Default value** — has default, not overridden
3. **Determined** — explicitly set or computed to a concrete value
4. **`auto`** — delegated to the constraint solver; how to bound it, and which commands resolve it: the `solving` chunk — topic `solving` of `reify_language_reference`
5. **Constrained** — bounded by constraints but not fully determined

## Rules

- Type annotation is mandatory
- Default value is optional (if absent, parameter is `undef`)
- Three-way distinction for unspecified parameters:
  1. No default, not specified → `undef`
  2. Has default, not specified → default value
  3. Explicitly `undef` → `undef` even if default exists
- A dimensioned parameter's default carries a unit of its OWN dimension: `param width : Length = 50mm`.
  This is a rule, not a style: `param width : Length = 50` is an error (`ParamDefaultTypeMismatch`).
  A bare number is dimensionless, not millimetres by default, and bare `0` is no exception. A `Real`
  parameter is dimensionless and takes a bare number.

```reify-invalid
structure def Plate {
    param width     : Length = 50    // ParamDefaultTypeMismatch: not "50mm by default"
    param thickness : Length = 0     // ParamDefaultTypeMismatch: bare 0 is no exception
    param ratio     : Real   = 0.5   // a Real is dimensionless, so a bare number is right
}

structure def Rack {
    sub shelf : Plate { thickness = 3 }   // ArgTypeMismatch: a value set in a sub block
}
```

## Determinacy Predicates

```reify-schematic
determined(p)              // Has a concrete value
constrained(p)             // Has constraints but may not be fully determined
undetermined(p)            // No value, no constraints
partially_determined(p)    // Some but not all dimensions determined
```

## Setting Parameters

When instantiating a sub-structure:
```reify-fragment
sub bracket : Bracket {
    thickness = 3mm
    width = 100mm
}
```

Each value set in the block follows the same rule, so `thickness = 3` is rejected
(`ArgTypeMismatch`).

Every position the rule covers, and the code each reports: topic `units` of
`reify_language_reference`, section "The Construction Boundary".
Why a plain number is not accepted at a dimensioned slot, worked and compile-gated:
`examples/best_practices/dimensioned_construction.ri`.
