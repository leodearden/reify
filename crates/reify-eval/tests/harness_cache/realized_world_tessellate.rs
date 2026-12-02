//! Realized-world α #10154 (PRD `docs/prds/v0_6/realized-world-evaluation.md`
//! D11, D12, §5.6): a feature datum or a curated selection reaches its op on
//! the tessellate entries, cold and selective-warm.
//!
//! - Cold (B14): `tessellate_realizations` renders a consumer whose argument
//!   reads a datum or a curated selection, inline or let-bound. A cell the
//!   walk evaluates after a realization reads its realized handle (D11).
//! - Selective-warm, demand set and two renders behind it: an edit neither
//!   the consumer nor its receiver reads leaves a datum consumer exempt,
//!   inline (B10) or let-bound (B10b). An edit the datum's receiver reads
//!   re-runs the consumer and its mesh follows (B11). An edit only the
//!   consumer reads re-runs the consumer together with the unchanged producer
//!   it reaches through the datum or the selection (B15).
//!
//! Oracle: per-realization dispatch tallies, the consumer's mesh and its
//! bounding box, and the absence of an unresolved-argument diagnostic. Real
//! OCCT, since a datum and a curated selection need a kernel that answers
//! topology questions; each test skips with one line without it.

use reify_compiler::CompiledModule;
use reify_constraints::SimpleConstraintChecker;
use reify_core::{RealizationNodeId, ValueCellId};
use reify_eval::cache::NodeId;
use reify_eval::{BuildScheduler, Engine, MeshSurface, TessellateResult};
use reify_ir::Value;
use reify_test_support::{errors_only, mm, parse_and_compile_with_stdlib};

const ENTITY: &str = "P";

/// The phrases an op's diagnostic carries when an argument reached it
/// unresolved.
const UNRESOLVED: [&str; 2] = ["got undef", "did not resolve"];

/// A structure `P` patterning `g` about `axis`, a datum of the revolved
/// cylinder `cyl`, with the further members `lets`. `px` moves `cyl`, `n` is
/// read by the pattern alone, and `k` only by the independent body `c`.
fn pattern(lets: &str, axis: &str) -> String {
    format!(
        "structure P {{
    param px : Length = -10mm
    param n : Int = 4
    param k : Length = 5mm
    let cyl = revolve(rectangle(20mm, 10mm), point3(px, 0mm, 0mm), dir(0.0, 1.0, 0.0), 6.283185307179586rad)
    let g = box(2mm, 2mm, 2mm)
    let c = box(k, 5mm, 5mm)
    {lets}
    let r = circular_pattern(g, {axis}, n, 90deg)
}}"
    )
}

/// The pattern about `cyl.axis` written in the op's argument.
fn inline_pattern() -> String {
    pattern("", "cyl.axis")
}

/// The pattern about `a`, a let bound to `cyl.axis`.
fn let_bound_pattern() -> String {
    pattern("let a : Axis = cyl.axis", "a")
}

/// A structure `P` filleting the box `b` along `selection`, with the further
/// members `lets`. `radius` is read by the fillet alone.
fn fillet(lets: &str, selection: &str) -> String {
    format!(
        "structure P {{
    param radius : Length = 1mm
    let b = box(50mm, 30mm, 10mm)
    {lets}
    let r = fillet(b, {selection}, radius)
}}"
    )
}

fn inline_fillet() -> String {
    fillet("", "edges(b)")
}

fn let_bound_fillet() -> String {
    fillet("let e = edges(b)", "e")
}

/// B1's inline plane datum, of a face selected from the box `b`.
const INLINE_PLANE_MIRROR: &str = "structure P {
    let b = box(10mm, 20mm, 30mm)
    let top = single(faces_by_normal(b, dir(0, 0, 1), 1deg))
    let r = mirror(b, top.plane)
}";

/// A real-OCCT engine under the unified schedule over `source`, which must
/// compile cleanly, or `None` (after one skip line) when OCCT is absent.
fn occt_engine(source: &str, what: &str) -> Option<(CompiledModule, Engine)> {
    let compiled = parse_and_compile_with_stdlib(source);
    assert!(
        errors_only(&compiled).is_empty(),
        "{what} must compile cleanly, got {:#?}",
        errors_only(&compiled)
    );
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping real-OCCT assertions for {what}: OCCT not available");
        return None;
    }
    let mut planner = reify_geometry::SingleKernelHolder::new();
    planner.register_kernel(Box::new(reify_kernel_occt::OcctKernelHandle::spawn()));
    let mut engine = Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(SimpleConstraintChecker),
        Some(Box::new(planner)),
    );
    engine.set_build_scheduler(BuildScheduler::UnifiedDag);
    Some((compiled, engine))
}

/// The id of `P`'s realization bound to `name`.
fn rid(compiled: &CompiledModule, name: &str) -> RealizationNodeId {
    compiled
        .templates
        .iter()
        .flat_map(|t| t.realizations.iter())
        .find(|r| r.id.entity == ENTITY && r.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("the fixture must compile a realization {ENTITY}.{name}"))
        .id
        .clone()
}

