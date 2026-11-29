//! The `ModalOptions` and `BucklingOptions` decoders, one per consuming read
//! set (PRD C1 inv 5):
//!
//! - [`ModalOptions`]: what `modal_analysis`, the FEA free-vibration solve,
//!   reads: all eight params;
//! - [`MechanismModalOptions`]: what the mechanism modal solve reads:
//!   `n_modes`, `shift_frequency` and `damping`;
//! - [`BucklingOptions`]: what `solver::buckling` reads: all seven params.
//!
//! #7079 and #7084 attach their declaration of each read set here.
//!
//! Every field declared with a default is read as declared, and none falls
//! back to a value restated from the `.ri`: an absent one is `Missing`.
//!
//! The three `ModalOptions` params declared WITHOUT a default keep their
//! absent semantics, because a ctor that omits one drops the field (#7874)
//! and the stdlib's own `ModalOptions()` reaches the solvers that way:
//! - `damping` absent, `Undef` or not a structure is [`DampingKind::Absent`];
//! - `boundary_conditions` absent is no supports;
//! - `reference_direction` absent, `Undef`, not a `Vector3` or of zero norm is
//!   [`SLENDER_BEAM_BENDING_AXIS`].
//!
//! #7874 declares their defaults, after which each absence is `Missing`.
//!
//! Undef policy (ruling R5 B1; PRD `dimension-checked-readers.md` decision 2
//! / row B6): every other position, the options value included, is
//! `Unresolved` on `Undef`, so a trampoline fails quietly through `into_failed`.

use reify_ir::{StructureInstanceData, Value};
use reify_solver_elastic::ElementOrder;
use reify_stdlib::modal::free_vibration::frequency_hz_to_eigenvalue;

use super::{
    DecodeStdlibInput, InputDecodeError, SupportSpec, closed_set_member, decode_supports,
    read_vec3, required_bool, required_enum, required_field, required_field_or_bare,
    required_finite_field, required_positive_count, required_string, spellings_of,
};
use crate::arg_acceptance::{dimensionless_spec, frequency_spec, time_spec};

const MODAL: &str = "ModalOptions";
const BUCKLING: &str = "BucklingOptions";

/// The `.ri` spelling of each [`ElementOrder`]: the one statement of that fact.
const ELEMENT_ORDERS: [(&str, ElementOrder); 2] =
    [("P1", ElementOrder::P1), ("P2", ElementOrder::P2)];

const ELEMENT_ORDER_NAMES: [&str; ELEMENT_ORDERS.len()] = spellings_of(&ELEMENT_ORDERS);

/// The transverse direction a slender beam bends in: the participation
/// direction when the author gives no usable `reference_direction`. It is not
/// a declared default, since `reference_direction` declares none (#7874).
pub(crate) const SLENDER_BEAM_BENDING_AXIS: [f64; 3] = [0.0, 0.0, 1.0];

/// The `ModalOptions` params the FEA free-vibration solve reads, in SI.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModalOptions {
    pub(crate) n_modes: usize,
    pub(crate) tol: f64,
    pub(crate) max_iters: usize,
    pub(crate) shift_frequency_hz: f64,
    /// The shift in eigenvalue (λ) space, the space the eigensolver works in:
    /// the one Hz → λ crossing (INV-AD-4).
    pub(crate) sigma: f64,
    pub(crate) element_order: ElementOrder,
    /// A unit vector.
    pub(crate) reference_direction: [f64; 3],
    pub(crate) damping: DampingKind,
    /// The `damping` field as given, which `ModalResult.damping` echoes.
    pub(crate) damping_echo: Value,
    pub(crate) boundary_conditions: Vec<SupportSpec>,
    /// The `boundary_conditions` field as given, which
    /// `ModalResult.boundary_conditions` echoes.
    pub(crate) boundary_conditions_echo: Value,
}

impl DecodeStdlibInput for ModalOptions {
    const STRUCTURE: &'static str = MODAL;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        let ShiftFrequency { hz, sigma } = shift_frequency(data)?;
        let Damping { kind, echo } = damping(data)?;
        let (boundary_conditions, boundary_conditions_echo) = boundary_conditions(data)?;
        Ok(ModalOptions {
            n_modes: positive_count(data, MODAL, "n_modes")?,
            tol: tolerance(data, MODAL)?,
            max_iters: positive_count(data, MODAL, "max_iters")?,
            shift_frequency_hz: hz,
            sigma,
            element_order: element_order(data, MODAL)?,
            reference_direction: reference_direction(data)?,
            damping: kind,
            damping_echo: echo,
            boundary_conditions,
            boundary_conditions_echo,
        })
    }
}

