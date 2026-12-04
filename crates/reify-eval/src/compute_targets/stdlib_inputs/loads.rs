//! The decode of a solver's `loads : List<Load>` input.
//!
//! Each magnitude reads only as a `Scalar` of the dimension its field
//! declares (`PointLoad.force : Force`, `PressureLoad.magnitude :
//! Pressure`, `Gravity.magnitude : Acceleration`): a bare number is
//! refused, naming its field (PRD `dimension-checked-readers.md` row B2).
//!
//! Undef policy (PRD `dimension-checked-readers.md` decision 2 / row B6,
//! deciding #7793 question 2): a load with ANY unresolved read position
//! (the item, a magnitude, the direction, a pressure's face or direction, a
//! point load's build-time target) is omitted, quietly. Applying it along a
//! direction the author never fully specified would be a plausible wrong
//! number. [`decode_loads`] states that once, as its one fold, and counts
//! what it omitted, so a caller can tell an empty list from one whose loads
//! have not resolved yet. An unresolved
//! `loads` list has no load to omit: it is `Unresolved`, which
//! [`InputDecodeError::into_failed`] turns into the quiet `Failed`, as an
//! unresolved `supports` list is.
//!
//! A defined item that is not a structure, or whose kind no stdlib load
//! declares, fails the whole decode: a load is never dropped for being
//! unrecognised. So does a kind the solver path does not honour yet:
//! [`decode_loads`] takes the [`LoadPath`] it decodes for, and
//! [`honoured_kind`] is the one statement of which path honours which kind,
//! naming the live task that owns honouring each refused one.

use reify_ir::{StructureInstanceData, UnitVec3, Value};

use super::{
    DecodeFailure, HonourOwner, InputDecodeError, Target, VariantPayload, closed_set_member,
    decode_optional_target, read_direction, required_direction, required_field,
    required_variant_and_payload, spellings_of, structure_fields, table_member,
};
use crate::arg_acceptance::{acceleration_spec, force_spec, pressure_spec};

/// The trait every load conforms to: the path of a load whose kind is the
/// fault.
const LOAD: &str = "Load";
const POINT_LOAD: &str = "PointLoad";
const PRESSURE_LOAD: &str = "PressureLoad";
const GRAVITY: &str = "Gravity";

/// Every load kind the stdlib declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadKind {
    Point,
    Pressure,
    Gravity,
    Traction,
    BodyForce,
}

/// The `.ri` name of each [`LoadKind`]: the one statement of that set.
const LOAD_KINDS: [(&str, LoadKind); 5] = [
    (POINT_LOAD, LoadKind::Point),
    (PRESSURE_LOAD, LoadKind::Pressure),
    (GRAVITY, LoadKind::Gravity),
    ("TractionLoad", LoadKind::Traction),
    ("BodyForce", LoadKind::BodyForce),
];

/// The solver path a `loads` list is decoded for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadPath {
    /// The elastic solve on its synthetic box.
    ElasticBox,
    /// The elastic solve on a realized mesh.
    ElasticRealized,
    /// The buckling solve's column.
    BucklingColumn,
}

impl LoadPath {
    /// The path, as a refusal names it.
    fn on(self) -> &'static str {
        match self {
            Self::ElasticBox => "the elastic synthetic box",
            Self::ElasticRealized => "a realized mesh",
            Self::BucklingColumn => "the buckling column",
        }
    }
}

/// A load kind a solver path applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppliedKind {
    Point,
    Pressure,
    Gravity,
}

/// Applying TractionLoad and BodyForce on every solver path is owned by #5800.
const TRACTION_AND_BODY_FORCE_OWNER: u32 = 5800;

/// Honouring PressureLoad and Gravity on the buckling column is owned by #7081.
const BUCKLING_PRESSURE_AND_GRAVITY_OWNER: u32 = 7081;

/// Applying PressureLoad on a realized mesh is owned by #5313. The box path
/// resolves a pressure's face by box-face name against [0,L]×[0,W]×[0,H],
/// which no realized mesh has.
const REALIZED_PRESSURE_OWNER: u32 = 5313;

