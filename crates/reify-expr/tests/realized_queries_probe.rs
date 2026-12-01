//! A realization-dependent member asks the realized world attached to its
//! evaluation context (docs/prds/v0_6/realized-world-evaluation.md §5.2).
//!
//! Every test drives the public seam: an [`EvalContext`] carrying a stub
//! [`RealizedQueries`] that logs each question it is asked and gives one
//! scripted answer.

use std::cell::RefCell;

use reify_ast::QuantifierKind;
use reify_core::identity::RealizationNodeId;
use reify_core::ty::SelectorKind as ManifoldKind;
use reify_core::{Diagnostic, DiagnosticCode, SourceSpan, Type, ValueCellId};
use reify_expr::{
    CellRead, EvalContext, Evaluated, PendingReader, RealizedAnswer, RealizedQueries, eval_expr,
    eval_expr_or_pending,
};
use reify_ir::realized_query::{DatumMember, RealizedQueryKind, SelectorCoercion};
use reify_ir::value::{GeometryHandleRef, LeafQuery, SelectorValue};
use reify_ir::{
    CompiledExpr, CompiledExprKind, CompiledMatchArm, CompiledPattern, CtorGeometryLet,
    DeterminacyState, PersistentMap, ResolvedFunction, UndefCause, UnitVec3, Value, ValueMap,
};
use reify_test_support::builders::{
    compiled_function, conditional_expr, lambda_expr, list_expr, std_call, user_fn_call,
};

// ── The stub world ──────────────────────────────────────────────────────────

/// A realized world that gives one scripted answer and logs every question.
struct StubWorld {
    answer: RealizedAnswer,
    calls: RefCell<Vec<(RealizedQueryKind, Vec<Value>)>>,
}

impl StubWorld {
    fn answering(answer: RealizedAnswer) -> Self {
        Self {
            answer,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(RealizedQueryKind, Vec<Value>)> {
        self.calls.borrow().clone()
    }
}

impl RealizedQueries for StubWorld {
    fn resolve(&self, kind: &RealizedQueryKind, args: &[Value]) -> RealizedAnswer {
        self.calls.borrow_mut().push((kind.clone(), args.to_vec()));
        self.answer.clone()
    }
}

fn feature_datum(member: DatumMember) -> RealizedQueryKind {
    RealizedQueryKind::FeatureDatum(member)
}

fn selector_geometry(coercion: SelectorCoercion) -> RealizedQueryKind {
    RealizedQueryKind::SelectorGeometry(coercion)
}

// ── Values ──────────────────────────────────────────────────────────────────

const ENTITY: &str = "Probe";

fn cell(member: &str) -> ValueCellId {
    ValueCellId::new(ENTITY, member)
}

fn handle() -> Value {
    Value::GeometryHandle {
        realization_ref: RealizationNodeId::new(ENTITY, 0),
        upstream_values_hash: [3u8; 32],
        kernel_handle: None,
    }
}

fn face_selector() -> Value {
    let target = GeometryHandleRef {
        realization_ref: RealizationNodeId::new(ENTITY, 0),
        upstream_values_hash: [3u8; 32],
        kernel_handle: None,
    };
    Value::Selector(
        SelectorValue::leaf(ManifoldKind::Face, target, LeafQuery::All)
            .expect("Face/All is a valid leaf"),
    )
}

fn origin() -> Value {
    Value::Point(vec![
        Value::length(0.0),
        Value::length(0.0),
        Value::length(0.0),
    ])
}

fn z_direction() -> Value {
    Value::Direction(UnitVec3::from_vector([0.0, 0.0, 1.0]).expect("z is a unit vector"))
}

fn axis_value() -> Value {
    Value::Axis {
        origin: Box::new(origin()),
        direction: Box::new(z_direction()),
    }
}

fn plane_value() -> Value {
    Value::Plane {
        origin: Box::new(origin()),
        normal: Box::new(z_direction()),
    }
}

fn store(cells: &[(&str, Value)]) -> ValueMap {
    let mut values = ValueMap::new();
    for (member, value) in cells {
        values.insert(cell(member), value.clone());
    }
    values
}

// ── Expressions ─────────────────────────────────────────────────────────────

fn read(id: ValueCellId, ty: Type) -> CompiledExpr {
    CompiledExpr::value_ref(id, ty)
}

fn cyl_ref() -> CompiledExpr {
    read(cell("cyl"), Type::Geometry)
}

/// `object.member`, as the compiler lowers a datum projection.
fn project(object: CompiledExpr, member: &str, ty: Type) -> CompiledExpr {
    CompiledExpr::method_call(object, member.to_string(), vec![], ty)
}

fn literal(value: Value, ty: Type) -> CompiledExpr {
    CompiledExpr::literal(value, ty)
}

// ── A feature datum asks the world ──────────────────────────────────────────

#[test]
fn a_datum_of_a_geometry_handle_is_the_worlds_answer() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let values = store(&[("cyl", handle())]);
    let ctx = EvalContext::new(&values, &[]).with_realized_queries(&world);

    let got = eval_expr(&project(cyl_ref(), "axis", Type::Axis), &ctx);

    assert_eq!(got, axis_value());
    assert_eq!(
        world.calls(),
        vec![(feature_datum(DatumMember::Axis), vec![handle()])]
    );
}

#[test]
fn a_datum_of_a_selector_is_the_worlds_answer() {
    let world = StubWorld::answering(RealizedAnswer::Value(plane_value()));
    let values = store(&[("sel", face_selector())]);
    let ctx = EvalContext::new(&values, &[]).with_realized_queries(&world);
    let sel = read(cell("sel"), Type::Selector(ManifoldKind::Face));

    let got = eval_expr(&project(sel, "plane", Type::Plane), &ctx);

    assert_eq!(got, plane_value());
    assert_eq!(
        world.calls(),
        vec![(feature_datum(DatumMember::Plane), vec![face_selector()])]
    );
}

// ── Every child context inherits the world ──────────────────────────────────

#[test]
fn a_datum_in_a_user_function_body_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let values = store(&[("cyl", handle())]);
    let body = project(
        read(ValueCellId::new("ax_of", "c"), Type::Geometry),
        "axis",
        Type::Axis,
    );
    let functions = vec![compiled_function(
        "ax_of",
        &[("c", Type::Geometry)],
        vec![],
        body,
    )];
    let ctx = EvalContext::new(&values, &functions).with_realized_queries(&world);