/// The `ModalOptions` params the mechanism modal solve reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MechanismModalOptions {
    pub(crate) n_modes: usize,
    pub(crate) shift_frequency_hz: f64,
    pub(crate) damping: DampingKind,
    /// The `damping` field as given, which `ModalResult.damping` echoes.
    pub(crate) damping_echo: Value,
}

impl DecodeStdlibInput for MechanismModalOptions {
    const STRUCTURE: &'static str = MODAL;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        let Damping { kind, echo } = damping(data)?;
        Ok(MechanismModalOptions {
            n_modes: positive_count(data, MODAL, "n_modes")?,
            shift_frequency_hz: shift_frequency(data)?.hz,
            damping: kind,
            damping_echo: echo,
        })
    }
}

/// The buckling eigensolve strategy `BucklingOptions.mode` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BucklingMode {
    ShiftInvert,
    Dense,
    LanczosNoShift,
}

/// The `.ri` spelling of each [`BucklingMode`]: the one statement of that fact.
const BUCKLING_MODES: [(&str, BucklingMode); 3] = [
    ("shift_invert", BucklingMode::ShiftInvert),
    ("dense", BucklingMode::Dense),
    ("lanczos_no_shift", BucklingMode::LanczosNoShift),
];

const BUCKLING_MODE_NAMES: [&str; BUCKLING_MODES.len()] = spellings_of(&BUCKLING_MODES);

impl BucklingMode {
    /// How the `.ri` spells this mode.
    pub(crate) fn spelling(self) -> &'static str {
        BUCKLING_MODES
            .iter()
            .find(|(_, mode)| *mode == self)
            .map(|(spelling, _)| *spelling)
            .expect("BUCKLING_MODES lists every BucklingMode")
    }
}

/// The `BucklingOptions` params `solver::buckling` reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BucklingOptions {
    pub(crate) n_modes: usize,
    pub(crate) tol: f64,
    pub(crate) max_iters: usize,
    pub(crate) element_order: ElementOrder,
    pub(crate) mode: BucklingMode,
    /// The dimensionless load-multiplier shift.
    pub(crate) sigma: f64,
    pub(crate) auto_dense: bool,
}

impl DecodeStdlibInput for BucklingOptions {
    const STRUCTURE: &'static str = BUCKLING;

    fn decode_fields(data: &StructureInstanceData) -> Result<Self, InputDecodeError> {
        Ok(BucklingOptions {
            n_modes: positive_count(data, BUCKLING, "n_modes")?,
            tol: tolerance(data, BUCKLING)?,
            max_iters: positive_count(data, BUCKLING, "max_iters")?,
            element_order: element_order(data, BUCKLING)?,
            mode: closed_set_member(
                required_string(data, BUCKLING, "mode")?,
                BUCKLING,
                "mode",
                &BUCKLING_MODES,
                &BUCKLING_MODE_NAMES,
            )?,
            sigma: required_field(data, BUCKLING, "sigma", &dimensionless_spec())?,
            auto_dense: required_bool(data, BUCKLING, "auto_dense")?,
        })
    }
}

/// A count whose declaration constrains it `> 0`.
fn positive_count(
    data: &StructureInstanceData,
    input: &'static str,
    key: &'static str,
) -> Result<usize, InputDecodeError> {
    required_positive_count(data, input, key).map(|count| count as usize)
}

/// The eigensolver tolerance, a finite ratio its declaration constrains
/// `> 0`.
fn tolerance(data: &StructureInstanceData, input: &'static str) -> Result<f64, InputDecodeError> {
    const KEY: &str = "tol";
    let tol = required_finite_field(data, input, KEY, &dimensionless_spec())?;
    if tol > 0.0 {
        Ok(tol)
    } else {
        Err(InputDecodeError::wrong_shape(
            input,
            Some(KEY),
            "a positive number",
            tol.to_string(),
        ))
    }
}

fn element_order(
    data: &StructureInstanceData,
    input: &'static str,
) -> Result<ElementOrder, InputDecodeError> {
    required_enum(
        data,
        input,
        "element_order",
        &ELEMENT_ORDERS,
        &ELEMENT_ORDER_NAMES,
    )
}

/// `ModalOptions.shift_frequency` in Hz and in eigenvalue space.
struct ShiftFrequency {
    hz: f64,
    sigma: f64,
}

