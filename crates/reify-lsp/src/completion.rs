use std::collections::HashSet;

use tower_lsp::lsp_types::{
    CompletionItem, CompletionItemKind, Documentation, MarkupContent, MarkupKind, Position, Url,
};

use reify_core::units::LENGTH_MIGRATION_HINT;

use crate::analysis::AnalysisContext;
use crate::convert::position_to_offset;

/// The syntactic context at the cursor position, used to filter completions.
#[derive(Debug)]
pub enum CursorContext {
    /// Cursor is outside all structure/occurrence spans.
    TopLevel,
    /// Cursor is inside a structure/occurrence body on a line that doesn't
    /// indicate a more specific context (expression, dot access, type position).
    StructureBody {
        /// Name of the enclosing structure/occurrence.
        structure_name: String,
    },
    /// Cursor is in an expression position (after `=`, inside a constraint, etc).
    Expression {
        /// Name of the enclosing structure, if any.
        structure_name: Option<String>,
    },
    /// Cursor is immediately after a `.` — member access.
    DotAccess,
    /// Cursor is in a type annotation position (after `:` in a declaration).
    TypePosition,
}

/// Determine the syntactic context at the given cursor position.
// G-allow: same-file caller only; audit counts cross-file refs
pub fn determine_context(source: &str, position: Position, ctx: &AnalysisContext) -> CursorContext {
    let offset = position_to_offset(source, position);

    // Check if cursor is inside a structure/occurrence span
    let enclosing = ctx.enclosing_decl_name_at(offset);

    if enclosing.is_none() {
        return CursorContext::TopLevel;
    }

    let structure_name = enclosing.unwrap().to_string();

    // Extract the current line prefix (text from start of line to cursor)
    let line_prefix = extract_line_prefix(source, offset);

    // Check for DotAccess: scan backward through whitespace for a '.'
    {
        let trimmed = line_prefix.trim_end();
        if trimmed.ends_with('.') {
            return CursorContext::DotAccess;
        }
    }

    // TypePosition: the cursor follows the declaration's name/type separator, i.e. the
    // first ':' on the line, with no '=' or '(' before it (else it is a named argument)
    // and no '=' after it. Must precede Expression since 'param x: ' has no '=' yet.
    {
        let trimmed = line_prefix.trim_start();
        if starts_with_decl_keyword(trimmed)
            && let Some(colon_pos) = line_prefix.find(':')
        {
            let before_colon = &line_prefix[..colon_pos];
            let after_colon = &line_prefix[colon_pos + 1..];
            if !before_colon.contains(['=', '(']) && !after_colon.contains('=') {
                return CursorContext::TypePosition;
            }
        }
    }

    // Check for Expression: cursor after '=' on the line, or inside a constraint expression
    {
        if line_prefix.contains('=') {
            // Cursor is after an '=' sign — expression position
            // But only if the cursor is after the last '=' on the line
            if let Some(eq_pos) = line_prefix.rfind('=') {
                let cursor_in_line = line_prefix.len();
                if cursor_in_line > eq_pos {
                    return CursorContext::Expression {
                        structure_name: Some(structure_name),
                    };
                }
            }
        }

        // Constraint lines: everything after "constraint " is an expression
        let trimmed = line_prefix.trim_start();
        if trimmed.starts_with("constraint") && trimmed.len() > "constraint".len() {
            let after_kw = &trimmed["constraint".len()..];
            if after_kw.starts_with(|c: char| c.is_whitespace()) {
                return CursorContext::Expression {
                    structure_name: Some(structure_name),
                };
            }
        }
    }

    // Default: inside a structure body but no more specific context
    CursorContext::StructureBody { structure_name }
}

/// Extract the text from the start of the current line to the given byte offset.
fn extract_line_prefix(source: &str, offset: usize) -> &str {
    let start = source[..offset].rfind('\n').map(|pos| pos + 1).unwrap_or(0);
    &source[start..offset]
}

/// Check if a trimmed line starts with a declaration keyword (param, let, sub).
fn starts_with_decl_keyword(trimmed: &str) -> bool {
    for kw in &["param", "let", "sub"] {
        if trimmed.starts_with(kw) && trimmed[kw.len()..].starts_with(|c: char| c.is_whitespace()) {
            return true;
        }
    }
    false
}

/// Compute completion items for the given position.
///
/// Returns context-sensitive completions based on the cursor position:
/// - TopLevel: top-level keywords, type names, structure names, builtins
/// - StructureBody: body/expr keywords, scoped members, structures, builtins, types
/// - Expression: expr keywords, members, builtins, structures, types
/// - DotAccess: member names only
/// - TypePosition: type names and structure names only
// G-allow: LSP public API entry point; production caller uses the _in_context/_with_parsed/_from_parsed variant
pub fn compute_completions(source: &str, uri: &Url, position: Position) -> Vec<CompletionItem> {
    let ctx = AnalysisContext::new(source, uri);
    compute_completions_in_context(&ctx, source, position)
}

/// Compute completion items for `position` using a pre-built [`AnalysisContext`].
///
/// This is the injectable core shared by the per-request wrapper
/// [`compute_completions`] and the server's cache-fed path: the server builds
/// the context once from the per-document parse cache (one parse per edit) and
/// calls this directly, while the wrapper builds a fresh context per call.
/// Context classification ([`determine_context`]) depends only on `source` +
/// `position` + the supplied context.
pub fn compute_completions_in_context(
    ctx: &AnalysisContext,
    source: &str,
    position: Position,
) -> Vec<CompletionItem> {
    let mut items = Vec::new();
    let cursor_ctx = determine_context(source, position, ctx);

    match cursor_ctx {
        CursorContext::TopLevel => {
            push_keywords(&mut items, TOP_LEVEL_KEYWORDS);
            push_builtins(&mut items);
            push_type_names(&mut items);
            push_type_alias_names(&mut items, ctx);
            push_entity_names(&mut items, ctx);
        }
        CursorContext::StructureBody { ref structure_name } => {
            push_keywords(&mut items, BODY_KEYWORDS);
            push_keywords(&mut items, CONTEXTUAL_BODY_KEYWORDS);
            push_keywords(&mut items, EXPR_KEYWORDS);
            push_builtins(&mut items);
            push_type_names(&mut items);
            push_type_alias_names(&mut items, ctx);
            push_scoped_members(&mut items, ctx, structure_name);
            push_entity_names(&mut items, ctx);
        }
        CursorContext::Expression {
            ref structure_name, ..
        } => {
            push_keywords(&mut items, EXPR_KEYWORDS);
            push_builtins(&mut items);
            push_type_names(&mut items);
            push_type_alias_names(&mut items, ctx);
            if let Some(name) = structure_name {
                push_scoped_members(&mut items, ctx, name);
            } else {
                push_all_members(&mut items, ctx);
            }
            push_entity_names(&mut items, ctx);
        }
        CursorContext::DotAccess => {
            push_all_members(&mut items, ctx);
            push_complex_methods(&mut items);
        }
        CursorContext::TypePosition => {
            push_type_names(&mut items);
            push_type_alias_names(&mut items, ctx);
            push_entity_names(&mut items, ctx);
        }
    }

    items
}

fn push_keywords(items: &mut Vec<CompletionItem>, keywords: &[&str]) {
    for kw in keywords {
        items.push(CompletionItem {
            label: kw.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            ..Default::default()
        });
    }
}

fn push_builtins(items: &mut Vec<CompletionItem>) {
    for info in BUILTIN_FUNCTIONS {
        items.push(CompletionItem {
            label: info.name.to_string(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(info.signature.to_string()),
            documentation: Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: builtin_doc_with_length_gate_note(info),
            })),
            sort_text: Some(format!("{}-{}", info.sort_group, info.name)),
            ..Default::default()
        });
    }
}

/// Per-builtin dimensioned example, for entries whose LENGTH-semantic
/// arguments Contract C gates (task 6450).
/// Keyed by name rather than new `BuiltinFunctionInfo` fields so the other
/// ~80 non-geometry entries need no touch. This is NOT a restatement of the
/// authoritative position table — that table is `pub(crate)` to
/// reify-compiler/reify-eval and unreachable from here (see `arg_acceptance`'s
/// module doc, crates/reify-eval/src/arg_acceptance.rs) — it is pinned
/// BEHAVIOURALLY by
/// `completion::tests::gated_length_builtins_advertise_their_dimension_requirement`,
/// which asserts the bare form of every compile-checked row here is actually
/// rejected and the dimensioned form actually evaluates clean.
///
/// Positions elsewhere in `BUILTIN_FUNCTIONS` deliberately left
/// dimensionless, scoped to what actually appears in this table (the wider
/// gated families named in task 6450's own description — patterns,
/// translate/rotate_around, revolve, line_segment, arc, helix, interp,
/// bezier, nurbs poles, ... — have no entry here at all, so naming them
/// would invent a residual with no surface).
///
/// Which positions are gated, and which are deliberately left bare, is pinned
/// by reify-eval's units-length closure guard
/// (crates/reify-eval/tests/harness_geometry/units_length_closure_guard.rs).
/// This table mirrors that guard's verdicts for the `01-geometry` rows, and
/// `tests::length_gated_tables_stay_in_sync` reds when a `01-geometry`
/// signature types a slot `Length` without a row here.
const LENGTH_GATED_EXAMPLES: &[(&str, &str)] = &[
    ("box", "box(20mm, 10mm, 30mm)"),
    ("cylinder", "cylinder(5mm, 20mm)"),
    ("sphere", "sphere(10mm)"),
    ("box_centered", "box_centered(20mm, 10mm, 30mm)"),
    ("cylinder_centered", "cylinder_centered(5mm, 20mm)"),
    ("cone", "cone(10mm, 5mm, 20mm)"),
    ("rounded_box", "rounded_box(20mm, 20mm, 10mm, 2mm)"),
    ("torus", "torus(20mm, 5mm)"),
    (
        "half_space",
        "half_space(point3(0mm, 0mm, 0mm), dir(0, 0, 1))",
    ),
    ("wedge", "wedge(20mm, 20mm, 10mm, 5mm)"),
    ("rectangle", "rectangle(20mm, 10mm)"),
    ("circle", "circle(10mm)"),
    ("rounded_rect", "rounded_rect(20mm, 20mm, 2mm)"),
    ("polygon", "polygon(0mm, 0mm, 10mm, 0mm, 5mm, 10mm)"),
    ("ellipse", "ellipse(10mm, 5mm)"),
];

/// Render a builtin's popup documentation, appending a units clause built
/// from the shared [`LENGTH_MIGRATION_HINT`] const, for entries in
/// [`LENGTH_GATED_EXAMPLES`]. `doc` cannot carry
/// the units clause baked in as a `&'static str` literal: `concat!` only
/// accepts literal tokens, not a named `const` (confirmed —
/// `concat!("...", LENGTH_MIGRATION_HINT, "...")` fails to compile with
/// "expected a literal"), so composing here at completion-render time is how
/// the popup imports the one shared wording instead of hand-copying it (G7).
///
/// The clause reads "a bare number would mean SI metres and is rejected",
/// not "is read as ... and rejected": under the gate a bare number is never
/// actually read as metres, it is rejected outright — the 1000×-metres
/// misreading is the historical hazard Contract C closes, so asserting both
/// in one breath would be self-contradictory.
fn builtin_doc_with_length_gate_note(info: &BuiltinFunctionInfo) -> String {
    match LENGTH_GATED_EXAMPLES
        .iter()
        .find(|(name, _)| *name == info.name)
    {
        Some((_, example)) => {
            format!(
                "{} Length arguments must be dimensioned — a bare number would mean SI metres \
                 and is rejected; {LENGTH_MIGRATION_HINT}, e.g. `{example}`.",
                info.doc
            )
        }
        None => info.doc.to_string(),
    }
}

fn push_type_names(items: &mut Vec<CompletionItem>) {
    for ty in TYPE_NAMES {
        items.push(CompletionItem {
            label: ty.to_string(),
            kind: Some(CompletionItemKind::CLASS),
            ..Default::default()
        });
    }
}

/// Push user-declared type aliases as CLASS-kind completions.
///
/// Iterates the PARSED declarations and keeps only those whose name is also in
/// `CompiledModule.type_aliases`. That set holds only the OPEN DOCUMENT's own
/// aliases — prelude-seeded aliases are filtered out by the compiler's
/// `TypeAliasRegistry::into_compiled` — so the membership test is exactly the
/// document-scoping filter, and no stdlib alias can leak into the list.
///
/// Driving the loop from the parse rather than from `compiled.type_aliases` buys
/// three things:
///
/// 1. **Source order.** `compiled.type_aliases` is in name order, completion
///    wants source order, and these items carry no `sort_text` to re-impose an
///    order downstream, so the order must come from the parse.
/// 2. **A single signature source.** `format_type_alias_signature` takes the
///    parsed `reify_ast::TypeAliasDecl`, which is always available here —
///    keeping the completion `detail` byte-identical to hover with no divergent
///    fallback. The compiled entry could not feed it: `CompiledTypeAlias`
///    carries `type_params` as `reify_ir::TypeParam`, not the
///    `reify_ast::TypeParamDecl` that `format_type_params` consumes, so
///    rendering from it would need a SECOND, IR-shaped renderer of the same
///    user-visible grammar — the exact drift this reuse avoids.
///
///    Note what is NOT a reason: `type_expr` being `None`. Every entry in
///    `compiled.type_aliases` has `type_expr == Some(..)`, parameterized or
///    not — `resolve_alias_dfs` clones it unconditionally at both of its
///    registrations, the cycle placeholder and the resolved path, and
///    `into_compiled` carries it through verbatim. The `None`
///    arm arises only for NON-PARAMETRIC PRELUDE entries built by
///    `from_compiled_for_prelude`, and those are excluded from
///    `type_aliases` by `seeded_names`. So `type_expr.is_none()` is not a
///    parameterized-alias discriminator and must not be used as one.
/// 3. **O(D + A) instead of O(D × A).** Completion fires per keystroke, and the
///    previous shape rescanned every declaration once per alias.
///
/// Task #6341.
fn push_type_alias_names(items: &mut Vec<CompletionItem>, ctx: &AnalysisContext) {
    if ctx.compiled.type_aliases.is_empty() {
        return;
    }
    let mut in_document: HashSet<&str> = ctx
        .compiled
        .type_aliases
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    for decl in &ctx.parsed.declarations {
        // `remove` doubles as the membership test and the emitted-once guard: a
        // document that declares the same alias twice (a normal transient state
        // while editing) parses as two `TypeAlias` decls but compiles to one
        // entry, and a plain `contains` would offer the name twice. Draining the
        // set on first use keeps each name to a single item without a second
        // allocation. Task #6341.
        if let reify_ast::Declaration::TypeAlias(t) = decl
            && in_document.remove(t.name.as_str())
        {
            items.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(crate::hover::format_type_alias_signature(t)),
                ..Default::default()
            });
        }
    }
}

fn push_all_members(items: &mut Vec<CompletionItem>, ctx: &AnalysisContext) {
    for (name, _kind, cell_type) in ctx.member_names() {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::VARIABLE),
            detail: Some(cell_type.to_string()),
            ..Default::default()
        });
    }
}

fn push_scoped_members(
    items: &mut Vec<CompletionItem>,
    ctx: &AnalysisContext,
    structure_name: &str,
) {
    for (name, _kind, cell_type) in ctx.member_names_for_structure(structure_name) {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::VARIABLE),
            detail: Some(cell_type.to_string()),
            ..Default::default()
        });
    }
}

fn push_entity_names(items: &mut Vec<CompletionItem>, ctx: &AnalysisContext) {
    for entity in ctx.entity_names() {
        items.push(CompletionItem {
            label: entity.name.to_string(),
            kind: Some(CompletionItemKind::STRUCT),
            ..Default::default()
        });
    }
}

/// Push METHOD-kind completions for the fixed list of complex-number methods.
///
/// This is emitted unconditionally in the DotAccess cursor context. A full
/// type-aware method completion would require running compilation-time type
/// inference inside the LSP on each keystroke — out of scope for this polish
/// pass. If the user dotted into a non-Complex value, they get a few extra
/// suggestions alongside the correct ones.
fn push_complex_methods(items: &mut Vec<CompletionItem>) {
    for name in COMPLEX_METHODS {
        items.push(CompletionItem {
            label: name.to_string(),
            kind: Some(CompletionItemKind::METHOD),
            detail: Some("complex method".to_string()),
            ..Default::default()
        });
    }
}

/// Keywords that are only valid at the top level (outside structure bodies).
pub(crate) const TOP_LEVEL_KEYWORDS: &[&str] = &[
    "structure",
    "occurrence",
    "import",
    "fn",
    "trait",
    "enum",
    "type",
];