    let got = eval_expr(&user_fn_call("ax_of", vec![cyl_ref()], Type::Axis), &ctx);

    assert_eq!(got, axis_value());
    assert_eq!(world.calls().len(), 1, "{:?}", world.calls());
}

#[test]
fn a_datum_in_a_flat_map_lambda_body_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let values = store(&[("cyl", handle())]);
    let element = read(ValueCellId::new("__lambda", "c"), Type::Geometry);
    let lambda = lambda_expr(
        vec![("c", Type::Geometry)],
        list_expr(vec![project(element, "axis", Type::Axis)]),
    );
    let call = std_call(
        "flat_map",
        vec![list_expr(vec![cyl_ref()]), lambda],
        Type::List(Box::new(Type::Axis)),
    );
    let ctx = EvalContext::new(&values, &[]).with_realized_queries(&world);

    let got = eval_expr(&call, &ctx);

    assert_eq!(got, Value::List(vec![axis_value()]));
    assert_eq!(world.calls().len(), 1, "{:?}", world.calls());
}

/// `forall c in [cyl]: c.axis`, the world answering `true` so the predicate
/// folds to a Bool only when the world answered it.
fn forall_over_cyl_datum() -> CompiledExpr {
    let variable = ValueCellId::new("__forall", "c");
    CompiledExpr::quantifier(
        QuantifierKind::ForAll,
        "c".to_string(),
        variable.clone(),
        list_expr(vec![cyl_ref()]),
        project(read(variable, Type::Geometry), "axis", Type::Bool),
    )
}

#[test]
fn a_datum_in_a_forall_predicate_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(Value::Bool(true)));
    let values = store(&[("cyl", handle())]);
    let ctx = EvalContext::new(&values, &[]).with_realized_queries(&world);

    let got = eval_expr(&forall_over_cyl_datum(), &ctx);

    assert_eq!(got, Value::Bool(true));
    assert_eq!(world.calls().len(), 1, "{:?}", world.calls());
}

