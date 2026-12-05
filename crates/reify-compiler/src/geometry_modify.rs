use reify_core::{Diagnostic, DiagnosticLabel, SourceSpan};
use reify_ir::CompiledExpr;

use crate::arg_check::{check_arg_count_at_least, check_arg_count_exact};
use crate::types::{CompiledGeometryOp, GeomRef, ModifyKind};

/// Shared helper for 2-argument modify operations (thicken, chamfer, fillet).
///
/// Validates that exactly 2 arguments were provided, emits a labeled diagnostic if not,
/// then builds `CompiledGeometryOp::Modify` with args `[("target", ...), (arg2_name, ...)]`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_modify_2arg(
    name: &str,
    kind: ModifyKind,
    arg2_name: &str,
    compiled_args: Vec<CompiledExpr>,
    target: GeomRef,
    expr_span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
    mut sub_ops: Vec<CompiledGeometryOp>,
) -> Option<Vec<CompiledGeometryOp>> {
    if !check_arg_count_exact(name, compiled_args.len(), 2, expr_span, diagnostics) {
        return None;
    }
    let mut it = compiled_args.into_iter();
    let op = CompiledGeometryOp::Modify {
        kind,
        target,
        args: vec![
            ("target".to_string(), it.next().unwrap()),
            (arg2_name.to_string(), it.next().unwrap()),
        ],
    };
    sub_ops.push(op);
    Some(sub_ops)
}

/// A curated edge or face selection, as the op reads it: wrapped in
/// `ResolveSelector` unless its static type is already `List<Geometry>`. The
/// wrap is value-driven when evaluated, so a value that is not a selector
/// passes through it unchanged.
fn curated_selection(arg: CompiledExpr) -> CompiledExpr {
    if crate::coerce::is_list_geometry(&arg.result_type) {
        arg
    } else {
        CompiledExpr::resolve_selector(arg)
    }
}

