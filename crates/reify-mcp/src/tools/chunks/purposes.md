# Purpose Declarations

Purposes are named, parameterized declaration kinds that control what constraints and objectives are active. They express requirements over the shape and state of a design.

## Syntax

```reify
purpose manufacturing_ready(subject : Structure) {
    constraint forall p in subject.geometric_params: determined(p)
    constraint forall p in subject.material_params: determined(p)
    minimize subject.cost
}
```

## Activation

When activated, a purpose's constraints and outputs are present in the evaluation graph; when deactivated, they are absent. The checking/solving/proposing mode is determined by input determinacy state.

## Entity References

Purpose parameters are entity references, not values. Type annotation is an entity-kind selector: `Structure`, `Occurrence`, `Constraint`, or `Field`.

Entity references provide reflective access:

| Member | Returns | Meaning |
|--------|---------|---------|
| `.params` | `List<ParamRef>` | All param declarations |
| `.geometric_params` | `List<ParamRef>` | Params with geometric dimensions |
| `.material_params` | `List<ParamRef>` | Params with material properties |

These three are the only reflective members. Members such as `.sub_entities`, `.ports` and `.constraints` are not supported.

## Standard Library Purposes

The standard library defines exactly two purposes:

- `design_review` — every param must be constrained (a solver variable); a param with a concrete value fails it
- `simulation_ready` — every geometric param must be determined; if any material param is constrained, every material param must also be determined

`manufacturing_ready`, as in the Syntax example above, is not part of the standard library. It is a purpose a user writes; `examples/m5_purpose.ri` declares a simpler `manufacturing_ready` (every param determined).