#[test]
fn a_datum_in_a_forall_predicate_under_a_determinacy_snapshot_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(Value::Bool(true)));
    let values = store(&[("cyl", handle())]);
    let snapshot: PersistentMap<ValueCellId, (Value, DeterminacyState)> = PersistentMap::new();
    let ctx = EvalContext::new(&values, &[])
        .with_determinacy(&snapshot)
        .with_realized_queries(&world);

    let got = eval_expr(&forall_over_cyl_datum(), &ctx);

    assert_eq!(got, Value::Bool(true));
    assert_eq!(world.calls().len(), 1, "{:?}", world.calls());
}

// ── What a datum is when the world has no value ─────────────────────────────

#[test]
fn with_no_world_a_datum_is_undef_awaiting_realization() {
    let values = store(&[("cyl", handle())]);
    let causes = RefCell::new(Vec::new());
    let ctx = EvalContext::new(&values, &[]).with_undef_cause_sink(&causes);

    let got = eval_expr(&project(cyl_ref(), "axis", Type::Axis), &ctx);

    assert!(got.is_undef(), "{got:?}");
    assert_eq!(*causes.borrow(), vec![UndefCause::AwaitingRealization]);
}

#[test]
fn a_world_awaiting_realization_leaves_the_datum_undef_awaiting_realization() {
    let world = StubWorld::answering(RealizedAnswer::AwaitingRealization);
    let values = store(&[("cyl", handle())]);
    let causes = RefCell::new(Vec::new());
    let ctx = EvalContext::new(&values, &[])
        .with_undef_cause_sink(&causes)
        .with_realized_queries(&world);

    let got = eval_expr(&project(cyl_ref(), "axis", Type::Axis), &ctx);

    assert!(got.is_undef(), "{got:?}");
    assert_eq!(*causes.borrow(), vec![UndefCause::AwaitingRealization]);
}

#[test]
fn a_failed_answer_leaves_the_datum_undef_with_the_worlds_cause() {
    let cause = UndefCause::OpContractFailed {
        code: DiagnosticCode::OpContractViolation,
        span: SourceSpan::empty(0),
    };
    let world = StubWorld::answering(RealizedAnswer::Failed(cause.clone()));
    let values = store(&[("cyl", handle())]);
    let causes = RefCell::new(Vec::new());
    let ctx = EvalContext::new(&values, &[])
        .with_undef_cause_sink(&causes)
        .with_realized_queries(&world);

    let got = eval_expr(&project(cyl_ref(), "axis", Type::Axis), &ctx);

    assert!(got.is_undef(), "{got:?}");
    assert_eq!(*causes.borrow(), vec![cause]);
}

// ── Where the world is not asked ────────────────────────────────────────────

fn bore_ref() -> CompiledExpr {
    read(cell("bore"), Type::Geometry)
}

/// Evaluate `expr` over a store holding the handles `cyl` and `bore`, with
/// `world`, a diagnostics sink and an undef-cause sink attached, returning
/// the value and what each sink recorded.
fn eval_watched(
    expr: &CompiledExpr,
    world: &StubWorld,
) -> (Value, Vec<Diagnostic>, Vec<UndefCause>) {
    let values = store(&[("cyl", handle()), ("bore", handle())]);
    let diagnostics = RefCell::new(Vec::new());
    let causes = RefCell::new(Vec::new());
    let ctx = EvalContext::new(&values, &[])
        .with_runtime_diagnostics(&diagnostics)
        .with_undef_cause_sink(&causes)
        .with_realized_queries(world);
    let got = eval_expr(expr, &ctx);
    (got, diagnostics.into_inner(), causes.into_inner())
}

const SIDE: &str = "Side";

fn side(variant: &str) -> CompiledExpr {
    literal(
        Value::enum_unit(SIDE, variant),
        Type::Enum(SIDE.to_string()),
    )
}

/// `match discriminant { [variant] => body, … }` over `Side`.
fn match_on(discriminant: CompiledExpr, arms: Vec<(&str, CompiledExpr)>) -> CompiledExpr {
    let result_type = arms[0].1.result_type.clone();
    let arms = arms
        .into_iter()
        .map(|(variant, body)| CompiledMatchArm {
            patterns: vec![CompiledPattern::variant(variant)],
            body,
        })
        .collect();
    CompiledExpr::match_expr(discriminant, arms, result_type)
}

#[test]
fn the_unselected_branch_of_an_if_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let expr = conditional_expr(
        literal(Value::Bool(false), Type::Bool),
        project(cyl_ref(), "axis", Type::Axis),
        literal(axis_value(), Type::Axis),
    );

    let (got, diagnostics, causes) = eval_watched(&expr, &world);

    assert_eq!(got, axis_value());
    assert_eq!(world.calls(), vec![]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(causes.is_empty(), "{causes:?}");
}