/// Which load kinds each solver path honours: a kind `path` does not honour
/// yet is refused, naming the live task that owns honouring it there.
fn honoured_kind(path: LoadPath, kind: LoadKind) -> Result<AppliedKind, HonourOwner> {
    let owned_by = |task| {
        Err(HonourOwner {
            on: path.on(),
            task,
        })
    };
    match (kind, path) {
        (LoadKind::Point, _) => Ok(AppliedKind::Point),
        (LoadKind::Pressure | LoadKind::Gravity, LoadPath::BucklingColumn) => {
            owned_by(BUCKLING_PRESSURE_AND_GRAVITY_OWNER)
        }
        (LoadKind::Pressure, LoadPath::ElasticRealized) => owned_by(REALIZED_PRESSURE_OWNER),
        (LoadKind::Pressure, LoadPath::ElasticBox) => Ok(AppliedKind::Pressure),
        (LoadKind::Gravity, LoadPath::ElasticBox | LoadPath::ElasticRealized) => {
            Ok(AppliedKind::Gravity)
        }
        (LoadKind::Traction | LoadKind::BodyForce, _) => owned_by(TRACTION_AND_BODY_FORCE_OWNER),
    }
}

/// One declared load.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LoadSpec {
    Point(PointLoadSpec),
    Pressure(PressureLoadSpec),
    Gravity(GravitySpec),
}

/// A `PointLoad`: `force` newtons along the unit `direction`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PointLoadSpec {
    pub force: f64,
    pub direction: UnitVec3,
    /// The face handles the build resolved the load to (the task-4092
    /// realized-mesh seam), an undeclared field.
    pub target: Option<Target>,
}

/// A `PressureLoad`: `magnitude` pascals on `face`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PressureLoadSpec {
    pub magnitude: f64,
    pub face: Option<Target>,
    pub direction: PressureDirection,
}

/// A `Gravity` load: `magnitude` m·s⁻² along the unit `direction`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GravitySpec {
    pub magnitude: f64,
    pub direction: UnitVec3,
}

/// The direction a `PressureLoad` pushes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PressureDirection {
    /// Along the face's inward normal.
    Normal,
    /// Along `dir`, in the solve's global coordinates: not face-relative and
    /// not projected onto the face (PRD `docs/prds/v0_6/direction-typing.md`
    /// D9′).
    Fixed { dir: UnitVec3 },
}

/// The decoder of one [`PressureDirection`] variant's named-field payload.
type PressureDirectionDecoder = fn(&VariantPayload) -> Result<PressureDirection, InputDecodeError>;

/// The `.ri` name of each [`PressureDirection`] variant and its payload
/// decoder: the one statement of that set.
const PRESSURE_DIRECTIONS: [(&str, PressureDirectionDecoder); 2] =
    [("Normal", normal_direction), ("Fixed", fixed_direction)];

const PRESSURE_DIRECTION_NAMES: [&str; PRESSURE_DIRECTIONS.len()] =
    spellings_of(&PRESSURE_DIRECTIONS);

/// A `loads` list as one solver path reads it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DecodedLoads {
    /// One per decoded item, in order.
    pub loads: Vec<LoadSpec>,
    /// How many items were omitted as unresolved.
    pub omitted: usize,
}

/// The positional `loads` input as `path` reads it.
pub(crate) fn decode_loads(
    value: &Value,
    path: LoadPath,
) -> Result<DecodedLoads, InputDecodeError> {
    let items = match value {
        Value::List(items) => items,
        Value::Undef => {
            return Err(InputDecodeError::new(
                "loads",
                None,
                DecodeFailure::Unresolved,
            ));
        }
        other => {
            return Err(InputDecodeError::wrong_shape(
                "loads",
                None,
                "List",
                format!("{other:?}"),
            ));
        }
    };
    let mut loads = Vec::with_capacity(items.len());
    let mut omitted = 0;
    for item in items {
        match decode_load(item, path) {
            Ok(load) => loads.push(load),
            Err(err) if err.is_unresolved() => omitted += 1,
            Err(err) => return Err(err),
        }
    }
    Ok(DecodedLoads { loads, omitted })
}

/// One item, as `path` reads it: an `Undef` item, or one with an unresolved
/// position, is `Unresolved`. A kind `path` refuses is refused before any of
/// its fields is read.
fn decode_load(item: &Value, path: LoadPath) -> Result<LoadSpec, InputDecodeError> {
    let data = structure_fields(item, LOAD)?;
    let kind = load_kind(&data.type_name)?;
    Ok(match honoured_kind(path, kind) {
        Ok(AppliedKind::Point) => LoadSpec::Point(PointLoadSpec {
            force: required_field(data, POINT_LOAD, "force", &force_spec())?,
            direction: required_direction(data, POINT_LOAD, "direction")?,
            target: point_load_target(data)?,
        }),
        Ok(AppliedKind::Pressure) => LoadSpec::Pressure(PressureLoadSpec {
            magnitude: required_field(data, PRESSURE_LOAD, "magnitude", &pressure_spec())?,
            face: resolved_or_unresolved(
                decode_optional_target(data, PRESSURE_LOAD, "face")?,
                PRESSURE_LOAD,
                "face",
            )?,
            direction: pressure_direction(data)?,
        }),
        Ok(AppliedKind::Gravity) => LoadSpec::Gravity(GravitySpec {
            magnitude: required_field(data, GRAVITY, "magnitude", &acceleration_spec())?,
            direction: required_direction(data, GRAVITY, "direction")?,
        }),
        Err(owner) => return Err(unsupported_kind(&data.type_name, Some(owner))),
    })
}

