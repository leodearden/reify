//! The `ElasticMaterial` input: the isotropic pair `youngs_modulus` /
//! `poisson_ratio` every FEA trampoline reads, and the `density` a `Gravity`
//! load scales.

use reify_ir::StructureInstanceData;
use reify_solver_elastic::IsotropicElastic;

use super::{DecodeStdlibInput, InputDecodeError, required_field};
use crate::arg_acceptance::{density_spec, dimensionless_spec, pressure_spec};

/// `ElasticMaterial`'s isotropic pair, decoded off any conformer by shape:
/// `youngs_modulus` a Pressure, `poisson_ratio` dimensionless. `density` is
/// [`MaterialDensity`]'s, and `yield_stress` stays with the trampolines that
/// read it.
impl DecodeStdlibInput for IsotropicElastic {
    const STRUCTURE: &'static str = "ElasticMaterial";

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(IsotropicElastic {
            youngs_modulus: required_field(
                data,
                Self::STRUCTURE,
                "youngs_modulus",
                &pressure_spec(),
            )?,
            poisson_ratio: required_field(
                data,
                Self::STRUCTURE,
                "poisson_ratio",
                &dimensionless_spec(),
            )?,
        })
    }
}

/// `ElasticMaterial.density`, in kg·m⁻³: a `Scalar<Density>` only, read by
/// a trampoline whose `Gravity` load scales it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MaterialDensity(pub f64);

impl DecodeStdlibInput for MaterialDensity {
    const STRUCTURE: &'static str = "ElasticMaterial";

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        required_field(data, Self::STRUCTURE, "density", &density_spec()).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;
    use reify_ir::Value;
    use reify_solver_elastic::IsotropicElastic;

    use super::super::test_support::{
        hand_built_material, material_missing_poisson_ratio, material_with_length_youngs_modulus,
        steel_density, steel_youngs_modulus,
    };
    use super::super::{DecodeFailure, DecodeStdlibInput, InputDecodeError};
    use super::MaterialDensity;
    use crate::arg_acceptance::FieldRejection;
    use crate::compute_targets::{scalar, structure};

    fn failure_at(field: Option<&'static str>, failure: DecodeFailure) -> InputDecodeError {
        InputDecodeError {
            input: "ElasticMaterial",
            field,
            failure,
        }
    }

    /// The decoder is shape-based: any conformer carrying the isotropic pair
    /// decodes, whatever its `type_name`.
    #[test]
    fn any_isotropic_shaped_conformer_decodes() {
        for type_name in ["HandBuiltSteel", "Steel_AISI_1045"] {
            let material = structure(
                type_name,
                vec![
                    ("youngs_modulus", steel_youngs_modulus()),
                    ("poisson_ratio", Value::Real(0.29)),
                    ("density", steel_density()),
                ],
            );
            assert_eq!(
                IsotropicElastic::decode(&material),
                Ok(IsotropicElastic {
                    youngs_modulus: 2.0e11,
                    poisson_ratio: 0.29,
                }),
                "{type_name}"
            );
        }
    }

    /// A missing field is named by the trait, not the conformer's type_name.
    #[test]
    fn a_missing_field_is_named_by_the_trait() {
        assert_eq!(
            IsotropicElastic::decode(&material_missing_poisson_ratio()),
            Err(failure_at(Some("poisson_ratio"), DecodeFailure::Missing))
        );
        assert_eq!(
            IsotropicElastic::decode(&hand_built_material(vec![(
                "poisson_ratio",
                Value::Real(0.29)
            )])),
            Err(failure_at(Some("youngs_modulus"), DecodeFailure::Missing))
        );
    }