#[test]
fn an_undef_condition_asks_the_world_for_neither_branch() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let expr = conditional_expr(
        literal(Value::Undef, Type::Bool),
        project(cyl_ref(), "axis", Type::Axis),
        project(bore_ref(), "axis", Type::Axis),
    );

    let (got, diagnostics, causes) = eval_watched(&expr, &world);

    assert!(got.is_undef(), "{got:?}");
    assert_eq!(world.calls(), vec![]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(causes.is_empty(), "{causes:?}");
}

/// The arm that asks the world comes first, so an evaluator that ran each
/// arm's body before testing its pattern would ask it.
#[test]
fn the_unselected_arm_of_a_match_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let expr = match_on(
        side("Rim"),
        vec![
            ("Hub", project(cyl_ref(), "axis", Type::Axis)),
            ("Rim", literal(axis_value(), Type::Axis)),
        ],
    );

    let (got, diagnostics, causes) = eval_watched(&expr, &world);

    assert_eq!(got, axis_value());
    assert_eq!(world.calls(), vec![]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(causes.is_empty(), "{causes:?}");
}

#[test]
fn an_undef_discriminant_asks_the_world_for_no_arm() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let expr = match_on(
        literal(Value::Undef, Type::Enum(SIDE.to_string())),
        vec![
            ("Hub", project(cyl_ref(), "axis", Type::Axis)),
            ("Rim", project(bore_ref(), "axis", Type::Axis)),
        ],
    );

    let (got, diagnostics, causes) = eval_watched(&expr, &world);

    assert!(got.is_undef(), "{got:?}");
    assert_eq!(world.calls(), vec![]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(causes.is_empty(), "{causes:?}");
}

#[test]
fn a_datum_of_a_datum_value_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let values = store(&[("a", axis_value())]);
    let ctx = EvalContext::new(&values, &[]).with_realized_queries(&world);

    let got = eval_expr(
        &project(read(cell("a"), Type::Axis), "dir", Type::Direction),
        &ctx,
    );

    assert_eq!(got, z_direction());
    assert_eq!(world.calls(), vec![]);
}

#[test]
fn a_self_datum_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let values = ValueMap::new();
    let ctx = EvalContext::new(&values, &[]).with_realized_queries(&world);
    let self_ref = read(cell("__self"), Type::StructureRef(ENTITY.to_string()));

    let got = eval_expr(
        &project(self_ref, "origin", Type::point3(Type::length())),
        &ctx,
    );

    assert!(
        !got.is_undef(),
        "self.origin is the identity frame's origin"
    );
    assert_eq!(world.calls(), vec![]);
}

// ── A pending receiver never asks the world ─────────────────────────────────

/// A round's store: some cells here, the rest not here yet.
struct RoundStore {
    here: Vec<(ValueCellId, Value)>,
}

impl PendingReader for RoundStore {
    fn read(&self, id: &ValueCellId) -> CellRead {
        match self.here.iter().find(|(cell, _)| cell == id) {
            Some((_, value)) => CellRead::Here(value.clone()),
            None => CellRead::NotHereYet,
        }
    }
}

#[test]
fn a_datum_of_a_pending_receiver_is_pending_and_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let empty = ValueMap::new();
    let ctx = EvalContext::new(&empty, &[]).with_realized_queries(&world);
    let round = RoundStore { here: vec![] };

    let got = eval_expr_or_pending(&project(cyl_ref(), "axis", Type::Axis), &ctx, &round);

    assert_eq!(got, Evaluated::Pending);
    assert_eq!(world.calls(), vec![]);
}

/// `[cyl, late][0].axis` with `late` not here yet: the receiver is a handle,
/// but it was read beside a pending operand, so nothing beyond giving a value
/// runs.
#[test]
fn a_datum_of_a_receiver_read_beside_a_pending_operand_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let empty = ValueMap::new();
    let ctx = EvalContext::new(&empty, &[]).with_realized_queries(&world);
    let round = RoundStore {
        here: vec![(cell("cyl"), handle())],
    };
    let receiver = CompiledExpr::index_access(
        list_expr(vec![cyl_ref(), read(cell("late"), Type::Geometry)]),
        literal(Value::Int(0), Type::Int),
        Type::Geometry,
    );

    let got = eval_expr_or_pending(&project(receiver, "axis", Type::Axis), &ctx, &round);

    assert_eq!(got, Evaluated::Pending);
    assert_eq!(world.calls(), vec![]);
}

