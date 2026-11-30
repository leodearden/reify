use std::collections::HashMap;

use reify_core::identity::RealizationNodeId;
use reify_core::ty::SelectorKind;
use reify_core::{Diagnostic, DiagnosticCode, Severity};
use reify_expr::{RealizedAnswer, RealizedQueries};
use reify_ir::realized_query::{DatumMember, RealizedQueryKind, SelectorCoercion};
use reify_ir::value::{GeometryHandleRef, LeafQuery, SelectorValue};
use reify_ir::{
    GeometryHandleId, KernelHandle, KernelId, PersistentMap, QueryCapability, ReprKind,
    StructureInstanceData, StructureTypeId, TopologyAttributeTable, UndefCause, UnitVec3, Value,
};
use reify_test_support::mocks::MockGeometryKernel;

use super::*;
use crate::sweep_classifier::{SweptKind, SweptKindTable};

const HASH: [u8; 32] = [7u8; 32];
const AXIS: RealizedQueryKind = RealizedQueryKind::FeatureDatum(DatumMember::Axis);

fn unit_dir(v: [f64; 3]) -> Value {
    Value::Direction(UnitVec3::from_vector(v).expect("test direction is non-degenerate"))
}

fn point(p: [f64; 3]) -> Value {
    Value::Point(p.iter().map(|c| Value::length(*c)).collect())
}

fn axis_value(origin: [f64; 3], dir: [f64; 3]) -> Value {
    Value::Axis {
        origin: Box::new(point(origin)),
        direction: Box::new(unit_dir(dir)),
    }
}

fn plane_value(origin: [f64; 3], normal: [f64; 3]) -> Value {
    Value::Plane {
        origin: Box::new(point(origin)),
        normal: Box::new(unit_dir(normal)),
    }
}

fn assert_axis_on_world_z(v: &Value) {
    let Value::Axis { origin, direction } = v else {
        panic!("expected Value::Axis; got {v:?}");
    };
    let Value::Point(o) = origin.as_ref() else {
        panic!("axis origin must be a Point; got {origin:?}");
    };
    let o: Vec<f64> = o.iter().map(|c| c.as_f64().expect("numeric")).collect();
    let Value::Direction(d) = direction.as_ref() else {
        panic!("axis direction must be a Direction; got {direction:?}");
    };
    let d = d.components();
    assert!(
        o[0].abs() < 1e-9 && o[1].abs() < 1e-9,
        "origin off the Z line: {o:?}"
    );
    assert!(
        d[0].abs() < 1e-9 && d[1].abs() < 1e-9 && (d[2].abs() - 1.0).abs() < 1e-9,
        "direction not parallel to Z: {d:?}"
    );
}

fn handle(realization: &str, kernel_handle: Option<GeometryHandleId>) -> Value {
    Value::GeometryHandle {
        realization_ref: RealizationNodeId::new(realization, 0),
        upstream_values_hash: HASH,
        kernel_handle,
    }
}

fn target(realization: &str, kernel_handle: Option<GeometryHandleId>) -> GeometryHandleRef {
    GeometryHandleRef {
        realization_ref: RealizationNodeId::new(realization, 0),
        upstream_values_hash: HASH,
        kernel_handle,
    }
}

fn all_faces_of(realization: &str, kernel_handle: Option<GeometryHandleId>) -> Value {
    Value::Selector(
        SelectorValue::leaf(
            SelectorKind::Face,
            target(realization, kernel_handle),
            LeafQuery::All,
        )
        .expect("Face/All leaf"),
    )
}

fn ambiguous_count(diagnostics: &[Diagnostic]) -> usize {
    diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && d.code == Some(DiagnosticCode::FeatureDatumAmbiguous)
        })
        .count()
}

fn is_datum_failure(answer: &RealizedAnswer) -> bool {
    matches!(
        answer,
        RealizedAnswer::Failed(UndefCause::OpContractFailed {
            code: DiagnosticCode::FeatureDatumAmbiguous,
            ..
        })
    )
}