/// Keywords that start declaration lines inside a structure body.
pub(crate) const BODY_KEYWORDS: &[&str] = &[
    "param",
    "let",
    "constraint",
    "sub",
    "auto",
    "purpose",
    "minimize",
    "maximize",
    "port",
    "connect",
    "where",
];

/// Statement keywords that the grammar reads as keywords only at the head of a
/// body statement; anywhere else they stay ordinary identifiers
/// (`let chain = a < b`). They complete beside [`BODY_KEYWORDS`] but are not
/// reserved words, so, unlike that list, rename accepts them as new names.
pub(crate) const CONTEXTUAL_BODY_KEYWORDS: &[&str] = &["chain"];

/// Keywords valid inside expressions (conditions, values, operators).
pub(crate) const EXPR_KEYWORDS: &[&str] =
    &["if", "then", "else", "and", "or", "not", "true", "false"];

/// Metadata for a single built-in function exposed in LSP completions.
struct BuiltinFunctionInfo {
    name: &'static str,
    signature: &'static str,
    doc: &'static str,
    /// Category prefix used for sort_text grouping (e.g. "03-trig").
    sort_group: &'static str,
}

/// All built-in functions, organized by category.
///
/// Each entry provides: name, signature (shown in detail), brief doc
/// (shown in documentation popup), and sort_group (for grouping in
/// the completion list).
const BUILTIN_FUNCTIONS: &[BuiltinFunctionInfo] = &[
    // --- 01-geometry: solid geometry primitives ---
    BuiltinFunctionInfo {
        name: "box",
        signature: "box(size_x: Length, size_y: Length, size_z: Length) -> Solid",
        doc: "Creates a rectangular box solid centred at the origin. size_x/size_y/size_z are the X/Y/Z extents (the positional width, depth, height).",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "cylinder",
        signature: "cylinder(radius: Length, height: Length) -> Solid",
        doc: "Creates a cylinder solid along the Z axis.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "sphere",
        signature: "sphere(radius: Length) -> Solid",
        doc: "Creates a sphere solid centred at the origin.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "box_centered",
        signature: "box_centered(size_x: Length, size_y: Length, size_z: Length) -> Solid",
        doc: "Creates a rectangular box solid centred at the origin. size_x/size_y/size_z are the X/Y/Z extents (the positional width, depth, height).",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "cylinder_centered",
        signature: "cylinder_centered(radius: Length, height: Length) -> Solid",
        doc: "Creates a cylinder solid centred on the origin along the Z axis.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "cone",
        signature: "cone(bottom_radius: Length, top_radius: Length, height: Length) -> Solid",
        doc: "Creates a (truncated) cone solid along the Z axis; `top_radius` of 0 gives a pointed cone.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "rounded_box",
        signature: "rounded_box(width: Length, depth: Length, height: Length, corner_r: Length) -> Solid",
        doc: "Creates a rectangular box solid, centred at the origin on all 3 axes, with the 4 vertical (plan-view) edges rounded to radius `corner_r`. Requires `corner_r > 0` and `2*corner_r < min(width, depth)`; this is checked at compile time only when width/depth/corner_r are all constant — a param-driven value that violates it fails at evaluation time with an opaque kernel error instead of a diagnostic.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "torus",
        signature: "torus(major_radius: Length, minor_radius: Length) -> Solid",
        doc: "Creates a torus solid.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "half_space",
        signature: "half_space(origin: Point3<Length>, normal: Direction) -> Solid",
        doc: "Creates an unbounded half-space solid. The boundary plane passes through `origin` (a `point3` of lengths) with the outward `normal` (a Direction, `dir(x, y, z)`) pointing toward the retained material side. Unbounded=true: use with boolean intersection to obtain bounded results.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "wedge",
        signature: "wedge(width: Length, depth: Length, height: Length, top_width: Length) -> Solid",
        doc: "Creates a wedge solid — a box with a sloped top of width `top_width`.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "rectangle",
        signature: "rectangle(width: Length, height: Length) -> Surface",
        doc: "Creates a rectangular 2D profile.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "circle",
        signature: "circle(radius: Length) -> Surface",
        doc: "Creates a circular 2D profile.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "rounded_rect",
        signature: "rounded_rect(width: Length, depth: Length, corner_r: Length) -> Surface",
        doc: "Creates a planar rounded-rectangle 2D profile, centred at the origin in the XY plane (z=0), with the 4 corners rounded to radius `corner_r`. Requires `corner_r > 0` and `2*corner_r < min(width, depth)`; this is checked at compile time only when width/depth/corner_r are all constant — a param-driven value that violates it fails at evaluation time with an opaque kernel error instead of a diagnostic.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "polygon",
        signature: "polygon(x1: Length, y1: Length, x2: Length, y2: Length, ...) -> Surface",
        doc: "Creates a polygonal 2D profile from variadic flat coordinate pairs — at least 3 vertices (6 args), and an even number of args.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "ellipse",
        signature: "ellipse(semi_major: Length, semi_minor: Length) -> Surface",
        doc: "Creates an elliptical 2D profile.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "apply_transform",
        signature: "apply_transform(geometry, transform: Transform) -> Geometry",
        doc: "Applies a rigid-body `Transform` to `geometry`, returning the transformed value of the same kind.",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "is_closed",
        signature: "is_closed(g: Geometry) -> Bool",
        doc: "True if the boundary has no free edges (the weaker half of watertight; `Closed` only).",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "is_connected",
        signature: "is_connected(g: Geometry) -> Bool",
        doc: "True if the shape is a single connected component (no disjoint sub-bodies).",
        sort_group: "01-geometry",
    },
    BuiltinFunctionInfo {
        name: "is_bounded",
        signature: "is_bounded(g: Geometry) -> Bool",
        doc: "True if the shape has a finite bounding box (no infinite half-spaces).",
        sort_group: "01-geometry",
    },
    // --- 02-numeric: numeric / scalar math ---
    BuiltinFunctionInfo {
        name: "abs",
        signature: "abs(x) -> Real",
        doc: "Absolute value of `x`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "sqrt",
        signature: "sqrt(x: Real) -> Real",
        doc: "Square root of `x`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "floor",
        signature: "floor(x: Real) -> Int",
        doc: "Largest integer ≤ `x`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "ceil",
        signature: "ceil(x: Real) -> Int",
        doc: "Smallest integer ≥ `x`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "round",
        signature: "round(x: Real) -> Int",
        doc: "Round `x` to the nearest integer.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "sign",
        signature: "sign(x: Real) -> Real",
        doc: "Sign of `x`: +1, −1, or 0.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "log",
        signature: "log(x: Real) -> Real",
        doc: "Natural logarithm of `x`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "log10",
        signature: "log10(x: Real) -> Real",
        doc: "Base-10 logarithm of `x`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "exp",
        signature: "exp(x: Real) -> Real",
        doc: "Euler's number raised to the power `x` (eˣ).",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "min",
        signature: "min(a, b) -> Real",
        doc: "Returns the smaller of `a` and `b`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "max",
        signature: "max(a, b) -> Real",
        doc: "Returns the larger of `a` and `b`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "pow",
        signature: "pow(base: Real, exp: Real) -> Real",
        doc: "Raises `base` to the power `exp`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "mod",
        signature: "mod(a: Int, b: Int) -> Int",
        doc: "Integer remainder of `a` divided by `b`; undef for non-Int arguments or `b` = 0.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "clamp",
        signature: "clamp(x, lo, hi) -> Real",
        doc: "Clamps `x` to the range [`lo`, `hi`].",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "lerp",
        signature: "lerp(a, b, t: Real) -> Real",
        doc: "Linearly interpolates from `a` to `b` by factor `t`.",
        sort_group: "02-numeric",
    },
    BuiltinFunctionInfo {
        name: "remap",
        signature: "remap(x, in_lo, in_hi, out_lo, out_hi) -> Real",
        doc: "Maps `x` from the input range to the output range.",
        sort_group: "02-numeric",
    },
    // --- 03-trig: trigonometric functions ---
    BuiltinFunctionInfo {
        name: "sin",
        signature: "sin(angle: Angle) -> Real",
        doc: "Sine of `angle`.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "cos",
        signature: "cos(angle: Angle) -> Real",
        doc: "Cosine of `angle`.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "tan",
        signature: "tan(angle: Angle) -> Real",
        doc: "Tangent of `angle`.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "asin",
        signature: "asin(x: Real) -> Angle",
        doc: "Arc-sine of `x`; returns an angle.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "acos",
        signature: "acos(x: Real) -> Angle",
        doc: "Arc-cosine of `x`; returns an angle.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "atan",
        signature: "atan(x: Real) -> Angle",
        doc: "Arc-tangent of `x`; returns an angle.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "atan2",
        signature: "atan2(y: Real, x: Real) -> Angle",
        doc: "Two-argument arc-tangent; returns the angle of the vector (`x`, `y`).",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "sinh",
        signature: "sinh(x: Real) -> Real",
        doc: "Hyperbolic sine of `x`.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "cosh",
        signature: "cosh(x: Real) -> Real",
        doc: "Hyperbolic cosine of `x`.",
        sort_group: "03-trig",
    },
    BuiltinFunctionInfo {
        name: "tanh",
        signature: "tanh(x: Real) -> Real",
        doc: "Hyperbolic tangent of `x`.",
        sort_group: "03-trig",
    },
    // --- 04-linalg: linear algebra ---
    BuiltinFunctionInfo {
        name: "dot",
        signature: "dot(a: Vector, b: Vector) -> Real",
        doc: "Dot product of vectors `a` and `b`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "cross",
        signature: "cross(a: Vector, b: Vector) -> Vector",
        doc: "Cross product of 3D vectors `a` and `b`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "normalize",
        signature: "normalize(v: Vector) -> Vector",
        doc: "Returns a unit vector in the direction of `v`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "dir",
        signature: "dir(x: Real, y: Real, z: Real) -> Direction | dir(v: Vector3<Dimensionless>) -> Direction",
        doc: "Unit Direction from three dimensionless components (Int, Real or dimensionless Scalar) or a Vector3<Dimensionless>; a dimensioned component is rejected, and a zero or non-finite vector is an E_DegenerateDirection error.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "magnitude",
        signature: "magnitude(v: Vector) -> Real",
        doc: "Euclidean length of vector `v`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "determinant",
        signature: "determinant(m: Matrix) -> Real",
        doc: "Determinant of square matrix `m`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "inverse",
        signature: "inverse(m: Matrix) -> Matrix",
        doc: "Inverse of square matrix `m`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "transpose",
        signature: "transpose(m: Matrix) -> Matrix",
        doc: "Transpose of matrix `m`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "outer",
        signature: "outer(a: Vector, b: Vector) -> Matrix",
        doc: "Outer (tensor) product of vectors `a` and `b`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "trace",
        signature: "trace(m: Matrix) -> Real",
        doc: "Trace (sum of diagonal elements) of matrix `m`.",
        sort_group: "04-linalg",
    },
    BuiltinFunctionInfo {
        name: "eigenvalues",
        signature: "eigenvalues(m: Matrix) -> List<Real>",
        doc: "Real eigenvalues of square matrix `m`, as a list; undef if any eigenvalue is complex.",
        sort_group: "04-linalg",
    },
    // --- 05-complex: complex number operations ---
    BuiltinFunctionInfo {
        name: "complex",
        signature: "complex(re: Real, im: Real) -> Complex",
        doc: "Constructs a complex number with real part `re` and imaginary part `im`.",
        sort_group: "05-complex",
    },
    BuiltinFunctionInfo {
        name: "conjugate",
        signature: "conjugate(z: Complex) -> Complex",
        doc: "Complex conjugate of `z`.",
        sort_group: "05-complex",
    },
    BuiltinFunctionInfo {
        name: "phase",
        signature: "phase(z: Complex) -> Angle",
        doc: "Phase angle of complex number `z`.",
        sort_group: "05-complex",
    },
    BuiltinFunctionInfo {
        name: "complex_magnitude",
        signature: "complex_magnitude(z: Complex) -> Real",
        doc: "Magnitude (absolute value) of complex number `z`.",
        sort_group: "05-complex",
    },
    BuiltinFunctionInfo {
        name: "complex_add",
        signature: "complex_add(a: Complex, b: Complex) -> Complex",
        doc: "Sum of complex numbers `a` and `b`.",
        sort_group: "05-complex",
    },
    BuiltinFunctionInfo {
        name: "complex_mul",
        signature: "complex_mul(a: Complex, b: Complex) -> Complex",
        doc: "Product of complex numbers `a` and `b`.",
        sort_group: "05-complex",
    },
    BuiltinFunctionInfo {
        name: "complex_div",
        signature: "complex_div(a: Complex, b: Complex) -> Complex",
        doc: "Quotient of complex numbers `a` and `b`.",
        sort_group: "05-complex",
    },
    // --- 06-constructors: geometry value constructors ---
    BuiltinFunctionInfo {
        name: "point2",
        signature: "point2(x: Real, y: Real) -> Point",
        doc: "Constructs a 2D point.",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "point3",
        signature: "point3(x: Real, y: Real, z: Real) -> Point",
        doc: "Constructs a 3D point.",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "vec2",
        signature: "vec2(x: Real, y: Real) -> Vector",
        doc: "Constructs a 2D vector.",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "vec3",
        signature: "vec3(x: Real, y: Real, z: Real) -> Vector",
        doc: "Constructs a 3D vector.",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "frame3",
        signature: "frame3(origin: Point, basis: Orientation) -> Frame",
        doc: "Constructs a 3D coordinate frame from an origin and orientation.",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "frame3_identity",
        signature: "frame3_identity() -> Frame",
        doc: "Returns the identity 3D frame (origin at zero, standard orientation).",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "transform3",
        signature: "transform3(rotation: Orientation, translation: Vector) -> Transform",
        doc: "Constructs a 3D rigid-body transform from a rotation and translation.",
        sort_group: "06-constructors",
    },
    BuiltinFunctionInfo {
        name: "transform3_identity",
        signature: "transform3_identity() -> Transform",
        doc: "Returns the identity 3D transform (no rotation, no translation).",
        sort_group: "06-constructors",
    },
    // --- 07-orientation: orientation constructors ---
    BuiltinFunctionInfo {
        name: "orient_identity",
        signature: "orient_identity() -> Orientation",
        doc: "Returns the identity orientation (no rotation).",
        sort_group: "07-orientation",
    },
    BuiltinFunctionInfo {
        name: "orient_quaternion",
        signature: "orient_quaternion(w: Real, x: Real, y: Real, z: Real) -> Orientation",
        doc: "Constructs an orientation from a unit quaternion (w, x, y, z).",
        sort_group: "07-orientation",
    },
    BuiltinFunctionInfo {
        name: "orient_euler",
        signature: "orient_euler(convention: EulerConvention, a: Angle, b: Angle, c: Angle) -> Orientation<3>",
        doc: "Constructs an orientation by composing three angles about the body axes named by an `EulerConvention` (e.g. `EulerConvention.XYZ`), in that order. The convention comes FIRST: it selects the meaning of the three angles that follow, matching R_xyz(a, b, c) notation. All twelve conventions are available — six Tait-Bryan (three distinct axes) and six proper/classic Euler (first axis repeated as third).",
        sort_group: "07-orientation",
    },
    BuiltinFunctionInfo {
        name: "orient_to_euler",
        signature: "orient_to_euler(q: Orientation<3>, convention: EulerConvention) -> List<Angle>",
        doc: "Decomposes an orientation into the three angles that rebuild it under the given `EulerConvention` — returned in convention order, so `EulerConvention.XYZ` yields the X, then Y, then Z angle. Subject-FIRST, like its sibling decomposers `orient_log(q)` / `orient_to_axis_angle(q)` / `orient_inverse(q)`; note the deliberate asymmetry with the `orient_euler` constructor above.",
        sort_group: "07-orientation",
    },
    BuiltinFunctionInfo {
        name: "orient_basis",
        signature: "orient_basis(x_axis: Direction, y_axis: Direction, z_axis: Direction) -> Orientation",
        doc: "Constructs an orientation from three mutually orthogonal, right-handed unit Directions (`dir(x, y, z)`), the rotated frame's x, y and z axes.",
        sort_group: "07-orientation",
    },
    BuiltinFunctionInfo {
        name: "orient_axis_angle",
        signature: "orient_axis_angle(axis: Direction, angle: Angle) -> Orientation",
        doc: "Constructs an orientation from a unit Direction axis (`dir(x, y, z)`) and a rotation angle.",
        sort_group: "07-orientation",
    },
    BuiltinFunctionInfo {
        name: "orient_look_at",
        signature: "orient_look_at(forward: Direction, up: Direction) -> Orientation",
        doc: "Constructs an orientation whose local Z axis points along the unit Direction `forward`, using the Direction `up` to resolve the remaining rotation about that axis. Both are spelled `dir(x, y, z)`.",
        sort_group: "07-orientation",
    },
    // --- 08-coordinate: coordinate frames, planes, axes ---
    BuiltinFunctionInfo {
        name: "frame_to_frame",
        signature: "frame_to_frame(from: Frame, to: Frame) -> Transform",
        doc: "Computes the transform that maps `from` frame to `to` frame.",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "project",
        signature: "project(point: Point, to: Frame) -> Point | project(vector: Vector, to: Frame) -> Vector",
        doc: "Expresses a point or vector in the coordinate frame `to` (points have the frame origin subtracted before rotation; vectors are rotation-only).",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "plane_xy",
        signature: "plane_xy(z: Length) -> Plane",
        doc: "The plane parallel to XY at offset `z` along Z (a Plane datum; its `.origin` is `point3(0mm, 0mm, z)` and its `.normal` is the Direction `dir(0, 0, 1)`).",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "plane_xz",
        signature: "plane_xz(y: Length) -> Plane",
        doc: "The plane parallel to XZ at offset `y` along Y (a Plane datum; its `.origin` is `point3(0mm, y, 0mm)` and its `.normal` is the Direction `dir(0, 1, 0)`).",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "plane_yz",
        signature: "plane_yz(x: Length) -> Plane",
        doc: "The plane parallel to YZ at offset `x` along X (a Plane datum; its `.origin` is `point3(x, 0mm, 0mm)` and its `.normal` is the Direction `dir(1, 0, 0)`).",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "axis_x",
        signature: "axis_x(origin: Point3<Length>) -> Axis",
        doc: "The axis through `origin` along +X (an Axis datum; its `.dir` is `dir(1, 0, 0)`).",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "axis_y",
        signature: "axis_y(origin: Point3<Length>) -> Axis",
        doc: "The axis through `origin` along +Y (an Axis datum; its `.dir` is `dir(0, 1, 0)`).",
        sort_group: "08-coordinate",
    },
    BuiltinFunctionInfo {
        name: "axis_z",
        signature: "axis_z(origin: Point3<Length>) -> Axis",
        doc: "The axis through `origin` along +Z (an Axis datum; its `.dir` is `dir(0, 0, 1)`).",
        sort_group: "08-coordinate",
    },
    // --- 09-bbox: bounding box ---
    // A BoundingBox is Length-valued by construction (task 6081), so the two
    // accessors return `Vector3<Length>` / `Point3<Length>` — not an
    // unqualified `Vector` / `Point`. `bbox` is the 2-point CONSTRUCTOR; the
    // one-argument `bbox(solid)` form these entries used to declare is
    // `bounding_box`'s signature, not this one.
    BuiltinFunctionInfo {
        name: "bbox",
        signature: "bbox(min: Point3<Length>, max: Point3<Length>) -> BoundingBox",
        doc: "Constructs an axis-aligned bounding box from its min and max corner points.",
        sort_group: "09-bbox",
    },
    BuiltinFunctionInfo {
        name: "bbox_size",
        signature: "bbox_size(bb: BoundingBox) -> Vector3<Length>",
        doc: "Returns the size (width × height × depth) of a bounding box.",
        sort_group: "09-bbox",
    },
    BuiltinFunctionInfo {
        name: "bbox_center",
        signature: "bbox_center(bb: BoundingBox) -> Point3<Length>",
        doc: "Returns the centre point of a bounding box.",
        sort_group: "09-bbox",
    },
    // --- 10-field: field operations ---
    BuiltinFunctionInfo {
        name: "sample",
        signature: "sample(field: Field<D, C>, at: D) -> C",
        doc: "Evaluates a field at the given point, returning the field's codomain value.",
        sort_group: "10-field",
    },
    BuiltinFunctionInfo {
        name: "gradient",
        signature: "gradient(field: Field<Point<N, Length>, Scalar<Q>>) -> Field<Point<N, Length>, Vector<N, Q/Length>>",
        doc: "Gradient of a scalar field, as a field. Takes the field only; sample the result with `sample`. A vector-valued field is not supported: the call is accepted, but sampling its gradient gives undef.",
        sort_group: "10-field",
    },
    BuiltinFunctionInfo {
        name: "divergence",
        signature: "divergence(field: Field<Point<N, Length>, Vector<N, Q>>) -> Field<Point<N, Length>, Scalar<Q/Length>>",
        doc: "Divergence of a vector field, as a scalar field. Takes the field only; sample the result with `sample`.",
        sort_group: "10-field",
    },
    BuiltinFunctionInfo {
        name: "curl",
        signature: "curl(field: Field<Point3<Length>, Vector3<Q>>) -> Field<Point3<Length>, Vector3<Q/Length>>",
        doc: "Curl of a 3D vector field, as a vector field. Takes the field only; sample the result with `sample`.",
        sort_group: "10-field",
    },
    BuiltinFunctionInfo {
        name: "laplacian",
        signature: "laplacian(field: Field<Point<N, Length>, Scalar<Q>>) -> Field<Point<N, Length>, Scalar<Q/Length^2>>",
        doc: "Laplacian of a scalar field, as a scalar field. Takes the field only; sample the result with `sample`.",
        sort_group: "10-field",
    },
    // --- 11-determinacy: constraint-system query functions ---
    BuiltinFunctionInfo {
        name: "determined",
        signature: "determined(x) -> Bool",
        doc: "Returns `true` if the value `x` is fully determined by the constraint system.",
        sort_group: "11-determinacy",
    },
    BuiltinFunctionInfo {
        name: "undetermined",
        signature: "undetermined(x) -> Bool",
        doc: "Returns `true` if the value `x` is not yet determined.",
        sort_group: "11-determinacy",
    },
    BuiltinFunctionInfo {
        name: "constrained",
        signature: "constrained(x) -> Bool",
        doc: "Returns `true` if the value `x` has at least one active constraint.",
        sort_group: "11-determinacy",
    },
    BuiltinFunctionInfo {
        name: "partially_determined",
        signature: "partially_determined(x) -> Bool",
        doc: "Returns `true` if the value `x` is partially — but not fully — determined.",
        sort_group: "11-determinacy",
    },
];