// ── A ctor's identity fold never sees the world (D6) ────────────────────────

const CTOR: &str = "B";

fn member_ref(member: &str, ty: Type) -> CompiledExpr {
    read(ValueCellId::new(CTOR, member), ty)
}

/// Stand-in for reify-eval's symbolic selector hook: `stub_sel(x)` names the
/// value `x` has in the scope the hook was handed, and is Undef when that
/// scope holds no `x`.
fn stub_mint(expr: &CompiledExpr, values: &ValueMap, _: &mut Vec<Diagnostic>) -> Option<Value> {
    let CompiledExprKind::FunctionCall { function, args } = &expr.kind else {
        return None;
    };
    if function.name != "stub_sel" {
        return None;
    }
    match args.first().map(|a| &a.kind) {
        Some(CompiledExprKind::ValueRef(id)) => values
            .get(id)
            .map(|target| Value::String(format!("selector over {target:?}"))),
        _ => None,
    }
}

fn stub_sel(arg: CompiledExpr) -> CompiledExpr {
    CompiledExpr {
        content_hash: reify_core::ContentHash::of(b"stub_sel").combine(arg.content_hash),
        result_type: Type::Geometry,
        kind: CompiledExprKind::FunctionCall {
            function: ResolvedFunction {
                name: "stub_sel".to_string(),
                qualified_name: "std::stub_sel".to_string(),
            },
            args: vec![arg],
        },
    }
}

/// `B(cyl: <handle>)` whose template holds `lets` and `geometry_lets`.
fn ctor_over_cyl(
    lets: Vec<(String, CompiledExpr)>,
    geometry_lets: Vec<CtorGeometryLet>,
) -> CompiledExpr {
    CompiledExpr::structure_instance_ctor(
        reify_ir::StructureTypeId(0),
        CTOR.to_string(),
        1,
        vec![("cyl".to_string(), literal(handle(), Type::Geometry))],
        vec![],
        lets,
        geometry_lets,
        None,
        Type::StructureRef(CTOR.to_string()),
    )
}

fn construct(expr: &CompiledExpr, world: Option<&StubWorld>) -> Value {
    let outer = ValueMap::new();
    let ctx = EvalContext::simple(&outer).with_symbolic_selector_ctor(stub_mint);
    let ctx = match world {
        Some(world) => ctx.with_realized_queries(world),
        None => ctx,
    };
    let instance = eval_expr(expr, &ctx);
    assert!(
        matches!(instance, Value::StructureInstance(_)),
        "ctor must build a StructureInstance, got {instance:?}"
    );
    instance
}

/// The geometry let `body` hashes `cyl.axis` into its identity, and `tip`
/// selects over `body` in member scope. With a world attached the fold still
/// evaluates `cyl.axis` without it, so no handle is minted over a resolved
/// datum and the instance is the one built with no world.
#[test]
fn a_ctor_geometry_lets_identity_fold_never_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let body = CtorGeometryLet {
        member: "body".to_string(),
        realization: RealizationNodeId::new(CTOR, 0),
        upstream_args: vec![(
            "axis".to_string(),
            project(member_ref("cyl", Type::Geometry), "axis", Type::Axis),
        )],
    };
    let ctor = ctor_over_cyl(
        vec![(
            "tip".to_string(),
            stub_sel(member_ref("body", Type::Geometry)),
        )],
        vec![body],
    );

    let with_world = construct(&ctor, Some(&world));
    let without_world = construct(&ctor, None);

    assert_eq!(world.calls(), vec![]);
    assert_eq!(with_world, without_world);
}

#[test]
fn a_ctor_field_member_reading_a_datum_asks_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(axis_value()));
    let ctor = ctor_over_cyl(
        vec![(
            "ax".to_string(),
            project(member_ref("cyl", Type::Geometry), "axis", Type::Axis),
        )],
        vec![],
    );

    let Value::StructureInstance(instance) = construct(&ctor, Some(&world)) else {
        unreachable!("construct asserts a StructureInstance");
    };

    assert_eq!(instance.fields.get("ax"), Some(&axis_value()));
    assert_eq!(
        world.calls(),
        vec![(feature_datum(DatumMember::Axis), vec![handle()])]
    );
}

