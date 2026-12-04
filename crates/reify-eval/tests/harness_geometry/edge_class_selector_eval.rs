//! Kernel-free `Engine::eval` of the edge-class selectors (task #5202): each
//! name mints a symbolic `Selector(Edge)` leaf whose query fixes the class, with
//! `tol` defaulting to 1° and taking the let-bound angle when one is passed.
//! `vertical_edges` is sugar for `edges_parallel_to(.., dir(0, 0, 1), ..)`, so
//! the two evaluate to the same value.

use reify_constraints::SimpleConstraintChecker;
use reify_core::identity::ValueCellId;
use reify_core::ty::SelectorKind;
use reify_eval::Engine;
use reify_ir::value::{EdgeConvexity, LeafQuery};
use reify_ir::{Value, ValueMap};
use reify_test_support::{assert_selector_leaf_targeting, compile_source_with_stdlib, errors_only};

const WIDGET_SRC: &str = r#"structure def Widget {
    param width  : Length = 10mm
    param height : Length = 20mm
    param depth  : Length = 30mm
    param body   : Solid  = box(width, height, depth)
    let up = dir(0, 0, 1)
    let tol = 3deg
    let top_edges_default = top_edges(body)
    let top_edges_tol = top_edges(body, tol)
    let bottom_edges_default = bottom_edges(body)
    let bottom_edges_tol = bottom_edges(body, tol)
    let vertical_edges_default = vertical_edges(body)
    let vertical_edges_tol = vertical_edges(body, tol)
    let concave_edges_default = concave_edges(body)
    let concave_edges_tol = concave_edges(body, tol)
    let convex_edges_default = convex_edges(body)
    let convex_edges_tol = convex_edges(body, tol)
    let parallel_to_up = edges_parallel_to(body, up, tol)
}"#;

const ONE_DEG: f64 = std::f64::consts::PI / 180.0;
const THREE_DEG: f64 = 3.0 * ONE_DEG;
const UP: [f64; 3] = [0.0, 0.0, 1.0];
const DOWN: [f64; 3] = [0.0, 0.0, -1.0];

fn eval_widget() -> ValueMap {
    let compiled = compile_source_with_stdlib(WIDGET_SRC);
    let errors = errors_only(&compiled);
    assert!(
        errors.is_empty(),
        "WIDGET_SRC must compile clean, got {errors:#?}"
    );
    let mut engine = Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(SimpleConstraintChecker),
        None,
    );
    engine.eval(&compiled).values
}

fn cell(values: &ValueMap, name: &str) -> Value {
    values.get_or_undef(&ValueCellId::new("Widget", name))
}

fn assert_tol(label: &str, actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 1e-12,
        "{label}: tol_rad must be {expected}, got {actual}"
    );
}

/// The selector name's leaf query, as a function of the tolerance it carries.
fn expected_query(name: &str, tol_rad: f64) -> LeafQuery {
    match name {
        "top_edges" => LeafQuery::BoundaryOfFacesByNormal { dir: UP, tol_rad },
        "bottom_edges" => LeafQuery::BoundaryOfFacesByNormal { dir: DOWN, tol_rad },
        "vertical_edges" => LeafQuery::ByParallel { axis: UP, tol_rad },
        "concave_edges" => LeafQuery::ByConvexity {
            convexity: EdgeConvexity::Concave,
            tol_rad,
        },
        "convex_edges" => LeafQuery::ByConvexity {
            convexity: EdgeConvexity::Convex,
            tol_rad,
        },
        other => panic!("no expected query for {other}"),
    }
}

/// Compare everything but the tolerance exactly, and the tolerance to 1e-12.
fn assert_query_matches(label: &str, actual: &LeafQuery, expected: &LeafQuery) {
    match (actual, expected) {
        (
            LeafQuery::BoundaryOfFacesByNormal { dir, tol_rad },
            LeafQuery::BoundaryOfFacesByNormal {
                dir: want_dir,
                tol_rad: want_tol,
            },
        ) => {
            assert_eq!(dir, want_dir, "{label}: dir");
            assert_tol(label, *tol_rad, *want_tol);
        }
        (
            LeafQuery::ByParallel { axis, tol_rad },
            LeafQuery::ByParallel {
                axis: want_axis,
                tol_rad: want_tol,
            },
        ) => {
            assert_eq!(axis, want_axis, "{label}: axis");
            assert_tol(label, *tol_rad, *want_tol);
        }
        (
            LeafQuery::ByConvexity { convexity, tol_rad },
            LeafQuery::ByConvexity {
                convexity: want_convexity,
                tol_rad: want_tol,
            },
        ) => {
            assert_eq!(convexity, want_convexity, "{label}: convexity");
            assert_tol(label, *tol_rad, *want_tol);
        }
        _ => panic!("{label}: expected a leaf query shaped like {expected:?}, got {actual:?}"),
    }
}

#[test]
fn each_name_mints_its_symbolic_edge_leaf_at_both_arities() {
    let values = eval_widget();
    for name in [
        "top_edges",
        "bottom_edges",
        "vertical_edges",
        "concave_edges",
        "convex_edges",
    ] {
        for (suffix, tol_rad) in [("default", ONE_DEG), ("tol", THREE_DEG)] {
            let label = format!("Widget.{name}_{suffix}");
            let value = cell(&values, &format!("{name}_{suffix}"));
            let expected = expected_query(name, tol_rad);
            assert_selector_leaf_targeting(
                Some(&value),
                &label,
                SelectorKind::Edge,
                None,
                |query| assert_query_matches(&label, query, &expected),
            );
        }
    }
}

#[test]
fn vertical_edges_is_edges_parallel_to_up() {
    let values = eval_widget();
    let sugar = cell(&values, "vertical_edges_tol");
    let spelled_out = cell(&values, "parallel_to_up");
    assert!(
        matches!(sugar, Value::Selector(_)),
        "vertical_edges_tol: {sugar:?}"
    );
    assert_eq!(sugar.content_hash(), spelled_out.content_hash());
    assert_eq!(sugar, spelled_out);
}