    #[test]
    fn a_length_youngs_modulus_is_rejected_at_the_trait_path() {
        match IsotropicElastic::decode(&material_with_length_youngs_modulus()) {
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
                ..
            }) => {
                assert_eq!(path, "ElasticMaterial.youngs_modulus");
                assert_eq!(rejection.expected, "Pressure");
            }
            other => panic!("a LENGTH youngs_modulus must be Rejected, got {other:?}"),
        }
    }

    #[test]
    fn a_dimensioned_poisson_ratio_is_rejected_at_the_trait_path() {
        let material = hand_built_material(vec![
            ("youngs_modulus", steel_youngs_modulus()),
            ("poisson_ratio", scalar(0.3, DimensionVector::PRESSURE)),
        ]);
        match IsotropicElastic::decode(&material) {
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
                ..
            }) => {
                assert_eq!(path, "ElasticMaterial.poisson_ratio");
                assert_eq!(rejection.expected, "Real");
            }
            other => panic!("a PRESSURE poisson_ratio must be Rejected, got {other:?}"),
        }
    }

    #[test]
    fn an_undef_field_and_an_undef_material_are_unresolved() {
        let undef_modulus = hand_built_material(vec![
            ("youngs_modulus", Value::Undef),
            ("poisson_ratio", Value::Real(0.29)),
        ]);
        assert_eq!(
            IsotropicElastic::decode(&undef_modulus),
            Err(failure_at(
                Some("youngs_modulus"),
                DecodeFailure::Unresolved
            ))
        );
        assert_eq!(
            IsotropicElastic::decode(&Value::Undef),
            Err(failure_at(None, DecodeFailure::Unresolved))
        );
    }

    #[test]
    fn a_non_structure_material_is_not_a_structure_named_by_the_trait() {
        assert!(matches!(
            IsotropicElastic::decode(&Value::Real(1.0)),
            Err(InputDecodeError {
                input: "ElasticMaterial",
                field: None,
                failure: DecodeFailure::NotAStructure { .. },
            })
        ));
    }

    #[test]
    fn every_dimensionless_poisson_ratio_spelling_decodes() {
        for poisson_ratio in [
            Value::Real(0.0),
            Value::Int(0),
            scalar(0.0, DimensionVector::DIMENSIONLESS),
        ] {
            let material = hand_built_material(vec![
                ("youngs_modulus", steel_youngs_modulus()),
                ("poisson_ratio", poisson_ratio.clone()),
            ]);
            assert_eq!(
                IsotropicElastic::decode(&material),
                Ok(IsotropicElastic {
                    youngs_modulus: 2.0e11,
                    poisson_ratio: 0.0,
                }),
                "poisson_ratio {poisson_ratio:?}"
            );
        }
    }

    #[test]
    fn a_mass_density_scalar_reads_its_si_value() {
        assert_eq!(
            MaterialDensity::decode(&hand_built_material(vec![("density", steel_density())])),
            Ok(MaterialDensity(7850.0))
        );
    }

    /// A bare number, or a `Scalar` of another dimension, is refused at the
    /// trait path, never read as kg·m⁻³.
    #[test]
    fn a_bare_or_wrong_dimension_density_is_rejected_at_the_trait_path() {
        for density in [
            Value::Real(7850.0),
            Value::Int(7850),
            scalar(7850.0, DimensionVector::PRESSURE),
        ] {
            let material = hand_built_material(vec![("density", density.clone())]);
            match MaterialDensity::decode(&material) {
                Err(InputDecodeError {
                    failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
                    ..
                }) => {
                    assert_eq!(path, "ElasticMaterial.density", "{density:?}");
                    assert_eq!(rejection.expected, "Density", "{density:?}");
                }
                other => panic!("a {density:?} density must be Rejected, got {other:?}"),
            }
        }
    }

    /// PRD decision 3: an absent density is `Missing`, never a 0.0 default.
    #[test]
    fn an_absent_density_is_missing() {
        assert_eq!(
            MaterialDensity::decode(&hand_built_material(vec![(
                "youngs_modulus",
                steel_youngs_modulus()
            )])),
            Err(InputDecodeError::missing("ElasticMaterial", "density"))
        );
    }

    /// PRD decision 2: an unresolved density, or material, fails quietly.
    #[test]
    fn an_undef_density_or_material_is_unresolved() {
        for material in [
            hand_built_material(vec![("density", Value::Undef)]),
            Value::Undef,
        ] {
            let err = MaterialDensity::decode(&material).expect_err("nothing to read yet");
            assert!(err.is_unresolved(), "{err:?}");
        }
    }

    #[test]
    fn a_non_structure_material_has_no_density() {
        assert!(matches!(
            MaterialDensity::decode(&Value::Real(42.0)),
            Err(InputDecodeError {
                input: "ElasticMaterial",
                field: None,
                failure: DecodeFailure::NotAStructure { .. },
            })
        ));
    }

    /// `decode_fields` reads an already-destructured instance the same way.
    #[test]
    fn decode_fields_reads_destructured_data() {
        let Value::StructureInstance(data) = material_missing_poisson_ratio() else {
            unreachable!("the preset is a StructureInstance");
        };
        assert_eq!(
            IsotropicElastic::decode_fields(&data),
            Err(failure_at(Some("poisson_ratio"), DecodeFailure::Missing))
        );
    }
}