/// Compile a modify operation into CompiledGeometryOps.
///
/// Takes pre-resolved target GeomRef, expr_span for diagnostics, and pre-accumulated sub_ops.
///
/// All arms use the passed `target`, push to sub_ops, and return Some(sub_ops).
///
/// chamfer/fillet are registered in geometry_arg_indices() alongside
/// shell/thicken/draft, so their target is resolved via geom_ref(0) in the caller
/// (geometry.rs). This function honours whatever target it receives.
pub(crate) fn compile_modify_op(
    name: &str,
    compiled_args: Vec<CompiledExpr>,
    target: GeomRef,
    expr_span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
    mut sub_ops: Vec<CompiledGeometryOp>,
) -> Option<Vec<CompiledGeometryOp>> {
    match name {
        // shell(target, thickness, ...)
        "shell" => {
            if !check_arg_count_at_least("shell", compiled_args.len(), 2, expr_span, diagnostics) {
                return None;
            }
            let mut it = compiled_args.into_iter();
            let mut shell_args = vec![
                ("target".to_string(), it.next().unwrap()),
                ("thickness".to_string(), it.next().unwrap()),
            ];
            // Remaining args are face indices to remove
            for (i, expr) in it.enumerate() {
                shell_args.push((format!("face_{}", i), expr));
            }
            let op = CompiledGeometryOp::Modify {
                kind: ModifyKind::Shell,
                target,
                args: shell_args,
            };
            sub_ops.push(op);
            Some(sub_ops)
        }
        // thicken(target, offset)
        "thicken" => compile_modify_2arg(
            "thicken",
            ModifyKind::Thicken,
            "offset",
            compiled_args,
            target,
            expr_span,
            diagnostics,
            sub_ops,
        ),
        // zone_slab(face, width) — offset face ±w/2 and cap into a centered slab solid
        "zone_slab" => compile_modify_2arg(
            "zone_slab",
            ModifyKind::ZoneSlab,
            "width",
            compiled_args,
            target,
            expr_span,
            diagnostics,
            sub_ops,
        ),
        // offset_solid(target, distance)
        "offset_solid" => compile_modify_2arg(
            "offset_solid",
            ModifyKind::OffsetSolid,
            "distance",
            compiled_args,
            target,
            expr_span,
            diagnostics,
            sub_ops,
        ),
        // offset_surface(surface, distance) — no 3-arg overload, unlike offset_curve.
        "offset_surface" => compile_modify_2arg(
            "offset_surface",
            ModifyKind::OffsetSurface,
            "distance",
            compiled_args,
            target,
            expr_span,
            diagnostics,
            sub_ops,
        ),
        // offset_curve(curve, distance)            — 2-arg planar offset (overload 1)
        // offset_curve(curve, distance, reference) — 3-arg reference Surface (overload 2)
        // offset_curve(curve, distance, direction) — 3-arg Direction (overload 3)
        // The 3rd arg's role (reference Surface vs Direction) is
        // disambiguated at EVAL time on its Value variant, so the compiler stashes
        // it under the neutral name "third" and validates only the 2-or-3 arity here.
        "offset_curve" => match compiled_args.len() {
            2 => compile_modify_2arg(
                "offset_curve",
                ModifyKind::OffsetCurve,
                "distance",
                compiled_args,
                target,
                expr_span,
                diagnostics,
                sub_ops,
            ),
            3 => {
                let mut it = compiled_args.into_iter();
                let op = CompiledGeometryOp::Modify {
                    kind: ModifyKind::OffsetCurve,
                    target,
                    args: vec![
                        ("target".to_string(), it.next().unwrap()),
                        ("distance".to_string(), it.next().unwrap()),
                        ("third".to_string(), it.next().unwrap()),
                    ],
                };
                sub_ops.push(op);
                Some(sub_ops)
            }
            // offset_curve accepts only the 2-arg planar form or the 3-arg
            // reference/direction form. Emit a labeled diagnostic mirroring
            // fillet/chamfer's range-arity message.
            got => {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "offset_curve() expects 2 or 3 arguments, got {got}"
                    ))
                    .with_label(DiagnosticLabel::new(expr_span, "wrong number of arguments")),
                );
                None
            }
        },
        // draft(target, angle, plane)            — 3-arg all-draftable back-compat
        // draft(target, faces, angle, plane)     — 4-arg curated face selection
        "draft" => match compiled_args.len() {
            3 => {
                let mut it = compiled_args.into_iter();
                let op = CompiledGeometryOp::Modify {
                    kind: ModifyKind::Draft,
                    target,
                    args: vec![
                        ("target".to_string(), it.next().unwrap()),
                        ("angle".to_string(), it.next().unwrap()),
                        ("plane".to_string(), it.next().unwrap()),
                    ],
                };
                sub_ops.push(op);
                Some(sub_ops)
            }
            4 => {
                let mut it = compiled_args.into_iter();
                let op = CompiledGeometryOp::Modify {
                    kind: ModifyKind::Draft,
                    target,
                    args: vec![
                        ("target".to_string(), it.next().unwrap()),
                        ("faces".to_string(), curated_selection(it.next().unwrap())),
                        ("angle".to_string(), it.next().unwrap()),
                        ("plane".to_string(), it.next().unwrap()),
                    ],
                };
                sub_ops.push(op);
                Some(sub_ops)
            }
            // draft accepts only the 3-arg all-draftable form or the 4-arg
            // curated-faces form — emit a labeled diagnostic mirroring fillet.
            got => {
                diagnostics.push(
                    Diagnostic::error(format!("draft() expects 3 or 4 arguments, got {got}"))
                        .with_label(DiagnosticLabel::new(expr_span, "wrong number of arguments")),
                );
                None
            }
        },
        // shell_open(target, thickness, open_faces)  — 3-arg curated face selection
        //
        // Mirrors the `draft` 4-arg and `fillet` 3-arg curated arms.
        // Routes to ModifyKind::Shell (same as the legacy `shell` arm) so the existing
        // Shell eval arm and IR variant are reused.  The eval arm branches on the
        // presence of the "open_faces" named arg to distinguish the curated from the
        // legacy numeric path.
        "shell_open" => {
            if !check_arg_count_exact("shell_open", compiled_args.len(), 3, expr_span, diagnostics)
            {
                return None;
            }
            let mut it = compiled_args.into_iter();
            let op = CompiledGeometryOp::Modify {
                kind: ModifyKind::Shell,
                target,
                args: vec![
                    ("target".to_string(), it.next().unwrap()),
                    ("thickness".to_string(), it.next().unwrap()),
                    (
                        "open_faces".to_string(),
                        curated_selection(it.next().unwrap()),
                    ),
                ],
            };
            sub_ops.push(op);
            Some(sub_ops)
        }
        // chamfer(target, distance)        — 2-arg all-edges back-compat
        // chamfer(target, edges, distance) — 3-arg curated edge selection
        "chamfer" => match compiled_args.len() {
            2 => compile_modify_2arg(
                "chamfer",
                ModifyKind::Chamfer,
                "distance",
                compiled_args,
                target,
                expr_span,
                diagnostics,
                sub_ops,
            ),
            3 => {
                let mut it = compiled_args.into_iter();
                let op = CompiledGeometryOp::Modify {
                    kind: ModifyKind::Chamfer,
                    target,
                    args: vec![
                        ("target".to_string(), it.next().unwrap()),
                        ("edges".to_string(), curated_selection(it.next().unwrap())),
                        ("distance".to_string(), it.next().unwrap()),
                    ],
                };
                sub_ops.push(op);
                Some(sub_ops)
            }
            // chamfer accepts only the 2-arg all-edges form or the 3-arg
            // curated-edges form; the 4-arg asymmetric form is chamfer_asymmetric.
            // Emit a labeled diagnostic mirroring fillet's range-arity message.
            got => {
                diagnostics.push(
                    Diagnostic::error(format!("chamfer() expects 2 or 3 arguments, got {got}"))
                        .with_label(DiagnosticLabel::new(expr_span, "wrong number of arguments")),
                );
                None
            }
        },
        // chamfer_asymmetric(target, edges, d1, d2) — 4-arg per-edge two-distance
        // chamfer (β, task 4185). Unlike chamfer, this form ALWAYS carries an
        // explicit `edges` selector and the two distinct setbacks `d1`/`d2`; it
        // lowers to ModifyKind::ChamferAsymmetric → GeometryOp::ChamferAsymmetric.
        "chamfer_asymmetric" => {
            if !check_arg_count_exact(
                "chamfer_asymmetric",
                compiled_args.len(),
                4,
                expr_span,
                diagnostics,
            ) {
                return None;
            }
            let mut it = compiled_args.into_iter();
            let op = CompiledGeometryOp::Modify {
                kind: ModifyKind::ChamferAsymmetric,
                target,
                args: vec![
                    ("target".to_string(), it.next().unwrap()),
                    ("edges".to_string(), curated_selection(it.next().unwrap())),
                    ("d1".to_string(), it.next().unwrap()),
                    ("d2".to_string(), it.next().unwrap()),
                ],
            };
            sub_ops.push(op);
            Some(sub_ops)
        }
        // fillet(target, radius)             — 2-arg all-edges back-compat
        // fillet(target, edges, radius)      — 3-arg curated edge selection
        "fillet" => match compiled_args.len() {
            2 => compile_modify_2arg(
                "fillet",
                ModifyKind::Fillet,
                "radius",
                compiled_args,
                target,
                expr_span,
                diagnostics,
                sub_ops,
            ),
            3 => {
                let mut it = compiled_args.into_iter();
                let op = CompiledGeometryOp::Modify {
                    kind: ModifyKind::Fillet,
                    target,
                    args: vec![
                        ("target".to_string(), it.next().unwrap()),
                        ("edges".to_string(), curated_selection(it.next().unwrap())),
                        ("radius".to_string(), it.next().unwrap()),
                    ],
                };
                sub_ops.push(op);
                Some(sub_ops)
            }
            // No range-arity helper exists (only exact/at_least), so emit a labeled
            // diagnostic mirroring check_arg_count_*'s format. fillet accepts only the
            // 2-arg all-edges form or the 3-arg curated-edges form.
            got => {
                diagnostics.push(
                    Diagnostic::error(format!("fillet() expects 2 or 3 arguments, got {got}"))
                        .with_label(DiagnosticLabel::new(expr_span, "wrong number of arguments")),
                );
                None
            }
        },
        // fillet_all(target, radius) — all-edges alias: identical to 2-arg fillet.
        // Uses compile_modify_2arg with ModifyKind::Fillet → CompiledGeometryOp::Modify{Fillet}
        // with NO "edges" arg, so it reaches the same eval None-edges branch as 2-arg fillet.
        "fillet_all" => compile_modify_2arg(
            "fillet_all",
            ModifyKind::Fillet,
            "radius",
            compiled_args,
            target,
            expr_span,
            diagnostics,
            sub_ops,
        ),
        _ => unreachable!("compile_modify_op called with non-modify name: {}", name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use reify_core::{DiagnosticCode, Type, ValueCellId};
    use reify_ir::{CompiledExprKind, Value};

    use crate::types::BooleanOp;

    fn scalar_literal(v: f64) -> CompiledExpr {
        CompiledExpr::literal(Value::Real(v), Type::dimensionless_scalar())
    }

    #[test]
    fn compile_modify_2arg_chamfer_builds_correct_args() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(5);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_2arg(
            "chamfer",
            ModifyKind::Chamfer,
            "distance",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_2arg should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Chamfer,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "distance"]);
            }
            other => panic!("expected Modify(Chamfer), got {:?}", other),
        }
    }

    #[test]
    fn compile_modify_2arg_thicken_builds_correct_args() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(3);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_2arg(
            "thicken",
            ModifyKind::Thicken,
            "offset",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_2arg should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Thicken,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "offset"]);
            }
            other => panic!("expected Modify(Thicken), got {:?}", other),
        }
    }

    #[test]
    fn compile_modify_2arg_fillet_builds_correct_args() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_2arg(
            "fillet",
            ModifyKind::Fillet,
            "radius",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_2arg should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Fillet,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "radius"]);
            }
            other => panic!("expected Modify(Fillet), got {:?}", other),
        }
    }

    /// 3-arg `fillet(solid, edges, radius)` is recognised by `compile_modify_op`
    /// and lowered to named args `[target, edges, radius]` (curated edge selection).
    #[test]
    fn compile_modify_op_fillet_3arg_builds_curated_edge_args() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "fillet",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op fillet (3-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Fillet,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "edges", "radius"]);
            }
            other => panic!("expected Modify(Fillet) with 3 args, got {:?}", other),
        }
    }

    /// 2-arg `fillet(solid, radius)` through `compile_modify_op` is unchanged
    /// (back-compat): named args `[target, radius]`, no `edges` slot.
    #[test]
    fn compile_modify_op_fillet_2arg_back_compat_through_dispatcher() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "fillet",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op fillet (2-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Fillet,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "radius"]);
            }
            other => panic!("expected Modify(Fillet) with 2 args, got {:?}", other),
        }
    }

    /// `fillet` accepts only 2 or 3 args: a 1-arg and a 4-arg call each return
    /// None and emit ≥1 arity diagnostic.
    #[test]
    fn compile_modify_op_fillet_rejects_1arg_and_4arg() {
        let span = SourceSpan::new(10, 20);
        // 1 arg → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![scalar_literal(1.0)];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "fillet",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 1-arg fillet");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 1-arg fillet"
            );
        }
        // 4 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
                scalar_literal(4.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "fillet",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 4-arg fillet");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 4-arg fillet"
            );
        }
    }

    /// 3-arg `chamfer(solid, edges, distance)` is recognised by `compile_modify_op`
    /// and lowered to named args `[target, edges, distance]` (curated edge
    /// selection), mirroring the 3-arg fillet form.
    #[test]
    fn compile_modify_op_chamfer_3arg_builds_curated_edge_args() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "chamfer",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op chamfer (3-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Chamfer,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "edges", "distance"]);
            }
            other => panic!("expected Modify(Chamfer) with 3 args, got {:?}", other),
        }
    }

    /// 2-arg `chamfer(solid, distance)` through `compile_modify_op` is unchanged
    /// (back-compat): named args `[target, distance]`, no `edges` slot.
    #[test]
    fn compile_modify_op_chamfer_2arg_back_compat() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "chamfer",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op chamfer (2-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Chamfer,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "distance"]);
            }
            other => panic!("expected Modify(Chamfer) with 2 args, got {:?}", other),
        }
    }

    /// `chamfer` accepts only 2 or 3 args: a 1-arg and a 4-arg call each return
    /// None and emit ≥1 arity diagnostic (the 4-arg form is `chamfer_asymmetric`).
    #[test]
    fn compile_modify_op_chamfer_rejects_1arg_and_4arg() {
        let span = SourceSpan::new(10, 20);
        // 1 arg → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![scalar_literal(1.0)];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "chamfer",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 1-arg chamfer");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 1-arg chamfer"
            );
        }
        // 4 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
                scalar_literal(4.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "chamfer",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 4-arg chamfer");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 4-arg chamfer"
            );
        }
    }

    /// 4-arg `chamfer_asymmetric(solid, edges, d1, d2)` is recognised by
    /// `compile_modify_op` and lowered to named args `[target, edges, d1, d2]`
    /// with `ModifyKind::ChamferAsymmetric` (the NEW per-edge two-distance form,
    /// β / task 4185). The asymmetric op always carries an explicit `edges` arg.
    ///
    /// RED until step-12 adds `ModifyKind::ChamferAsymmetric` and the
    /// `chamfer_asymmetric` dispatch arm.
    #[test]
    fn compile_modify_op_chamfer_asymmetric_4arg_builds_args() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
            scalar_literal(4.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "chamfer_asymmetric",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op chamfer_asymmetric (4-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::ChamferAsymmetric,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "edges", "d1", "d2"]);
            }
            other => panic!(
                "expected Modify(ChamferAsymmetric) with 4 args, got {:?}",
                other
            ),
        }
    }

    /// `chamfer_asymmetric` accepts ONLY the exact 4-arg form: a 3-arg and a
    /// 5-arg call each return None and emit ≥1 arity diagnostic.
    ///
    /// RED until step-12 adds the `chamfer_asymmetric` arm (today the name hits
    /// the `_ => unreachable!()` fallthrough in `compile_modify_op`).
    #[test]
    fn compile_modify_op_chamfer_asymmetric_rejects_3arg_and_5arg() {
        let span = SourceSpan::new(10, 20);
        // 3 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "chamfer_asymmetric",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(
                result.is_none(),
                "expected None for 3-arg chamfer_asymmetric"
            );
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 3-arg chamfer_asymmetric"
            );
        }
        // 5 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
                scalar_literal(4.0),
                scalar_literal(5.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "chamfer_asymmetric",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(
                result.is_none(),
                "expected None for 5-arg chamfer_asymmetric"
            );
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 5-arg chamfer_asymmetric"
            );
        }
    }

    #[test]
    fn compile_modify_2arg_rejects_wrong_arg_count_with_label() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0)]; // only 1 arg, need 2
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(5);
        let span = SourceSpan::new(10, 20);
        let result = compile_modify_2arg(
            "chamfer",
            ModifyKind::Chamfer,
            "distance",
            args,
            target,
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(result.is_none(), "expected None for wrong arg count");
        assert_eq!(diagnostics.len(), 1, "expected exactly one diagnostic");
        assert!(
            diagnostics[0]
                .message
                .contains("chamfer() expects 2 arguments, got 1"),
            "unexpected message: {:?}",
            diagnostics[0].message
        );
        assert!(
            !diagnostics[0].labels.is_empty(),
            "expected at least one label on arg-count diagnostic"
        );
        assert!(
            !diagnostics[0].labels[0].span.is_empty(),
            "expected non-empty span on arg-count label"
        );
    }

    #[test]
    fn compile_modify_op_shell_direct() {
        // shell(target, thickness, face_0) — 3 args, target = GeomRef::Step(5)
        let args: Vec<CompiledExpr> = (1..=3).map(|i| scalar_literal(i as f64)).collect();
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(5);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "shell",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op shell should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Shell,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "thickness", "face_0"]);
            }
            other => panic!("expected Modify(Shell), got {:?}", other),
        }
    }

    /// One tail parameter of a fallback fixture, carrying the dimension its `param`
    /// declaration is written in.
    ///
    /// The dimension is DATA on the row rather than inferred from the name: every tail
    /// argument must satisfy the compile-layer slot at its position (`builtin_signatures`),
    /// or the fixture reports an `ArgTypeMismatch` that has nothing to do with the fallback
    /// path under test. `draft`'s `angle` is the one tail argument slotted as an ANGLE
    /// (PRD 3 leaf ζ, task 5782).
    #[derive(Clone, Copy)]
    enum TailParam {
        Length(&'static str),
        Angle(&'static str),
    }

    impl TailParam {
        fn name(self) -> &'static str {
            match self {
                TailParam::Length(name) | TailParam::Angle(name) => name,
            }
        }

        fn declaration(self, magnitude: usize) -> String {
            match self {
                TailParam::Length(name) => format!("    param {name}: Length = {magnitude}mm\n"),
                TailParam::Angle(name) => format!("    param {name}: Angle = {magnitude}deg\n"),
            }
        }
    }

    /// The `param` declarations and the call-site argument list for a fixture's tail.
    fn tail_param_source(tail: &[TailParam]) -> (String, String) {
        let decls = tail
            .iter()
            .enumerate()
            .map(|(i, param)| param.declaration(i + 2))
            .collect();
        let call = tail
            .iter()
            .map(|param| param.name())
            .collect::<Vec<_>>()
            .join(", ");
        (decls, call)
    }

    /// The only diagnostic is the typed rejection of the scalar `target` (task #5425,
    /// PRD uniform-member-access C2): a coded `GeometryOperandNotGeometry` naming its type.
    fn assert_single_typed_target_rejection(fn_name: &str, diagnostics: &[Diagnostic]) {
        let [d] = diagnostics else {
            panic!(
                "{fn_name}(): expected exactly the target's typed rejection, got: {diagnostics:?}"
            );
        };
        assert_eq!(
            d.severity,
            reify_core::Severity::Error,
            "{fn_name}(): {d:?}"
        );
        assert_eq!(
            d.code,
            Some(DiagnosticCode::GeometryOperandNotGeometry),
            "{fn_name}(): {d:?}"
        );
        assert!(
            d.message.contains(&format!(
                "{fn_name}() argument 1 must be a geometry expression"
            )) && d.message.contains("Scalar[m]"),
            "{fn_name}(): names the position and the type: {}",
            d.message
        );
    }

    /// Assert that `fn_name(target, tail[0], tail[1], ...)` with a scalar `target` param
    /// is rejected by type, and still lowers with its target falling back to
    /// `GeomRef::Step(0)` (the step_offset when there are no prior sub-ops) so lowering
    /// is anti-cascade. Each [`TailParam`] becomes a `param` declaration in the
    /// generated source; the call is `fn_name(target, name0, name1, ...)`.
    ///
    /// Tail arg values are `(i+2)` in their declared dimension regardless of real-world
    /// semantics (e.g. `draft`'s `plane` would be a geometry). This is intentional: the
    /// fallback path under test is triggered by `target` not being a geometry ref; arg
    /// types for tail parameters do not affect that path, provided each one satisfies its
    /// compile-layer slot (see [`TailParam`]).
    fn assert_non_geometry_target_fallback(kind: ModifyKind, fn_name: &str, tail: &[TailParam]) {
        let (param_decls, tail_call) = tail_param_source(tail);
        let source = format!(
            "structure S {{\n    param target: Length = 5mm\n{decls}    let result = {f}(target, {tail})\n}}",
            f = fn_name,
            decls = param_decls,
            tail = tail_call,
        );
        let parsed = reify_syntax::parse(
            &source,
            reify_core::ModulePath::single(format!("test_fallback_{}", fn_name)),
        );
        assert!(
            parsed.errors.is_empty(),
            "{}(): parse errors: {:?}",
            fn_name,
            parsed.errors
        );
        let compiled = crate::compile(&parsed);
        assert_single_typed_target_rejection(fn_name, &compiled.diagnostics);
        let ops = &compiled.templates[0].realizations[0].operations;
        assert_eq!(
            ops.len(),
            1,
            "{}(): expected 1 op, got {}",
            fn_name,
            ops.len()
        );
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: op_kind,
                target: op_target,
                ..
            } => {
                assert_eq!(
                    *op_kind, kind,
                    "{}(): expected {:?}, got {:?}",
                    fn_name, kind, op_kind
                );
                assert_eq!(
                    *op_target,
                    GeomRef::Step(0),
                    "{}(): non-geometry target should fall back to GeomRef::Step(0), got {:?}",
                    fn_name,
                    op_target
                );
            }
            other => panic!(
                "{}(): expected Modify({:?}), got {:?}",
                fn_name, kind, other
            ),
        }
    }

    /// Returns the canonical test-table for all single-geometry-target modify kinds:
    /// `(ModifyKind, fn_name, tail_arg_names)`.
    ///
    /// ## Exhaustiveness guarantees
    ///
    /// **First-line tripwire** — the no-wildcard closure below has no wildcard arm.  Adding a new
    /// `ModifyKind` variant causes a compile error here, drawing the author's attention before
    /// the new kind can silently escape regression coverage.
    ///
    /// **Compile-time coverage lock** — `const _: () = assert!(CASES.len() ==
    /// ModifyKind::VARIANT_COUNT, ...)` immediately after the `CASES` declaration makes it a hard
    /// compile error (caught at `cargo check`) to add a variant without also extending `CASES`.
    /// The pattern follows `crates/reify-kernel-occt/src/lib.rs:36` which uses the same idiom to
    /// pin a Rust/C++ floor-constant invariant.
    fn single_geom_target_kinds() -> &'static [(ModifyKind, &'static str, &'static [TailParam])] {
        use TailParam::{Angle, Length};
        static CASES: &[(ModifyKind, &str, &[TailParam])] = &[
            (ModifyKind::Chamfer, "chamfer", &[Length("distance")]),
            (
                ModifyKind::ChamferAsymmetric,
                "chamfer_asymmetric",
                &[Length("edges"), Length("d1"), Length("d2")],
            ),
            (ModifyKind::Fillet, "fillet", &[Length("radius")]),
            (ModifyKind::Thicken, "thicken", &[Length("offset")]),
            (ModifyKind::Shell, "shell", &[Length("thickness")]),
            (
                ModifyKind::Draft,
                "draft",
                &[Angle("angle"), Length("plane")],
            ),
            (ModifyKind::ZoneSlab, "zone_slab", &[Length("width")]),
            (
                ModifyKind::OffsetSolid,
                "offset_solid",
                &[Length("distance")],
            ),
            (
                ModifyKind::OffsetSurface,
                "offset_surface",
                &[Length("distance")],
            ),
            (
                ModifyKind::OffsetCurve,
                "offset_curve",
                &[Length("distance")],
            ),
        ];
        // Compile-time coverage lock: if CASES.len() ever falls out of step with
        // ModifyKind::VARIANT_COUNT, `cargo check` fails here before any test runs.
        const _: () = assert!(
            CASES.len() == ModifyKind::VARIANT_COUNT,
            "CASES table must cover every ModifyKind variant \
             — bump ModifyKind::VARIANT_COUNT and add the new entry to CASES together"
        );
        // Exhaustiveness sentinel (first-line tripwire): no wildcard arm ensures a new
        // ModifyKind variant causes a compile error here, requiring an explicit update.
        let _ = |k: ModifyKind| match k {
            ModifyKind::Chamfer
            | ModifyKind::ChamferAsymmetric
            | ModifyKind::Fillet
            | ModifyKind::Thicken
            | ModifyKind::Shell
            | ModifyKind::Draft
            | ModifyKind::ZoneSlab
            | ModifyKind::OffsetSolid
            | ModifyKind::OffsetSurface
            | ModifyKind::OffsetCurve => (),
        };
        CASES
    }

    #[test]
    fn compile_modify_op_non_geometry_target_fallback_all_single_geom_target_kinds() {
        for &(kind, fn_name, tail) in single_geom_target_kinds() {
            assert_non_geometry_target_fallback(kind, fn_name, tail);
        }
    }

    /// Regression-lock helper: verify that `fn_name(target, tail[0], ...)` with a
    /// scalar `target` param nested inside `union(sphere(1mm), fn_name(target, ...))` is
    /// rejected by type and falls back to `GeomRef::Step(1)` (the step_offset after the
    /// sphere occupies step 0), NOT a hardcoded `Step(0)` as was the pre-fix bug
    /// (task-612/task-1732).
    ///
    /// Tail params are declared exactly as in `assert_non_geometry_target_fallback` — see it
    /// for the rationale (the fallback path is independent of tail arg types).
    /// The sphere compiles at step_offset=0 and emits 1 op; the modify call then compiles
    /// at step_offset=1.  Expected ops: [Primitive(Sphere), Modify(<kind>, target=Step(1)),
    /// Boolean(Union, left=Step(0), right=Step(1))].
    fn assert_non_geometry_target_fallback_step_offset_nonzero(
        kind: ModifyKind,
        fn_name: &str,
        tail: &[TailParam],
    ) {
        let (param_decls, tail_call) = tail_param_source(tail);
        let source = format!(
            "structure S {{\n    param target: Length = 5mm\n{decls}    let result = union(sphere(1mm), {f}(target, {tail}))\n}}",
            f = fn_name,
            decls = param_decls,
            tail = tail_call,
        );
        let parsed = reify_syntax::parse(
            &source,
            reify_core::ModulePath::single(format!("test_{}_step_offset_nonzero", fn_name)),
        );
        assert!(
            parsed.errors.is_empty(),
            "{}(): parse errors: {:?}",
            fn_name,
            parsed.errors
        );
        let compiled = crate::compile(&parsed);
        assert_single_typed_target_rejection(fn_name, &compiled.diagnostics);
        let ops = &compiled.templates[0].realizations[0].operations;
        assert_eq!(
            ops.len(),
            3,
            "{}(): expected 3 ops [Primitive(Sphere), Modify({:?}), Boolean(Union)], got {}",
            fn_name,
            kind,
            ops.len()
        );
        // ops[1] must be the modify op with target=Step(1), NOT Step(0).
        // Step(1) proves the fallback uses step_offset (== 1 here), not a hardcoded 0.
        match &ops[1] {
            CompiledGeometryOp::Modify {
                kind: op_kind,
                target: op_target,
                ..
            } => {
                assert_eq!(
                    *op_kind, kind,
                    "{}(): expected {:?} at ops[1], got {:?}",
                    fn_name, kind, op_kind
                );
                assert_eq!(
                    *op_target,
                    GeomRef::Step(1),
                    "{}(): non-geometry target should fall back to GeomRef::Step(step_offset=1), \
                     not Step(0); Step(0) would indicate the pre-fix hardcoded-zero bug \
                     (task-612/task-1732) has regressed",
                    fn_name
                );
            }
            other => panic!(
                "{}(): expected Modify({:?}) at ops[1], got {:?}",
                fn_name, kind, other
            ),
        }
        // Sanity-check ops[2]: union with left=Step(0) right=Step(1), confirming
        // the step_offset assignment that the modify call naturally fell back to.
        match &ops[2] {
            CompiledGeometryOp::Boolean { op, left, right } => {
                assert_eq!(
                    *op,
                    BooleanOp::Union,
                    "{}(): expected Union at ops[2]",
                    fn_name
                );
                assert_eq!(
                    *left,
                    GeomRef::Step(0),
                    "{}(): union left should be Step(0)",
                    fn_name
                );
                assert_eq!(
                    *right,
                    GeomRef::Step(1),
                    "{}(): union right should be Step(1)",
                    fn_name
                );
            }
            other => panic!(
                "{}(): expected Boolean(Union) at ops[2], got {:?}",
                fn_name, other
            ),
        }
    }

    #[test]
    fn compile_modify_op_non_geometry_target_fallback_step_offset_nonzero_all_single_geom_target_kinds()
     {
        // Regression-lock for all 5 single-geometry-target modify kinds — proves each
        // uses step_offset from context rather than a hardcoded 0 (task-612/task-1732).
        for &(kind, fn_name, tail) in single_geom_target_kinds() {
            assert_non_geometry_target_fallback_step_offset_nonzero(kind, fn_name, tail);
        }
    }

    // Assert that the `CASES` table in `single_geom_target_kinds()` contains exactly one entry
    // per `ModifyKind` variant — i.e., that the set of variants in the table has the same
    // cardinality as `ModifyKind::VARIANT_COUNT`.
    //
    // ## Gap this closes
    //
    // The two existing exhaustiveness tripwires in `single_geom_target_kinds()` protect against
    // *missing* entries but not against *duplicate-with-omission* edits:
    //
    // 1. **Compile-time count assert** (`geometry_modify.rs` — the `const _: () = assert!(
    //    CASES.len() == ModifyKind::VARIANT_COUNT, ...)` immediately after the `CASES`
    //    declaration): fires at `cargo check` if the table length drifts from the variant count,
    //    but passes for any table of exactly 5 rows — including one with two `Chamfer` rows and
    //    zero `Draft` rows.
    //
    // 2. **No-wildcard sentinel closure** (`geometry_modify.rs` — the `let _ = |k: ModifyKind|
    //    match k { ModifyKind::Chamfer | ... => () }` below `CASES`): fails to compile when a
    //    new variant is added without updating the closure, but only enumerates variants; it does
    //    not cross-check the `CASES` rows against that enumeration.
    //
    // Neither tripwire catches a routine table edit that silently swaps one variant for a
    // duplicate. This test closes that gap by collecting the `ModifyKind` keys from `CASES` into
    // a `HashSet` and asserting the set's length equals `ModifyKind::VARIANT_COUNT`. A
    // duplicate row shrinks the set size below the count, failing the assertion.
    // (See `single_geom_target_kinds_cases_table_unique_variant_set` below.)
    // ── δ: draft arity dispatch tests ──────────────────────────────────────────

    /// 4-arg `draft(solid, faces, angle, plane)` is recognised by `compile_modify_op`
    /// and lowered to named args `[target, faces, angle, plane]` (curated face selection).
    ///
    /// RED until step-4 rewrites the draft arm.
    #[test]
    fn compile_modify_op_draft_4arg_builds_curated_face_args() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
            scalar_literal(4.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "draft",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op draft (4-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Draft,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "faces", "angle", "plane"]);
            }
            other => panic!("expected Modify(Draft) with 4 args, got {:?}", other),
        }
    }

    /// 3-arg `draft(solid, angle, plane)` through `compile_modify_op` is unchanged
    /// (back-compat): named args `[target, angle, plane]`, no `faces` slot.
    #[test]
    fn compile_modify_op_draft_3arg_back_compat() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "draft",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op draft (3-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Draft,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "angle", "plane"]);
            }
            other => panic!("expected Modify(Draft) with 3 args, got {:?}", other),
        }
    }

    /// `draft` accepts only 3 or 4 args: a 2-arg and a 5-arg call each return
    /// None and emit a labeled diagnostic "draft() expects 3 or 4 arguments, got N".
    ///
    /// RED until step-4 rewrites the draft arm (current code emits
    /// "draft() expects 3 arguments, got N" via check_arg_count_exact).
    #[test]
    fn compile_modify_op_draft_rejects_2arg_and_5arg() {
        let span = SourceSpan::new(10, 20);
        // 2 args → None + diagnostic containing "3 or 4"
        {
            let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "draft",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 2-arg draft");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 2-arg draft"
            );
            assert!(
                diagnostics[0].message.contains("3 or 4"),
                "expected diagnostic to mention '3 or 4', got: {:?}",
                diagnostics[0].message
            );
        }
        // 5 args → None + diagnostic containing "3 or 4"
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
                scalar_literal(4.0),
                scalar_literal(5.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "draft",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 5-arg draft");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 5-arg draft"
            );
            assert!(
                diagnostics[0].message.contains("3 or 4"),
                "expected diagnostic to mention '3 or 4', got: {:?}",
                diagnostics[0].message
            );
        }
    }

    // --- shell_open compiler tests (γ step-1 RED) ---

    /// `shell_open(solid, thickness, open_faces)` — the 3-arg curated form — must
    /// produce a single `Modify { kind: ModifyKind::Shell, args: [target, thickness, open_faces] }`.
    ///
    /// RED until step-2 adds the "shell_open" arm to `compile_modify_op`.
    #[test]
    fn compile_modify_op_shell_open_3arg_builds_curated_face_args() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "shell_open",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics for shell_open 3-arg: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op shell_open (3-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::Shell,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(
                    names,
                    vec!["target", "thickness", "open_faces"],
                    "arg names must be [target, thickness, open_faces]"
                );
            }
            other => panic!(
                "expected Modify(Shell) with 3 curated args, got {:?}",
                other
            ),
        }
    }

    /// `shell_open` accepts only exactly 3 args — a 2-arg and a 4-arg call must
    /// each return None and emit ≥1 arity diagnostic.
    ///
    /// RED until step-2 adds the "shell_open" arm to `compile_modify_op`.
    #[test]
    fn compile_modify_op_shell_open_rejects_2arg_and_4arg() {
        let span = SourceSpan::new(10, 20);
        // 2 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "shell_open",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 2-arg shell_open");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 2-arg shell_open"
            );
        }
        // 4 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
                scalar_literal(4.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "shell_open",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 4-arg shell_open");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 4-arg shell_open"
            );
        }
    }

    #[test]
    fn single_geom_target_kinds_cases_table_unique_variant_set() {
        use std::collections::HashSet;
        let variants: HashSet<ModifyKind> = single_geom_target_kinds()
            .iter()
            .map(|&(k, _, _)| k)
            .collect();
        assert_eq!(
            variants.len(),
            ModifyKind::VARIANT_COUNT,
            "CASES table has duplicate variants — every ModifyKind must appear exactly once \
             (got {:?}, expected {} unique entries); a duplicate-with-omission edit (e.g., two \
             `Chamfer` rows and zero `Draft`) would slip past the count-only `const _: () = \
             assert!(CASES.len() == ModifyKind::VARIANT_COUNT, ...)` check above",
            variants,
            ModifyKind::VARIANT_COUNT,
        );
    }

    // ── ι: offset_curve arity / overload dispatch tests ───────────────────────

    /// 2-arg `offset_curve(curve, distance)` is recognised by `compile_modify_op`
    /// and lowered to named args `[target, distance]` (planar offset, overload 1).
    /// The Modify args vec is prefixed with `("target", arg0)` per the
    /// `compile_modify_2arg` convention.
    ///
    /// RED until step-12 adds `ModifyKind::OffsetCurve` and the `offset_curve`
    /// dispatch arm in `compile_modify_op`.
    #[test]
    fn compile_modify_op_offset_curve_2arg_builds_target_distance_args() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "offset_curve",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op offset_curve (2-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::OffsetCurve,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "distance"]);
            }
            other => panic!("expected Modify(OffsetCurve) with 2 args, got {:?}", other),
        }
    }

    /// 3-arg `offset_curve(curve, distance, third)` is recognised by
    /// `compile_modify_op` and lowered to named args `[target, distance, third]`.
    /// The 3rd arg is the overload-2 reference Surface OR the overload-3
    /// Direction — disambiguated at EVAL time on its `Value` variant, so the compiler
    /// just stashes it under the neutral name `"third"`.
    ///
    /// RED until step-12 adds `ModifyKind::OffsetCurve` and the `offset_curve`
    /// dispatch arm in `compile_modify_op`.
    #[test]
    fn compile_modify_op_offset_curve_3arg_builds_target_distance_third_args() {
        let args: Vec<CompiledExpr> = vec![
            scalar_literal(1.0),
            scalar_literal(2.0),
            scalar_literal(3.0),
        ];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "offset_curve",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op offset_curve (3-arg) should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::OffsetCurve,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "distance", "third"]);
            }
            other => panic!("expected Modify(OffsetCurve) with 3 args, got {:?}", other),
        }
    }

    /// `offset_curve` accepts only 2 or 3 args: a 1-arg and a 4-arg call each
    /// return None and push ≥1 arity diagnostic.
    ///
    /// RED until step-12 adds the `offset_curve` arm (today the name hits the
    /// `_ => unreachable!()` fallthrough in `compile_modify_op`).
    #[test]
    fn compile_modify_op_offset_curve_rejects_1arg_and_4arg() {
        let span = SourceSpan::new(10, 20);
        // 1 arg → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![scalar_literal(1.0)];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "offset_curve",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 1-arg offset_curve");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 1-arg offset_curve"
            );
        }
        // 4 args → None + ≥1 diagnostic
        {
            let args: Vec<CompiledExpr> = vec![
                scalar_literal(1.0),
                scalar_literal(2.0),
                scalar_literal(3.0),
                scalar_literal(4.0),
            ];
            let mut diagnostics: Vec<Diagnostic> = vec![];
            let result = compile_modify_op(
                "offset_curve",
                args,
                GeomRef::Step(0),
                span,
                &mut diagnostics,
                vec![],
            );
            assert!(result.is_none(), "expected None for 4-arg offset_curve");
            assert!(
                !diagnostics.is_empty(),
                "expected at least one diagnostic for 4-arg offset_curve"
            );
        }
    }

    // ── θ: offset_surface arity / lowering tests ──────────────────────────────

    /// `offset_surface(target, distance)` is recognised by `compile_modify_op`
    /// and lowered to named args `[target, distance]` via `compile_modify_2arg`
    /// (mirrors the `offset_solid` / `thicken` 2-arg shape — unlike
    /// `offset_curve`, `offset_surface` has no 3-arg overload).
    ///
    /// RED until step-6 adds `ModifyKind::OffsetSurface` and the
    /// `offset_surface` dispatch arm in `compile_modify_op`.
    #[test]
    fn compile_modify_op_offset_surface_builds_target_distance_args() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0), scalar_literal(2.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let target = GeomRef::Step(7);
        let span = SourceSpan::new(0, 0);
        let result = compile_modify_op(
            "offset_surface",
            args,
            target.clone(),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
        );
        let ops = result.expect("compile_modify_op offset_surface should return Some");
        assert_eq!(ops.len(), 1);
        match &ops[0] {
            CompiledGeometryOp::Modify {
                kind: ModifyKind::OffsetSurface,
                target: op_target,
                args: op_args,
            } => {
                assert_eq!(*op_target, target);
                let names: Vec<&str> = op_args.iter().map(|(n, _)| n.as_str()).collect();
                assert_eq!(names, vec!["target", "distance"]);
            }
            other => panic!("expected Modify(OffsetSurface) with 2 args, got {:?}", other),
        }
    }

    /// `offset_surface` accepts only 2 args (target, distance): a 1-arg call
    /// returns `None` and pushes at least one diagnostic.
    ///
    /// RED until step-6 adds the `offset_surface` arm (today the name hits
    /// the `_ => unreachable!()` fallthrough in `compile_modify_op`).
    #[test]
    fn compile_modify_op_offset_surface_rejects_1arg() {
        let args: Vec<CompiledExpr> = vec![scalar_literal(1.0)];
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let span = SourceSpan::new(10, 20);
        let result = compile_modify_op(
            "offset_surface",
            args,
            GeomRef::Step(0),
            span,
            &mut diagnostics,
            vec![],
        );
        assert!(result.is_none(), "expected None for 1-arg offset_surface");
        assert!(
            !diagnostics.is_empty(),
            "expected at least one diagnostic for 1-arg offset_surface"
        );
    }

    // ── The curated selection slot coerces its selector (realized-world α) ──

    /// Each curated-selection form, its arity, and the name and index of the
    /// slot holding the selected edges or faces.
    const CURATED_FORMS: &[(&str, usize, &str, usize)] = &[
        ("fillet", 3, "edges", 1),
        ("chamfer", 3, "edges", 1),
        ("chamfer_asymmetric", 4, "edges", 1),
        ("draft", 4, "faces", 1),
        ("shell_open", 3, "open_faces", 2),
    ];

    fn read_typed(member: &str, ty: Type) -> CompiledExpr {
        CompiledExpr::value_ref(ValueCellId::new("P", member), ty)
    }

    fn edge_selector() -> CompiledExpr {
        read_typed("e", Type::Selector(reify_core::ty::SelectorKind::Edge))
    }

    /// The named args `name` lowers `args` to.
    fn modify_args(name: &str, args: Vec<CompiledExpr>) -> Vec<(String, CompiledExpr)> {
        let mut diagnostics: Vec<Diagnostic> = vec![];
        let ops = compile_modify_op(
            name,
            args,
            GeomRef::Step(7),
            SourceSpan::new(0, 0),
            &mut diagnostics,
            vec![],
        )
        .unwrap_or_else(|| panic!("{name} must compile: {diagnostics:?}"));
        assert!(diagnostics.is_empty(), "{name}: {diagnostics:?}");
        match ops.into_iter().next() {
            Some(CompiledGeometryOp::Modify { args, .. }) => args,
            other => panic!("{name}: expected a Modify op, got {other:?}"),
        }
    }

    /// Args of `arity` scalars with `curated` at `slot`.
    fn args_with(arity: usize, slot: usize, curated: &CompiledExpr) -> Vec<CompiledExpr> {
        (0..arity)
            .map(|i| {
                if i == slot {
                    curated.clone()
                } else {
                    scalar_literal(i as f64)
                }
            })
            .collect()
    }

    /// `true` when `got` is exactly `ResolveSelector { arg }`.
    fn is_resolve_selector_of(got: &CompiledExpr, arg: &CompiledExpr) -> bool {
        matches!(got.kind, CompiledExprKind::ResolveSelector { .. })
            && got.content_hash == CompiledExpr::resolve_selector(arg.clone()).content_hash
    }

    /// Lower every curated form with `curated` in its curated slot, asserting
    /// that slot is wrapped in `ResolveSelector` exactly when `wrapped`, and
    /// every other slot is passed through unchanged.
    fn assert_curated_slot(curated: &CompiledExpr, wrapped: bool) {
        for &(name, arity, slot_name, slot) in CURATED_FORMS {
            let inputs = args_with(arity, slot, curated);
            let lowered = modify_args(name, inputs.clone());
            assert_eq!(lowered.len(), arity, "{name}");
            for (i, ((arg_name, got), input)) in lowered.iter().zip(&inputs).enumerate() {
                if i == slot {
                    assert_eq!(arg_name, slot_name, "{name}");
                    assert_eq!(
                        is_resolve_selector_of(got, input),
                        wrapped,
                        "{name}: curated `{slot_name}` slot, wrap expected = {wrapped}, got {got:?}"
                    );
                    if !wrapped {
                        assert_eq!(got.content_hash, input.content_hash, "{name}");
                    }
                } else {
                    assert_eq!(
                        got.content_hash, input.content_hash,
                        "{name}: non-curated `{arg_name}` must pass through unchanged"
                    );
                }
            }
        }
    }

    #[test]
    fn compile_modify_op_wraps_a_selector_in_the_curated_slot() {
        assert_curated_slot(&edge_selector(), true);
    }

    #[test]
    fn compile_modify_op_wraps_any_other_non_list_geometry_in_the_curated_slot() {
        assert_curated_slot(&read_typed("g", Type::Geometry), true);
        assert_curated_slot(&scalar_literal(9.0), true);
    }

    #[test]
    fn compile_modify_op_leaves_a_list_of_geometry_in_the_curated_slot() {
        let list_geometry = Type::List(Box::new(Type::Geometry));
        let edge = read_typed("e", Type::Geometry);
        assert_curated_slot(
            &CompiledExpr::list_literal(vec![edge], list_geometry.clone()),
            false,
        );
        assert_curated_slot(&read_typed("es", list_geometry), false);
    }

    /// A selector in a magnitude slot is never wrapped, and the all-edges /
    /// all-faces forms carry no curated slot to wrap.
    #[test]
    fn compile_modify_op_never_wraps_a_non_curated_slot() {
        let all_forms: &[(&str, usize)] = &[
            ("fillet", 2),
            ("chamfer", 2),
            ("fillet_all", 2),
            ("draft", 3),
            ("fillet", 3),
            ("chamfer", 3),
            ("chamfer_asymmetric", 4),
            ("draft", 4),
            ("shell_open", 3),
        ];
        for &(name, arity) in all_forms {
            let curated_slot = CURATED_FORMS
                .iter()
                .find(|(n, a, _, _)| *n == name && *a == arity)
                .map(|&(_, _, _, slot)| slot);
            for magnitude in 1..arity {
                if Some(magnitude) == curated_slot {
                    continue;
                }
                let inputs = args_with(arity, magnitude, &edge_selector());
                let lowered = modify_args(name, inputs.clone());
                let (arg_name, got) = &lowered[magnitude];
                assert_eq!(
                    got.content_hash, inputs[magnitude].content_hash,
                    "{name}/{arity}: `{arg_name}` must not be wrapped"
                );
            }
        }
    }
}