/// The kind a load's `type_name` names: a name no stdlib load declares is
/// an `UnsupportedKind`.
fn load_kind(type_name: &str) -> Result<LoadKind, InputDecodeError> {
    table_member(type_name, &LOAD_KINDS).ok_or_else(|| unsupported_kind(type_name, None))
}

fn unsupported_kind(type_name: &str, owner: Option<HonourOwner>) -> InputDecodeError {
    InputDecodeError::new(
        LOAD,
        None,
        DecodeFailure::UnsupportedKind {
            kind: type_name.to_string(),
            owner,
        },
    )
}

/// A `PointLoad`'s undeclared `target`, read only as the resolved handle
/// list the realized-mesh node set reads (or `Undef`, its unresolved form):
/// any other value is not this seam's.
fn point_load_target(data: &StructureInstanceData) -> Result<Option<Target>, InputDecodeError> {
    match data.fields.get("target") {
        Some(Value::List(_) | Value::Undef) => resolved_or_unresolved(
            decode_optional_target(data, POINT_LOAD, "target")?,
            POINT_LOAD,
            "target",
        ),
        _ => Ok(None),
    }
}

/// `target`, with a [`Target::Unresolved`] made the `Unresolved` decode
/// error the loads' Undef policy omits.
fn resolved_or_unresolved(
    target: Option<Target>,
    input: &'static str,
    field: &'static str,
) -> Result<Option<Target>, InputDecodeError> {
    match target {
        Some(Target::Unresolved) => Err(InputDecodeError::new(
            input,
            Some(field),
            DecodeFailure::Unresolved,
        )),
        target => Ok(target),
    }
}

/// `PressureLoad.direction`: a variant outside [`PRESSURE_DIRECTIONS`] is an
/// `UnknownVariant`; the enum's type name is not checked.
fn pressure_direction(data: &StructureInstanceData) -> Result<PressureDirection, InputDecodeError> {
    let (variant, payload) = required_variant_and_payload(data, PRESSURE_LOAD, "direction")?;
    closed_set_member(
        variant,
        PRESSURE_LOAD,
        "direction",
        &PRESSURE_DIRECTIONS,
        &PRESSURE_DIRECTION_NAMES,
    )?(payload)
}

fn normal_direction(_payload: &VariantPayload) -> Result<PressureDirection, InputDecodeError> {
    Ok(PressureDirection::Normal)
}

