# Standard Library Overview

The Reify standard library (`std.*`) provides domain-specific functionality.

## Module Tree

- `std.math` — numeric, trig, linalg, complex
- `std.units` — dimensions, SI, imperial, constants
- `std.geometry` — constructors, primitives, booleans, modify, sweep, transform, pattern, query, traits
- `std.structural` — structural analysis traits
- `std.ports` — base ports, mechanical, electrical, thermal, fluid
- `std.materials` — base, mechanical, thermal, electrical, optical, chemical
- `std.tolerancing` — dimensional, geometric (GD&T), surface
- `std.process` — manufacturing process traits, DFM rules
- `std.io` — import/export (STEP, STL, 3MF, etc.)
- `std.analysis` — analysis trait, stress analysis, results
- `std.fields` — field operations, interpolation, spatial operators
- `std.determinacy` — determinacy predicates, standard purposes

## Key Math Functions

`abs`, `min`, `max`, `clamp`, `lerp`, `sqrt`, `pow`, `log`, `exp`
`sin`, `cos`, `tan` (take `Angle`)
`asin`, `acos`, `atan`, `atan2` (return `Angle`)
`dot`, `cross`, `normalize`, `magnitude`, `determinant`, `inverse`, `dir` (three dimensionless components, or a `Vector3<Dimensionless>`, to a unit `Direction`), `vector` (a `Direction` back to `Vector3<Dimensionless>`)

## Key Geometry Operations

<!-- SYNC: signatures verified by crates/reify-compiler/tests/harness_doc_chunks/stdlib_chunk_geometry_ops_smoke.rs -->

Positions/lengths take a `Length` (e.g. `5mm`); angles take an `Angle` (e.g. `90deg`); a direction or normal argument is a `Direction`, written `dir(x, y, z)`; counts are plain numbers.

**Booleans:** `union(a, b)`, `difference(a, b)`, `intersection(a, b)`; variadic `union_all(a, b, …)`, `intersection_all(a, b, …)`
**Modify:** `fillet(solid, radius)` or `fillet(solid, edges, radius)`, `fillet_all(solid, radius)`, `chamfer(solid, distance)` or `chamfer(solid, edges, distance)`, `chamfer_asymmetric(solid, edges, d1, d2)` (the edge selector is mandatory here, unlike `chamfer`), `shell(solid, thickness, faces…)` (thickness first, then optional face indices to remove), `shell_open(solid, thickness, faces)` (takes a curated face SELECTOR, e.g. the result of `faces`, where `shell` takes numeric face indices), `offset_solid(solid, distance)`, `offset_surface(surface, distance)`, `thicken(solid, offset)`, `draft(solid, angle, plane)` or `draft(solid, faces, angle, plane)`, `offset_curve(curve, distance)`
**Sweep:** `extrude(profile, distance)`, `extrude_symmetric(profile, total_distance)` (the distance is the TOTAL extent, half each way), `extrude_infinite(profile, direction)` (yields an UNBOUNDED solid, semi-infinite along `direction`, a `Direction`; negate it for the other side), `extrude_infinite_symmetric(profile, direction)` (UNBOUNDED both ways), `revolve(profile, origin, direction, angle)` (`origin` a `Point3`, `direction` a `Direction`), `revolve(profile, axis, angle)` (`axis` an `Axis` datum), `revolve_full(profile, origin, direction)` (a full turn, so it takes no angle), `sweep(profile, path)` (the profile is transported exactly as posed, never re-oriented onto the path; it is refused when the path's start tangent lies within 4 degrees of the profile's plane — topic `geometry` has the details), `sweep_guided(profile, path, guide)`, `pipe(path, radius)` (the path comes FIRST and there is no profile argument — the circular section is built from the radius), `loft(profile1, profile2, …)`, `loft_guided(profile1, profile2, …, guide)` (the guide is the TRAILING argument)
**Transform:** `translate(geo, dx, dy, dz)`, `rotate(geo, axis, angle)` (the axis is a Direction, built with `dir`) or `rotate(geo, orientation)`, `rotate_around(geo, pivot, axis, angle)` (turns about an arbitrary point, not the origin; the pivot is a `point3` of lengths and the axis a Direction), `mirror(geo, plane)` or `mirror(geo, origin, normal)` (a `point3` origin of lengths and a Direction normal), `scale(geo, factor)`, `apply_transform(geo, transform)` (takes a RIGID transform — rotation plus translation), `affine_apply(geo, map)` (takes a GENERAL affine map, so it may also scale non-uniformly or shear)
**Pattern:** `linear_pattern(geo, direction, count, spacing)` (the direction is a Direction, built with `dir`), `linear_pattern_2d(geo, direction1, count1, spacing1, direction2, count2, spacing2)` (each axis is ordered direction, then count, then spacing; each direction is a Direction, built with `dir`), `circular_pattern(geo, axis, count, angle)` (`axis` an `Axis` datum, e.g. `axis_z(point3(0mm, 0mm, 0mm))`), `arbitrary_pattern(geo, transforms)` (a list of transforms) or `arbitrary_pattern(geo, dx1, dy1, dz1, …)` (explicit offset triples)
**Split:** `split(solid, plane)` → `List<Geometry>` — a topology selector (returns the pieces on each side of the plane), not a CSG boolean
**Curves:** `line_segment(x1, y1, z1, x2, y2, z2)`, `arc(center, radius, start_angle, end_angle, normal)`, `helix(radius, pitch, height)`, `interp(x1, y1, z1, …)` (coordinate triples), `bezier(x1, y1, z1, …)` (coordinate triples), `nurbs(degree, n_points, coords…, weights…)`
Curve coordinates are length-semantic and must be dimensioned — `0mm`, not `0`; a bare number is rejected rather than read as SI metres. That covers every `interp` and `bezier` argument and `nurbs`' `coords…`. What stays dimensionless: `arc`'s angles (its normal is a Direction, written `dir(x, y, z)`), and `nurbs`' `degree` and `n_points` (counts), its `weights…` (rational blending factors) and its trailing knots (parameter-space values).