fn tally(engine: &Engine, compiled: &CompiledModule, name: &str) -> usize {
    engine
        .last_dispatch_count_by_realization()
        .get(&rid(compiled, name))
        .copied()
        .unwrap_or(0)
}

/// `(name, tally)` for every realization of `P`, for assertion messages.
fn tallies(engine: &Engine, compiled: &CompiledModule) -> Vec<(String, usize)> {
    compiled
        .templates
        .iter()
        .flat_map(|t| t.realizations.iter())
        .filter_map(|r| r.name.clone())
        .map(|name| {
            let n = tally(engine, compiled, &name);
            (name, n)
        })
        .collect()
}

fn mesh_of<'a>(
    result: &'a TessellateResult,
    compiled: &CompiledModule,
    name: &str,
) -> Option<&'a MeshSurface> {
    let path = rid(compiled, name).to_string();
    result.meshes.iter().find(|m| m.entity_path == path)
}

/// The x-extent `(min, max)` of `P.name`'s mesh, in metres.
#[track_caller]
fn x_extent(result: &TessellateResult, compiled: &CompiledModule, name: &str) -> (f32, f32) {
    let surface =
        mesh_of(result, compiled, name).unwrap_or_else(|| panic!("P.{name} must be rendered"));
    surface
        .mesh
        .vertices
        .chunks_exact(3)
        .map(|v| v[0])
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        })
}

/// `P.name` was rendered, and no op reported an argument that reached it
/// unresolved.
#[track_caller]
fn assert_rendered(result: &TessellateResult, compiled: &CompiledModule, name: &str, what: &str) {
    let unresolved: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .filter(|m| UNRESOLVED.iter().any(|phrase| m.contains(phrase)))
        .collect();
    assert!(
        unresolved.is_empty(),
        "{what}: no argument may reach its op unresolved, got {unresolved:#?}"
    );
    assert!(
        mesh_of(result, compiled, name).is_some(),
        "{what}: P.{name} must be rendered, got meshes for {:?}",
        result
            .meshes
            .iter()
            .map(|m| &m.entity_path)
            .collect::<Vec<_>>()
    );
}

/// Evaluates, demands every realization of `P` and renders twice, asserting
/// the first render draws `consumer` and the second runs nothing. Returns the
/// first render.
fn warm(engine: &mut Engine, compiled: &CompiledModule, consumer: &str) -> TessellateResult {
    engine.eval(compiled);
    let every = compiled
        .templates
        .iter()
        .flat_map(|t| t.realizations.iter())
        .map(|r| NodeId::Realization(r.id.clone()));
    engine.set_demand_selective(every);

    let first = render(engine, compiled);
    assert_rendered(&first, compiled, consumer, "premise: the first render");
    render(engine, compiled);
    let reused = tallies(engine, compiled);
    assert!(
        reused.iter().all(|(_, n)| *n == 0),
        "premise: a render after no edit runs nothing: {reused:?}"
    );
    first
}

fn render(engine: &mut Engine, compiled: &CompiledModule) -> TessellateResult {
    engine
        .tessellate_snapshot(compiled)
        .expect("tessellate_snapshot answers after eval()")
}

fn edit(engine: &mut Engine, param: &str, value: Value) {
    engine
        .edit_param(ValueCellId::new(ENTITY, param), value)
        .unwrap_or_else(|e| panic!("edit_param(P.{param}) must succeed: {e:?}"));
}

// ── B14: cold ────────────────────────────────────────────────────────────────

#[test]
fn a_cold_tessellate_renders_ops_fed_a_datum_or_a_curated_selection() {
    let cases = [
        ("inline axis datum", inline_pattern()),
        ("inline plane datum", INLINE_PLANE_MIRROR.to_string()),
        ("inline curated fillet", inline_fillet()),
        ("let-bound curated fillet", let_bound_fillet()),
    ];
    for (what, source) in cases {
        let Some((compiled, mut engine)) = occt_engine(&source, what) else {
            return;
        };

        let result = engine.tessellate_realizations(&compiled);

        assert_rendered(&result, &compiled, "r", what);
    }
}

/// `h`'s field `g` is fed the body `b`, which the walk realizes before `h`.
const CTOR_OF_A_BODY: &str = "structure def H2 { param g : Geometry }

structure P {
    let b = box(10mm, 10mm, 10mm)
    let h = H2(g: b)
}";

/// `P.h`'s field `g` holds the body's realized handle.
#[track_caller]
fn assert_ctor_field_realized(values: &reify_ir::ValueMap, what: &str) {
    let g = match values.get(&ValueCellId::new(ENTITY, "h")) {
        Some(Value::StructureInstance(data)) => data.fields.get("g"),
        other => panic!("{what}: P.h must be an H2 instance, got {other:?}"),
    };
    assert!(
        matches!(
            g,
            Some(Value::GeometryHandle {
                kernel_handle: Some(_),
                ..
            })
        ),
        "{what}: H2.g must hold b's realized handle, got {g:?}"
    );
}