// ── A selector coerced to geometry asks the world ───────────────────────────

fn sel_ref() -> CompiledExpr {
    read(cell("sel"), Type::Selector(ManifoldKind::Face))
}

fn handle_list() -> Value {
    Value::List(vec![handle()])
}

fn resolve(selector: CompiledExpr) -> CompiledExpr {
    CompiledExpr::resolve_selector(selector)
}

/// Evaluate `expr` over a store holding `sel`, with `world` attached when
/// given, returning the value and the undef causes recorded.
fn eval_over_sel(
    expr: &CompiledExpr,
    sel: Value,
    world: Option<&StubWorld>,
) -> (Value, Vec<UndefCause>) {
    let values = store(&[("sel", sel)]);
    let causes = RefCell::new(Vec::new());
    let ctx = EvalContext::new(&values, &[]).with_undef_cause_sink(&causes);
    let ctx = match world {
        Some(world) => ctx.with_realized_queries(world),
        None => ctx,
    };
    let got = eval_expr(expr, &ctx);
    (got, causes.into_inner())
}

#[test]
fn a_resolved_selector_is_the_worlds_list() {
    let world = StubWorld::answering(RealizedAnswer::Value(handle_list()));

    let (got, causes) = eval_over_sel(&resolve(sel_ref()), face_selector(), Some(&world));

    assert_eq!(got, handle_list());
    assert_eq!(
        world.calls(),
        vec![(
            selector_geometry(SelectorCoercion::List),
            vec![face_selector()]
        )]
    );
    assert!(causes.is_empty(), "{causes:?}");
}

#[test]
fn with_no_world_a_resolved_selector_passes_the_selector_through() {
    let (got, causes) = eval_over_sel(&resolve(sel_ref()), face_selector(), None);

    assert_eq!(got, face_selector());
    assert!(causes.is_empty(), "{causes:?}");
}

#[test]
fn a_world_awaiting_realization_passes_the_selector_through() {
    let world = StubWorld::answering(RealizedAnswer::AwaitingRealization);

    let (got, causes) = eval_over_sel(&resolve(sel_ref()), face_selector(), Some(&world));

    assert_eq!(got, face_selector());
    assert_eq!(world.calls().len(), 1, "{:?}", world.calls());
    assert!(causes.is_empty(), "{causes:?}");
}

/// `single`'s own contract failure is the one cause recorded; its span is a
/// placeholder, so only the code is matched.
fn is_one_op_contract_failure(causes: &[UndefCause]) -> bool {
    matches!(
        causes,
        [UndefCause::OpContractFailed {
            code: DiagnosticCode::OpContractViolation,
            ..
        }]
    )
}

/// `single(selector)` as the compiler emits it: `coerce_list_helper_args`
/// wraps the selector argument in `ResolveSelector`.
fn single_of_sel() -> CompiledExpr {
    std_call("single", vec![resolve(sel_ref())], Type::Geometry)
}

#[test]
fn with_no_world_single_of_a_selector_is_undef_with_an_op_contract_failure() {
    let expr = single_of_sel();

    let (got, causes) = eval_over_sel(&expr, face_selector(), None);

    assert!(got.is_undef(), "{got:?}");
    assert!(is_one_op_contract_failure(&causes), "{causes:?}");
}

#[test]
fn a_world_awaiting_realization_leaves_single_of_a_selector_undef_with_an_op_contract_failure() {
    let world = StubWorld::answering(RealizedAnswer::AwaitingRealization);
    let expr = single_of_sel();

    let (got, causes) = eval_over_sel(&expr, face_selector(), Some(&world));

    assert!(got.is_undef(), "{got:?}");
    assert!(is_one_op_contract_failure(&causes), "{causes:?}");
    assert_eq!(
        world.calls(),
        vec![
            (
                selector_geometry(SelectorCoercion::List),
                vec![face_selector()]
            ),
            (
                selector_geometry(SelectorCoercion::Single),
                vec![face_selector()]
            ),
        ]
    );
}