/// Built-in type names.
const TYPE_NAMES: &[&str] = &["Scalar", "Bool", "Int", "Real", "String"];

/// Method names offered in `DotAccess` completions as METHOD-kind items.
///
/// These are the methods defined on `Value::Complex` (see
/// `reify-expr/src/complex.rs::eval_complex_method` and
/// `reify-stdlib/src/complex.rs`). Emission is unconditional in DotAccess
/// context — a future type-aware filter could restrict to actual Complex
/// receivers.
const COMPLEX_METHODS: &[&str] = &["re", "im", "magnitude", "phase", "conjugate"];

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp::lsp_types::{CompletionItemKind, Url};

    fn test_uri() -> Url {
        Url::parse("file:///test.ri").unwrap()
    }

    const GUARDED_GROUP_SOURCE: &str = "structure S {\n    param cond : Bool = true\n    where cond {\n        param guarded_x : Length = 5mm\n    }\n}";

    // --- step-07: injectable completion core over a shared AnalysisContext ---

    /// `compute_completions_in_context`, fed a context built from a shared
    /// parse, must return completion items identical to the
    /// `compute_completions` wrapper — proving the cache-fed core path is
    /// output-equivalent to the per-request path.
    #[test]
    fn compute_completions_in_context_matches_wrapper() {
        let source = reify_test_support::bracket_source();
        let uri = test_uri();
        let position = Position::new(1, 0); // inside the structure body

        let parsed = std::sync::Arc::new(reify_compiler::parse_with_stdlib(
            source,
            reify_core::ModulePath::single("test"),
        ));
        let ctx = AnalysisContext::from_parsed(parsed);

        let via_context = compute_completions_in_context(&ctx, source, position);
        let via_wrapper = compute_completions(source, &uri, position);

        assert!(
            !via_context.is_empty(),
            "in-context completions should be non-empty in a structure body"
        );
        assert_eq!(
            via_context, via_wrapper,
            "in-context completions must match the wrapper output"
        );
    }

    // --- step-9: completion tests ---

    #[test]
    fn completions_include_keywords() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let keywords: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .collect();
        // Should include at least: structure, param, let, constraint, sub, import,
        // if, then, else, and, or, not, true, false, auto
        assert!(
            keywords.len() >= 12,
            "expected at least 12 keywords, got {}",
            keywords.len()
        );
        let keyword_labels: Vec<&str> = keywords.iter().map(|k| k.label.as_str()).collect();
        assert!(keyword_labels.contains(&"param"), "should include 'param'");
        assert!(keyword_labels.contains(&"let"), "should include 'let'");
        assert!(
            keyword_labels.contains(&"constraint"),
            "should include 'constraint'"
        );
        // Note: Position(1,0) is inside the structure body, so 'structure'
        // (a top-level keyword) is not expected here after position-aware narrowing.
    }

    /// The completion lists are UX tables over the language's keywords: every
    /// word they offer is a `reify_syntax::KEYWORDS` row. Membership only — the
    /// lists may offer rename-accepted words, so rename policy is not checked.
    #[test]
    fn completion_keywords_are_keyword_table_rows() {
        for w in TOP_LEVEL_KEYWORDS
            .iter()
            .chain(BODY_KEYWORDS)
            .chain(EXPR_KEYWORDS)
        {
            assert!(
                reify_syntax::lookup_keyword(w).is_some(),
                "completion offers {w:?}, which is not a reify_syntax::KEYWORDS row"
            );
        }
    }

    #[test]
    fn completions_include_scope_identifiers() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(7, 17));
        let variables: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::VARIABLE))
            .collect();
        let var_labels: Vec<&str> = variables.iter().map(|v| v.label.as_str()).collect();
        // Should include all value cells: width, height, thickness,
        // fillet_radius, hole_diameter, volume (and possibly body)
        assert!(
            variables.len() >= 6,
            "expected at least 6 scope variables, got {}",
            variables.len()
        );
        assert!(var_labels.contains(&"width"), "should include 'width'");
        assert!(var_labels.contains(&"height"), "should include 'height'");
        assert!(
            var_labels.contains(&"thickness"),
            "should include 'thickness'"
        );
        assert!(var_labels.contains(&"volume"), "should include 'volume'");
        // Variables should have type detail
        let width_item = variables.iter().find(|v| v.label == "width").unwrap();
        assert!(width_item.detail.is_some(), "width should have type detail");
        assert!(
            width_item.detail.as_ref().unwrap().contains("Scalar"),
            "width detail should mention Scalar"
        );
    }

    #[test]
    fn completions_include_structure_names() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let structs: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::STRUCT))
            .collect();
        assert!(
            structs.iter().any(|s| s.label == "Bracket"),
            "should include 'Bracket' struct"
        );
    }

    #[test]
    fn completions_include_builtin_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let functions: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .collect();
        let func_labels: Vec<&str> = functions.iter().map(|f| f.label.as_str()).collect();
        // Should include built-in geometry/math functions
        assert!(func_labels.contains(&"box"), "should include 'box'");
        assert!(func_labels.contains(&"sin"), "should include 'sin'");
        assert!(func_labels.contains(&"cos"), "should include 'cos'");
        assert!(func_labels.contains(&"sqrt"), "should include 'sqrt'");
        assert!(func_labels.contains(&"abs"), "should include 'abs'");
        assert!(func_labels.contains(&"min"), "should include 'min'");
        assert!(func_labels.contains(&"max"), "should include 'max'");
    }

    #[test]
    fn polygon_completion_advertises_compiling_flat_form() {
        // Authoritative compiler arm: crates/reify-compiler/src/geometry.rs's
        // `compile_geometry_call_inner`, "polygon" match arm — accepts ONLY
        // variadic flat coordinate pairs (x1, y1, x2, y2, ...) — at least 6
        // args (3 points), an even count — NOT a `List<Point2<Length>>`
        // structured argument. The served completion signature must match
        // what the compiler actually accepts, or autocomplete guides
        // designers toward code that fails to compile.
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let polygon_item = items
            .iter()
            .find(|i| i.kind == Some(CompletionItemKind::FUNCTION) && i.label == "polygon")
            .expect("should include 'polygon' builtin function completion");
        let detail = polygon_item
            .detail
            .as_ref()
            .expect("polygon completion should have a detail (signature)");
        assert!(
            !detail.contains("List<Point2"),
            "polygon signature must not advertise the non-compiling structured-list form, got: {detail}"
        );
        assert!(
            detail.contains("x1") && detail.contains("y1"),
            "polygon signature must advertise the compiling variadic flat coordinate-pair form (x1, y1, ...), got: {detail}"
        );
        // polygon's Length-typing is pinned by
        // `geometry_completion_signatures_type_gated_slots_as_length`, not
        // duplicated here.
    }

    // --- task 6450: gated-length builtins advertise their dimension requirement ---
    //
    // The authoritative per-builtin position table lives outside this crate's
    // reach — reify-compiler::builtin_signatures and reify-eval::arg_acceptance
    // are both `pub(crate)` to their own crate (see the module doc of the
    // latter, crates/reify-eval/src/arg_acceptance.rs, for the full table) —
    // so instead of hand-copying it, each row below is pinned BEHAVIOURALLY
    // against the real gate: the compiler is the oracle, not a restatement of
    // it (G7).

    /// Evaluate a single `.ri` expression through the same parse → compile →
    /// check pipeline `AnalysisContext` runs for the LSP (`AnalysisContext::new`
    /// delegating to `AnalysisContext::from_parsed`), and return every
    /// diagnostic message from BOTH layers Contract C spans.
    /// `AnalysisContext` keeps `compiled` (COMPILE-time diagnostics — where
    /// box/cylinder/sphere/... are gated, per reify-compiler::builtin_signatures)
    /// and `check_result` (the lightweight EVAL-time `check()` diagnostics)
    /// as separate fields, mirroring reify-lsp/src/diagnostics.rs's own
    /// two-source merge for published diagnostics; a caller wanting the full
    /// picture a user would see must combine them, same as here. Neither
    /// field observes polygon's variadic route or rounded_box/rounded_rect's
    /// lowered gate — see [`GateReach::BuildOnly`] for where those actually
    /// fire and why that makes them structurally invisible here.
    fn eval_expr_diagnostics(expr: &str) -> Vec<String> {
        let source = format!("structure S {{\n    let v = {expr}\n}}");
        let ctx = AnalysisContext::new(&source, &test_uri());
        ctx.compiled
            .diagnostics
            .iter()
            .chain(ctx.check_result.diagnostics.iter())
            .map(|d| d.message.clone())
            .collect()
    }

    /// Where a row's LENGTH gate can be OBSERVED from, which decides whether
    /// this test can pin it behaviourally (task 6450, esc-6450-2).
    #[derive(PartialEq)]
    enum GateReach {
        /// The surface name has a `builtin_arg_slots` entry in
        /// `reify-compiler`'s `builtin_signatures.rs`, so `check_builtin_arg_types`
        /// diagnoses the bare form at COMPILE time — reachable from the
        /// lightweight `AnalysisContext::check()` pipeline reify-lsp itself
        /// uses, hence assertable here.
        CompileCheck,
        /// The row's Length positions have no compile slot, so its gate
        /// fires only from inside `reify-eval`'s realization loop
        /// (`engine_build.rs`), under `build()`/`realize_for_check()` — which
        /// `AnalysisContext::from_parsed` never calls (the "C2" lightweight
        /// path). It is structurally invisible to reify-lsp either way —
        /// reaching it here would mean linking `reify-kernel-occt` into
        /// reify-lsp's dev-deps purely to prove a doc string — so these rows
        /// assert (c) only. The requirement itself is confirmed to varying
        /// degrees per row, not by a comment here but by reify-eval's own
        /// tests: `polygon`'s fully-bare form is pinned end-to-end, hint text
        /// included, by `polygon_bare_vertex_drops_op_dimensioned_builds`
        /// (crates/reify-eval/tests/harness_geometry/geometry_length_args_units_e2e.rs).
        /// `rounded_box`'s MIXED-dimension form is pinned as dropped — though
        /// under a different "unresolved" message, not the hint — by
        /// `rounded_box_bare_corner_radius_reports_unresolved_not_non_finite`
        /// in the same file; neither its nor `rounded_rect`'s fully-bare form
        /// has a test pinning the hint text. That gap is filed as a
        /// follow-up rather than fixed here — reify-eval is outside this
        /// task's `reify-lsp`-only scope. `half_space`'s bare origin
        /// component is pinned as rejected, naming `origin.z`, by
        /// `half_space_bare_origin_component_is_rejected_at_build`
        /// (crates/reify-eval/tests/harness_geometry/direction_pattern_primitive_forms_e2e.rs).
        BuildOnly,
    }
    use GateReach::{BuildOnly, CompileCheck};

    /// Look up a gated builtin's canonical dimensioned example from
    /// [`LENGTH_GATED_EXAMPLES`] — the same table `builtin_doc_with_length_gate_note`
    /// renders the served documentation from — rather than hand-copying it
    /// into a second table. That is what makes `length_gated_tables_stay_in_sync`
    /// below meaningful: a dimensioned example can only ever come from one
    /// place.
    fn dimensioned_example(name: &str) -> &'static str {
        LENGTH_GATED_EXAMPLES
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("{name}: no LENGTH_GATED_EXAMPLES entry"))
            .1
    }

    /// One row per empirically-gated `01-geometry` builtin (task 6450):
    /// `(builtin_name, bare_call, gate_reach)`. The dimensioned call is
    /// deliberately NOT a fourth column here — it is looked up from
    /// `LENGTH_GATED_EXAMPLES` via `dimensioned_example` so the doc-string
    /// example and this test's behavioural pin can never drift apart (see
    /// `length_gated_tables_stay_in_sync`, which also
    /// asserts the two tables name the same builtins and that every
    /// `LENGTH_GATED_EXAMPLES` row is a real `BUILTIN_FUNCTIONS` entry).
    ///
    /// The four `BuildOnly` rows are exactly the names whose Length positions
    /// have no compile slot in `builtin_signatures.rs`'s `builtin_arg_slots`:
    /// `rounded_box` / `rounded_rect` lower to boolean composes, `polygon`'s
    /// variadic vertex stream is excluded there by design, and `half_space`'s
    /// only Length position is its Point3 origin, which no slot kind describes
    /// (its one slot is the Direction normal).
    const GATED_LENGTH_BUILTIN_ROWS: &[(&str, &str, GateReach)] = &[
        ("box", "box(20, 10, 30)", CompileCheck),
        ("cylinder", "cylinder(5, 20)", CompileCheck),
        ("sphere", "sphere(10)", CompileCheck),
        ("box_centered", "box_centered(20, 10, 30)", CompileCheck),
        ("cylinder_centered", "cylinder_centered(5, 20)", CompileCheck),
        ("cone", "cone(10, 5, 20)", CompileCheck),
        ("rounded_box", "rounded_box(20, 20, 10, 2)", BuildOnly),
        ("torus", "torus(20, 5)", CompileCheck),
        (
            "half_space",
            "half_space(point3(0, 0, 0), dir(0, 0, 1))",
            BuildOnly,
        ),
        ("wedge", "wedge(20, 20, 10, 5)", CompileCheck),
        ("rectangle", "rectangle(20, 10)", CompileCheck),
        ("circle", "circle(10)", CompileCheck),
        ("rounded_rect", "rounded_rect(20, 20, 2)", BuildOnly),
        ("polygon", "polygon(0, 0, 10, 0, 5, 10)", BuildOnly),
        ("ellipse", "ellipse(10, 5)", CompileCheck),
    ];

    /// Drift guard: `LENGTH_GATED_EXAMPLES` (the doc-string example table)
    /// and `GATED_LENGTH_BUILTIN_ROWS` (this suite's behavioural-pin table)
    /// must name exactly the same builtins; every `LENGTH_GATED_EXAMPLES`
    /// entry must resolve to a real `BUILTIN_FUNCTIONS` row; and every
    /// `BUILTIN_FUNCTIONS` signature that types a slot `Length` must have a
    /// `LENGTH_GATED_EXAMPLES` row. That third check is the direction that
    /// actually rots: a builtin that becomes LENGTH-gated but gains no example row
    /// would silently omit the units clause from its popup, and neither of
    /// the first two checks nor
    /// `geometry_completion_signatures_type_gated_slots_as_length` (whose
    /// loop is scoped to these same 15 rows) would ever inspect it. Without
    /// the first two: a row added to `GATED_LENGTH_BUILTIN_ROWS` alone is
    /// caught the moment `dimensioned_example` fails to find it, but a row
    /// added to `LENGTH_GATED_EXAMPLES` alone would ship a doc claim with no
    /// behavioural pin at all, and a typo'd or stale `LENGTH_GATED_EXAMPLES`
    /// key is simply never looked up by `builtin_doc_with_length_gate_note`'s
    /// `find` and never reds. All three are failure modes that open up as the
    /// gated set grows.
    #[test]
    fn length_gated_tables_stay_in_sync() {
        let example_names: HashSet<&str> = LENGTH_GATED_EXAMPLES
            .iter()
            .map(|(name, _)| *name)
            .collect();
        let row_names: HashSet<&str> = GATED_LENGTH_BUILTIN_ROWS
            .iter()
            .map(|(name, _, _)| *name)
            .collect();
        assert_eq!(
            example_names, row_names,
            "LENGTH_GATED_EXAMPLES and GATED_LENGTH_BUILTIN_ROWS must name \
             exactly the same builtins"
        );
        for name in &example_names {
            assert!(
                BUILTIN_FUNCTIONS.iter().any(|info| info.name == *name),
                "LENGTH_GATED_EXAMPLES has a dead row: {name:?} is not a \
                 registered BUILTIN_FUNCTIONS entry"
            );
        }
        // Converse: a builtin whose signature already types a slot `Length`
        // but has no LENGTH_GATED_EXAMPLES row would silently serve a popup
        // with no units clause. Scoped to the `01-geometry` sort group — the
        // documented boundary of this sweep (see LENGTH_GATED_EXAMPLES's doc
        // comment) — so this cannot fire on an unrelated Length-typed
        // neighbour like `09-bbox`'s `bbox(min: Point3<Length>, ...)`, whose
        // STATIC signature narrowing (task 6081) is not a Contract C argument
        // gate. Matches "Length" anywhere in the signature rather than the
        // exact "`: Length`" spelling every row happens to use today, so a
        // future `01-geometry` row typed `Point3<Length>`/`Vector3<Length>`
        // (rather than flat scalar slots) cannot escape this check the way an
        // exact-substring match would let it. Verified: today exactly the 15
        // rows above have a Length-typed slot, so this is green on landing
        // and reds the moment a 16th one appears unpaired.
        for info in BUILTIN_FUNCTIONS
            .iter()
            .filter(|info| info.sort_group == "01-geometry")
        {
            if info.signature.contains("Length") {
                assert!(
                    example_names.contains(info.name),
                    "{}: BUILTIN_FUNCTIONS signature types a slot as Length \
                     but has no LENGTH_GATED_EXAMPLES entry, so its popup \
                     would omit the units clause",
                    info.name
                );
            }
        }
    }

    /// Each gated geometry builtin's SERVED completion documentation must
    /// carry the units requirement AND its dimensioned example — pinned
    /// BEHAVIOURALLY so the doc can never claim a gate that does not exist
    /// and every advertised example is one that actually evaluates clean.
    ///
    /// Assertion (c) reads the completion item's rendered `documentation`
    /// (via `compute_completions`), not the raw `BuiltinFunctionInfo.doc`
    /// field directly — see [`builtin_doc_with_length_gate_note`] for why
    /// `doc` cannot carry this baked in. This mirrors the existing
    /// `polygon_completion_advertises_compiling_flat_form` and
    /// `builtin_completions_have_documentation` precedent of asserting on
    /// served completion output rather than the source struct.
    ///
    /// Per row: (a) for `CompileCheck` rows, the BARE form is rejected with
    /// `LENGTH_MIGRATION_HINT` — matching the hint TEXT, not the builtin
    /// name, since a lowered alias diagnoses under its lowered
    /// `box`/`cylinder` name; `BuildOnly` rows instead pin the premise that
    /// justifies skipping this check (see [`GateReach::BuildOnly`]). (b) the
    /// DIMENSIONED form evaluates with NO diagnostics at all, for all 15
    /// rows — not merely none containing the hint, so a wrong-arity or
    /// misspelled example reds here instead of shipping into the popup
    /// unnoticed. (c) the served `documentation` contains both the hint and
    /// the dimensioned example, for all 15 rows.
    #[test]
    fn gated_length_builtins_advertise_their_dimension_requirement() {
        use reify_core::units::LENGTH_MIGRATION_HINT;
        use tower_lsp::lsp_types::Documentation;

        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));

        for (name, bare, reach) in GATED_LENGTH_BUILTIN_ROWS {
            let (name, bare) = (*name, *bare);
            let dimensioned = dimensioned_example(name);
            let bare_diags = eval_expr_diagnostics(bare);
            if *reach == CompileCheck {
                assert!(
                    bare_diags.iter().any(|m| m.contains(LENGTH_MIGRATION_HINT)),
                    "{name}: bare form `{bare}` should be rejected with the \
                     LENGTH_MIGRATION_HINT, got diagnostics: {bare_diags:?}"
                );
            } else {
                // Pins the premise that justifies skipping the positive
                // check above: a `BuildOnly` row's bare form must genuinely
                // be undiagnosed by this harness today. If a future compiler
                // change gives the builtin a `builtin_arg_slots` arm, this
                // reds and says so — promote it to `CompileCheck` rather
                // than leaving a stale, silently-wrong opt-out.
                assert!(
                    !bare_diags.iter().any(|m| m.contains(LENGTH_MIGRATION_HINT)),
                    "{name}: marked BuildOnly but its bare form IS diagnosed \
                     here — promote it to CompileCheck. diagnostics: {bare_diags:?}"
                );
            }

            let dimensioned_diags = eval_expr_diagnostics(dimensioned);
            assert!(
                dimensioned_diags.is_empty(),
                "{name}: dimensioned form `{dimensioned}` should evaluate \
                 clean (no diagnostics), got: {dimensioned_diags:?}"
            );

            let item = find_builtin_item(&items, name);
            let doc_text = match &item.documentation {
                Some(Documentation::MarkupContent(mc)) => mc.value.as_str(),
                other => panic!("{name}: expected MarkupContent documentation, got: {other:?}"),
            };
            assert!(
                doc_text.contains(LENGTH_MIGRATION_HINT),
                "{name}: served documentation should contain the LENGTH_MIGRATION_HINT, got: {doc_text}"
            );
            assert!(
                doc_text.contains(dimensioned),
                "{name}: served documentation should show the dimensioned example `{dimensioned}`, got: {doc_text}"
            );
        }
    }

    /// `builtin_doc_with_length_gate_note`'s `None` arm — a builtin absent
    /// from `LENGTH_GATED_EXAMPLES` — must serve its documentation
    /// byte-identical to the raw `BuiltinFunctionInfo.doc`, with no units
    /// clause at all. Nothing else in this suite iterates the ~80 non-gated
    /// rows, so an over-broad match (e.g. a future `starts_with` in place of
    /// the exact-name `find`) could silently ship a false dimension claim on
    /// a dimensionless builtin like `sqrt` with no test reddening — the same
    /// failure class `half_space`'s `Float`-vs-gate contradiction was, just
    /// inverted.
    #[test]
    fn non_gated_builtin_documentation_is_served_unchanged() {
        use reify_core::units::LENGTH_MIGRATION_HINT;
        use tower_lsp::lsp_types::Documentation;

        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));

        let item = find_builtin_item(&items, "sqrt");
        let doc_text = match &item.documentation {
            Some(Documentation::MarkupContent(mc)) => mc.value.as_str(),
            other => panic!("sqrt: expected MarkupContent documentation, got: {other:?}"),
        };
        let raw_doc = BUILTIN_FUNCTIONS
            .iter()
            .find(|info| info.name == "sqrt")
            .expect("sqrt must be a registered builtin")
            .doc;
        assert_eq!(
            doc_text, raw_doc,
            "sqrt is not LENGTH-gated; its served documentation must equal \
             its raw doc verbatim"
        );
        assert!(
            !doc_text.contains(LENGTH_MIGRATION_HINT),
            "sqrt is not LENGTH-gated; its served documentation must not \
             carry the units clause, got: {doc_text}"
        );
    }

    /// A gated geometry builtin's served completion **signature** (the
    /// `detail` field) must type its LENGTH-gated slots as `Length`, not
    /// `Real` — advertising `Real` is worse than omitting a units note
    /// entirely, because it affirmatively contradicts the gate. Scoped to
    /// exactly the 15 `GATED_LENGTH_BUILTIN_ROWS` names (not every builtin in
    /// the table) so this cannot fire on a legitimately dimensionless
    /// neighbour elsewhere — e.g. `02-numeric`'s `sqrt(x: Real)`.
    ///
    /// Two checks per row: the negative `!detail.contains(": Real")`, and a
    /// positive `detail.contains("Length")`, which also matches a
    /// `Point3<Length>` slot. The negative alone passes for a signature with
    /// NO type annotations at all — `polygon`'s shape before its coordinates
    /// were retyped — so the positive check is what actually closes that gap,
    /// uniformly for every row. `half_space`'s outward normal is additionally
    /// pinned as a `Direction` (direction-typing ι-c).
    #[test]
    fn geometry_completion_signatures_type_gated_slots_as_length() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));

        for (name, _, _) in GATED_LENGTH_BUILTIN_ROWS {
            let name = *name;
            let detail = served_signature(&items, name);
            assert!(
                !detail.contains(": Real"),
                "{name}: signature should not type any gated slot as Real, got: {detail}"
            );
            assert!(
                detail.contains("Length"),
                "{name}: signature should type at least one gated slot as \
                 Length, got: {detail}"
            );
        }

        let half_space = served_signature(&items, "half_space");
        assert!(
            half_space.contains("normal: Direction"),
            "half_space's outward normal is a Direction, got: {half_space}"
        );
    }

    /// The editor names box's parameters the way a diagnostic names them, in
    /// the same order.
    ///
    /// `served` is the parameter list completion advertises; `compiler` is the
    /// slot each `ArgTypeMismatch` blames for a bare `<name>(1, 2, 3)`, in
    /// emission order. An author told "box: size_y argument expects Length"
    /// must find `size_y` at that position in the signature popup.
    #[test]
    fn box_signatures_name_the_compiler_slots_in_order() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));

        for name in ["box", "box_centered"] {
            let signature = served_signature(&items, name);
            let served = served_param_names(&signature);

            let compiled = reify_test_support::compile_source(&format!(
                "structure def S {{\n    let b = {name}(1, 2, 3)\n}}\n"
            ));
            let compiler: Vec<&str> = compiled
                .diagnostics
                .iter()
                .filter(|d| d.code == Some(reify_core::DiagnosticCode::ArgTypeMismatch))
                .filter_map(|d| reify_test_support::named_length_argument(&d.message))
                .collect();

            assert_eq!(
                compiler.len(),
                3,
                "{name}: a bare {name}(1, 2, 3) should blame three LENGTH slots; \
                 diagnostics: {:#?}",
                compiled.diagnostics
            );
            assert_eq!(
                served, compiler,
                "{name}: the served signature `{signature}` must name the slots \
                 the compiler's diagnostics name, in order"
            );
        }
    }

    #[test]
    fn re_im_not_in_builtin_completions() {
        // re, im, real, imag are method-only accessors, not standalone builtins.
        // They should NOT appear in function completions.
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(
            !func_labels.contains(&"re"),
            "'re' should not be in builtin function completions"
        );
        assert!(
            !func_labels.contains(&"im"),
            "'im' should not be in builtin function completions"
        );
        assert!(
            !func_labels.contains(&"real"),
            "'real' should not be in builtin function completions"
        );
        assert!(
            !func_labels.contains(&"imag"),
            "'imag' should not be in builtin function completions"
        );
    }

    #[test]
    fn complex_methods_appear_as_method_kind_on_dot_access() {
        // When the cursor is in a DotAccess context (immediately after `.`),
        // the complex-number methods re, im, magnitude, phase, conjugate must
        // be offered as METHOD-kind completions. This is the positive counterpart
        // to `re_im_not_in_builtin_completions` (which asserts they are NOT
        // offered as FUNCTION completions at non-dot positions).
        let source = "structure S {\n    let z = complex(1.0, 2.0)\n    constraint z.\n}";
        // Line 2, col 17: just after the "." in "    constraint z."
        let items = compute_completions(source, &test_uri(), Position::new(2, 17));

        let method_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::METHOD))
            .map(|m| m.label.as_str())
            .collect();

        for expected in &["re", "im", "magnitude", "phase", "conjugate"] {
            assert!(
                method_labels.contains(expected),
                "expected '{}' as METHOD-kind completion in DotAccess context, got {:?}",
                expected,
                method_labels
            );
        }
    }

    #[test]
    fn completions_include_type_names() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let types: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::CLASS))
            .collect();
        let type_labels: Vec<&str> = types.iter().map(|t| t.label.as_str()).collect();
        assert!(type_labels.contains(&"Scalar"), "should include 'Scalar'");
        assert!(type_labels.contains(&"Bool"), "should include 'Bool'");
        assert!(type_labels.contains(&"Int"), "should include 'Int'");
        assert!(type_labels.contains(&"Real"), "should include 'Real'");
        assert!(type_labels.contains(&"String"), "should include 'String'");
    }

    #[test]
    fn completions_on_empty_source_still_include_keywords_and_builtins() {
        let items = compute_completions("", &test_uri(), Position::new(0, 0));
        let keywords: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .collect();
        let functions: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .collect();
        assert!(
            !keywords.is_empty(),
            "empty source should still have keywords"
        );
        assert!(
            !functions.is_empty(),
            "empty source should still have built-in functions"
        );
    }

    #[test]
    fn completions_include_occurrence_names() {
        let source = "occurrence def Joint {\n    param diameter: Length = 10mm\n}";
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let structs: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::STRUCT))
            .collect();
        assert!(
            structs.iter().any(|s| s.label == "Joint"),
            "should include 'Joint' occurrence in completions"
        );
    }

    // --- position-sensitive completion tests ---

    #[test]
    fn completion_top_level_excludes_body_keywords() {
        // Source: one structure, then a blank line. Cursor is outside any structure.
        let source = "structure Foo {\n    param x: Length = 1mm\n}\n";
        let items = compute_completions(source, &test_uri(), Position::new(3, 0));

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        // At top level, structure-defining and import keywords should be present
        assert!(
            keyword_labels.contains(&"structure"),
            "top-level should include 'structure'"
        );
        assert!(
            keyword_labels.contains(&"import"),
            "top-level should include 'import'"
        );

        // Body-only keywords should NOT be present at top level
        // (Future keywords like fn, trait, enum would also be asserted here once added to KEYWORDS)
        assert!(
            !keyword_labels.contains(&"param"),
            "top-level should NOT include 'param'"
        );
        assert!(
            !keyword_labels.contains(&"let"),
            "top-level should NOT include 'let'"
        );
        assert!(
            !keyword_labels.contains(&"constraint"),
            "top-level should NOT include 'constraint'"
        );
        assert!(
            !keyword_labels.contains(&"sub"),
            "top-level should NOT include 'sub'"
        );
    }

    /// `type` declares a top-level type alias, so it belongs in TOP_LEVEL_KEYWORDS
    /// alongside structure/fn/trait/enum. Task #6341.
    #[test]
    fn completion_top_level_offers_type_keyword() {
        let source = "structure Foo {\n    param x: Length = 1mm\n}\n";
        let items = compute_completions(source, &test_uri(), Position::new(3, 0));

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        assert!(
            keyword_labels.contains(&"type"),
            "top-level should include the 'type' keyword, got: {keyword_labels:?}"
        );
    }

    #[test]
    fn completion_inside_body_excludes_top_level_keywords() {
        let source = reify_test_support::bracket_source();
        // Line 6 is the empty line between params and lets, inside body (col 0 since line is empty)
        let items = compute_completions(source, &test_uri(), Position::new(6, 0));

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        // Inside a structure body, declaration keywords should be present
        assert!(
            keyword_labels.contains(&"param"),
            "body should include 'param'"
        );
        assert!(keyword_labels.contains(&"let"), "body should include 'let'");
        assert!(
            keyword_labels.contains(&"constraint"),
            "body should include 'constraint'"
        );
        assert!(keyword_labels.contains(&"sub"), "body should include 'sub'");

        // Top-level-only keywords should NOT appear inside a body
        assert!(
            !keyword_labels.contains(&"structure"),
            "body should NOT include 'structure'"
        );
        assert!(
            !keyword_labels.contains(&"import"),
            "body should NOT include 'import'"
        );
    }

    fn keyword_labels(items: &[CompletionItem]) -> Vec<&str> {
        items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect()
    }

    /// `chain` starts a body statement, so it completes where one can begin and
    /// nowhere inside an expression.
    #[test]
    fn completion_offers_chain_keyword_where_a_body_statement_can_start() {
        let source = reify_test_support::bracket_source();
        // Line 6 is the empty line between params and lets, inside the body.
        let in_body = compute_completions(source, &test_uri(), Position::new(6, 0));
        assert!(
            keyword_labels(&in_body).contains(&"chain"),
            "a body statement position should include 'chain'"
        );

        let source = "structure Foo {\n    let x = \n}";
        // Line 1, col 12 is after "    let x = " — inside the expression.
        let in_expression = compute_completions(source, &test_uri(), Position::new(1, 12));
        assert!(
            !keyword_labels(&in_expression).contains(&"chain"),
            "an expression position should NOT include 'chain'"
        );
    }

    /// A contextual keyword is an identifier everywhere but at the head of a body
    /// statement, so, unlike the reserved [`BODY_KEYWORDS`], it stays a legal
    /// rename target. Both halves are checked: rename accepts the name, and the
    /// parser reads the renamed buffer back clean.
    #[test]
    fn contextual_body_keywords_remain_legal_rename_targets() {
        let source = "structure S {\n    param a: Length = 1mm\n    let total = a * 2\n    constraint total > 0mm\n}";
        let parse = |text: &str| reify_syntax::parse(text, reify_core::ModulePath::single("test"));
        let parsed = parse(source);
        assert!(
            parsed.errors.is_empty(),
            "fixture must parse clean: {:?}",
            parsed.errors
        );
        let on_total = crate::convert::offset_to_position(
            source,
            source.find("total").expect("fixture declares `total`") as u32,
        );
        let rename_to = |new_name: &str| {
            crate::references::compute_rename(source, &parsed, &test_uri(), on_total, new_name)
        };

        assert!(
            CONTEXTUAL_BODY_KEYWORDS.contains(&"chain"),
            "`chain` is the contextual keyword this test exists for"
        );
        for keyword in CONTEXTUAL_BODY_KEYWORDS {
            assert!(
                rename_to(keyword).is_some(),
                "renaming a binding to the contextual keyword `{keyword}` must be accepted"
            );
            let renamed = parse(&source.replace("total", keyword));
            assert!(
                renamed.errors.is_empty(),
                "`{keyword}` must re-parse clean as an identifier: {:?}",
                renamed.errors
            );
        }

        // A reserved body keyword is still refused, so the acceptance above is
        // down to the keyword being contextual and not to the cursor position.
        assert!(
            rename_to("let").is_none(),
            "a reserved keyword must stay refused as a rename target"
        );
    }

    #[test]
    fn completion_expression_excludes_declaration_keywords() {
        // Cursor is in an expression position (after `= `)
        let source = "structure Foo {\n    let x = \n}";
        // Line 1, col 12 is after "    let x = " — inside the expression
        let items = compute_completions(source, &test_uri(), Position::new(1, 12));

        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        // In an expression, builtin functions should be available
        assert!(
            func_labels.contains(&"sin"),
            "expression should include 'sin'"
        );
        assert!(
            func_labels.contains(&"cos"),
            "expression should include 'cos'"
        );

        // Declaration keywords should NOT appear in expression context
        assert!(
            !keyword_labels.contains(&"param"),
            "expression should NOT include 'param'"
        );
        assert!(
            !keyword_labels.contains(&"let"),
            "expression should NOT include 'let'"
        );
        assert!(
            !keyword_labels.contains(&"constraint"),
            "expression should NOT include 'constraint'"
        );
        assert!(
            !keyword_labels.contains(&"structure"),
            "expression should NOT include 'structure'"
        );
    }

    #[test]
    fn completion_after_dot_returns_only_members() {
        // Cursor is after a dot — should only return member completions
        // Note: Bar is undefined, but the exclusion assertions are what matter
        let source = "structure Foo {\n    param a: Length = 1mm\n    param b: Length = 2mm\n    sub part: Bar\n    let x = part.\n}";
        // Line 4, col 17 is after the dot on "    let x = part."
        let items = compute_completions(source, &test_uri(), Position::new(4, 17));

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();

        let type_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::CLASS))
            .map(|t| t.label.as_str())
            .collect();

        // After a dot, no keywords should appear
        assert!(
            keyword_labels.is_empty(),
            "after dot should have no keywords, got: {:?}",
            keyword_labels
        );
        // After a dot, no builtin functions should appear
        assert!(
            func_labels.is_empty(),
            "after dot should have no builtin functions, got: {:?}",
            func_labels
        );
        // After a dot, no type names should appear
        assert!(
            type_labels.is_empty(),
            "after dot should have no type names, got: {:?}",
            type_labels
        );
        // Ideally this would also assert that Bar's members are returned,
        // but Bar is undefined so we can only check exclusions here.
    }

    #[test]
    fn completion_after_dot_defined_struct_returns_only_members() {
        // Foo is defined with params a and b.
        // Bar references Foo via `sub part: Foo`, then `let x = part.` triggers dot-access.
        // This test has both positive (a, b present) AND negative (no keywords/functions/types)
        // assertions, addressing the vacuous_test finding in the exclusion-only test above.
        let source = "structure Foo {\n    param a: Length = 1mm\n    param b: Length = 2mm\n}\nstructure Bar {\n    sub part: Foo\n    let x = part.\n}";
        // Line 6, col 17 is after the dot on "    let x = part."
        let items = compute_completions(source, &test_uri(), Position::new(6, 17));

        let var_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::VARIABLE))
            .map(|v| v.label.as_str())
            .collect();

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();

        let type_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::CLASS))
            .map(|t| t.label.as_str())
            .collect();

        // Positive: Foo's members should appear
        assert!(
            !var_labels.is_empty(),
            "after dot with defined struct should have member completions"
        );
        assert!(
            var_labels.contains(&"a"),
            "should include Foo's 'a', got: {:?}",
            var_labels
        );
        assert!(
            var_labels.contains(&"b"),
            "should include Foo's 'b', got: {:?}",
            var_labels
        );

        // Negative: no keywords, functions, or types after dot
        assert!(
            keyword_labels.is_empty(),
            "after dot should have no keywords, got: {:?}",
            keyword_labels
        );
        assert!(
            func_labels.is_empty(),
            "after dot should have no builtin functions, got: {:?}",
            func_labels
        );
        assert!(
            type_labels.is_empty(),
            "after dot should have no type names, got: {:?}",
            type_labels
        );
    }

    #[test]
    fn completion_after_dot_includes_known_members() {
        // Two defined structures so push_all_members returns real members.
        let source = "structure Bracket {\n    param width: Length = 80mm\n    param height: Length = 100mm\n}\nstructure Assembly {\n    sub part: Bracket\n    let x = part.\n}";
        // Line 6, col 17 is after the dot on "    let x = part."
        let items = compute_completions(source, &test_uri(), Position::new(6, 17));

        let var_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::VARIABLE))
            .map(|v| v.label.as_str())
            .collect();

        // DotAccess context calls push_all_members, which returns members from
        // all defined structures. Bracket's params should appear.
        assert!(
            !var_labels.is_empty(),
            "after dot with defined structures should have member completions"
        );
        assert!(
            var_labels.contains(&"width"),
            "should include Bracket's 'width', got: {:?}",
            var_labels
        );
        assert!(
            var_labels.contains(&"height"),
            "should include Bracket's 'height', got: {:?}",
            var_labels
        );
    }

    // --- task #6341: user-declared type aliases in type position ---

    /// An alias declared in the open document completes in type position, with a
    /// `detail` byte-identical to the hover signature so the two surfaces agree.
    #[test]
    fn completion_type_position_includes_user_type_aliases() {
        let source = "type Speed = Length / Time\nstructure Foo {\n    param x: \n}";
        // Line 2, col 13 is after "    param x: " — in type position.
        let items = compute_completions(source, &test_uri(), Position::new(2, 13));

        let alias = items
            .iter()
            .find(|i| i.label == "Speed")
            .unwrap_or_else(|| {
                panic!(
                    "type position should offer the user alias 'Speed', got: {:?}",
                    items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>()
                )
            });
        assert_eq!(alias.kind, Some(CompletionItemKind::CLASS));
        assert_eq!(alias.detail, Some("type Speed = Length / Time".to_string()));
    }

    /// The document-scoped contract: prelude-seeded aliases are filtered out of
    /// `compiled.type_aliases`, so completion must not surface them either.
    /// `Rate`, `HeatCapacity` and `Stress` are real stdlib prelude aliases.
    #[test]
    fn completion_type_position_excludes_stdlib_aliases() {
        let source = "structure Foo {\n    param x: \n}";
        let items = compute_completions(source, &test_uri(), Position::new(1, 13));

        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        for stdlib_alias in ["Rate", "HeatCapacity", "Stress"] {
            assert!(
                !labels.contains(&stdlib_alias),
                "stdlib prelude alias '{stdlib_alias}' must not be offered, got: {labels:?}"
            );
        }
    }

    /// Aliases appear everywhere `push_type_names` already runs, not only in
    /// `TypePosition`.
    #[test]
    fn completion_structure_body_includes_user_type_aliases() {
        let source = "type Speed = Length / Time\nstructure Foo {\n    param x: Length = 1mm\n\n}";
        // Line 3 is the blank line inside Foo's body.
        let items = compute_completions(source, &test_uri(), Position::new(3, 0));

        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(
            labels.contains(&"Speed"),
            "structure body should also offer the user alias 'Speed', got: {labels:?}"
        );
    }

    /// Order pin. `compiled.type_aliases` is in name order, and these items set
    /// no `sort_text` to re-impose another, so driving the loop from the parse is
    /// what makes the order source order. The three names are deliberately
    /// ordered so source order differs from alphabetical: iterating the compiled
    /// list, or any sort-by-name, fails this test.
    #[test]
    fn completion_type_aliases_are_offered_in_source_order() {
        let source = "type Zeta = Length / Time\ntype Alpha = Bool\ntype Mid = Length\n\
                      structure Foo {\n    param x: \n}";
        // Line 4, col 13 is after "    param x: " — in type position.
        let items = compute_completions(source, &test_uri(), Position::new(4, 13));

        let aliases: Vec<&str> = items
            .iter()
            .map(|i| i.label.as_str())
            .filter(|l| matches!(*l, "Zeta" | "Alpha" | "Mid"))
            .collect();
        assert_eq!(
            aliases,
            vec!["Zeta", "Alpha", "Mid"],
            "aliases must be offered in source order, not name order"
        );
    }

    /// Shadow path. `phase_aliases` SKIPS prelude seeding for any name the user
    /// redeclares (`crates/reify-compiler/src/compile_builder/aliases_phase.rs`),
    /// so a user alias that reuses a prelude alias name is registered as
    /// user-declared and must still be offered — it is never marked into
    /// `seeded_names` and so is never filtered out of `compiled.type_aliases`.
    ///
    /// This is the one boundary the two negative tests above cannot pin: they
    /// assert "prelude alias absent" using names the user never declares, so if
    /// the compiler ever DID mark a shadowed name as seeded, the alias would
    /// silently vanish from completion and hover while every one of those tests
    /// kept passing (more strongly, even). `Rate` is a real stdlib prelude alias.
    #[test]
    fn completion_offers_user_alias_that_shadows_a_prelude_alias() {
        let source = "type Rate = Length
structure Foo {
    param x: 
}";
        // Line 2, col 13 is after "    param x: " — in type position.
        let items = compute_completions(source, &test_uri(), Position::new(2, 13));

        let shadowing: Vec<&CompletionItem> = items.iter().filter(|i| i.label == "Rate").collect();
        assert_eq!(
            shadowing.len(),
            1,
            "the shadowing user alias 'Rate' must be offered exactly once, got: {:?}",
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>()
        );
        assert_eq!(shadowing[0].kind, Some(CompletionItemKind::CLASS));
        assert_eq!(
            shadowing[0].detail,
            Some("type Rate = Length".to_string()),
            "the shadowing alias must render the USER's body, not the prelude's"
        );
    }

    /// A document that declares the same alias twice parses as two `TypeAlias`
    /// declarations but compiles to a single entry (the compiler emits a
    /// duplicate-alias diagnostic and keeps one). Since the loop is driven from
    /// the parse, a plain membership test would push the name twice. Half-typed
    /// duplicate declarations are a normal transient state while editing, so the
    /// list must stay free of cosmetic duplicates in an already-erroring buffer.
    #[test]
    fn completion_offers_a_duplicated_alias_only_once() {
        let source = "type Speed = Length / Time
type Speed = Length
                      structure Foo {
    param x: 
}";
        // Line 3, col 13 is after "    param x: " — in type position.
        let items = compute_completions(source, &test_uri(), Position::new(3, 13));

        let speeds = items.iter().filter(|i| i.label == "Speed").count();
        assert_eq!(
            speeds,
            1,
            "a doubly-declared alias must be offered once, got {speeds} items: {:?}",
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn completion_type_position_returns_types_and_structs() {
        // Cursor is in a type annotation position (after `x: `)
        let source = "structure Foo {\n    param x: \n}";
        // Line 1, col 13 is after "    param x: " — in type position
        let items = compute_completions(source, &test_uri(), Position::new(1, 13));

        let type_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::CLASS))
            .map(|t| t.label.as_str())
            .collect();

        let struct_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::STRUCT))
            .map(|s| s.label.as_str())
            .collect();

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();

        // In type position, type names should be present
        assert!(
            type_labels.contains(&"Scalar"),
            "type position should include 'Scalar'"
        );
        assert!(
            type_labels.contains(&"Bool"),
            "type position should include 'Bool'"
        );
        assert!(
            type_labels.contains(&"Int"),
            "type position should include 'Int'"
        );
        assert!(
            type_labels.contains(&"Real"),
            "type position should include 'Real'"
        );
        assert!(
            type_labels.contains(&"String"),
            "type position should include 'String'"
        );

        // Structure names should be available as types
        assert!(
            struct_labels.contains(&"Foo"),
            "type position should include struct 'Foo'"
        );

        // Keywords should NOT appear in type position
        assert!(
            !keyword_labels.contains(&"param"),
            "type position should NOT include 'param'"
        );
        assert!(
            !keyword_labels.contains(&"let"),
            "type position should NOT include 'let'"
        );
        assert!(
            !keyword_labels.contains(&"structure"),
            "type position should NOT include 'structure'"
        );

        // Builtin functions should NOT appear in type position
        assert!(
            !func_labels.contains(&"sin"),
            "type position should NOT include 'sin'"
        );
        assert!(
            !func_labels.contains(&"box"),
            "type position should NOT include 'box'"
        );
    }

    #[test]
    fn completion_constraint_expr_excludes_declaration_keywords() {
        let source = reify_test_support::bracket_source();
        // Line 9: "    constraint thickness > 2mm" — col 27 is inside the expression
        let items = compute_completions(source, &test_uri(), Position::new(9, 27));

        let var_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::VARIABLE))
            .map(|v| v.label.as_str())
            .collect();

        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();

        let keyword_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::KEYWORD))
            .map(|k| k.label.as_str())
            .collect();

        // In a constraint expression, member variables should be available
        assert!(
            var_labels.contains(&"width"),
            "constraint expr should include 'width'"
        );
        assert!(
            var_labels.contains(&"height"),
            "constraint expr should include 'height'"
        );

        // Builtin functions should be available in expressions
        assert!(
            func_labels.contains(&"sin"),
            "constraint expr should include 'sin'"
        );
        assert!(
            func_labels.contains(&"abs"),
            "constraint expr should include 'abs'"
        );

        // Declaration keywords should NOT appear inside a constraint expression
        assert!(
            !keyword_labels.contains(&"param"),
            "constraint expr should NOT include 'param'"
        );
        assert!(
            !keyword_labels.contains(&"let"),
            "constraint expr should NOT include 'let'"
        );
        assert!(
            !keyword_labels.contains(&"constraint"),
            "constraint expr should NOT include 'constraint'"
        );
        assert!(
            !keyword_labels.contains(&"structure"),
            "constraint expr should NOT include 'structure'"
        );
    }

    // --- determine_context unit tests ---

    #[test]
    fn determine_context_top_level_outside_structure() {
        // Cursor on line 3 (after the closing brace) is outside any structure.
        let source = "structure Foo {\n    param x: Length = 1mm\n}\n";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(3, 0), &ctx);
        assert!(
            matches!(result, CursorContext::TopLevel),
            "expected TopLevel, got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_structure_body_blank_line() {
        // Cursor inside bracket source on the empty line 6 (col 0 since line is empty).
        let source = reify_test_support::bracket_source();
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(6, 0), &ctx);
        assert!(
            matches!(result, CursorContext::StructureBody { .. }),
            "expected StructureBody, got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_expression_after_equals() {
        // "let x = " — cursor after '=' on a let line
        let source = "structure Foo {\n    let x = \n}";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(1, 12), &ctx);
        assert!(
            matches!(result, CursorContext::Expression { .. }),
            "expected Expression after '=', got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_expression_in_constraint() {
        // "constraint thickness > 2mm" — cursor inside the expression
        let source = reify_test_support::bracket_source();
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(9, 27), &ctx);
        assert!(
            matches!(result, CursorContext::Expression { .. }),
            "expected Expression in constraint, got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_expression_param_default() {
        // "param x: Length = " — cursor after '=' in a param default
        let source = "structure Foo {\n    param x: Length = \n}";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(1, 23), &ctx);
        assert!(
            matches!(result, CursorContext::Expression { .. }),
            "expected Expression after param default '=', got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_dot_access_after_dot() {
        // "let x = part." — cursor immediately after the dot
        let source =
            "structure Foo {\n    param a: Length = 1mm\n    sub part: Bar\n    let x = part.\n}";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(3, 18), &ctx);
        assert!(
            matches!(result, CursorContext::DotAccess),
            "expected DotAccess after '.', got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_dot_access_with_trailing_space() {
        // "let x = part. " — cursor after dot + space
        let source =
            "structure Foo {\n    param a: Length = 1mm\n    sub part: Bar\n    let x = part. \n}";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(3, 19), &ctx);
        assert!(
            matches!(result, CursorContext::DotAccess),
            "expected DotAccess after '. ', got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_type_position_after_colon_in_param() {
        // "param x: " — cursor after ': ' in a param declaration
        let source = "structure Foo {\n    param x: \n}";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(1, 13), &ctx);
        assert!(
            matches!(result, CursorContext::TypePosition),
            "expected TypePosition after ':' in param, got {:?}",
            result
        );
    }

    #[test]
    fn determine_context_type_position_after_colon_in_let() {
        // "let x: " — cursor after ': ' in a let with type annotation
        let source = "structure Foo {\n    let x: Int = 5\n}";
        let ctx = AnalysisContext::new(source, &test_uri());
        // Position right after "let x: " — col 11 = after "    let x: "
        let result = determine_context(source, Position::new(1, 11), &ctx);
        assert!(
            matches!(result, CursorContext::TypePosition),
            "expected TypePosition after ':' in let, got {:?}",
            result
        );
    }

    fn context_at_end_of_line(line: &str) -> CursorContext {
        let source = format!("structure Foo {{\n{line}\n}}");
        let ctx = AnalysisContext::new(&source, &test_uri());
        determine_context(&source, Position::new(1, line.len() as u32), &ctx)
    }

    #[test]
    fn determine_context_named_argument_colon_is_expression() {
        for line in [
            "    sub s = Foo(a: ",
            "    let x = f(a: ",
            "    constraint c(x: ",
            "    let x: Int = f(a: ",
        ] {
            let result = context_at_end_of_line(line);
            assert!(
                matches!(result, CursorContext::Expression { .. }),
                "expected Expression for {line:?}, got {result:?}"
            );
        }
    }

    #[test]
    fn determine_context_declaration_colon_stays_type_position() {
        for line in ["    param x: ", "    let x: ", "    sub s: "] {
            let result = context_at_end_of_line(line);
            assert!(
                matches!(result, CursorContext::TypePosition),
                "expected TypePosition for {line:?}, got {result:?}"
            );
        }
    }

    #[test]
    fn determine_context_empty_source_is_top_level() {
        let source = "";
        let ctx = AnalysisContext::new(source, &test_uri());
        let result = determine_context(source, Position::new(0, 0), &ctx);
        assert!(
            matches!(result, CursorContext::TopLevel),
            "expected TopLevel for empty source, got {:?}",
            result
        );
    }

    /// Spot-check that one representative (source, position) pair per `CursorContext`
    /// variant resolves to the expected context. Intentionally covers every variant of
    /// the enum — including `DotAccess`, `TypePosition`, and `TopLevel` which also have
    /// dedicated per-variant `determine_context_*` tests — so that this table acts as a
    /// single compact regression guard for all branches simultaneously. The overlap with
    /// per-variant tests is deliberate: it ensures no future refactor silently breaks one
    /// branch without this table catching it.
    #[test]
    fn determine_context_at_sampled_positions() {
        let check =
            |source: &str, pos: Position, label: &str, matcher: fn(&CursorContext) -> bool| {
                let ctx = AnalysisContext::new(source, &test_uri());
                let result = determine_context(source, pos, &ctx);
                assert!(
                    matcher(&result),
                    "expected {} @ {:?}, got {:?}",
                    label,
                    pos,
                    result
                );
            };
        // (a) bracket_source() @ Position(1,0) → StructureBody
        check(
            reify_test_support::bracket_source(),
            Position::new(1, 0),
            "bracket_source/StructureBody",
            |r| matches!(r, CursorContext::StructureBody { .. }),
        );
        // (b) bracket_source() @ Position(7,17) → Expression
        check(
            reify_test_support::bracket_source(),
            Position::new(7, 17),
            "bracket_source/Expression",
            |r| matches!(r, CursorContext::Expression { .. }),
        );
        // (c) occurrence def Joint source @ Position(1,0) → StructureBody
        check(
            "occurrence def Joint {\n    param diameter: Length = 10mm\n}",
            Position::new(1, 0),
            "Joint occurrence/StructureBody",
            |r| matches!(r, CursorContext::StructureBody { .. }),
        );
        // (d) guarded-group source @ Position(1,0) → StructureBody
        check(
            GUARDED_GROUP_SOURCE,
            Position::new(1, 0),
            "guarded-group/StructureBody",
            |r| matches!(r, CursorContext::StructureBody { .. }),
        );
        // (e) dot-access source @ Position(3,18) → DotAccess
        check(
            "structure Foo {\n    param a: Length = 1mm\n    sub part: Bar\n    let x = part.\n}",
            Position::new(3, 18),
            "dot-access/DotAccess",
            |r| matches!(r, CursorContext::DotAccess),
        );
        // (f) type-position source @ Position(1,13) → TypePosition
        check(
            "structure Foo {\n    param x: \n}",
            Position::new(1, 13),
            "type-position/TypePosition",
            |r| matches!(r, CursorContext::TypePosition),
        );
        // (g) top-level source @ Position(3,0) → TopLevel
        check(
            "structure Foo {\n    param x: Length = 1mm\n}\n",
            Position::new(3, 0),
            "top-level/TopLevel",
            |r| matches!(r, CursorContext::TopLevel),
        );
    }

    // --- guarded-group completion tests ---

    #[test]
    fn completions_include_guarded_group_members() {
        let source = GUARDED_GROUP_SOURCE;
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let variables: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::VARIABLE))
            .collect();
        let var_labels: Vec<&str> = variables.iter().map(|v| v.label.as_str()).collect();
        assert!(
            var_labels.contains(&"cond"),
            "should include top-level param 'cond', got: {var_labels:?}"
        );
        assert!(
            var_labels.contains(&"guarded_x"),
            "should include guarded-group param 'guarded_x', got: {var_labels:?}"
        );
    }

    // --- linalg builtin completions (step-11) ---

    #[test]
    fn completions_include_linalg_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"dot"), "should include 'dot'");
        assert!(func_labels.contains(&"cross"), "should include 'cross'");
        assert!(
            func_labels.contains(&"normalize"),
            "should include 'normalize'"
        );
        assert!(func_labels.contains(&"dir"), "should include 'dir'");
        assert!(
            func_labels.contains(&"magnitude"),
            "should include 'magnitude'"
        );
    }

    // --- stdlib completions: trig functions (step-1) ---
    #[test]
    fn completions_include_all_trig_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"asin"), "should include 'asin'");
        assert!(func_labels.contains(&"acos"), "should include 'acos'");
        assert!(func_labels.contains(&"atan"), "should include 'atan'");
        assert!(func_labels.contains(&"atan2"), "should include 'atan2'");
        assert!(func_labels.contains(&"sinh"), "should include 'sinh'");
        assert!(func_labels.contains(&"cosh"), "should include 'cosh'");
        assert!(func_labels.contains(&"tanh"), "should include 'tanh'");
    }

    // --- stdlib completions: numeric functions (step-2) ---
    #[test]
    fn completions_include_all_numeric_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"floor"), "should include 'floor'");
        assert!(func_labels.contains(&"ceil"), "should include 'ceil'");
        assert!(func_labels.contains(&"round"), "should include 'round'");
        assert!(func_labels.contains(&"sign"), "should include 'sign'");
        assert!(func_labels.contains(&"log"), "should include 'log'");
        assert!(func_labels.contains(&"log10"), "should include 'log10'");
        assert!(func_labels.contains(&"exp"), "should include 'exp'");
        assert!(func_labels.contains(&"pow"), "should include 'pow'");
        assert!(func_labels.contains(&"mod"), "should include 'mod'");
        assert!(func_labels.contains(&"clamp"), "should include 'clamp'");
        assert!(func_labels.contains(&"lerp"), "should include 'lerp'");
        assert!(func_labels.contains(&"remap"), "should include 'remap'");
    }

    // --- stdlib completions: geometry constructors (step-3) ---
    #[test]
    fn completions_include_geometry_constructors() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"point2"), "should include 'point2'");
        assert!(func_labels.contains(&"point3"), "should include 'point3'");
        assert!(func_labels.contains(&"vec2"), "should include 'vec2'");
        assert!(func_labels.contains(&"vec3"), "should include 'vec3'");
        assert!(func_labels.contains(&"frame3"), "should include 'frame3'");
        assert!(
            func_labels.contains(&"frame3_identity"),
            "should include 'frame3_identity'"
        );
        assert!(
            func_labels.contains(&"transform3"),
            "should include 'transform3'"
        );
        assert!(
            func_labels.contains(&"transform3_identity"),
            "should include 'transform3_identity'"
        );
        assert!(func_labels.contains(&"bbox"), "should include 'bbox'");
        assert!(
            func_labels.contains(&"bbox_size"),
            "should include 'bbox_size'"
        );
        assert!(
            func_labels.contains(&"bbox_center"),
            "should include 'bbox_center'"
        );
    }

    // --- bbox declared signatures are Length-valued (task 6081) ---
    //
    // A bounding box is spatial by construction, so the two accessors return
    // `Vector3<Length>` / `Point3<Length>`, not an unqualified `Vector` /
    // `Point`. These are the only other USER-VISIBLE declared signatures for
    // these builtins, so leaving them un-narrowed would reintroduce the exact
    // static/runtime disagreement the ruling removes, just in another surface.
    //
    // `bbox`'s entry also carried a pre-existing ARITY bug: `bbox(solid)` is
    // `bounding_box`'s signature, not the 2-point constructor's.
    //
    // Asserted by CONTENT, not by full-string equality against the table rows.
    // What this pins is the semantic claim — the declared quantities are
    // Length-narrowed, and `bbox` is the 2-point constructor. Parameter names,
    // spacing and arrow rendering are cosmetic, and pinning them would mean a
    // purely presentational reword reds these tests while saying nothing about
    // behaviour.

    /// Find a builtin's completion item by name, as `compute_completions`
    /// would serve it to an editor. The shared lookup behind
    /// `served_signature` below, and used directly wherever a test needs
    /// another field of the served `CompletionItem` (e.g. `documentation`),
    /// so no test needs to close over `items` in a bespoke find of its own.
    fn find_builtin_item<'a>(items: &'a [CompletionItem], name: &str) -> &'a CompletionItem {
        items
            .iter()
            .find(|i| i.kind == Some(CompletionItemKind::FUNCTION) && i.label == name)
            .unwrap_or_else(|| panic!("{name}: missing FUNCTION completion"))
    }

    /// A builtin's SERVED completion signature (the rendered `detail`
    /// field) — what an editor actually shows for it. `builtin_signature`
    /// below reads the source `BUILTIN_FUNCTIONS` table directly instead:
    /// prefer `served_signature` when the claim under test is about served
    /// output, and reach for `builtin_signature` only when the claim is
    /// about the table itself, as `bbox_declared_signatures_are_length_narrowed`
    /// deliberately is.
    fn served_signature(items: &[CompletionItem], name: &str) -> String {
        find_builtin_item(items, name)
            .detail
            .clone()
            .unwrap_or_else(|| panic!("{name}: completion has no detail (signature)"))
    }

    /// The parts of `text` separated by commas outside any `<..>` or `(..)`
    /// nesting, trimmed. The `>` of a `->` arrow closes no nesting.
    fn split_top_level_commas(text: &str) -> Vec<&str> {
        let mut parts = Vec::new();
        let mut depth = 0usize;
        let mut start = 0usize;
        let mut previous = None;
        for (index, ch) in text.char_indices() {
            match ch {
                '<' | '(' => depth += 1,
                '>' if previous != Some('-') => depth = depth.saturating_sub(1),
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    parts.push(text[start..index].trim());
                    start = index + 1;
                }
                _ => {}
            }
            previous = Some(ch);
        }
        parts.push(text[start..].trim());
        parts
    }

    /// The parameters a served signature lists, in order: the top-level
    /// entries of its first `(..)`, each `name: Type`, trimmed. An empty `()`
    /// lists no parameters. Every served-signature test reads parameters
    /// through here.
    fn served_params(signature: &str) -> Vec<&str> {
        let (_, rest) = signature
            .split_once('(')
            .unwrap_or_else(|| panic!("signature has no parameter list: {signature}"));
        let mut depth = 0usize;
        let close = rest
            .char_indices()
            .find_map(|(index, ch)| match ch {
                '(' => {
                    depth += 1;
                    None
                }
                ')' if depth == 0 => Some(index),
                ')' => {
                    depth -= 1;
                    None
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("signature has no parameter list: {signature}"));
        split_top_level_commas(&rest[..close])
            .into_iter()
            .filter(|param| !param.is_empty())
            .collect()
    }

    /// The parameter names a served signature lists, in order: the text before
    /// each parameter's `:`.
    fn served_param_names(signature: &str) -> Vec<&str> {
        served_params(signature)
            .into_iter()
            .map(|param| param.split(':').next().unwrap_or(param).trim())
            .collect()
    }

    /// Unit tests of the shared parser on the generic-typed rows that motivated
    /// it, independent of what the completion table currently serves.
    #[test]
    fn served_params_split_only_top_level_commas() {
        assert_eq!(
            served_param_names("sample(field: Field<D, C>, at: D) -> C"),
            ["field", "at"]
        );
        assert_eq!(
            served_params("map(f: fn(Real, Real) -> Real, xs: List<Real>) -> List<Real>"),
            ["f: fn(Real, Real) -> Real", "xs: List<Real>"]
        );
        assert!(served_params("now() -> Real").is_empty());
    }

    /// `dir` has two arities; the served signature must advertise both.
    #[test]
    fn dir_completion_advertises_both_arities() {
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );
        let sig = served_signature(&items, "dir");
        for part in ["dir(x", "dir(v", "-> Direction"] {
            assert!(
                sig.contains(part),
                "dir's served signature must carry {part:?}; got: {sig}"
            );
        }
    }

    /// The six axis-aligned datum constructors must be served with the
    /// codomain and arity a real call has.
    ///
    /// Return type: the text after the served signature's final `->` must
    /// equal the compiler's `cell_type` for `let d = <name>(<sample>)`, and
    /// the type of the value that call evaluates to.
    ///
    /// Arity: the compiler's datum typing is arity-blind (`units.rs`
    /// `datum_constructor_result_type`), so the source of truth is eval:
    /// reify-stdlib geometry's `make_plane` / `make_axis` return `undef` for
    /// any argument count but one. The served list must therefore name
    /// exactly one parameter, and the one-argument call must evaluate to a
    /// datum rather than `undef`.
    #[test]
    fn axis_aligned_datum_completion_rows_agree_with_the_compiler() {
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );
        let rows = [
            ("plane_xy", "5mm"),
            ("plane_xz", "5mm"),
            ("plane_yz", "5mm"),
            ("axis_x", "point3(0mm, 0mm, 0mm)"),
            ("axis_y", "point3(0mm, 0mm, 0mm)"),
            ("axis_z", "point3(0mm, 0mm, 0mm)"),
        ];

        for (name, sample) in rows {
            let signature = served_signature(&items, name);
            let served_return = served_return(&signature);
            let served_params = served_param_names(&signature);

            let source = format!("structure def S {{\n    let d = {name}({sample})\n}}\n");
            let compiled = reify_test_support::compile_source_with_stdlib(&source);
            let compiler_type = reify_test_support::get_value_cell(&compiled, "d")
                .cell_type
                .to_string();
            assert!(
                matches!(compiler_type.as_str(), "Plane" | "Axis"),
                "{name}({sample}) should compile to a Plane or Axis datum; got {compiler_type}"
            );
            assert_eq!(
                served_return, compiler_type,
                "{name}: the served signature `{signature}` must return the type \
                 the compiler gives `{name}({sample})`"
            );

            let ctx = AnalysisContext::new(&source, &test_uri());
            let evaluated_type = ctx
                .get_value("S", "d")
                .and_then(|value| value.try_infer_type())
                .map(|ty| ty.to_string());
            assert_eq!(
                evaluated_type.as_deref(),
                Some(compiler_type.as_str()),
                "{name}({sample}) must evaluate to a {compiler_type}, not undef"
            );
            assert_eq!(
                served_params.len(),
                1,
                "{name}: the served signature `{signature}` must name exactly the \
                 one parameter `{name}({sample})` evaluates with"
            );
        }
    }

    /// The return type a served signature advertises: the text after its last
    /// `->`, trimmed.
    fn served_return(signature: &str) -> &str {
        signature
            .rsplit_once("->")
            .map(|(_, ret)| ret.trim())
            .unwrap_or_else(|| panic!("signature has no return type: {signature}"))
    }

    /// The head of a type: its text before the first `<`, without the
    /// dimension digit some spellings carry. `List<Int>` -> `List`, and
    /// `Orientation<3>`, `Orientation3` and `Orientation` are one head.
    fn type_head(ty: &str) -> &str {
        ty.split('<')
            .next()
            .unwrap_or(ty)
            .trim()
            .trim_end_matches(|ch: char| ch.is_ascii_digit())
    }

    /// The source of a structure `S` whose cell `r` is `call`, after `setup`.
    fn call_source(setup: &str, call: &str) -> String {
        format!("structure def S {{\n    {setup}\n    let r = {call}\n}}\n")
    }

    /// The compiler's type for the cell `r` of `source`; panics unless `source`
    /// compiles without errors.
    fn compiled_result_type(source: &str, call: &str) -> String {
        let compiled = reify_test_support::compile_source_with_stdlib(source);
        let errors = reify_test_support::errors_only(&compiled);
        assert!(
            errors.is_empty(),
            "{call} must compile cleanly; got: {errors:?}"
        );
        reify_test_support::get_value_cell(&compiled, "r")
            .cell_type
            .to_string()
    }

    /// The kind (`Value::kind_name`) of the value the cell `r` of `source`
    /// evaluates to; panics when there is no value or it is undef. The kind is
    /// read rather than `try_infer_type`: an undef value infers as `Bool`, and a
    /// frame, transform or matrix infers as nothing.
    fn evaluated_result_kind(source: &str, call: &str) -> &'static str {
        let ctx = AnalysisContext::new(source, &test_uri());
        let value = ctx
            .get_value("S", "r")
            .unwrap_or_else(|| panic!("{call} must evaluate to a value"));
        assert!(
            !value.is_undef(),
            "{call} must evaluate to a defined value, not undef"
        );
        value.kind_name()
    }

    /// For each row, the served return type's head must equal the head of the
    /// compiler's cell type for a real call AND the kind of the value that call
    /// evaluates to. A head is the text before the first `<`, without a
    /// trailing dimension digit (the compiler's `Frame3` is the served `Frame`).
    ///
    /// Rows are the served return types spelled as the compiler and the
    /// evaluator spell them. A `Real` row is one whose result is literally
    /// dimensionless, not the `Scalar<Q>` of a dimension-generic row. Rows
    /// whose short vocabulary differs from theirs are left out: `Point`,
    /// `Vector` and `Angle`, `Matrix` (the compiler and evaluator say `Tensor`),
    /// and `Solid` / `Surface` (the compiler says `Geometry`). So are the
    /// geometry predicates (`is_closed`, ..), which evaluate to undef without
    /// a geometry kernel.
    #[test]
    fn completion_return_heads_agree_with_the_compiler_and_evaluator() {
        const COMPLEX: &str = "let z = complex(1.0, 2.0)";
        const LENGTH: &str = "let x = 1mm";
        const FRAMES: &str = "let a = frame3_identity()\n    let b = frame3_identity()";
        const BOUNDS: &str = "let bb = bbox(point3(0mm, 0mm, 0mm), point3(1mm, 2mm, 3mm))";
        const MATRIX: &str = "let m = matrix([[2.0, 0.0], [0.0, 3.0]])";
        let rows = [
            ("eigenvalues", MATRIX, "eigenvalues(m)"),
            ("mod", "", "mod(7, 3)"),
            ("determined", LENGTH, "determined(x)"),
            ("undetermined", LENGTH, "undetermined(x)"),
            ("constrained", LENGTH, "constrained(x)"),
            ("partially_determined", LENGTH, "partially_determined(x)"),
            ("complex", "", "complex(1.0, 2.0)"),
            ("conjugate", COMPLEX, "conjugate(z)"),
            ("complex_add", COMPLEX, "complex_add(z, z)"),
            ("complex_mul", COMPLEX, "complex_mul(z, z)"),
            ("complex_div", COMPLEX, "complex_div(z, z)"),
            (
                "frame3",
                "",
                "frame3(point3(0mm, 0mm, 0mm), orient_identity())",
            ),
            ("frame3_identity", "", "frame3_identity()"),
            (
                "transform3",
                "",
                "transform3(orient_identity(), vec3(0mm, 0mm, 0mm))",
            ),
            ("transform3_identity", "", "transform3_identity()"),
            ("frame_to_frame", FRAMES, "frame_to_frame(a, b)"),
            ("orient_identity", "", "orient_identity()"),
            (
                "orient_quaternion",
                "",
                "orient_quaternion(1.0, 0.0, 0.0, 0.0)",
            ),
            (
                "orient_euler",
                "",
                "orient_euler(EulerConvention.XYZ, 0.1, 0.2, 0.3)",
            ),
            (
                "orient_to_euler",
                "",
                "orient_to_euler(orient_identity(), EulerConvention.XYZ)",
            ),
            (
                "orient_basis",
                "",
                "orient_basis(dir(1.0, 0.0, 0.0), dir(0.0, 1.0, 0.0), dir(0.0, 0.0, 1.0))",
            ),
            (
                "orient_axis_angle",
                "",
                "orient_axis_angle(dir(0.0, 0.0, 1.0), 90deg)",
            ),
            (
                "orient_look_at",
                "",
                "orient_look_at(dir(1.0, 0.0, 0.0), dir(0.0, 0.0, 1.0))",
            ),
            ("dir", "", "dir(1.0, 0.0, 0.0)"),
            (
                "bbox",
                "",
                "bbox(point3(0mm, 0mm, 0mm), point3(1mm, 2mm, 3mm))",
            ),
            ("bbox_size", BOUNDS, "bbox_size(bb)"),
            ("bbox_center", BOUNDS, "bbox_center(bb)"),
            ("determinant", MATRIX, "determinant(m)"),
            ("trace", MATRIX, "trace(m)"),
            ("complex_magnitude", COMPLEX, "complex_magnitude(z)"),
            ("sin", "", "sin(30deg)"),
            ("cos", "", "cos(30deg)"),
            ("tan", "", "tan(30deg)"),
            ("sinh", "", "sinh(0.5)"),
            ("cosh", "", "cosh(0.5)"),
            ("tanh", "", "tanh(0.5)"),
            ("exp", "", "exp(1.0)"),
            ("log", "", "log(2.0)"),
            ("log10", "", "log10(100.0)"),
        ];
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );

        for (name, setup, call) in rows {
            let signature = served_signature(&items, name);
            let served_head = type_head(served_return(&signature));
            let source = call_source(setup, call);

            let compiler_type = compiled_result_type(&source, call);
            let evaluated_kind = evaluated_result_kind(&source, call);

            assert_eq!(
                served_head,
                type_head(&compiler_type),
                "{name}: the served signature `{signature}` must return the head of the \
                 compiler type `{compiler_type}` for `{call}`"
            );
            assert_eq!(
                served_head, evaluated_kind,
                "{name}: the served signature `{signature}` must return the kind of the \
                 value `{call}` evaluates to, `{evaluated_kind}`"
            );
        }
    }

    /// For each row, the served return type's head must equal the kind of the
    /// value a real call evaluates to, and the call must compile cleanly.
    ///
    /// These are the rows the compiler cannot witness: it types `floor(2.5)`
    /// as `Real`, not the `Int` it evaluates to.
    #[test]
    fn completion_return_heads_agree_with_the_evaluator() {
        let rows = [
            ("floor", "", "floor(2.5)"),
            ("ceil", "", "ceil(2.5)"),
            ("round", "", "round(2.5)"),
        ];
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );

        for (name, setup, call) in rows {
            let signature = served_signature(&items, name);
            let source = call_source(setup, call);

            compiled_result_type(&source, call);
            let evaluated_kind = evaluated_result_kind(&source, call);

            assert_eq!(
                type_head(served_return(&signature)),
                evaluated_kind,
                "{name}: the served signature `{signature}` must return the kind of the \
                 value `{call}` evaluates to, `{evaluated_kind}`"
            );
        }
    }

    /// The top-level generic arguments of a type spelled `Name<A, B, ..>`.
    fn top_level_generic_args(ty: &str) -> Vec<&str> {
        let inner = ty
            .split_once('<')
            .and_then(|(_, rest)| rest.rsplit_once('>'))
            .map(|(inner, _)| inner)
            .unwrap_or_else(|| panic!("type has no generic arguments: {ty}"));
        split_top_level_commas(inner)
    }

    /// The type a served signature gives its first parameter: the text after
    /// the first `:` of the first parameter.
    fn served_first_param_type(signature: &str) -> &str {
        served_params(signature)
            .first()
            .and_then(|param| param.split_once(':'))
            .map(|(_, ty)| ty.trim())
            .unwrap_or_else(|| panic!("signature has no typed first parameter: {signature}"))
    }

    /// The codomain of a `reify_core::Type::Field`; panics on any other type.
    fn field_codomain(ty: &reify_core::Type) -> &reify_core::Type {
        match ty {
            reify_core::Type::Field { codomain, .. } => codomain,
            other => panic!("expected a Field type; got {other}"),
        }
    }

    /// The (kind, quantity dimension) the compiler gives a field codomain:
    /// `Scalar` and its dimension, or `Vector` and its component quantity's
    /// dimension.
    fn compiler_codomain_claim(
        codomain: &reify_core::Type,
    ) -> (&'static str, reify_core::DimensionVector) {
        use reify_core::Type;
        let quantity_dimension = |quantity: &Type| match quantity {
            Type::Scalar { dimension } => *dimension,
            other => panic!("a codomain quantity must be a Scalar; got {other}"),
        };
        match codomain {
            Type::Scalar { dimension } => ("Scalar", *dimension),
            Type::Vector { quantity, .. } => ("Vector", quantity_dimension(quantity)),
            other => panic!("a differential codomain must be a Scalar or Vector; got {other}"),
        }
    }

    /// What a served differential-operator return type claims about its
    /// result codomain: the codomain's kind (`Scalar` or `Vector`, ignoring any
    /// dimension suffix such as the `3` of `Vector3`) and the power of
    /// `Length` the operand's codomain quantity is divided by.
    fn served_codomain_claim(served_return: &str) -> (&str, i8) {
        let codomain = top_level_generic_args(served_return)
            .get(1)
            .copied()
            .unwrap_or_else(|| panic!("a Field type needs a codomain: {served_return}"));
        let kind = codomain
            .split(|ch: char| !ch.is_alphanumeric())
            .next()
            .unwrap_or_default()
            .trim_end_matches(|ch: char| ch.is_ascii_digit());
        let length_power = if codomain.contains("/Length^2") {
            2
        } else if codomain.contains("/Length") {
            1
        } else {
            0
        };
        (kind, length_power)
    }

    /// The differential operators must be served with the codomain the
    /// compiler gives them, over Length-dimensioned fixtures.
    ///
    /// For each operator, the served return type's codomain must claim the
    /// same kind (Scalar or Vector) as the compiler's codomain for a call,
    /// and the Length power it divides the operand's quantity by must be the
    /// power the compiler divides it by. A Length codomain makes the power
    /// observable: were the compiler to fall back to the operand's type, the
    /// result dimension would no longer be the operand's divided by a Length
    /// power. Parameter and codomain spellings are not compared.
    #[test]
    fn differential_operator_completion_rows_claim_the_compiler_codomain() {
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );
        let rows = [
            ("gradient", "Field<Point3<Length>, Length>"),
            ("divergence", "Field<Point3<Length>, Vector3<Length>>"),
            ("curl", "Field<Point3<Length>, Vector3<Length>>"),
            ("laplacian", "Field<Point3<Length>, Length>"),
        ];

        for (name, field_type) in rows {
            let signature = served_signature(&items, name);
            let (served_kind, length_power) = served_codomain_claim(served_return(&signature));

            let source = format!(
                "structure def S {{\n    param f : {field_type}\n    let r = {name}(f)\n}}\n"
            );
            let compiled = reify_test_support::compile_source_with_stdlib(&source);
            let errors = reify_test_support::errors_only(&compiled);
            assert!(
                errors.is_empty(),
                "{name}(f) over `{field_type}` must compile cleanly; got: {errors:?}"
            );
            let operand = reify_test_support::get_value_cell(&compiled, "f");
            let result = reify_test_support::get_value_cell(&compiled, "r");
            let (operand_kind, operand_dimension) =
                compiler_codomain_claim(field_codomain(&operand.cell_type));
            let (result_kind, result_dimension) =
                compiler_codomain_claim(field_codomain(&result.cell_type));

            assert_eq!(
                served_kind, result_kind,
                "{name}: the served signature `{signature}` must return a {result_kind} \
                 codomain, as the compiler types `{name}(f)` (`{}`)",
                result.cell_type
            );
            assert_eq!(
                result_dimension,
                operand_dimension.div(&reify_core::DimensionVector::LENGTH.pow(length_power)),
                "{name}: the served signature `{signature}` divides the operand's \
                 {operand_kind} quantity by Length^{length_power}, but the compiler types \
                 `{name}(f)` as `{}`",
                result.cell_type
            );
        }
    }

    /// `sample` returns the codomain of its field argument.
    ///
    /// The compiler's type for `sample(f, ..)` must equal the codomain of
    /// `f`'s field type, and the served return must be the codomain slot of
    /// the served first parameter's `Field<D, C>`. The first is a premise
    /// about the compiler that reads no served row; the second is the served
    /// row agreeing with itself.
    #[test]
    fn sample_completion_row_returns_its_field_codomain() {
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );
        let signature = served_signature(&items, "sample");
        let source = "structure def S {\n    param f : Field<Point3<Length>, Length>\n    \
                      let r = sample(f, point3(0mm, 0mm, 0mm))\n}\n";
        let compiled = reify_test_support::compile_source_with_stdlib(source);
        let errors = reify_test_support::errors_only(&compiled);
        assert!(
            errors.is_empty(),
            "sample(f, ..) must compile cleanly; got: {errors:?}"
        );
        let operand = reify_test_support::get_value_cell(&compiled, "f");
        let result = reify_test_support::get_value_cell(&compiled, "r");
        assert_eq!(
            &result.cell_type,
            field_codomain(&operand.cell_type),
            "sample(f, ..) must type as the codomain of f"
        );
        let served_field_type = served_first_param_type(&signature);
        assert_eq!(
            top_level_generic_args(served_field_type).get(1).copied(),
            Some(served_return(&signature)),
            "sample: the served signature `{signature}` must return the codomain \
             of its first parameter's field type"
        );
    }

    /// The arities `gradient`, `laplacian` and `sample` are served with must
    /// be the arities the evaluator accepts.
    ///
    /// Over a 1-D `fn_field`, a call with as many arguments as the served
    /// signature names must compile and evaluate to a field (`gradient`,
    /// `laplacian`) or a defined value (`sample`), and the same call with one
    /// further argument must evaluate to undef or to no value at all.
    ///
    /// `divergence` and `curl` are not covered: both reject a 1-D domain at
    /// any arity, and a unit-test fixture cannot construct a Point3-domain
    /// field value for the evaluator to differentiate (a lambda parameter
    /// typed `Point3<Length>` and a `field def` domain of `Point3` are both
    /// unresolved types, and an FEA-sampled field needs a solve), so no
    /// fixture call can tell their arities apart.
    #[test]
    fn field_operator_completion_rows_name_the_arity_the_evaluator_accepts() {
        let items = compute_completions(
            reify_test_support::bracket_source(),
            &test_uri(),
            Position::new(1, 0),
        );

        for name in ["gradient", "laplacian", "sample"] {
            let signature = served_signature(&items, name);
            let served_arguments: Vec<&str> = std::iter::once("f")
                .chain(std::iter::repeat_n(
                    "3.0",
                    served_param_names(&signature).len() - 1,
                ))
                .collect();
            let call = format!("{name}({})", served_arguments.join(", "));
            let call_with_extra_argument = format!("{name}({}, 1.0)", served_arguments.join(", "));
            let source_of = |call: &str| {
                format!(
                    "structure def S {{\n    let f = fn_field(|p| 2.0 * p)\n    let r = {call}\n}}\n"
                )
            };

            let source = source_of(&call);
            let compiled = reify_test_support::compile_source_with_stdlib(&source);
            let errors = reify_test_support::errors_only(&compiled);
            assert!(
                errors.is_empty(),
                "{call} must compile cleanly; got: {errors:?}"
            );
            let ctx = AnalysisContext::new(&source, &test_uri());
            let value = ctx.get_value("S", "r");
            if name == "sample" {
                assert!(
                    value.is_some_and(|value| !value.is_undef()),
                    "{name}: the served signature `{signature}` names {} argument(s), \
                     but `{call}` evaluated to {value:?}",
                    served_arguments.len()
                );
            } else {
                assert!(
                    matches!(value, Some(reify_ir::Value::Field { .. })),
                    "{name}: the served signature `{signature}` names {} argument(s), \
                     but `{call}` evaluated to {value:?}",
                    served_arguments.len()
                );
            }

            let source = source_of(&call_with_extra_argument);
            let ctx = AnalysisContext::new(&source, &test_uri());
            assert!(
                ctx.get_value("S", "r")
                    .is_none_or(reify_ir::Value::is_undef),
                "{name}: `{call_with_extra_argument}` has one argument more than the \
                 served signature `{signature}` and must not evaluate to a value"
            );
        }
    }

    fn builtin_signature(name: &str) -> &'static str {
        BUILTIN_FUNCTIONS
            .iter()
            .find(|info| info.name == name)
            .unwrap_or_else(|| panic!("{name:?} must be a registered builtin"))
            .signature
    }

    #[test]
    fn bbox_declared_signatures_are_length_narrowed() {
        // (builtin, the qualified type its declared signature must carry)
        for (name, qualified) in [
            ("bbox", "Point3<Length>"),
            ("bbox_size", "Vector3<Length>"),
            ("bbox_center", "Point3<Length>"),
        ] {
            let sig = builtin_signature(name);
            assert!(
                sig.contains(qualified),
                "{name}'s declared signature must carry the Length-narrowed \
                 {qualified}; got: {sig}"
            );
            // The pre-narrowing spellings: an unqualified return type, which is
            // the static/runtime disagreement this ruling removes.
            assert!(
                !sig.ends_with("-> Vector") && !sig.ends_with("-> Point"),
                "{name} must not declare an unqualified Vector/Point return; got: {sig}"
            );
        }

        // `bbox` is the 2-point CONSTRUCTOR. Its entry used to declare the
        // one-argument `bbox(solid)`, which is `bounding_box`'s signature.
        let bbox_sig = builtin_signature("bbox");
        assert_eq!(
            served_params(bbox_sig).len(),
            2,
            "bbox takes two corner points; the 1-arg form is `bounding_box`. got: {bbox_sig}"
        );
    }

    // --- stdlib completions: new geometry primitives (task-4162) ---
    #[test]
    fn completions_include_new_geometry_primitives() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"cone"), "should include 'cone'");
        assert!(func_labels.contains(&"torus"), "should include 'torus'");
        assert!(func_labels.contains(&"wedge"), "should include 'wedge'");
        assert!(
            func_labels.contains(&"cylinder_centered"),
            "should include 'cylinder_centered'"
        );
        assert!(
            func_labels.contains(&"box_centered"),
            "should include 'box_centered'"
        );
        assert!(
            func_labels.contains(&"rectangle"),
            "should include 'rectangle'"
        );
        assert!(func_labels.contains(&"circle"), "should include 'circle'");
        assert!(
            func_labels.contains(&"polygon"),
            "should include 'polygon'"
        );
        assert!(
            func_labels.contains(&"ellipse"),
            "should include 'ellipse'"
        );
        assert!(
            func_labels.contains(&"rounded_box"),
            "should include 'rounded_box'"
        );
        assert!(
            func_labels.contains(&"rounded_rect"),
            "should include 'rounded_rect'"
        );
    }

    // --- stdlib completions: orientation functions (step-4) ---
    #[test]
    fn completions_include_orientation_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(
            func_labels.contains(&"orient_identity"),
            "should include 'orient_identity'"
        );
        assert!(
            func_labels.contains(&"orient_quaternion"),
            "should include 'orient_quaternion'"
        );
        assert!(
            func_labels.contains(&"orient_euler"),
            "should include 'orient_euler'"
        );
        assert!(
            func_labels.contains(&"orient_basis"),
            "should include 'orient_basis'"
        );
        assert!(
            func_labels.contains(&"orient_axis_angle"),
            "should include 'orient_axis_angle'"
        );
    }

    // --- Euler-builtin completion entries (task #6082) ---

    /// The decomposer sorts with its orientation neighbours.
    ///
    /// `sort_group` is a structured field with a real consumer — it decides
    /// where the entry lands in the completion list — so an entry filed under
    /// the wrong group still hovers correctly while sorting into the wrong
    /// neighbourhood.
    #[test]
    fn orient_to_euler_sorts_with_the_orientation_group() {
        let entry = BUILTIN_FUNCTIONS
            .iter()
            .find(|f| f.name == "orient_to_euler")
            .expect("BUILTIN_FUNCTIONS has no entry named \"orient_to_euler\"");
        assert_eq!(
            entry.sort_group, "07-orientation",
            "orient_to_euler must sort with its orientation neighbours"
        );
    }

    // --- stdlib completions: complex functions (step-5) ---
    #[test]
    fn completions_include_complex_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"complex"), "should include 'complex'");
        assert!(
            func_labels.contains(&"conjugate"),
            "should include 'conjugate'"
        );
        assert!(func_labels.contains(&"phase"), "should include 'phase'");
        assert!(
            func_labels.contains(&"complex_magnitude"),
            "should include 'complex_magnitude'"
        );
        assert!(
            func_labels.contains(&"complex_add"),
            "should include 'complex_add'"
        );
        assert!(
            func_labels.contains(&"complex_mul"),
            "should include 'complex_mul'"
        );
        assert!(
            func_labels.contains(&"complex_div"),
            "should include 'complex_div'"
        );
    }

    // --- stdlib completions: plane/axis functions (step-6) ---
    #[test]
    fn completions_include_plane_axis_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(
            func_labels.contains(&"plane_xy"),
            "should include 'plane_xy'"
        );
        assert!(
            func_labels.contains(&"plane_xz"),
            "should include 'plane_xz'"
        );
        assert!(
            func_labels.contains(&"plane_yz"),
            "should include 'plane_yz'"
        );
        assert!(func_labels.contains(&"axis_x"), "should include 'axis_x'");
        assert!(func_labels.contains(&"axis_y"), "should include 'axis_y'");
        assert!(func_labels.contains(&"axis_z"), "should include 'axis_z'");
        assert!(
            func_labels.contains(&"frame_to_frame"),
            "should include 'frame_to_frame'"
        );
    }

    // --- stdlib completions: linalg extended (step-7) ---
    #[test]
    fn completions_include_linalg_extended() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(
            func_labels.contains(&"determinant"),
            "should include 'determinant'"
        );
        assert!(func_labels.contains(&"inverse"), "should include 'inverse'");
        assert!(
            func_labels.contains(&"transpose"),
            "should include 'transpose'"
        );
        assert!(func_labels.contains(&"outer"), "should include 'outer'");
        assert!(func_labels.contains(&"trace"), "should include 'trace'");
        assert!(
            func_labels.contains(&"eigenvalues"),
            "should include 'eigenvalues'"
        );
    }

    // --- stdlib completions: field ops and determinacy (step-8) ---
    #[test]
    fn completions_include_field_and_determinacy() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(func_labels.contains(&"sample"), "should include 'sample'");
        assert!(
            func_labels.contains(&"gradient"),
            "should include 'gradient'"
        );
        assert!(
            func_labels.contains(&"divergence"),
            "should include 'divergence'"
        );
        assert!(func_labels.contains(&"curl"), "should include 'curl'");
        assert!(
            func_labels.contains(&"determined"),
            "should include 'determined'"
        );
        assert!(
            func_labels.contains(&"undetermined"),
            "should include 'undetermined'"
        );
        assert!(
            func_labels.contains(&"constrained"),
            "should include 'constrained'"
        );
        assert!(
            func_labels.contains(&"partially_determined"),
            "should include 'partially_determined'"
        );
    }

    // --- stdlib completions: signatures in detail field (step-9) ---
    #[test]
    fn builtin_completions_have_signatures() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let functions: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .collect();
        assert!(
            !functions.is_empty(),
            "expected at least one FUNCTION completion"
        );
        for f in &functions {
            assert!(
                f.detail.as_ref().map(|d| !d.is_empty()).unwrap_or(false),
                "FUNCTION completion '{}' should have a non-empty detail (signature), got: {:?}",
                f.label,
                f.detail
            );
        }
    }

    // --- stdlib completions: markdown documentation (step-10) ---
    #[test]
    fn builtin_completions_have_documentation() {
        use tower_lsp::lsp_types::{Documentation, MarkupKind};
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let functions: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .collect();
        assert!(
            !functions.is_empty(),
            "expected at least one FUNCTION completion"
        );
        for f in &functions {
            match &f.documentation {
                Some(Documentation::MarkupContent(mc)) => {
                    assert_eq!(
                        mc.kind,
                        MarkupKind::Markdown,
                        "FUNCTION '{}' documentation should be Markdown",
                        f.label
                    );
                    assert!(
                        !mc.value.is_empty(),
                        "FUNCTION '{}' documentation should be non-empty",
                        f.label
                    );
                }
                other => panic!(
                    "FUNCTION '{}' should have MarkupContent documentation, got: {:?}",
                    f.label, other
                ),
            }
        }
    }

    // --- stdlib completions: sort_text by category (step-11) ---
    #[test]
    fn builtin_completions_have_sort_text_by_category() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let functions: Vec<_> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .collect();
        assert!(
            !functions.is_empty(),
            "expected at least one FUNCTION completion"
        );
        // Every FUNCTION completion must have sort_text set
        for f in &functions {
            assert!(
                f.sort_text.is_some(),
                "FUNCTION '{}' should have sort_text set",
                f.label
            );
        }
        // Trig functions should share the same sort_text prefix
        let trig_names = ["sin", "cos", "tan", "asin", "acos", "atan"];
        let trig_prefixes: Vec<_> = functions
            .iter()
            .filter(|f| trig_names.contains(&f.label.as_str()))
            .filter_map(|f| {
                f.sort_text.as_ref().and_then(|s| {
                    // prefix = everything before the last '-'
                    s.rfind('-').map(|pos| s[..pos].to_string())
                })
            })
            .collect();
        assert!(
            !trig_prefixes.is_empty(),
            "expected trig functions to have sort_text"
        );
        let first_prefix = &trig_prefixes[0];
        assert!(
            trig_prefixes.iter().all(|p| p == first_prefix),
            "all trig functions should share the same sort_text prefix, got: {:?}",
            trig_prefixes
        );
    }

    // --- stdlib completions: wired transform/query functions (task-4172) ---
    #[test]
    fn completions_include_wired_transform_query_functions() {
        let source = reify_test_support::bracket_source();
        let items = compute_completions(source, &test_uri(), Position::new(1, 0));
        let func_labels: Vec<&str> = items
            .iter()
            .filter(|i| i.kind == Some(CompletionItemKind::FUNCTION))
            .map(|f| f.label.as_str())
            .collect();
        assert!(
            func_labels.contains(&"apply_transform"),
            "should include 'apply_transform'"
        );
        assert!(
            func_labels.contains(&"project"),
            "should include 'project'"
        );
        assert!(
            func_labels.contains(&"orient_look_at"),
            "should include 'orient_look_at'"
        );
        assert!(
            func_labels.contains(&"is_closed"),
            "should include 'is_closed'"
        );
        assert!(
            func_labels.contains(&"is_connected"),
            "should include 'is_connected'"
        );
        assert!(
            func_labels.contains(&"is_bounded"),
            "should include 'is_bounded'"
        );
    }
}