/// `ModalOptions.shift_frequency`, a `Frequency` whose eigenvalue
/// λ = (2π·f)² must be finite, or it would poison `K − σM`. A bare number or
/// an angular rate is not Hz, so it is refused rather than read as one.
fn shift_frequency(data: &StructureInstanceData) -> Result<ShiftFrequency, InputDecodeError> {
    const KEY: &str = "shift_frequency";
    let hz = required_field(data, MODAL, KEY, &frequency_spec())?;
    let sigma = frequency_hz_to_eigenvalue(hz);
    if sigma.is_finite() {
        Ok(ShiftFrequency { hz, sigma })
    } else {
        Err(InputDecodeError::wrong_shape(
            MODAL,
            Some(KEY),
            "a frequency whose eigenvalue (2π·f)² is finite",
            hz.to_string(),
        ))
    }
}

/// `ModalOptions.damping`, classified, and as given.
struct Damping {
    kind: DampingKind,
    echo: Value,
}

fn damping(data: &StructureInstanceData) -> Result<Damping, InputDecodeError> {
    let echo = data.fields.get("damping").cloned().unwrap_or(Value::Undef);
    Ok(Damping {
        kind: classify_descriptor(&echo)?,
        echo,
    })
}

/// `ModalOptions.boundary_conditions`, decoded, and as given: absent is no
/// supports.
fn boundary_conditions(
    data: &StructureInstanceData,
) -> Result<(Vec<SupportSpec>, Value), InputDecodeError> {
    match data.fields.get("boundary_conditions") {
        None => Ok((Vec::new(), Value::List(Vec::new()))),
        Some(supports) => Ok((decode_supports(supports)?, supports.clone())),
    }
}

/// `ModalOptions.reference_direction`, normalized. A component of the wrong
/// dimension is refused; a direction that is not a three-component vector, or
/// has zero norm, is [`SLENDER_BEAM_BENDING_AXIS`].
fn reference_direction(data: &StructureInstanceData) -> Result<[f64; 3], InputDecodeError> {
    const KEY: &str = "reference_direction";
    let raw = match data.fields.get(KEY) {
        Some(direction @ Value::Vector(components)) if components.len() == 3 => {
            read_vec3(direction, MODAL, Some(KEY), &dimensionless_spec())?
        }
        _ => return Ok(SLENDER_BEAM_BENDING_AXIS),
    };
    let norm = raw
        .iter()
        .map(|component| component * component)
        .sum::<f64>()
        .sqrt();
    Ok(if norm > 0.0 {
        raw.map(|component| component / norm)
    } else {
        SLENDER_BEAM_BENDING_AXIS
    })
}

/// How a `DampingDescriptor` value classifies against the refinements this
/// trampoline implements.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DampingKind {
    /// No `damping` field, or an `Undef` or non-structure one. Undamped, and
    /// silent: the caller declared no damping intent.
    Absent,
    /// An explicit `NoDamping` marker. Undamped, and silent: the caller
    /// declared an undamped model and got one. Kept distinct from [`Self::Absent`]
    /// because the two are different author intents even though both give ζ = 0.
    NoDamping,
    /// `RayleighDamping { alpha, beta }` — ζ_i = (α + β·ω_i²)/(2·ω_i).
    Rayleigh { alpha: f64, beta: f64 },
    /// `MaterialDamping { extra }` — selects the MODAL-STRAIN-ENERGY value
    /// source for `Mode.damping_ratio` (task #6878). The closed form and its
    /// derivation are owned by `structure def MaterialDamping`
    /// (`crates/reify-compiler/stdlib/modal_analysis.ri`) and PRD §C5; the
    /// near-zero-ω floor is owned by `total_damping_ratio`. This variant only
    /// SELECTS the value source — it neither evaluates it nor floors it — so
    /// neither is restated here.
    ///
    /// `extra` is the classified ADDITIVE companion descriptor, carried rather
    /// than pre-flattened to an `(α, β)` pair: the stdlib types that slot as the
    /// trait `DampingDescriptor`, so it accepts refinements this trampoline does
    /// not implement, and flattening would lose the difference between "the
    /// author declared no companion" and "the author declared one we dropped"
    /// (INV-SF-3, the same lossy-view defect #6875 split this classifier out
    /// of the old `(α, β)`-only read to fix).
    ///
    /// ζ_material is deliberately NOT carried here. This classifier only ever
    /// sees a `ModalOptions` value, and the loss factor η lives on the
    /// MATERIAL (`trait Damped { param loss_factor : Real }`,
    /// `crates/reify-compiler/stdlib/materials_fea.ri`, task #6877) — it is read
    /// separately by the producer via `modal_ops::extract_loss_factor`. Putting
    /// η in this variant would require the classifier to take an input it has
    /// no business knowing about.
    Material { extra: Box<DampingKind> },
    /// A `DampingDescriptor` refinement this trampoline does not implement,
    /// carrying its runtime `type_name` so the producer can name it in a
    /// diagnostic instead of silently substituting zero (INV-SF-3).
    Unsupported(String),
}

