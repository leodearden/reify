//! The material density a `Gravity` load scales, shared by the elastic-static
//! trampoline's load collection.
//!
//! The load magnitudes themselves are decoded by `stdlib_inputs::loads`
//! (S15 γ #8683). The density is no load magnitude and has no legacy bare
//! spelling, so it reads through the strict `read_field`, the reader the
//! as-printed trampoline gives the same `ElasticMaterial.density`. A refused
//! value — a `Scalar` of another dimension, or not a number — is a
//! [`FieldRejection`] naming `<Struct>.density`, coded
//! `DimensionedArgRejected`; its caller lifts it with
//! `InputDecodeError::refused`.

use reify_ir::Value;

use crate::arg_acceptance::{FieldRejection, density_spec, read_field};

/// The material's `density`, in kg·m⁻³: a `Scalar<Density>` only, exactly as
/// the as-printed reader accepts it, so a bare `Real`/`Int` is refused. A
/// material that is not a struct, or whose `density` is absent or `Undef`,
/// reads `0.0` (the default γ3 #5802 owns), so a `Gravity` load on it
/// contributes no body force.
pub(super) fn material_density(material: &Value) -> Result<f64, FieldRejection> {
    let Value::StructureInstance(data) = material else {
        return Ok(0.0);
    };
    Ok(read_field(data, "density", &density_spec())?.unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;

    use super::*;
    use crate::compute_targets::{scalar, structure};

    fn material(density: Value) -> Value {
        structure("Steel_AISI_1045", vec![("density", density)])
    }

    #[test]
    fn material_density_gates_the_density_dimension() {
        assert_eq!(
            material_density(&material(scalar(7850.0, DimensionVector::MASS_DENSITY))),
            Ok(7850.0)
        );
        assert_eq!(material_density(&material(Value::Undef)), Ok(0.0));
        let res = material_density(&material(scalar(7850.0, DimensionVector::PRESSURE)));
        assert!(
            matches!(
                &res,
                Err(FieldRejection { path, rejection })
                    if path == "Steel_AISI_1045.density" && rejection.expected == "Density"
            ),
            "a PRESSURE density must be a rejection naming the density, got {res:?}"
        );
    }

    /// The material density is not a load magnitude: it takes no legacy bare
    /// spelling, so it accepts exactly what the as-printed reader accepts.
    #[test]
    fn material_density_refuses_a_bare_density_like_the_as_printed_reader() {
        for bare in [Value::Real(7850.0), Value::Int(7850)] {
            let res = material_density(&material(bare.clone()));
            assert!(
                matches!(
                    &res,
                    Err(FieldRejection { path, rejection })
                        if path == "Steel_AISI_1045.density" && rejection.expected == "Density"
                ),
                "a bare {bare:?} density must be a rejection naming the density, got {res:?}"
            );
        }
    }

    /// The defensive fallback, made explicit so it is distinguishable from a
    /// latent bug: every `ElasticMaterial` conformer declares `density`, so it
    /// arises only from a malformed or absent material value.
    #[test]
    fn material_density_reads_zero_for_no_density_field_or_a_non_struct_material() {
        assert_eq!(
            material_density(&structure("NoFieldMaterial", vec![])),
            Ok(0.0)
        );
        assert_eq!(material_density(&Value::Real(42.0)), Ok(0.0));
    }
}