#[test]
fn with_no_world_an_index_into_a_selector_is_undef_and_records_no_cause() {
    let expr =
        CompiledExpr::index_access(sel_ref(), literal(Value::Int(0), Type::Int), Type::Geometry);

    let (got, causes) = eval_over_sel(&expr, face_selector(), None);

    assert!(got.is_undef(), "{got:?}");
    assert!(causes.is_empty(), "{causes:?}");
}

/// The datum's receiver is already undef, so the datum probe is never reached
/// and no `AwaitingRealization` is recorded.
#[test]
fn with_no_world_a_datum_read_through_single_carries_singles_cause() {
    let expr = project(single_of_sel(), "plane", Type::Plane);

    let (got, causes) = eval_over_sel(&expr, face_selector(), None);

    assert!(got.is_undef(), "{got:?}");
    assert!(is_one_op_contract_failure(&causes), "{causes:?}");
}

#[test]
fn a_failed_answer_leaves_the_resolved_selector_undef_with_the_worlds_cause() {
    let cause = UndefCause::OpContractFailed {
        code: DiagnosticCode::OpContractViolation,
        span: SourceSpan::empty(0),
    };
    let world = StubWorld::answering(RealizedAnswer::Failed(cause.clone()));

    let (got, causes) = eval_over_sel(&resolve(sel_ref()), face_selector(), Some(&world));

    assert!(got.is_undef(), "{got:?}");
    assert_eq!(causes, vec![cause]);
}

/// The coercion is value-driven: an operand that already evaluated to a list
/// is the list, and the world is not asked.
#[test]
fn a_resolved_list_passes_through_without_asking_the_world() {
    let world = StubWorld::answering(RealizedAnswer::Value(Value::List(vec![])));

    let (got, causes) = eval_over_sel(
        &resolve(read(cell("sel"), Type::List(Box::new(Type::Geometry)))),
        handle_list(),
        Some(&world),
    );

    assert_eq!(got, handle_list());
    assert_eq!(world.calls(), vec![]);
    assert!(causes.is_empty(), "{causes:?}");
}

#[test]
fn an_index_into_a_selector_is_the_worlds_element() {
    let world = StubWorld::answering(RealizedAnswer::Value(handle()));
    let expr =
        CompiledExpr::index_access(sel_ref(), literal(Value::Int(2), Type::Int), Type::Geometry);

    let (got, _) = eval_over_sel(&expr, face_selector(), Some(&world));

    assert_eq!(got, handle());
    assert_eq!(
        world.calls(),
        vec![(
            selector_geometry(SelectorCoercion::Index(2)),
            vec![face_selector()]
        )]
    );
}

#[test]
fn single_of_a_selector_is_the_worlds_element() {
    let world = StubWorld::answering(RealizedAnswer::Value(handle()));
    let expr = std_call("single", vec![sel_ref()], Type::Geometry);

    let (got, _) = eval_over_sel(&expr, face_selector(), Some(&world));

    assert_eq!(got, handle());
    assert_eq!(
        world.calls(),
        vec![(
            selector_geometry(SelectorCoercion::Single),
            vec![face_selector()]
        )]
    );
}

/// `[sel, late][0]`: a selector read beside an operand not here yet.
fn sel_beside_a_pending_operand() -> CompiledExpr {
    CompiledExpr::index_access(
        list_expr(vec![
            sel_ref(),
            read(cell("late"), Type::Selector(ManifoldKind::Face)),
        ]),
        literal(Value::Int(0), Type::Int),
        Type::Selector(ManifoldKind::Face),
    )
}

#[test]
fn a_selector_read_beside_a_pending_operand_never_asks_the_world() {
    let empty = ValueMap::new();
    let round = RoundStore {
        here: vec![(cell("sel"), face_selector())],
    };
    let coercions = [
        resolve(sel_beside_a_pending_operand()),
        CompiledExpr::index_access(
            sel_beside_a_pending_operand(),
            literal(Value::Int(0), Type::Int),
            Type::Geometry,
        ),
        std_call(
            "single",
            vec![sel_beside_a_pending_operand()],
            Type::Geometry,
        ),
    ];
    for expr in &coercions {
        let world = StubWorld::answering(RealizedAnswer::Value(handle_list()));
        let ctx = EvalContext::new(&empty, &[]).with_realized_queries(&world);

        let got = eval_expr_or_pending(expr, &ctx, &round);

        assert_eq!(got, Evaluated::Pending, "{expr:?}");
        assert_eq!(world.calls(), vec![], "{expr:?}");
    }
}
