//! The `ElasticMaterial` input: the isotropic pair `youngs_modulus` /
//! `poisson_ratio` every FEA trampoline reads, and the `density` a `Gravity`
//! load scales.

use reify_ir::StructureInstanceData;
use reify_solver_elastic::IsotropicElastic;

use super::{DecodeStdlibInput, InputDecodeError, optional_field, required_field};
use crate::arg_acceptance::{density_spec, dimensionless_spec, pressure_spec};

/// `ElasticMaterial`'s isotropic pair, decoded off any conformer by shape:
/// `youngs_modulus` a Pressure, `poisson_ratio` dimensionless. `density` is
/// [`material_density`]'s, and `yield_stress` stays with the trampolines that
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

/// Whether a solve needs its material's `density`: only a `Gravity` load
/// scales it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DensityNeed {
    /// A `Gravity` load scales it, so it must be present and resolved.
    Required,
    /// No load scales it: an absent or unresolved one reads as `None`, and a
    /// present one is still checked.
    CheckedIfPresent,
}

/// The `density` of a homogeneous material, in kg·m⁻³, read at
/// `<declared_by>.density` as a `Scalar<Density>` only. `declared_by` names
/// the structure that declares the field: `ElasticMaterial` for an isotropic
/// conformer, or the named anisotropic law, which declares its own.
///
/// A present value the spec refuses is `Rejected` whatever `need` is: a
/// malformed input is never read as absent. An absent density is `Missing`,
/// and an `Undef` one `Unresolved`, only when it is [`DensityNeed::Required`].
pub(crate) fn material_density(
    material: &StructureInstanceData,
    declared_by: &'static str,
    need: DensityNeed,
) -> Result<Option<f64>, InputDecodeError> {
    let density = optional_field(material, declared_by, "density", &density_spec());
    match (density, need) {
        (Ok(None), DensityNeed::Required) => Err(InputDecodeError::missing(declared_by, "density")),
        (Err(err), DensityNeed::CheckedIfPresent) if err.is_unresolved() => Ok(None),
        (density, _) => density,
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
    use super::{DensityNeed, material_density};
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

    /// The density `material` declares at `ElasticMaterial`, read for `need`.
    fn density(material: Value, need: DensityNeed) -> Result<Option<f64>, InputDecodeError> {
        let Value::StructureInstance(data) = material else {
            unreachable!("the material fixtures are StructureInstances, got {material:?}");
        };
        material_density(&data, "ElasticMaterial", need)
    }

    const EVERY_NEED: [DensityNeed; 2] = [DensityNeed::Required, DensityNeed::CheckedIfPresent];

    #[test]
    fn a_mass_density_scalar_reads_its_si_value() {
        for need in EVERY_NEED {
            assert_eq!(
                density(
                    hand_built_material(vec![("density", steel_density())]),
                    need
                ),
                Ok(Some(7850.0)),
                "{need:?}"
            );
        }
    }

    /// A bare number, or a `Scalar` of another dimension, is refused at the
    /// declaring structure's path whether or not a `Gravity` load needs it:
    /// never read as kg·m⁻³, and never read as absent.
    #[test]
    fn a_bare_or_wrong_dimension_density_is_rejected_whatever_the_need() {
        for need in EVERY_NEED {
            for value in [
                Value::Real(7850.0),
                Value::Int(7850),
                scalar(7850.0, DimensionVector::PRESSURE),
            ] {
                let material = hand_built_material(vec![("density", value.clone())]);
                match density(material, need) {
                    Err(InputDecodeError {
                        failure: DecodeFailure::Rejected(FieldRejection { path, rejection }),
                        ..
                    }) => {
                        assert_eq!(path, "ElasticMaterial.density", "{need:?}: {value:?}");
                        assert_eq!(rejection.expected, "Density", "{need:?}: {value:?}");
                    }
                    other => {
                        panic!("{need:?}: a {value:?} density must be Rejected, got {other:?}")
                    }
                }
            }
        }
    }

    /// The path names the structure that declares the density, which for a
    /// named anisotropic law is the law itself, not `ElasticMaterial`.
    #[test]
    fn a_refused_or_missing_density_names_its_declaring_structure() {
        let law = |fields| {
            let Value::StructureInstance(data) = structure("OrthotropicMaterial", fields) else {
                unreachable!("structure mints a StructureInstance");
            };
            data
        };
        assert!(matches!(
            material_density(
                &law(vec![("density", Value::Real(1600.0))]),
                "OrthotropicMaterial",
                DensityNeed::CheckedIfPresent,
            ),
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path, .. }),
                ..
            }) if path == "OrthotropicMaterial.density"
        ));
        assert_eq!(
            material_density(&law(vec![]), "OrthotropicMaterial", DensityNeed::Required),
            Err(InputDecodeError::missing("OrthotropicMaterial", "density"))
        );
    }

    /// PRD decision 3: a density a `Gravity` load needs and the material
    /// lacks is `Missing`, never a 0.0 default. Nothing else needs one.
    #[test]
    fn an_absent_density_is_missing_only_when_required() {
        let no_density = || hand_built_material(vec![("youngs_modulus", steel_youngs_modulus())]);
        assert_eq!(
            density(no_density(), DensityNeed::Required),
            Err(InputDecodeError::missing("ElasticMaterial", "density"))
        );
        assert_eq!(
            density(no_density(), DensityNeed::CheckedIfPresent),
            Ok(None)
        );
    }

    /// PRD decision 2: an unresolved density a `Gravity` load needs fails
    /// quietly; one nothing needs does not hold up the solve.
    #[test]
    fn an_undef_density_is_unresolved_only_when_required() {
        let undef = || hand_built_material(vec![("density", Value::Undef)]);
        let err = density(undef(), DensityNeed::Required).expect_err("nothing to read yet");
        assert!(err.is_unresolved(), "{err:?}");
        assert_eq!(density(undef(), DensityNeed::CheckedIfPresent), Ok(None));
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