/// The state a world borrows: one kernel and the tables a realization walk
/// produced.
struct Fixture {
    kernel: MockGeometryKernel,
    swept_kinds: SweptKindTable,
    attributes: TopologyAttributeTable,
    reprs: HashMap<RealizationNodeId, ReprKind>,
}

impl Fixture {
    fn new(kernel: MockGeometryKernel) -> Self {
        Self {
            kernel,
            swept_kinds: SweptKindTable::default(),
            attributes: TopologyAttributeTable::default(),
            reprs: HashMap::new(),
        }
    }

    /// A revolved cylinder about world Z: two coaxial end arcs, two cap
    /// planes and the revolve's construction history.
    fn revolved_cylinder(feature: GeometryHandleId) -> Self {
        let h = 0.005;
        let kernel = MockGeometryKernel::new()
            .with_extracted_faces(
                feature,
                vec![
                    GeometryHandleId(10),
                    GeometryHandleId(11),
                    GeometryHandleId(12),
                ],
            )
            .with_extracted_edges(feature, vec![GeometryHandleId(20), GeometryHandleId(21)])
            .with_face_analytic_datum_result(
                GeometryHandleId(11),
                plane_value([0.0, 0.0, h], [0.0, 0.0, 1.0]),
            )
            .with_face_analytic_datum_result(
                GeometryHandleId(12),
                plane_value([0.0, 0.0, -h], [0.0, 0.0, 1.0]),
            )
            .with_edge_analytic_datum_result(
                GeometryHandleId(20),
                axis_value([0.0, 0.0, h], [0.0, 0.0, 1.0]),
            )
            .with_edge_analytic_datum_result(
                GeometryHandleId(21),
                axis_value([0.0, 0.0, -h], [0.0, 0.0, -1.0]),
            );
        let mut fixture = Self::new(kernel);
        fixture.swept_kinds.record(
            feature,
            SweptKind::Revolve {
                axis_origin: [0.0, 0.0, 0.0],
                axis_dir: [0.0, 0.0, 1.0],
                angle_rad: 2.0 * std::f64::consts::PI,
                profile: GeometryHandleId(0),
            },
        );
        fixture
    }