## Interference & Clearance Queries
<!-- ORACLE-XREF -->

<!--
PLACEMENT IS LOAD-BEARING — do NOT tidy this pointer back into "Key Geometry Operations"
as a `**Queries:**` row. stdlib_chunk_geometry_ops_smoke.rs::documented_geometry_op_forms
scans ONLY that section's `**`-prefixed lines, and two live tests then hold every name it
finds to GEOMETRY_FUNCTION_NAMES + GEOMETRY_TOPOLOGY_SELECTOR_NAMES — which EXCLUDE the
query family — and to having a call in crates/reify-compiler/tests/fixtures/stdlib_geometry_ops_smoke.ri. So
`intersects` and `distance` on such a row are RED as phantom names. Its own `##` heading
resets that scanner, leaving the scanned line set above byte-identical.

The region below is guarded by
crates/reify-compiler/tests/harness_doc_chunks/oracle_xref_smoke.rs, matched on the
`ORACLE-XREF` marker line, never on this heading — retitling is free.
-->

`intersection(a, b)` above is the CSG boolean: it BUILDS the solid two bodies have in common. To
ASK whether two bodies foul, or how far apart they are, reach for the query pair instead —
`intersects(a, b) -> Bool` (do they overlap?) and `distance(a, b) -> Length` (the true minimum
surface gap) — both over let-bound geometry.

Both need a realized geometry kernel, and there are traps that make a wrong answer read as a PASS
rather than an error. Those, the posed and multi-body form, and a worked example are in the
`geometry` chunk — topic `geometry` of `reify_language_reference`.

## Constants

`pi`, `e`, `g` (gravity), `c` (light speed), `boltzmann`, `avogadro`, `planck`

## Prelude (Auto-imported)

Point/vector constructors, basic geometry constructors, `pi`, `e`, `true`, `false`, primitive types, `Option`, `List`, `Set`, `Map`, `Range`.