/// D11: a cell the walk evaluates after a realization reads that
/// realization's handle on a tessellate entry as on the build entries.
#[test]
fn a_cold_tessellate_gives_a_ctor_field_its_bodys_realized_handle() {
    let what = "ctor field fed a body";
    let Some((compiled, mut engine)) = occt_engine(CTOR_OF_A_BODY, what) else {
        return;
    };
    let built = engine.build(&compiled, reify_ir::ExportFormat::Step);
    assert_ctor_field_realized(&built.values, "premise: build");
    let (_, mut engine) = occt_engine(CTOR_OF_A_BODY, what).expect("OCCT is available");

    let result = engine.tessellate_realizations(&compiled);

    assert_ctor_field_realized(&result.values, "cold tessellate");
}

// ── B10, B10b: an edit neither the consumer nor its receiver reads ───────────

/// B10, and B10b's let-bound form. The PRD predicted the let-bound form
/// re-runs (D6's conservative limit); the selective gate folds over the
/// snapshot's values, where the let-bound datum is never resolved, so its
/// fold does not move either and the consumer is exempt.
#[test]
fn an_unrelated_edit_leaves_a_datum_consumer_exempt() {
    for (what, source) in [
        ("inline datum (B10)", inline_pattern()),
        ("let-bound datum (B10b)", let_bound_pattern()),
    ] {
        let Some((compiled, mut engine)) = occt_engine(&source, what) else {
            return;
        };
        warm(&mut engine, &compiled, "r");

        edit(&mut engine, "k", mm(10.0));
        render(&mut engine, &compiled);

        let seen = tallies(&engine, &compiled);
        assert!(
            tally(&engine, &compiled, "c") > 0,
            "{what}: premise: the edited c re-runs: {seen:?}"
        );
        assert_eq!(
            tally(&engine, &compiled, "r"),
            0,
            "{what}: the consumer is exempt from an unrelated edit: {seen:?}"
        );
    }
}

// ── B11: an edit the receiver reads ──────────────────────────────────────────

#[test]
fn a_receiver_edit_re_runs_the_datum_consumer_and_its_mesh_follows() {
    for (what, source) in [
        ("inline datum (B11)", inline_pattern()),
        ("let-bound datum (B11)", let_bound_pattern()),
    ] {
        let Some((compiled, mut engine)) = occt_engine(&source, what) else {
            return;
        };
        let before = x_extent(&warm(&mut engine, &compiled, "r"), &compiled, "r");

        edit(&mut engine, "px", mm(-20.0));
        let result = render(&mut engine, &compiled);

        let seen = tallies(&engine, &compiled);
        assert!(
            tally(&engine, &compiled, "r") > 0,
            "{what}: the consumer re-runs: {seen:?}"
        );
        assert_rendered(&result, &compiled, "r", what);
        let after = x_extent(&result, &compiled, "r");
        assert!(
            (after.0 - before.0).abs() > 1e-3,
            "{what}: the pattern follows its moved axis, x-extent {before:?} then {after:?}"
        );
    }
}

// ── B15: an edit only the consumer reads ─────────────────────────────────────

#[test]
fn a_pattern_count_edit_re_runs_the_unchanged_cylinder_its_datum_reads() {
    for (what, source) in [
        ("inline datum (B15)", inline_pattern()),
        ("let-bound datum (B15)", let_bound_pattern()),
    ] {
        let Some((compiled, mut engine)) = occt_engine(&source, what) else {
            return;
        };
        warm(&mut engine, &compiled, "r");

        edit(&mut engine, "n", Value::Int(3));
        let result = render(&mut engine, &compiled);

        let seen = tallies(&engine, &compiled);
        assert!(
            tally(&engine, &compiled, "cyl") > 0,
            "{what}: the unchanged cylinder the datum reads runs: {seen:?}"
        );
        assert_rendered(&result, &compiled, "r", what);
        assert!(
            tally(&engine, &compiled, "r") > 0,
            "{what}: the consumer re-tessellates: {seen:?}"
        );
        assert_eq!(
            tally(&engine, &compiled, "c"),
            0,
            "{what}: the independent c stays exempt: {seen:?}"
        );
    }
}

#[test]
fn a_fillet_radius_edit_re_runs_the_unchanged_body_its_selection_reads() {
    for (what, source) in [
        ("inline curated fillet (B15)", inline_fillet()),
        ("let-bound curated fillet (B15)", let_bound_fillet()),
    ] {
        let Some((compiled, mut engine)) = occt_engine(&source, what) else {
            return;
        };
        warm(&mut engine, &compiled, "r");

        edit(&mut engine, "radius", mm(2.0));
        let result = render(&mut engine, &compiled);

        let seen = tallies(&engine, &compiled);
        assert!(
            tally(&engine, &compiled, "r") > 0,
            "{what}: the fillet re-tessellates: {seen:?}"
        );
        assert!(
            tally(&engine, &compiled, "b") > 0,
            "{what}: the unchanged body the selection reads runs: {seen:?}"
        );
        assert_rendered(&result, &compiled, "r", what);
    }
}