    /// A box-like feature: two non-coaxial straight edges, no history, so its
    /// `.axis` is ambiguous.
    fn box_like(feature: GeometryHandleId) -> Self {
        Self::new(
            MockGeometryKernel::new()
                .with_extracted_faces(feature, vec![])
                .with_extracted_edges(feature, vec![GeometryHandleId(30), GeometryHandleId(31)])
                .with_edge_analytic_datum_result(
                    GeometryHandleId(30),
                    axis_value([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                )
                .with_edge_analytic_datum_result(
                    GeometryHandleId(31),
                    axis_value([0.0, 1.0, 0.0], [0.0, 1.0, 0.0]),
                ),
        )
    }

    /// A body whose only face is one cylindrical face on world Z.
    fn single_cylindrical_face(body: GeometryHandleId, face: GeometryHandleId) -> Self {
        Self::new(
            MockGeometryKernel::new()
                .with_extracted_faces(body, vec![face])
                .with_extracted_faces(face, vec![face])
                .with_face_analytic_datum_result(
                    face,
                    axis_value([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                ),
        )
    }

    fn world<'w>(&'w mut self, walk: &'w RealizedWalk) -> RealizedWorld<'w> {
        RealizedWorld::new(
            &mut self.kernel,
            &self.swept_kinds,
            &self.attributes,
            &self.reprs,
            walk,
        )
    }
}

// ── (a) a realized receiver answers its datum ───────────────────────────────

#[test]
fn realized_revolve_handle_answers_its_axis() {
    let feature = GeometryHandleId(1);
    let mut fixture = Fixture::revolved_cylinder(feature);
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let answer = resolve_realized(&AXIS, &[handle("Cyl", Some(feature))], &world);

    let RealizedAnswer::Value(axis) = answer else {
        panic!("a revolve's .axis must resolve to a value; got {answer:?}");
    };
    assert_axis_on_world_z(&axis);
    assert!(world.take_diagnostics().is_empty());
}

#[test]
fn the_world_answers_through_the_capability_as_the_resolver_does() {
    let feature = GeometryHandleId(1);
    let args = [handle("Cyl", Some(feature))];
    let mut fixture = Fixture::revolved_cylinder(feature);
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let direct = resolve_realized(&AXIS, &args, &world);
    let through_capability = (&world as &dyn RealizedQueries).resolve(&AXIS, &args);

    assert_eq!(direct, through_capability);
}

#[test]
fn a_datum_member_evaluated_with_the_world_attached_resolves() {
    use reify_core::{Type, ValueCellId};
    use reify_ir::{CompiledExpr, ValueMap};

    let feature = GeometryHandleId(1);
    let cyl = ValueCellId::new("P", "cyl");
    let mut values = ValueMap::new();
    values.insert(cyl.clone(), handle("Cyl", Some(feature)));
    let expr = CompiledExpr::method_call(
        CompiledExpr::value_ref(cyl, Type::Geometry),
        "axis".to_string(),
        vec![],
        Type::Axis,
    );
    let mut fixture = Fixture::revolved_cylinder(feature);
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let ctx = reify_expr::EvalContext::new(&values, &[]).with_realized_queries(&world);
    assert_axis_on_world_z(&reify_expr::eval_expr(&expr, &ctx));
}

// ── (b) one report per walk (D8, D16) ───────────────────────────────────────

#[test]
fn an_ambiguous_datum_fails_and_reports_once_per_walk() {
    let feature = GeometryHandleId(3);
    let args = [handle("Plate", Some(feature))];
    let mut fixture = Fixture::box_like(feature);

    let walk = RealizedWalk::new();
    let mut reported = Vec::new();
    for consumer in 0..2 {
        let world = fixture.world(&walk);
        let answer = resolve_realized(&AXIS, &args, &world);
        assert!(
            is_datum_failure(&answer),
            "consumer {consumer}: an ambiguous .axis must fail with the datum cause; got {answer:?}"
        );
        reported.extend(world.take_diagnostics());
    }
    assert_eq!(
        ambiguous_count(&reported),
        1,
        "two consumers in one walk must report the ambiguity once; got {reported:?}"
    );

    let next_walk = RealizedWalk::new();
    let world = fixture.world(&next_walk);
    let answer = resolve_realized(&AXIS, &args, &world);
    assert!(is_datum_failure(&answer), "{answer:?}");
    assert_eq!(
        ambiguous_count(&world.take_diagnostics()),
        1,
        "a fresh walk must report the ambiguity again"
    );
}

#[test]
fn a_scratch_walk_answers_from_the_outcomes_and_leaves_the_report_open() {
    let feature = GeometryHandleId(3);
    let args = [handle("Plate", None)];
    let mut fixture = Fixture::box_like(feature);
    let walk = RealizedWalk::new();
    walk.record_success(
        &RealizationNodeId::new("Plate", 0),
        HASH,
        KernelHandle {
            kernel: KernelId::Occt,
            id: feature,
        },
    );

    let scratch = walk.scratch();
    let answer = resolve_realized(&AXIS, &args, &fixture.world(&scratch));
    assert!(
        is_datum_failure(&answer),
        "the scratch knows the walk's recorded realization; got {answer:?}"
    );

    let world = fixture.world(&walk);
    let answer = resolve_realized(&AXIS, &args, &world);
    assert!(is_datum_failure(&answer), "{answer:?}");
    assert_eq!(
        ambiguous_count(&world.take_diagnostics()),
        1,
        "a question asked over the scratch must leave the walk's report open"
    );
}

#[test]
fn a_success_is_answered_again_from_the_walk_memo() {
    let feature = GeometryHandleId(1);
    let args = [handle("Cyl", Some(feature))];
    let mut fixture = Fixture::revolved_cylinder(feature);
    let walk = RealizedWalk::new();

    let first = resolve_realized(&AXIS, &args, &fixture.world(&walk));
    let mut emptied = Fixture::new(MockGeometryKernel::new());
    let second = resolve_realized(&AXIS, &args, &emptied.world(&walk));

    assert!(matches!(first, RealizedAnswer::Value(_)), "{first:?}");
    assert_eq!(
        first, second,
        "a memoized success must not query the kernel again"
    );
}

// ── (c) a receiver with no kernel handle: the walk's realization outcomes ───

#[test]
fn an_unrealized_receiver_awaits_realization() {
    let mut fixture = Fixture::revolved_cylinder(GeometryHandleId(1));
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let answer = resolve_realized(&AXIS, &[handle("Cyl", None)], &world);

    assert_eq!(answer, RealizedAnswer::AwaitingRealization);
    assert!(world.take_diagnostics().is_empty());
}

#[test]
fn an_unrealized_receiver_resolves_through_its_recorded_realization() {
    let feature = GeometryHandleId(1);
    let mut fixture = Fixture::revolved_cylinder(feature);
    let walk = RealizedWalk::new();
    walk.record_success(
        &RealizationNodeId::new("Cyl", 0),
        HASH,
        KernelHandle {
            kernel: KernelId::Occt,
            id: feature,
        },
    );
    let world = fixture.world(&walk);

    let answer = resolve_realized(&AXIS, &[handle("Cyl", None)], &world);

    let RealizedAnswer::Value(axis) = answer else {
        panic!("a recorded realization must resolve the receiver; got {answer:?}");
    };
    assert_axis_on_world_z(&axis);
}

#[test]
fn an_unrealized_receiver_whose_realization_failed_answers_the_recorded_cause() {
    let mut fixture = Fixture::revolved_cylinder(GeometryHandleId(1));
    let walk = RealizedWalk::new();
    let cause = UndefCause::SolveFailed {
        detail: "recorded realization failure".to_string(),
    };
    walk.record_failure(&RealizationNodeId::new("Cyl", 0), HASH, cause.clone());
    let world = fixture.world(&walk);

    let answer = resolve_realized(&AXIS, &[handle("Cyl", None)], &world);

    assert_eq!(answer, RealizedAnswer::Failed(cause));
}

#[test]
fn a_selector_receiver_has_its_leaf_target_patched_from_the_walk() {
    let body = GeometryHandleId(1);
    let mut fixture = Fixture::single_cylindrical_face(body, GeometryHandleId(10));
    let args = [all_faces_of("Body", None)];

    let unrealized_walk = RealizedWalk::new();
    assert_eq!(
        resolve_realized(&AXIS, &args, &fixture.world(&unrealized_walk)),
        RealizedAnswer::AwaitingRealization
    );

    let walk = RealizedWalk::new();
    walk.record_success(
        &RealizationNodeId::new("Body", 0),
        HASH,
        KernelHandle {
            kernel: KernelId::Occt,
            id: body,
        },
    );
    let answer = resolve_realized(&AXIS, &args, &fixture.world(&walk));
    let RealizedAnswer::Value(axis) = answer else {
        panic!("a selector over a recorded realization must resolve; got {answer:?}");
    };
    assert_axis_on_world_z(&axis);
}

#[test]
fn a_realized_selector_receiver_answers_its_datum() {
    let body = GeometryHandleId(1);
    let mut fixture = Fixture::single_cylindrical_face(body, GeometryHandleId(10));
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let answer = resolve_realized(&AXIS, &[all_faces_of("Body", Some(body))], &world);

    let RealizedAnswer::Value(axis) = answer else {
        panic!("a realized selector's .axis must resolve; got {answer:?}");
    };
    assert_axis_on_world_z(&axis);
}

// ── (b) a selector coerced to geometry ──────────────────────────────────────

fn selector_geometry(coercion: SelectorCoercion) -> RealizedQueryKind {
    RealizedQueryKind::SelectorGeometry(coercion)
}

/// The kernel handles of a resolved `List<Geometry>`.
fn kernel_handles(value: &Value) -> Vec<Option<GeometryHandleId>> {
    let Value::List(elems) = value else {
        panic!("expected a List, got {value:?}");
    };
    elems
        .iter()
        .map(|e| match e {
            Value::GeometryHandle { kernel_handle, .. } => *kernel_handle,
            other => panic!("expected a sub-handle, got {other:?}"),
        })
        .collect()
}

fn is_selector_failure(answer: &RealizedAnswer) -> bool {
    matches!(
        answer,
        RealizedAnswer::Failed(UndefCause::OpContractFailed {
            code: DiagnosticCode::EvalUnresolved,
            ..
        })
    )
}

#[test]
fn a_realized_selector_resolves_to_its_sub_handles() {
    let body = GeometryHandleId(1);
    let mut fixture = Fixture::revolved_cylinder(body);
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let answer = resolve_realized(
        &selector_geometry(SelectorCoercion::List),
        &[all_faces_of("Body", Some(body))],
        &world,
    );

    let RealizedAnswer::Value(list) = answer else {
        panic!("a realized selector must resolve; got {answer:?}");
    };
    assert_eq!(
        kernel_handles(&list),
        vec![
            Some(GeometryHandleId(10)),
            Some(GeometryHandleId(11)),
            Some(GeometryHandleId(12))
        ]
    );
}

#[test]
fn single_and_index_pick_one_selected_sub_handle() {
    let body = GeometryHandleId(1);
    let mut fixture = Fixture::single_cylindrical_face(body, GeometryHandleId(10));
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);
    let args = [all_faces_of("Body", Some(body))];

    for coercion in [SelectorCoercion::Single, SelectorCoercion::Index(0)] {
        let answer = resolve_realized(&selector_geometry(coercion), &args, &world);
        let RealizedAnswer::Value(Value::GeometryHandle { kernel_handle, .. }) = answer else {
            panic!("{coercion:?} must pick the one face; got {answer:?}");
        };
        assert_eq!(kernel_handle, Some(GeometryHandleId(10)), "{coercion:?}");
    }
}

/// A selection the coercion cannot take (three faces for `single`, a position
/// past the end) fails, and the world reports nothing: the value's reader is
/// the one reporter (D16).
#[test]
fn a_coercion_that_does_not_resolve_fails_without_a_report() {
    let body = GeometryHandleId(1);
    let mut fixture = Fixture::revolved_cylinder(body);
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);
    let args = [all_faces_of("Body", Some(body))];

    for coercion in [SelectorCoercion::Single, SelectorCoercion::Index(3)] {
        let answer = resolve_realized(&selector_geometry(coercion), &args, &world);
        assert!(is_selector_failure(&answer), "{coercion:?}: {answer:?}");
    }
    let reported = world.take_diagnostics();
    assert!(reported.is_empty(), "{reported:?}");
    let reasons = world.take_selection_failures();
    assert!(reasons.is_empty(), "no repr gate refused: {reasons:?}");
}

/// A BRep-only selection of a body realized as Mesh fails at the repr gate.
/// The world reports nothing, and keeps the gate's error as the reason, once
/// per failed coercion.
#[test]
fn a_coercion_the_repr_gate_refuses_keeps_the_gate_error_as_its_reason() {
    let body = GeometryHandleId(1);
    let mut fixture = Fixture::revolved_cylinder(body);
    fixture
        .reprs
        .insert(RealizationNodeId::new("Body", 0), ReprKind::Mesh);
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);
    let mid_surface = Value::Selector(
        SelectorValue::leaf(
            SelectorKind::Face,
            target("Body", Some(body)),
            LeafQuery::ByRole(reify_ir::Role::MidSurfaceFace),
        )
        .expect("Face/ByRole leaf"),
    );

    let answer = resolve_realized(
        &selector_geometry(SelectorCoercion::List),
        &[mid_surface],
        &world,
    );

    assert!(is_selector_failure(&answer), "{answer:?}");
    let reported = world.take_diagnostics();
    assert!(reported.is_empty(), "{reported:?}");
    let reasons = world.take_selection_failures();
    assert!(
        matches!(
            reasons.as_slice(),
            [reason] if reason.severity == Severity::Error
                && reason.code == Some(DiagnosticCode::QueryNotSupportedOnRepr)
        ),
        "one repr-gate error must be kept as the reason, got {reasons:?}"
    );
}

#[test]
fn a_selector_over_an_unrealized_target_awaits_realization() {
    let mut fixture = Fixture::revolved_cylinder(GeometryHandleId(1));
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let answer = resolve_realized(
        &selector_geometry(SelectorCoercion::List),
        &[all_faces_of("Body", None)],
        &world,
    );

    assert_eq!(answer, RealizedAnswer::AwaitingRealization);
}

#[test]
fn a_non_selector_operand_fails() {
    let mut fixture = Fixture::revolved_cylinder(GeometryHandleId(1));
    let walk = RealizedWalk::new();
    let world = fixture.world(&walk);

    let answer = resolve_realized(
        &selector_geometry(SelectorCoercion::List),
        &[Value::Int(4)],
        &world,
    );

    assert!(is_selector_failure(&answer), "{answer:?}");
}

// ── (d) is_realized_determined (D7) ─────────────────────────────────────────

#[test]
fn realized_determined_values() {
    let determined = [
        Value::length(1.0),
        axis_value([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        Value::List(vec![
            handle("A", Some(GeometryHandleId(1))),
            handle("B", Some(GeometryHandleId(2))),
        ]),
        all_faces_of("Body", Some(GeometryHandleId(1))),
    ];
    for value in &determined {
        assert!(
            is_realized_determined(value),
            "{value:?} must count as determined"
        );
    }
}

#[test]
fn values_holding_undef_or_an_unrealized_handle_are_not_realized_determined() {
    let mut fields = PersistentMap::new();
    fields.insert("gap".to_string(), Value::Undef);
    let instance = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(0),
        type_name: "Widget".to_string(),
        version: 1,
        fields,
    }));
    let undetermined = [
        Value::Undef,
        Value::List(vec![Value::length(1.0), Value::Undef]),
        instance,
        handle("A", None),
        all_faces_of("Body", None),
        Value::List(vec![
            handle("A", Some(GeometryHandleId(1))),
            handle("B", None),
        ]),
    ];
    for value in &undetermined {
        assert!(
            !is_realized_determined(value),
            "{value:?} must not count as determined"
        );
    }
}