/// Classify a `DampingDescriptor` VALUE (not the options wrapping it).
///
/// The discriminator is the runtime `type_name`, matching the SIR-α nominal
/// type-tag the structure-defs document. A non-`StructureInstance` value —
/// including `Value::Undef` — classifies as [`DampingKind::Absent`], which is
/// what makes a malformed or defaulted-away descriptor silent rather than an
/// invented `NoDamping`.
///
/// This is the single extension point: a new descriptor adds ONE arm here and
/// both the FEA (`run_modal_analysis`) and mechanism (`run_mechanism_modal`)
/// producers inherit it — neither may re-implement the type-name match. The
/// damped-modal-bonded-heterogeneous PRD's `MaterialDamping` has LANDED as
/// exactly that one arm (task #6878).
///
/// The fn is RECURSIVE by design: `MaterialDamping.extra` is itself a
/// `DampingDescriptor`, so it is classified by this same code. That is what
/// guarantees a descriptor added here is automatically understood in `extra`
/// position too, rather than needing a second, drifting match.
///
/// `RayleighDamping`'s `alpha : Frequency` and `beta : Time` are required, and
/// read under the transitional bare rule (`accept_field_or_bare`): a legacy
/// bare number still reads as SI, a wrong dimension is refused.
pub(crate) fn classify_descriptor(val: &Value) -> Result<DampingKind, InputDecodeError> {
    let Value::StructureInstance(descriptor) = val else {
        return Ok(DampingKind::Absent);
    };
    Ok(match descriptor.type_name.as_str() {
        "RayleighDamping" => DampingKind::Rayleigh {
            alpha: required_field_or_bare(
                descriptor,
                "RayleighDamping",
                "alpha",
                &frequency_spec(),
            )?,
            beta: required_field_or_bare(descriptor, "RayleighDamping", "beta", &time_spec())?,
        },
        "NoDamping" => DampingKind::NoDamping,
        // Task #6878. A missing / `Value::Undef` `extra` recurses to `Absent`
        // through the guard above: the stdlib default
        // (`param extra : DampingDescriptor = NoDamping()`) means a value that
        // came through the author surface always supplies `NoDamping`, but the
        // trampoline must not ASSUME a well-formed value and invent a default
        // it never saw.
        "MaterialDamping" => DampingKind::Material {
            extra: Box::new(classify_descriptor(
                descriptor.fields.get("extra").unwrap_or(&Value::Undef),
            )?),
        },
        other => DampingKind::Unsupported(other.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;
    use reify_ir::{StructureInstanceData, StructureTypeId, Value};
    use reify_solver_elastic::{ElementOrder, SupportKind};
    use reify_stdlib::modal::free_vibration::frequency_hz_to_eigenvalue;
    use reify_test_support::stdlib_defaults::{
        stdlib_default_instance, with_fields, without_field,
    };

    use super::super::test_support::{fixed_support, named_target};
    use super::super::{DecodeFailure, DecodeStdlibInput, InputDecodeError, Target};
    use super::{
        BucklingMode, BucklingOptions, DampingKind, MechanismModalOptions, ModalOptions,
        SLENDER_BEAM_BENDING_AXIS,
    };
    use crate::arg_acceptance::FieldRejection;
    use crate::compute_targets::scalar;

    const MODAL: &str = "ModalOptions";
    const BUCKLING: &str = "BucklingOptions";

    fn struct_instance(type_name: &str, fields: Vec<(&str, Value)>) -> Value {
        Value::StructureInstance(Box::new(StructureInstanceData {
            type_id: StructureTypeId(u32::MAX),
            type_name: type_name.to_string(),
            version: 1,
            fields: fields
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        }))
    }

    fn no_damping() -> Value {
        struct_instance("NoDamping", vec![])
    }

    /// `RayleighDamping { alpha, beta }` with dimensioned fields, as the
    /// stdlib declares them.
    fn rayleigh_damping(alpha: f64, beta: f64) -> Value {
        struct_instance(
            "RayleighDamping",
            vec![
                ("alpha", scalar(alpha, DimensionVector::FREQUENCY)),
                ("beta", scalar(beta, DimensionVector::TIME)),
            ],
        )
    }

    fn vector(x: f64, y: f64, z: f64) -> Value {
        Value::Vector(vec![Value::Real(x), Value::Real(y), Value::Real(z)])
    }

    fn hz(f: f64) -> Value {
        scalar(f, DimensionVector::FREQUENCY)
    }

    fn supports() -> Value {
        Value::List(vec![fixed_support(named_target("x_min"))])
    }

    /// `ModalOptions()` with the three defaultless params supplied, as an
    /// author must until #7874 declares their defaults.
    fn modal() -> Value {
        with_fields(
            stdlib_default_instance(MODAL),
            &[
                ("damping", no_damping()),
                ("reference_direction", vector(0.0, 0.0, 1.0)),
                ("boundary_conditions", supports()),
            ],
        )
    }

    fn modal_with(key: &str, field: Value) -> Value {
        with_fields(modal(), &[(key, field)])
    }

    fn buckling() -> Value {
        stdlib_default_instance(BUCKLING)
    }

    fn buckling_with(key: &str, field: Value) -> Value {
        with_fields(buckling(), &[(key, field)])
    }

    fn at(input: &'static str, key: &'static str, failure: DecodeFailure) -> InputDecodeError {
        InputDecodeError::new(input, Some(key), failure)
    }

    fn assert_wrong_shape_at<T: std::fmt::Debug>(
        decoded: Result<T, InputDecodeError>,
        input: &str,
        key: &str,
    ) {
        match decoded {
            Err(InputDecodeError {
                input: got_input,
                field: Some(field),
                failure: DecodeFailure::WrongShape { .. },
            }) => assert_eq!((got_input, field), (input, key)),
            other => panic!("expected WrongShape at {input}.{key}, got {other:?}"),
        }
    }

    fn assert_rejected_at<T: std::fmt::Debug>(decoded: Result<T, InputDecodeError>, path: &str) {
        match decoded {
            Err(InputDecodeError {
                failure: DecodeFailure::Rejected(FieldRejection { path: got, .. }),
                ..
            }) => assert_eq!(got, path),
            other => panic!("expected Rejected at {path}, got {other:?}"),
        }
    }

    fn modal_decoded(options: &Value) -> ModalOptions {
        ModalOptions::decode(options).expect("these ModalOptions decode")
    }

    fn damping_of(options: &Value) -> DampingKind {
        modal_decoded(options).damping
    }

    // ── (a) the ctor-built instances decode, and a spelled field reaches it ──

    #[test]
    fn the_ctor_built_instances_decode_through_every_decoder() {
        ModalOptions::decode(&modal()).expect("ModalOptions() decodes");
        MechanismModalOptions::decode(&modal()).expect("ModalOptions() decodes for a mechanism");
        BucklingOptions::decode(&buckling()).expect("BucklingOptions() decodes");
    }

    #[test]
    fn a_spelled_modal_field_is_what_the_decode_reads() {
        let options = with_fields(
            modal(),
            &[
                ("n_modes", Value::Int(7)),
                ("tol", Value::Real(1e-7)),
                ("max_iters", Value::Int(50)),
                ("shift_frequency", hz(100.0)),
                ("element_order", Value::enum_unit("ElementOrder", "P2")),
            ],
        );
        let decoded = modal_decoded(&options);
        assert_eq!(
            (decoded.n_modes, decoded.tol, decoded.max_iters),
            (7, 1e-7, 50)
        );
        assert_eq!(decoded.shift_frequency_hz, 100.0);
        assert_eq!(decoded.sigma, frequency_hz_to_eigenvalue(100.0));
        assert_eq!(decoded.element_order, ElementOrder::P2);

        let mechanism = MechanismModalOptions::decode(&options).expect("decodes");
        assert_eq!(
            (mechanism.n_modes, mechanism.shift_frequency_hz),
            (7, 100.0)
        );
    }

    #[test]
    fn a_spelled_buckling_field_is_what_the_decode_reads() {
        let options = with_fields(
            buckling(),
            &[
                ("n_modes", Value::Int(3)),
                ("tol", Value::Real(1e-6)),
                ("max_iters", Value::Int(40)),
                ("element_order", Value::enum_unit("ElementOrder", "P2")),
                ("mode", Value::String("dense".to_string())),
                ("sigma", Value::Real(0.5)),
                ("auto_dense", Value::Bool(false)),
            ],
        );
        let decoded = BucklingOptions::decode(&options).expect("decodes");
        assert_eq!(
            (decoded.n_modes, decoded.tol, decoded.max_iters),
            (3, 1e-6, 40)
        );
        assert_eq!(decoded.element_order, ElementOrder::P2);
        assert_eq!(decoded.mode, BucklingMode::Dense);
        assert_eq!(decoded.sigma, 0.5);
        assert!(!decoded.auto_dense);
    }

    #[test]
    fn every_buckling_mode_spelling_round_trips() {
        for mode in [
            BucklingMode::ShiftInvert,
            BucklingMode::Dense,
            BucklingMode::LanczosNoShift,
        ] {
            let options = buckling_with("mode", Value::String(mode.spelling().to_string()));
            assert_eq!(
                BucklingOptions::decode(&options).map(|decoded| decoded.mode),
                Ok(mode)
            );
        }
    }

    // ── (b) an absent declared-with-default param is Missing ────────────────

    #[test]
    fn modal_options_reads_fields_and_an_absent_knob_is_missing() {
        for key in [
            "n_modes",
            "tol",
            "max_iters",
            "shift_frequency",
            "element_order",
        ] {
            assert_eq!(
                ModalOptions::decode(&without_field(modal(), key)).map(|_| ()),
                Err(at(MODAL, key, DecodeFailure::Missing)),
                "{key}"
            );
        }
        for key in ["n_modes", "shift_frequency"] {
            assert_eq!(
                MechanismModalOptions::decode(&without_field(modal(), key)).map(|_| ()),
                Err(at(MODAL, key, DecodeFailure::Missing)),
                "mechanism {key}"
            );
        }
    }

    #[test]
    fn every_absent_param_the_buckling_solve_reads_is_missing() {
        for key in [
            "n_modes",
            "tol",
            "max_iters",
            "element_order",
            "mode",
            "sigma",
            "auto_dense",
        ] {
            assert_eq!(
                BucklingOptions::decode(&without_field(buckling(), key)).map(|_| ()),
                Err(at(BUCKLING, key, DecodeFailure::Missing)),
                "{key}"
            );
        }
    }

    #[test]
    fn undef_options_are_unresolved() {
        for (decoded, input) in [
            (ModalOptions::decode(&Value::Undef).map(|_| ()), MODAL),
            (
                MechanismModalOptions::decode(&Value::Undef).map(|_| ()),
                MODAL,
            ),
            (BucklingOptions::decode(&Value::Undef).map(|_| ()), BUCKLING),
        ] {
            assert_eq!(
                decoded,
                Err(InputDecodeError::new(
                    input,
                    None,
                    DecodeFailure::Unresolved
                ))
            );
        }
        assert_eq!(
            ModalOptions::decode(&modal_with("tol", Value::Undef)).map(|_| ()),
            Err(at(MODAL, "tol", DecodeFailure::Unresolved))
        );
    }

    // ── (c) a value its declaration's constraint refuses is refused ─────────

    #[test]
    fn a_zero_count_is_a_wrong_shape() {
        for key in ["n_modes", "max_iters"] {
            assert_wrong_shape_at(
                ModalOptions::decode(&modal_with(key, Value::Int(0))),
                MODAL,
                key,
            );
            assert_wrong_shape_at(
                BucklingOptions::decode(&buckling_with(key, Value::Int(0))),
                BUCKLING,
                key,
            );
        }
    }

    #[test]
    fn a_non_positive_or_non_finite_tol_is_a_wrong_shape() {
        for tol in [0.0, -1.0, f64::NAN] {
            assert_wrong_shape_at(
                ModalOptions::decode(&modal_with("tol", Value::Real(tol))),
                MODAL,
                "tol",
            );
            assert_wrong_shape_at(
                BucklingOptions::decode(&buckling_with("tol", Value::Real(tol))),
                BUCKLING,
                "tol",
            );
        }
    }

    #[test]
    fn an_int_spelled_tol_reads_as_its_value() {
        assert_eq!(
            ModalOptions::decode(&modal_with("tol", Value::Int(1))).map(|decoded| decoded.tol),
            Ok(1.0)
        );
        assert_eq!(
            BucklingOptions::decode(&buckling_with("tol", Value::Int(1)))
                .map(|decoded| decoded.tol),
            Ok(1.0)
        );
    }

    #[test]
    fn an_unknown_element_order_names_both_orders() {
        let p3 = Value::enum_unit("ElementOrder", "P3");
        let unknown = DecodeFailure::UnknownVariant {
            got: "P3".into(),
            supported: &["P1", "P2"],
        };
        assert_eq!(
            ModalOptions::decode(&modal_with("element_order", p3.clone())).map(|_| ()),
            Err(at(MODAL, "element_order", unknown.clone()))
        );
        assert_eq!(
            BucklingOptions::decode(&buckling_with("element_order", p3)).map(|_| ()),
            Err(at(BUCKLING, "element_order", unknown))
        );
    }

    #[test]
    fn an_unknown_buckling_mode_names_the_three_modes() {
        assert_eq!(
            BucklingOptions::decode(&buckling_with("mode", Value::String("bogus".into())))
                .map(|_| ()),
            Err(at(
                BUCKLING,
                "mode",
                DecodeFailure::UnknownVariant {
                    got: "bogus".into(),
                    supported: &["shift_invert", "dense", "lanczos_no_shift"],
                }
            ))
        );
        assert_wrong_shape_at(
            BucklingOptions::decode(&buckling_with("mode", Value::Bool(true))),
            BUCKLING,
            "mode",
        );
    }

    #[test]
    fn a_dimensioned_buckling_sigma_is_rejected() {
        assert_rejected_at(
            BucklingOptions::decode(&buckling_with(
                "sigma",
                scalar(1.0, DimensionVector::PRESSURE),
            )),
            "BucklingOptions.sigma",
        );
    }

    // ── (d) shift_frequency is a finite Hz scalar whose λ is finite ─────────

    #[test]
    fn a_hz_shift_frequency_reads_as_its_eigenvalue() {
        for (f, expected) in [
            (300.0, frequency_hz_to_eigenvalue(300.0)),
            (0.0, 0.0),
            // Squaring erases the sign.
            (-300.0, frequency_hz_to_eigenvalue(300.0)),
        ] {
            let decoded = modal_decoded(&modal_with("shift_frequency", hz(f)));
            assert_eq!((decoded.shift_frequency_hz, decoded.sigma), (f, expected));
        }
    }

    #[test]
    fn a_shift_frequency_that_is_not_hz_is_rejected() {
        for shift in [
            scalar(300.0, DimensionVector::ANGULAR_VELOCITY),
            scalar(1.5, DimensionVector::DIMENSIONLESS),
            Value::Real(2.5),
            Value::Int(2),
        ] {
            assert_rejected_at(
                ModalOptions::decode(&modal_with("shift_frequency", shift.clone())),
                "ModalOptions.shift_frequency",
            );
            assert_rejected_at(
                MechanismModalOptions::decode(&modal_with("shift_frequency", shift)),
                "ModalOptions.shift_frequency",
            );
        }
    }

    #[test]
    fn a_shift_frequency_whose_eigenvalue_is_not_finite_is_a_wrong_shape() {
        for f in [1e200, f64::INFINITY, f64::NAN] {
            assert_wrong_shape_at(
                ModalOptions::decode(&modal_with("shift_frequency", hz(f))),
                MODAL,
                "shift_frequency",
            );
        }
    }

    // ── (e) the three defaultless params keep their absent semantics ────────

    #[test]
    fn an_absent_or_undef_damping_is_absent_and_echoes_what_was_there() {
        let absent = modal_decoded(&without_field(modal(), "damping"));
        assert_eq!(absent.damping, DampingKind::Absent);
        assert_eq!(absent.damping_echo, Value::Undef);
        let undef = modal_decoded(&modal_with("damping", Value::Undef));
        assert_eq!(undef.damping, DampingKind::Absent);
        let mechanism =
            MechanismModalOptions::decode(&without_field(modal(), "damping")).expect("decodes");
        assert_eq!(mechanism.damping, DampingKind::Absent);
        assert_eq!(mechanism.damping_echo, Value::Undef);
    }

    #[test]
    fn each_damping_descriptor_classifies_by_its_type_name() {
        assert_eq!(damping_of(&modal()), DampingKind::NoDamping);
        assert_eq!(
            damping_of(&modal_with("damping", rayleigh_damping(0.5, 1e-6))),
            DampingKind::Rayleigh {
                alpha: 0.5,
                beta: 1e-6
            }
        );
        assert_eq!(
            damping_of(&modal_with(
                "damping",
                struct_instance("ViscousDamping", vec![])
            )),
            DampingKind::Unsupported("ViscousDamping".to_string())
        );
        let echoed = modal_decoded(&modal_with("damping", rayleigh_damping(0.5, 1e-6)));
        assert_eq!(echoed.damping_echo, rayleigh_damping(0.5, 1e-6));
    }

    #[test]
    fn bare_real_rayleigh_coefficients_read_as_the_dimensioned_ones() {
        let bare = struct_instance(
            "RayleighDamping",
            vec![("alpha", Value::Real(0.5)), ("beta", Value::Real(1e-6))],
        );
        assert_eq!(
            damping_of(&modal_with("damping", bare)),
            damping_of(&modal_with("damping", rayleigh_damping(0.5, 1e-6)))
        );
    }

    #[test]
    fn material_damping_carries_its_recursively_classified_extra() {
        let material = |extra: Vec<(&str, Value)>| {
            modal_with("damping", struct_instance("MaterialDamping", extra))
        };
        let carried = |options: &Value| match damping_of(options) {
            DampingKind::Material { extra } => *extra,
            other => panic!("expected Material, got {other:?}"),
        };
        assert_eq!(carried(&material(vec![])), DampingKind::Absent);
        assert_eq!(
            carried(&material(vec![("extra", no_damping())])),
            DampingKind::NoDamping
        );
        assert_eq!(
            carried(&material(vec![("extra", rayleigh_damping(0.5, 1e-6))])),
            DampingKind::Rayleigh {
                alpha: 0.5,
                beta: 1e-6
            }
        );
        assert_eq!(
            carried(&material(vec![(
                "extra",
                struct_instance("ViscousDamping", vec![])
            )])),
            DampingKind::Unsupported("ViscousDamping".to_string())
        );
        assert_eq!(
            carried(&material(vec![(
                "extra",
                struct_instance("MaterialDamping", vec![])
            )])),
            DampingKind::Material {
                extra: Box::new(DampingKind::Absent)
            }
        );
    }

    #[test]
    fn a_dimensioned_rayleigh_coefficient_of_the_wrong_kind_is_rejected() {
        let wrong = struct_instance(
            "RayleighDamping",
            vec![
                ("alpha", scalar(0.5, DimensionVector::PRESSURE)),
                ("beta", scalar(1e-6, DimensionVector::TIME)),
            ],
        );
        assert_rejected_at(
            ModalOptions::decode(&modal_with("damping", wrong)),
            "RayleighDamping.alpha",
        );
    }

    #[test]
    fn absent_boundary_conditions_are_no_supports_and_a_present_list_decodes() {
        let absent = modal_decoded(&without_field(modal(), "boundary_conditions"));
        assert!(absent.boundary_conditions.is_empty());
        assert_eq!(absent.boundary_conditions_echo, Value::List(Vec::new()));

        let present = modal_decoded(&modal());
        assert_eq!(present.boundary_conditions.len(), 1);
        assert_eq!(present.boundary_conditions[0].kind, SupportKind::Fixed);
        assert_eq!(
            present.boundary_conditions[0].target,
            Target::Named("x_min".to_string())
        );
        assert_eq!(present.boundary_conditions_echo, supports());

        assert_eq!(
            ModalOptions::decode(&modal_with("boundary_conditions", Value::Undef))
                .map(|_| ())
                .map_err(|err| err.is_unresolved()),
            Err(true)
        );
    }

    #[test]
    fn reference_direction_normalizes_and_an_unusable_one_is_the_bending_axis() {
        let direction = |value: Value| {
            modal_decoded(&modal_with("reference_direction", value)).reference_direction
        };
        let got = direction(vector(3.0, 0.0, 0.0));
        assert!((got[0] - 1.0).abs() < 1e-12 && got[1] == 0.0 && got[2] == 0.0);
        let got = direction(vector(0.0, 0.0, 2.0));
        assert!(got[0] == 0.0 && got[1] == 0.0 && (got[2] - 1.0).abs() < 1e-12);

        for (label, unusable) in [
            ("zero norm", vector(0.0, 0.0, 0.0)),
            ("Undef", Value::Undef),
            (
                "a List, not a Vector",
                Value::List(vec![Value::Real(1.0), Value::Real(0.0), Value::Real(0.0)]),
            ),
            (
                "two components",
                Value::Vector(vec![Value::Real(1.0), Value::Real(0.0)]),
            ),
        ] {
            assert_eq!(direction(unusable), SLENDER_BEAM_BENDING_AXIS, "{label}");
        }
        assert_eq!(
            modal_decoded(&without_field(modal(), "reference_direction")).reference_direction,
            SLENDER_BEAM_BENDING_AXIS
        );
    }

    #[test]
    fn a_reference_direction_with_a_dimensioned_component_is_rejected() {
        let dimensioned = Value::Vector(vec![
            scalar(1.0, DimensionVector::PRESSURE),
            Value::Real(0.0),
            Value::Real(0.0),
        ]);
        assert_rejected_at(
            ModalOptions::decode(&modal_with("reference_direction", dimensioned)),
            "ModalOptions.reference_direction",
        );
    }

    // ── (f) the mechanism decoder reads its own read set only ───────────────

    #[test]
    fn the_mechanism_decode_ignores_what_only_the_fea_solve_reads() {
        for (key, malformed) in [
            (
                "reference_direction",
                Value::Vector(vec![
                    scalar(1.0, DimensionVector::PRESSURE),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
            ),
            ("tol", Value::Real(-1.0)),
            ("element_order", Value::enum_unit("ElementOrder", "P3")),
            ("max_iters", Value::Int(0)),
            ("boundary_conditions", Value::Bool(true)),
        ] {
            let options = modal_with(key, malformed);
            assert!(ModalOptions::decode(&options).is_err(), "{key}");
            MechanismModalOptions::decode(&options)
                .unwrap_or_else(|err| panic!("the mechanism does not read {key}: {err}"));
        }
    }
}