/// `Fixed { dir }`: an unresolved `dir` is `Unresolved`, and a value that is
/// not a `Direction` is `DatumRefused`, each at `PressureLoad.direction`.
fn fixed_direction(payload: &VariantPayload) -> Result<PressureDirection, InputDecodeError> {
    match payload.iter().find(|(name, _)| name == "dir") {
        Some((_, dir)) => Ok(PressureDirection::Fixed {
            dir: read_direction(dir, PRESSURE_LOAD, Some("direction"))?,
        }),
        None => Err(InputDecodeError::wrong_shape(
            PRESSURE_LOAD,
            Some("direction"),
            "Fixed { dir: Direction }",
            format!("{payload:?}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use reify_core::direction::DIRECTION_MIGRATION_HINT;
    use reify_core::{DiagnosticCode, DimensionVector};
    use reify_ir::{GeometryHandleId, UnitVec3, Value};
    use reify_test_support::values::direction_val;

    use super::*;
    use crate::arg_acceptance::FieldRejection;
    use crate::compute_targets::stdlib_inputs::test_support::{
        assert_one_coded_error, down, fixed_pressure_direction, gravity_load, named_target,
        normal_pressure_direction, point_load, pressure_load,
    };
    use crate::compute_targets::stdlib_inputs::{DecodeFailure, InputDecodeError, Target};
    use crate::compute_targets::{scalar, structure};

    const TARGET: &str = "solve_elastic_static_trampoline";

    /// `items` decoded for the elastic box, the path that honours every
    /// kind but `TractionLoad` and `BodyForce`.
    fn decode(items: Vec<Value>) -> Result<Vec<LoadSpec>, InputDecodeError> {
        decode_loads(&Value::List(items), LoadPath::ElasticBox).map(|decoded| decoded.loads)
    }

    fn newtons(n: f64) -> Value {
        scalar(n, DimensionVector::FORCE)
    }

    fn pascals(p: f64) -> Value {
        scalar(p, DimensionVector::PRESSURE)
    }

    fn g() -> Value {
        scalar(9.81, DimensionVector::ACCELERATION)
    }

    fn some(value: Value) -> Value {
        Value::Option(Some(Box::new(value)))
    }

    fn unit(direction: [f64; 3]) -> UnitVec3 {
        UnitVec3::from_vector(direction).expect("a non-degenerate fixture direction")
    }

    fn point(force: f64, direction: [f64; 3]) -> LoadSpec {
        LoadSpec::Point(PointLoadSpec {
            force,
            direction: unit(direction),
            target: None,
        })
    }

    /// `load` with the undeclared build-time `target` field set to `target`.
    fn with_target(load: Value, target: Value) -> Value {
        let Value::StructureInstance(mut data) = load else {
            unreachable!("the load builders mint a StructureInstance, got {load:?}");
        };
        data.fields.insert("target".to_string(), target);
        Value::StructureInstance(data)
    }

    /// The one decode error of a single-item `loads` list.
    fn decode_err(item: Value) -> InputDecodeError {
        decode(vec![item]).expect_err("the load must be refused")
    }

    fn assert_rejected_at(err: &InputDecodeError, path: &str) {
        assert!(
            matches!(
                &err.failure,
                DecodeFailure::Rejected(FieldRejection { path: got, .. }) if got == path
            ),
            "expected a rejection naming {path}, got {err:?}"
        );
    }

    fn assert_wrong_shape_at(err: &InputDecodeError, input: &str, field: Option<&str>) {
        assert!(
            err.input == input
                && err.field == field
                && matches!(err.failure, DecodeFailure::WrongShape { .. }),
            "expected a WrongShape at {input}.{field:?}, got {err:?}"
        );
    }

    #[test]
    fn each_load_kind_decodes_in_order() {
        let handle = |id| Value::GeometryHandle {
            realization_ref: reify_core::RealizationNodeId::new("TestBody", 0),
            upstream_values_hash: [0u8; 32],
            kernel_handle: Some(GeometryHandleId(id)),
        };
        let tip = with_target(
            point_load(newtons(1000.0), down()),
            Value::List(vec![handle(301)]),
        );
        assert_eq!(
            decode(vec![
                point_load(newtons(1000.0), direction_val(1.0, 0.0, 0.0)),
                pressure_load(
                    pascals(5.0e6),
                    some(named_target("x_max")),
                    normal_pressure_direction()
                ),
                gravity_load(g(), down()),
                tip,
            ]),
            Ok(vec![
                point(1000.0, [1.0, 0.0, 0.0]),
                LoadSpec::Pressure(PressureLoadSpec {
                    magnitude: 5.0e6,
                    face: Some(Target::Named("x_max".into())),
                    direction: PressureDirection::Normal,
                }),
                LoadSpec::Gravity(GravitySpec {
                    magnitude: 9.81,
                    direction: unit([0.0, 0.0, -1.0]),
                }),
                LoadSpec::Point(PointLoadSpec {
                    force: 1000.0,
                    direction: unit([0.0, 0.0, -1.0]),
                    target: Some(Target::Resolved(vec![GeometryHandleId(301)])),
                }),
            ])
        );
    }

    /// The decoder types the face; whether it is applicable is the solver's.
    #[test]
    fn a_pressure_load_with_no_face_decodes_with_no_face() {
        assert_eq!(
            decode(vec![pressure_load(
                pascals(1.0),
                Value::Option(None),
                normal_pressure_direction()
            )]),
            Ok(vec![LoadSpec::Pressure(PressureLoadSpec {
                magnitude: 1.0,
                face: None,
                direction: PressureDirection::Normal,
            })])
        );
    }

    /// D9′: a `Fixed` pressure carries its payload's global direction.
    #[test]
    fn a_fixed_pressure_direction_decodes_its_direction() {
        assert_eq!(
            decode(vec![pressure_load(
                pascals(1.0),
                named_target("x_max"),
                fixed_pressure_direction(direction_val(0.0, 1.0, 0.0)),
            )]),
            Ok(vec![LoadSpec::Pressure(PressureLoadSpec {
                magnitude: 1.0,
                face: Some(Target::Named("x_max".into())),
                direction: PressureDirection::Fixed {
                    dir: unit([0.0, 1.0, 0.0]),
                },
            })])
        );
    }

    /// The magnitude a decoded load carries, whatever its kind.
    fn magnitude_of(load: &LoadSpec) -> f64 {
        match load {
            LoadSpec::Point(point) => point.force,
            LoadSpec::Pressure(pressure) => pressure.magnitude,
            LoadSpec::Gravity(gravity) => gravity.magnitude,
        }
    }

    /// Row B2: a bare number at a dimensioned magnitude is refused, naming
    /// its field and the dimension it needed, while the dimensioned spelling
    /// of the same number reads its SI value.
    #[test]
    fn a_bare_magnitude_is_rejected_naming_its_field() {
        type LoadWithMagnitude = fn(Value) -> Value;
        let loads: [(&str, &str, LoadWithMagnitude, Value); 3] = [
            (
                "PointLoad.force",
                "Force",
                |magnitude| point_load(magnitude, down()),
                newtons(250.0),
            ),
            (
                "PressureLoad.magnitude",
                "Pressure",
                |magnitude| {
                    pressure_load(
                        magnitude,
                        named_target("x_min"),
                        normal_pressure_direction(),
                    )
                },
                pascals(250.0),
            ),
            (
                "Gravity.magnitude",
                "Acceleration",
                |magnitude| gravity_load(magnitude, down()),
                scalar(250.0, DimensionVector::ACCELERATION),
            ),
        ];
        for (path, expected, load, dimensioned) in loads {
            for bare in [Value::Real(250.0), Value::Int(250)] {
                let err = decode_err(load(bare.clone()));
                assert_rejected_at(&err, path);
                let DecodeFailure::Rejected(FieldRejection { rejection, .. }) = &err.failure else {
                    unreachable!("assert_rejected_at checked the variant");
                };
                assert_eq!(rejection.expected, expected, "{path}: {bare:?}");
                assert_one_coded_error(
                    &err.into_failed(TARGET),
                    DiagnosticCode::DimensionedArgRejected,
                    path,
                );
            }
            let decoded = decode(vec![load(dimensioned)]).expect("a dimensioned magnitude reads");
            assert_eq!(
                decoded.iter().map(magnitude_of).collect::<Vec<_>>(),
                [250.0],
                "{path}"
            );
        }
    }

    #[test]
    fn a_direction_decodes_to_the_unit_vector_it_holds() {
        let up = || direction_val(0.0, 1.0, 0.0);
        assert_eq!(
            decode(vec![
                point_load(newtons(1.0), up()),
                gravity_load(g(), up())
            ]),
            Ok(vec![
                point(1.0, [0.0, 1.0, 0.0]),
                LoadSpec::Gravity(GravitySpec {
                    magnitude: 9.81,
                    direction: unit([0.0, 1.0, 0.0]),
                }),
            ])
        );
    }

    #[test]
    fn a_wrong_dimension_magnitude_is_rejected_naming_its_field() {
        let length = || scalar(2.0, DimensionVector::LENGTH);
        assert_rejected_at(&decode_err(point_load(length(), down())), "PointLoad.force");
        assert_rejected_at(
            &decode_err(pressure_load(
                length(),
                named_target("x_max"),
                normal_pressure_direction(),
            )),
            "PressureLoad.magnitude",
        );
        assert_rejected_at(
            &decode_err(gravity_load(length(), down())),
            "Gravity.magnitude",
        );
    }

    /// C3: a raw vector is not a direction. The −Z fallback and the quietly
    /// omitted Undef component are both gone: a raw vector, even one holding
    /// an Undef component, fails the whole decode, naming its field. Which
    /// values the reader refuses is `read_direction`'s own test.
    #[test]
    fn a_direction_that_is_not_a_direction_is_refused_naming_its_field() {
        let not_directions = [
            Value::Vector(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(-1.0)]),
            Value::Vector(vec![Value::Real(1.0), Value::Undef, Value::Real(0.0)]),
        ];
        type LoadWithDirection = fn(Value) -> Value;
        let loads: [(&str, LoadWithDirection); 3] = [
            ("PointLoad", |direction| point_load(newtons(1.0), direction)),
            ("Gravity", |direction| gravity_load(g(), direction)),
            ("PressureLoad", |direction| {
                pressure_load(
                    pascals(1.0),
                    named_target("x_max"),
                    fixed_pressure_direction(direction),
                )
            }),
        ];
        for (input, load) in loads {
            for direction in &not_directions {
                assert_eq!(
                    decode(vec![
                        load(direction.clone()),
                        point_load(newtons(7.0), down())
                    ]),
                    Err(InputDecodeError::new(
                        input,
                        Some("direction"),
                        DecodeFailure::DatumRefused(
                            reify_ir::decode_direction(direction).unwrap_err()
                        ),
                    )),
                    "{input}: {direction:?} must fail the whole decode"
                );
            }
            let path = format!("{input}.direction");
            let outcome = decode_err(load(not_directions[0].clone())).into_failed(TARGET);
            let diagnostic =
                assert_one_coded_error(&outcome, DiagnosticCode::ComputeInputMalformed, &path);
            assert!(
                diagnostic.message.ends_with(DIRECTION_MIGRATION_HINT),
                "{path}: the message ends in the fix hint: {:?}",
                diagnostic.message
            );
        }
    }

    /// PRD D1: ctor lowering fills every declared param, so an absent one is
    /// a malformed hand-built input, never a default restated in Rust.
    #[test]
    fn an_absent_declared_field_is_missing() {
        let cases = [
            (
                structure("PointLoad", vec![("direction", down())]),
                "PointLoad",
                "force",
            ),
            (
                structure("PointLoad", vec![("force", newtons(1.0))]),
                "PointLoad",
                "direction",
            ),
            (
                structure(
                    "PressureLoad",
                    vec![
                        ("face", named_target("x_max")),
                        ("direction", normal_pressure_direction()),
                    ],
                ),
                "PressureLoad",
                "magnitude",
            ),
            (
                structure(
                    "PressureLoad",
                    vec![("magnitude", pascals(1.0)), ("face", named_target("x_max"))],
                ),
                "PressureLoad",
                "direction",
            ),
            (
                structure("Gravity", vec![("direction", down())]),
                "Gravity",
                "magnitude",
            ),
            (
                structure("Gravity", vec![("magnitude", g())]),
                "Gravity",
                "direction",
            ),
        ];
        for (load, input, field) in cases {
            assert_eq!(
                decode_err(load),
                InputDecodeError::missing(input, field),
                "{input}.{field}"
            );
        }
    }

    /// The compiler refuses a variant outside `PressureDirection`, so only a
    /// hand-built load reaches this arm.
    #[test]
    fn a_pressure_direction_outside_the_supported_set_is_an_unknown_variant() {
        let err = decode_err(pressure_load(
            pascals(1.0),
            named_target("x_max"),
            Value::enum_unit("PressureDirection", "Tangential"),
        ));
        assert_eq!(
            err,
            InputDecodeError::new(
                "PressureLoad",
                Some("direction"),
                DecodeFailure::UnknownVariant {
                    got: "Tangential".into(),
                    supported: &["Normal", "Fixed"],
                },
            )
        );
        assert_one_coded_error(
            &err.into_failed(TARGET),
            DiagnosticCode::ComputeInputMalformed,
            "PressureLoad.direction",
        );
    }

    /// Bmig2 (task 5312, D8): the retired `face: "x_max"` String form is a
    /// WrongShape at `PressureLoad.face`, never a silently dropped load.
    #[test]
    fn a_bare_string_pressure_face_is_a_wrong_shape() {
        assert_wrong_shape_at(
            &decode_err(pressure_load(
                pascals(1.0),
                Value::String("x_max".into()),
                normal_pressure_direction(),
            )),
            "PressureLoad",
            Some("face"),
        );
    }

    /// A non-enum direction, the retired `"normal"` String included, is a
    /// WrongShape at `PressureLoad.direction`.
    #[test]
    fn a_pressure_direction_that_is_not_an_enum_is_a_wrong_shape() {
        for direction in [Value::Real(1.0), Value::String("normal".into())] {
            assert_wrong_shape_at(
                &decode_err(pressure_load(
                    pascals(1.0),
                    named_target("x_max"),
                    direction,
                )),
                "PressureLoad",
                Some("direction"),
            );
        }
    }

    #[test]
    fn a_fixed_pressure_direction_without_dir_is_a_wrong_shape() {
        let fixed_without_dir = Value::Enum {
            type_name: "PressureDirection".into(),
            variant: "Fixed".into(),
            payload: vec![],
        };
        assert_wrong_shape_at(
            &decode_err(pressure_load(
                pascals(1.0),
                named_target("x_max"),
                fixed_without_dir,
            )),
            "PressureLoad",
            Some("direction"),
        );
    }

    /// Row B3: no solver path honours a `TractionLoad` or a `BodyForce` yet,
    /// so each path refuses them naming the live owner, structurally and in
    /// the one rendered message.
    #[test]
    fn a_traction_load_or_body_force_is_an_unsupported_kind() {
        for path in [
            LoadPath::ElasticBox,
            LoadPath::ElasticRealized,
            LoadPath::BucklingColumn,
        ] {
            for kind in ["TractionLoad", "BodyForce"] {
                let err = decode_loads(&Value::List(vec![structure(kind, vec![])]), path)
                    .expect_err("the kind is refused");
                let DecodeFailure::UnsupportedKind {
                    kind: got,
                    owner: Some(owner),
                } = &err.failure
                else {
                    panic!("{path:?}: {kind} must be refused naming its owner, got {err:?}");
                };
                assert_eq!(got, kind, "{path:?}");
                assert_eq!(owner.task, 5800, "{path:?}: {kind}");
                let outcome = err.into_failed(TARGET);
                let diagnostic =
                    assert_one_coded_error(&outcome, DiagnosticCode::FeaLoadKindUnsupported, kind);
                assert!(
                    diagnostic.message.ends_with("#5800"),
                    "{path:?}: {kind}: the message cites the owner: {:?}",
                    diagnostic.message
                );
            }
        }
    }

    /// The whole support matrix, one row per (kind, path) cell: `None` is
    /// applied, `Some(task)` refused naming that live owner. A row
    /// `honoured_kind` gains or loses is a one-line change here.
    #[test]
    fn every_load_kind_on_every_path_is_applied_or_refused_naming_its_owner() {
        use LoadPath::{BucklingColumn, ElasticBox, ElasticRealized};
        const PATHS: [LoadPath; 3] = [ElasticBox, ElasticRealized, BucklingColumn];
        let matrix: [(&str, LoadPath, Option<u32>); 15] = [
            ("PointLoad", ElasticBox, None),
            ("PointLoad", ElasticRealized, None),
            ("PointLoad", BucklingColumn, None),
            ("PressureLoad", ElasticBox, None),
            ("PressureLoad", ElasticRealized, Some(5313)),
            ("PressureLoad", BucklingColumn, Some(7081)),
            ("Gravity", ElasticBox, None),
            ("Gravity", ElasticRealized, None),
            ("Gravity", BucklingColumn, Some(7081)),
            ("TractionLoad", ElasticBox, Some(5800)),
            ("TractionLoad", ElasticRealized, Some(5800)),
            ("TractionLoad", BucklingColumn, Some(5800)),
            ("BodyForce", ElasticBox, Some(5800)),
            ("BodyForce", ElasticRealized, Some(5800)),
            ("BodyForce", BucklingColumn, Some(5800)),
        ];
        for (kind, _) in LOAD_KINDS {
            for path in PATHS {
                assert_eq!(
                    matrix
                        .iter()
                        .filter(|(k, p, _)| *k == kind && *p == path)
                        .count(),
                    1,
                    "the matrix has exactly one {kind} on {path:?} row"
                );
            }
        }
        let well_formed = |kind: &str| match kind {
            "PointLoad" => point_load(newtons(1.0), down()),
            "PressureLoad" => pressure_load(
                pascals(1.0),
                named_target("x_max"),
                normal_pressure_direction(),
            ),
            "Gravity" => gravity_load(g(), down()),
            refused => structure(refused, vec![]),
        };
        let decoded_kind = |load: &LoadSpec| match load {
            LoadSpec::Point(_) => "PointLoad",
            LoadSpec::Pressure(_) => "PressureLoad",
            LoadSpec::Gravity(_) => "Gravity",
        };
        for (kind, path, owner) in matrix {
            let decoded = decode_loads(&Value::List(vec![well_formed(kind)]), path);
            match owner {
                None => {
                    let loads = decoded
                        .unwrap_or_else(|err| panic!("{kind} on {path:?} is applied, got {err:?}"))
                        .loads;
                    assert_eq!(
                        loads.iter().map(decoded_kind).collect::<Vec<_>>(),
                        [kind],
                        "{kind} on {path:?}"
                    );
                }
                Some(task) => assert_eq!(
                    decoded,
                    Err(unsupported_kind(
                        kind,
                        Some(HonourOwner {
                            on: path.on(),
                            task
                        })
                    )),
                    "{kind} on {path:?} is refused naming #{task}"
                ),
            }
        }
    }

    /// A realized mesh cannot apply a PressureLoad yet, so that path refuses
    /// it naming the live owner, while the elastic box decodes it.
    #[test]
    fn a_pressure_load_is_refused_on_a_realized_mesh_naming_its_owner() {
        let pressure = || {
            pressure_load(
                pascals(1.0e6),
                named_target("x_max"),
                normal_pressure_direction(),
            )
        };
        let err = decode_loads(&Value::List(vec![pressure()]), LoadPath::ElasticRealized)
            .expect_err("a realized mesh refuses the pressure");
        assert!(
            matches!(
                &err.failure,
                DecodeFailure::UnsupportedKind {
                    kind,
                    owner: Some(HonourOwner { task: 5313, .. }),
                } if kind == "PressureLoad"
            ),
            "{err:?}"
        );
        assert!(
            decode(vec![pressure()]).is_ok(),
            "the elastic box decodes it"
        );
    }

    #[test]
    fn a_non_list_loads_is_a_wrong_shape() {
        let err = decode_loads(&point_load(newtons(1.0), down()), LoadPath::ElasticBox)
            .expect_err("not a list");
        assert_wrong_shape_at(&err, "loads", None);
    }

    /// Undef in, Undef out: an unresolved `loads` list is the quiet `Failed`,
    /// exactly as an unresolved `supports` list is.
    #[test]
    fn an_undef_loads_list_is_unresolved() {
        let err = decode_loads(&Value::Undef, LoadPath::ElasticBox)
            .expect_err("an Undef list has no loads");
        assert!(err.is_unresolved(), "{err:?}");
        assert_eq!(
            err,
            InputDecodeError::new("loads", None, DecodeFailure::Unresolved)
        );
    }

    /// dimension-checked-readers decision 2 / row B6, #7793 question 2: an
    /// unresolved read position omits its whole load, quietly. A direction
    /// is unresolved only as a whole: a `Direction` has no partial component.
    #[test]
    fn a_load_with_any_unresolved_position_is_omitted_quietly() {
        let unresolved = [
            Value::Undef,
            point_load(Value::Undef, down()),
            point_load(newtons(1.0), Value::Undef),
            with_target(point_load(newtons(1.0), down()), Value::Undef),
            pressure_load(
                Value::Undef,
                named_target("x_max"),
                normal_pressure_direction(),
            ),
            pressure_load(pascals(1.0), Value::Undef, normal_pressure_direction()),
            pressure_load(pascals(1.0), named_target("x_max"), Value::Undef),
            pressure_load(
                pascals(1.0),
                named_target("x_max"),
                fixed_pressure_direction(Value::Undef),
            ),
            gravity_load(Value::Undef, down()),
            gravity_load(g(), Value::Undef),
        ];
        for load in unresolved {
            assert_eq!(
                decode_loads(
                    &Value::List(vec![load.clone(), point_load(newtons(7.0), down())]),
                    LoadPath::ElasticBox
                ),
                Ok(DecodedLoads {
                    loads: vec![point(7.0, [0.0, 0.0, -1.0])],
                    omitted: 1,
                }),
                "{load:?} must be omitted, and counted, and its neighbour kept"
            );
        }
    }

    /// A kind no stdlib load declares, a misspelt one included, fails the
    /// whole decode naming it: a load is never dropped for being
    /// unrecognised.
    #[test]
    fn an_unknown_load_kind_is_an_unsupported_kind() {
        let err = decode(vec![
            structure("PointLaod", vec![("force", newtons(1.0))]),
            point_load(newtons(7.0), down()),
        ])
        .expect_err("an unknown kind fails the decode");
        assert_eq!(
            err,
            InputDecodeError::new(
                "Load",
                None,
                DecodeFailure::UnsupportedKind {
                    kind: "PointLaod".into(),
                    owner: None,
                },
            )
        );
        assert_one_coded_error(
            &err.into_failed(TARGET),
            DiagnosticCode::FeaLoadKindUnsupported,
            "PointLaod",
        );
    }

    /// A defined item that is not a structure is no load: it fails the whole
    /// decode. An `Undef` item is omitted instead, as
    /// `a_load_with_any_unresolved_position_is_omitted_quietly` pins.
    #[test]
    fn a_non_structure_load_item_is_not_a_structure() {
        let err = decode(vec![Value::Real(1.0), point_load(newtons(7.0), down())])
            .expect_err("a non-structure item fails the decode");
        assert_eq!(
            err,
            InputDecodeError::not_a_structure("Load", None, &Value::Real(1.0))
        );
        assert_one_coded_error(
            &err.into_failed(TARGET),
            DiagnosticCode::ComputeInputMalformed,
            "Load",
        );
    }

    /// The undeclared `target` seam (task 4092) is read only as the resolved
    /// handle list the realized-mesh node set reads.
    #[test]
    fn a_point_load_target_that_is_not_a_handle_list_is_no_target() {
        let named = with_target(point_load(newtons(1.0), down()), named_target("tip"));
        assert_eq!(decode(vec![named]), Ok(vec![point(1.0, [0.0, 0.0, -1.0])]));
    }
}