// ── the moved value-keyed helpers ───────────────────────────────────────────

#[test]
fn route_capability_routes_each_repr_and_fails_closed_with_one_diagnostic() {
    use QueryCapability::{BRepAndMesh, BRepOnly, MeshOnly};
    let cases = [
        (BRepOnly, ReprKind::BRep, CapabilityRoute::Occt),
        (BRepAndMesh, ReprKind::BRep, CapabilityRoute::Occt),
        (MeshOnly, ReprKind::BRep, CapabilityRoute::Unsupported),
        (MeshOnly, ReprKind::Mesh, CapabilityRoute::Manifold),
        (BRepAndMesh, ReprKind::Mesh, CapabilityRoute::Manifold),
        (BRepOnly, ReprKind::Mesh, CapabilityRoute::Unsupported),
        (BRepAndMesh, ReprKind::Sdf, CapabilityRoute::Unsupported),
        (BRepAndMesh, ReprKind::Voxel, CapabilityRoute::Unsupported),
        (
            BRepAndMesh,
            ReprKind::VolumeMesh,
            CapabilityRoute::Unsupported,
        ),
    ];
    for (capability, repr, expected) in cases {
        let mut diagnostics = Vec::new();
        let route = route_capability(capability, repr, "curvature", &mut diagnostics);
        assert_eq!(route, expected, "{capability:?} on {repr:?}");
        let coded = diagnostics
            .iter()
            .filter(|d| d.code == Some(DiagnosticCode::QueryNotSupportedOnRepr))
            .count();
        let expected_count = usize::from(expected == CapabilityRoute::Unsupported);
        assert_eq!(
            coded, expected_count,
            "{capability:?} on {repr:?}: {diagnostics:?}"
        );
        assert_eq!(diagnostics.len(), expected_count);
    }
}

#[test]
fn first_leaf_target_walks_to_the_left_most_leaf() {
    let leaf = |realization: &str, id: u64| {
        SelectorValue::leaf(
            SelectorKind::Face,
            target(realization, Some(GeometryHandleId(id))),
            LeafQuery::All,
        )
        .expect("leaf")
    };
    let union = SelectorValue::union(vec![leaf("A", 1), leaf("B", 2)]).expect("union");
    let difference = SelectorValue::difference(union, leaf("C", 3)).expect("difference");

    let first = first_leaf_target(&difference).expect("a leaf target");
    assert_eq!(first.realization_ref, RealizationNodeId::new("A", 0));
    assert_eq!(first.kernel_handle, Some(GeometryHandleId(1)));
}

/// `selector_is_provenance_leaf` classifies a single CreatedByFeature/
/// SplitByFeature leaf as `Some`, and every other leaf/composite as
/// `None` — sibling to `selector_is_attribute_role_leaf` (task 4831, P3β).
#[test]
fn selector_is_provenance_leaf_classifies_leaf_kinds() {
    let target = target("W", Some(GeometryHandleId(1)));
    let fid = reify_ir::FeatureId::realization("W", 0);

    let created = SelectorValue::leaf(
        SelectorKind::Face,
        target.clone(),
        LeafQuery::CreatedByFeature(fid.clone()),
    )
    .expect("leaf");
    assert!(
        selector_is_provenance_leaf(&created).is_some(),
        "a single CreatedByFeature leaf must classify as a provenance leaf"
    );

    let split = SelectorValue::leaf(
        SelectorKind::Face,
        target.clone(),
        LeafQuery::SplitByFeature(fid),
    )
    .expect("leaf");
    assert!(
        selector_is_provenance_leaf(&split).is_some(),
        "a single SplitByFeature leaf must classify as a provenance leaf"
    );

    let by_role = SelectorValue::leaf(
        SelectorKind::Face,
        target.clone(),
        LeafQuery::ByRole(reify_ir::Role::MidSurfaceFace),
    )
    .expect("leaf");
    assert!(
        selector_is_provenance_leaf(&by_role).is_none(),
        "a ByRole leaf must NOT classify as a provenance leaf"
    );

    let all =
        SelectorValue::leaf(SelectorKind::Face, target.clone(), LeafQuery::All).expect("leaf");
    assert!(
        selector_is_provenance_leaf(&all).is_none(),
        "an All leaf must NOT classify as a provenance leaf"
    );

    let created2 = SelectorValue::leaf(
        SelectorKind::Face,
        target,
        LeafQuery::CreatedByFeature(reify_ir::FeatureId::realization("W", 0)),
    )
    .expect("leaf");
    let composite = SelectorValue::union(vec![created, created2]).expect("union");
    assert!(
        selector_is_provenance_leaf(&composite).is_none(),
        "a composite (Union) selector must NOT classify as a single provenance leaf"
    );
}

#[test]
fn selector_is_attribute_role_leaf_classifies_only_a_bare_by_role_leaf() {
    let target = target("W", Some(GeometryHandleId(1)));
    let by_role = SelectorValue::leaf(
        SelectorKind::Face,
        target.clone(),
        LeafQuery::ByRole(reify_ir::Role::MidSurfaceFace),
    )
    .expect("leaf");
    assert_eq!(
        selector_is_attribute_role_leaf(&by_role),
        Some(reify_ir::Role::MidSurfaceFace)
    );

    let all = SelectorValue::leaf(SelectorKind::Face, target, LeafQuery::All).expect("leaf");
    assert_eq!(selector_is_attribute_role_leaf(&all), None);

    let composite = SelectorValue::union(vec![by_role, all]).expect("union");
    assert_eq!(selector_is_attribute_role_leaf(&composite), None);
}
