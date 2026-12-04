/// @file Tree-sitter grammar for the Reify CAD language (M1 subset)
/// @author Reify Authors

/**
 * Comma-separated list of `rule`, with optional trailing comma.
 * Returns `optional(seq(rule, repeat(seq(',', rule)), optional(',')))`.
 */
function commaSep(rule) {
  return optional(seq(rule, repeat(seq(',', rule)), optional(',')));
}

/**
 * Parenthesised argument-list tail shared by call-shaped rules:
 * function_call, ad_hoc_selector, trait_method_call.
 * Returns `seq('(', optional($.argument_list), ')')`.
 */
function callTail($) {
  return seq('(', optional($.argument_list), ')');
}

/**
 * Precedence of the prefix forms whose last child is an unterminated
 * expression: lambda body, quantifier predicate, conditional else-branch.
 * Below `implies` (-15), the loosest operator, so each body extends as far
 * right as possible. Ruling: docs/reify-language-spec.md §16.
 */
const TRAILING_BODY_PREC = -16;

/**
 * The set of member alternatives shared by `_member` and `_guard_member`.
 * Keeping them in a single source of truth prevents the two lists from
 * silently drifting when a new member form is added to one but forgotten in
 * the other.  `_member` adds `$.associated_type` on top; `_guard_member`
 * intentionally excludes it.
 */
function commonMembers($) {
  return [
    $.param_declaration,
    $.let_declaration,
    $.constraint_instantiation,
    $.constraint_declaration,
    $.sub_declaration,
    $.minimize_declaration,
    $.maximize_declaration,
    $.relate_block,
    $.sketch_block,
    $.guarded_block,
    $.port_declaration,
    $.connect_statement,
    $.chain_statement,
    $.forall_statement,
    $.meta_block,
    $.annotation,
    $.pragma,
    $.match_arm_decl_block,
    $.purpose_application,
  ];
}

module.exports = grammar({
  name: 'reify',

  externals: $ => [
    $._unit_expr_start,
    $._unit_mul_op,
    $._unit_div_op,
    // AUTO_TOKEN: emitted (consuming 'auto') by the external scanner.
    // Leading underscore keeps the CST node hidden so (auto_keyword) stays
    // the visible node — not (auto_keyword (auto_token)) — preserving corpus
    // compatibility with auto_type_arg.txt and existing tests.
    $._auto_token,
    // AUTO_RESERVATION_SENTINEL: referenced from `extras` so the external
    // scanner is invoked at EVERY lex position.  The scanner NEVER emits this
    // token; it exists only to keep the scanner subscribed so that it can emit
    // AUTO_TOKEN even at operand positions where AUTO_TOKEN is not in
    // valid_symbols (producing ERROR via out-of-valid emission).
    $._auto_reservation_sentinel,
    // RADIX_LITERAL: emitted (consuming the whole 0x.../0b... run) by the
    // external scanner.  A plain token() regex alternative for hex/binary would
    // be defeated by $._auto_reservation_sentinel in `extras`: the decimal DFA
    // matches only the leading `0`, then _unit_expr_start fires at `x`/`b`
    // (both unit-start chars) and the DFA consumes the rest as a unit_expr
    // unit_name — yielding quantity_literal(number_literal "0", unit_expr "xFF").
    // Only an external token consuming the WHOLE 0xFF/0b1010 run defeats this.
    $._radix_literal,
    // STRING_CONTENT: external content-run token for interpolated strings.
    // Consumed by the scanner (scanner.c STRING_CONTENT block) to capture literal
    // bytes between `"`, `{`, and `}` delimiters — including whitespace — that
    // would otherwise be eaten by the extras `/\s/` rule.  Aliased to the visible
    // `string_chunk` node at each call site in `interpolated_string`.
    $._string_content,
    // SELECTOR_AT: the ad_hoc_selector `@`, emitted by scanner.c only when it
    // shares its base expression's line (spec §6.1.3).
    // ENUM ORDER: must remain the LAST entry so appending preserves all prior indices.
    $._selector_at,
  ],

  extras: $ => [
    /\s/,
    $.line_comment,
    $.block_comment,
    // Sentinel that keeps the external scanner subscribed at every position
    // so it can fire AUTO_TOKEN (and force ERROR) at operand positions.
    $._auto_reservation_sentinel,
  ],

  conflicts: $ => [
    [$.param_declaration],
    [$.let_declaration],
    [$.constraint_declaration],
    [$.constraint_instantiation],
    [$.purpose_application],
    [$.minimize_declaration],
    [$.maximize_declaration],
    [$.sub_declaration],
    [$.param_assignment],
    [$.port_declaration],
    [$.pragma],
    [$.named_argument_list, $.argument_list],
    [$.constraint_instantiation, $.constraint_declaration],
    [$.type_expr, $.parameterized_type],
    // function_definition and function_signature share a common prefix (fn name
    // type_params '(' fn_param_list ')' optional('->' type_expr)) and diverge
    // only at '{' (body) vs end-of-member.  This entry keeps tree-sitter's GLR
    // split stable even if a future type_expr change introduces a brace-shaped
    // right edge.
    [$.function_definition, $.function_signature],
    // variant_construction (`Name { field: value }`) shares a common prefix with
    // any `_primary_expression` that reduces to a bare `identifier` when the next
    // token is `{`.  The GLR resolves the ambiguity by keeping both forks alive;
    // the construction fork dies if the brace content is not `field: value` pairs
    // (e.g. match arms or guarded-block members).
    // tree-sitter generate error: "Add a conflict for these rules:
    //   `_primary_expression`, `variant_construction`".
    // PRD §4.4 / task α (data-carrying-enums, step-6).
    [$._primary_expression, $.variant_construction],
    // import_path must stay live across a `.` so the parser can decide, on the
    // token AFTER it, whether the dot continues the path (`a.b.c`, `a.b.C`) or
    // introduces the destructured item list (`a.b.{C, D}`).  That is a
    // 2-token-lookahead decision an LR(1) table cannot make, so without this
    // entry `tree-sitter generate` aborts with:
    //   "Unresolved conflict for symbol sequence:  'import'  identifier  •  '.'
    //    …  Add a conflict for these rules: `import_path`".
    // Required by the `.`-before-`{` terminal in import_declaration below; per
    // the convention noted at the foot of this file, it is present only because
    // generate reported the conflict and named this rule.  Task #5931.
    [$.import_path],
  ],

  rules: {
    source_file: $ => seq(optional($.module_declaration), repeat($._declaration)),

    // `module company.products.actuators`
    // Placed ONLY here (not in _declaration) so that a module decl after any
    // other declaration is a natural parse ERROR — the grammar enforces the
    // top-of-file / one-per-file rule (PRD D-5, §7.2) with no extra code.
    module_declaration: $ => seq('module', field('path', $.import_path)),

    _declaration: $ => choice(
      $.structure_definition,
      $.occurrence_definition,
      $.import_declaration,
      $.enum_declaration,
      $.function_definition,
      $.trait_declaration,
      $.field_definition,
      $.purpose_declaration,
      $.constraint_definition,
      $.unit_declaration,
      $.type_alias_declaration,
      $.default_declaration,
      $.joint_definition,
      $.pragma,
      $.annotation,
    ),

    // ── Enum ──────────────────────────────────────────────────
    enum_declaration: $ => seq(
      optional('pub'),
      'enum',
      field('name', $.identifier),
      optional($.type_parameters),
      '{',
      commaSep($.enum_variant),
      '}',
    ),

    // A single variant in an enum body: either a bare name (`Point`) or a
    // named-field form (`Circle { radius: Length }`).
    // PRD §4.4 / task α (data-carrying-enums).
    enum_variant: $ => seq(
      field('name', $.identifier),
      optional(seq(
        '{',
        $.variant_field_decl,
        repeat(seq(',', $.variant_field_decl)),
        optional(','),
        '}',
      )),
    ),

    // A single `field: Type` pair inside an enum_variant payload.
    // PRD §4.4 / task α.
    variant_field_decl: $ => seq(
      field('field', $.identifier),
      ':',
      field('type', $.type_expr),
    ),

    // ── Function ─────────────────────────────────────────────
    // NOTE: optional('pub') is retained here because function_definition serves
    // both top-level and trait_member contexts.  In the trait_member arm, `pub`
    // is grammatically accepted but semantically vacuous — trait visibility is
    // governed by the trait declaration itself.  The lowering pass (task γ)
    // diagnoses `pub fn` inside a trait body.  function_signature (below) omits
    // `pub` because it is only reachable via trait_member.
    function_definition: $ => seq(
      optional('pub'),
      'fn',
      field('name', $.identifier),
      optional($.type_parameters),
      '(',
      optional($.fn_param_list),
      ')',
      optional(seq('->', field('return_type', $.type_expr))),
      $.fn_body,
    ),

    // Bodyless fn signature — only reachable via trait_member (not in _declaration).
    // Represents a required (no-default) associated function in a trait body.
    // Sibling of function_definition: same prefix but no fn_body, no optional('pub').
    function_signature: $ => seq(
      'fn',
      field('name', $.identifier),
      optional($.type_parameters),
      '(',
      optional($.fn_param_list),
      ')',
      optional(seq('->', field('return_type', $.type_expr))),
    ),

    fn_param_list: $ => choice(
      // Self-led: `self` receiver with optional following typed params.
      // Downstream uses child_by_field_name("receiver") to detect the receiver.
      seq(
        field('receiver', 'self'),
        optional(seq(',', $.fn_param, repeat(seq(',', $.fn_param)), optional(','))),
      ),
      // Typed params only (existing behaviour — no self receiver).
      seq(
        $.fn_param,
        repeat(seq(',', $.fn_param)),
        optional(','),
      ),
    ),

    fn_param: $ => seq(
      field('name', $.identifier),
      ':',
      field('type', $.type_expr),
      optional(seq('=', field('default', $._expression))),
    ),

    fn_body: $ => choice(
      // Block form: `{ [let y = e;]* result_expr }`
      seq('{', repeat($.fn_let_binding), field('result', $._expression), '}'),
      // Expression form: `= result_expr`  (spec §18 #10 — pure desugar)
      // The `=` token disambiguates from the block form at the grammar level;
      // lower_fn_body is unchanged because both arms share the `result` field.
      seq('=', field('result', $._expression)),
    ),

    fn_let_binding: $ => seq(
      'let',
      field('name', $.identifier),
      optional(seq(':', field('type', $.type_expr))),
      '=',
      field('value', $._expression),
      ';',
    ),

    // ── Imports ──────────────────────────────────────────────
    import_declaration: $ => seq(
      optional('pub'),
      'import',
      field('path', $.import_path),
      optional(choice(
        // Destructured: import a.b.{C, D}
        //
        // The `.` before the brace list is NORMATIVE, per the `import_path`
        // production in docs/reify-language-spec.md §15 "Grammar Summary":
        //   import_path ::= module_path ('.' '{' IDENT (',' IDENT)* '}')?
        // (corroborated by that spec's §7.3 "Import Forms" table, row
        // "Destructured import", and by the identical `import_path` production
        // in docs/initial-design/syntax-design-decisions.md §11 "Grammar
        // summary").  Pinned by tests/import_items_grammar_tests.rs (#5931).
        //
        // The braces deliberately stay a SEPARATE `items` field on
        // import_declaration rather than being folded into import_path the way
        // the spec EBNF nests them: lower_import (crates/reify-syntax/src/
        // ts_parser.rs) distinguishes Destructured from Aliased/Entity/Module
        // by which optional FIELD is present.  Only the surface `.` terminal is
        // normative here, so adding it settles the spelling without disturbing
        // the CST shape or the lowering.
        seq('.', field('items', $.import_items)),
        // Aliased: import a.b as x  OR  import a.b.C as X
        seq('as', field('alias', $.identifier)),
      )),
    ),

    // Dot-separated module path: `std.mechanical.fasteners`
    import_path: $ => seq(
      $.identifier,
      repeat(seq('.', $.identifier)),
    ),

    // Destructured import items: `{Bolt, Nut}`
    import_items: $ => seq(
      '{',
      commaSep($.identifier),
      '}',
    ),

    // ── Trait ────────────────────────────────────────────────
    trait_declaration: $ => seq(
      optional('pub'),
      'trait',
      field('name', $.identifier),
      optional($.type_parameters),
      optional(seq(':', $.trait_bound_list)),
      '{',
      repeat($.trait_member),
      '}',
    ),

    // `port_declaration` is deliberately absent: trait-required ports are deferred.
    // See docs/prds/v0_6/generic-assemblies-interface-traits.md (milestone #7882).
    trait_member: $ => choice(
      $.param_declaration,
      $.let_declaration,
      $.constraint_declaration,
      $.sub_declaration,
      $.associated_type,
      $.function_definition,
      $.function_signature,
      $.annotation,
      $.pragma,
      $.purpose_application,
    ),

    // ── Field definition ─────────────────────────────────────
    field_definition: $ => seq(
      optional('pub'),
      'field',
      'def',
      field('name', $.identifier),
      ':',
      field('domain', $.type_expr),
      '->',
      field('codomain', $.type_expr),
      '{',
      'source',
      '=',
      field('source', $.field_source),
      '}',
    ),

    field_source: $ => choice(
      $.field_source_analytical,
      $.field_source_sampled,
      $.field_source_composed,
      $.field_source_imported,
    ),

    field_source_analytical: $ => seq(
      'analytical',
      '{',
      field('expr', $._expression),
      '}',
    ),

    field_source_sampled: $ => seq(
      'sampled',
      '{',
      repeat($.field_config_entry),
      '}',
    ),

    field_config_entry: $ => seq(
      field('key', $.identifier),
      '=',
      field('value', $._expression),
    ),

    field_source_composed: $ => seq(
      'composed',
      '{',
      field('expr', $._expression),
      '}',
    ),

    field_source_imported: $ => seq(
      'imported',
      '{',
      repeat($.field_config_entry),
      '}',
    ),

    // ── Purpose ───────────────────────────────────────────────
    purpose_declaration: $ => seq(
      optional('pub'),
      'purpose',
      field('name', $.identifier),
      optional($.type_parameters),
      '(',
      commaSep($.purpose_param),
      ')',
      '{',
      repeat($.purpose_member),
      '}',
    ),

    purpose_param: $ => seq(
      field('name', $.identifier),
      ':',
      field('entity_kind', $.identifier),
    ),

    purpose_member: $ => choice(
      $.constraint_declaration,
      $.let_declaration,
      $.minimize_declaration,
      $.maximize_declaration,
      $.guarded_block,
      $.default_declaration,
      $.pragma,
      $.structure_definition,
      $.purpose_application,
    ),

    // Member line applying a purpose to the entity it is written in
    // (instances-on-the-core PRD, D2). Arguments are a call's arguments.
    purpose_application: $ => seq(
      'purpose',
      field('name', $.identifier),
      callTail($),
      optional(field('guard', $.where_clause)),
    ),

    // ── Constraint definition (top-level) ────────────────────
    // `constraint def Name<T> { param x : Length  x > 0 }`
    // Distinct from member-level `constraint_declaration` which starts with
    // `constraint <expr>`. The required `def` keyword disambiguates.
    constraint_definition: $ => seq(
      optional('pub'),
      'constraint',
      'def',
      field('name', $.identifier),
      optional($.type_parameters),
      '{',
      repeat($._constraint_def_body_item),
      '}',
    ),

    _constraint_def_body_item: $ => choice(
      $.param_declaration,
      $.let_declaration,
      $.constraint_def_predicate,
      $.pragma,
    ),

    // A bare expression predicate inside a constraint def body.
    // Named node so the lowering code can identify it by kind.
    constraint_def_predicate: $ => field('expr', $._expression),

    // ── Unit declaration (top-level) ─────────────────────────
    // `unit meter : Length`
    // `unit mm : Length = 0.001`
    // `unit degC : Temperature = 1 offset 273.15`
    unit_declaration: $ => seq(
      optional('pub'),
      'unit',
      field('name', $.identifier),
      ':',
      field('type', $.type_expr),
      optional(seq('=', field('conversion', $._expression))),
      optional(seq('offset', field('offset', $._expression))),
    ),

    // ── Type alias (top-level) ─────────────────────────────
    // `type Pressure = Force / Area`
    // `type Stress<T> = Force / Area`
    type_alias_declaration: $ => seq(
      optional('pub'),
      'type',
      field('name', $.identifier),
      optional($.type_parameters),
      '=',
      field('type', $.dimensional_type_expr),
    ),

    // ── Default declaration (top-level and purpose-body) ──────
    // `default Material = steel`
    //
    // `default` is a PLAIN string token (contextual keyword). tree-sitter only
    // makes it a lex candidate where the parse state admits it; `default_declaration`
    // is reachable ONLY at `_declaration` and `purpose_member` starts, and no
    // alternative at those positions begins with a bare identifier — so `'default'`
    // and `identifier` are never both valid at one state. Everywhere else (param/let
    // names, expression operands, member access, args) `default` continues to lex
    // as `identifier`. This mirrors the proven pattern for `undef`, `unit`, and
    // `type`. See task 4496 design decision for the full rationale.
    //
    // RHS is `$._expression` (NOT `_binding_value`; `auto` is meaningless for a
    // concrete default), mirroring `unit_declaration.conversion`.
    // No `pub` prefix and no annotations in v1 (task B may add them later).
    default_declaration: $ => seq(
      'default',
      field('type', $.type_expr),
      '=',
      field('value', $._expression),
    ),

    // ── Associated type ─────────────────────────────────────
    associated_type: $ => seq(
      'type',
      field('name', $.identifier),
      optional(seq('=', field('default', $.type_expr))),
    ),

    // ── Trait bound list (used by trait refinements and structure bounds) ──
    trait_bound_list: $ => seq(
      $.trait_bound_entry,
      repeat(seq('+', $.trait_bound_entry)),
    ),

    trait_bound_entry: $ => seq(
      field('name', $.identifier),
      optional(field('type_args', seq('<', $.type_arg_list, '>'))),
    ),

    // ── Type parameters ─────────────────────────────────────
    type_parameters: $ => seq(
      '<',
      $.type_parameter,
      repeat(seq(',', $.type_parameter)),
      optional(','),
      '>',
    ),

    type_parameter: $ => seq(
      field('name', $.identifier),
      optional(seq(':', field('bounds', $.trait_bound_list))),
      optional(seq('=', field('default', $.type_expr))),
    ),

    // ── Structure ───────────────────────────────────────────
    structure_definition: $ => seq(
      optional('pub'),
      'structure',
      optional('def'),
      field('name', $.identifier),
      optional($.type_parameters),
      optional(seq(':', $.trait_bound_list)),
      '{',
      repeat($._member),
      '}',
    ),

    // ── Occurrence ────────────────────────────────────────────
    occurrence_definition: $ => seq(
      optional('pub'),
      'occurrence',
      optional('def'),
      field('name', $.identifier),
      optional($.type_parameters),
      optional(seq(':', $.trait_bound_list)),
      '{',
      repeat($._member),
      '}',
    ),

    _member: $ => choice(
      // Shared alternatives: see commonMembers() above.
      ...commonMembers($),
      // Associated-type binding in structure/occurrence bodies (task 3971 ιₐ).
      // Mirrors the existing `$.associated_type` arm in `trait_member`; admits
      // `type X = Concrete` inside structure/occurrence bodies so conformers can
      // satisfy trait associated-type requirements.
      // NOTE: `_guard_member` intentionally excludes this via commonMembers().
      $.associated_type,
      // Override fn body in structure/occurrence bodies (task 4752).
      // Admits `fn name(self) -> T { … }` so a conformer can override a trait's
      // default-providing associated fn (FORK-D override semantics, PRD §7.2).
      // Only `function_definition` (with body) is admitted — NOT `function_signature`
      // (bodyless), because a conformer override MUST supply a body.
      // Added to `_member` only (not `commonMembers()`), so `_guard_member`
      // (guarded `where{…}` blocks) does not admit override fns — same scoping
      // decision as the `$.associated_type` arm above.
      $.function_definition,
    ),

    // ── Meta block ──────────────────────────────────────────
    meta_block: $ => seq(
      'meta',
      '{',
      commaSep($.meta_entry),
      '}',
    ),

    meta_entry: $ => seq(
      field('key', $.identifier),
      '=',
      field('value', $.string_literal),
    ),

    // ── Constraint instantiation (member-level) ──────────────
    // `constraint ConstraintName(arg: expr, ...)` inside structure bodies.
    // The required named_argument_list (name: value) disambiguates from
    // constraint_declaration (which parses an arbitrary expression).
    //
    // prec.dynamic(1, ...) breaks the tie against constraint_declaration —
    // since `function_call` now accepts named arguments via `argument_list`,
    // `constraint MinWall(wall: t)` is a valid constraint_declaration too
    // (a function-call expression). Prefer the named-arg-list interpretation.
    constraint_instantiation: $ => prec.dynamic(1, seq(
      'constraint',
      field('name', $.identifier),
      '(',
      $.named_argument_list,
      ')',
      optional(field('guard', $.where_clause)),
    )),

    // ── Where clause (guard) ────────────────────────────────
    where_clause: $ => seq(
      'where',
      field('condition', $._expression),
    ),

    // ── Guarded block ─────────────────────────────────────
    //
    // Guarded blocks use `_guard_member` (not `_member`) so that
    // `associated_type` bindings (`type X = Concrete`) are NOT admitted
    // inside `where cond { ... }` blocks — they are only valid at structure/
    // occurrence body level.  This mirrors the intent of the test
    // `associated_type_in_block_guard_rejected_by_parser`.
    guarded_block: $ => seq(
      'where',
      field('condition', $._expression),
      '{',
      repeat($._guard_member),
      '}',
      optional(seq('else', '{', repeat($._guard_member), '}')),
    ),

    // ── Guard-body member ─────────────────────────────────
    // Shares commonMembers() with `_member` but omits `$.associated_type`:
    // `associated_type` is only valid at structure/occurrence body level;
    // guarded blocks are nested inside those bodies and must not admit type
    // bindings.  Using the shared helper keeps the two lists in sync — any
    // future member form added to commonMembers() appears here automatically.
    _guard_member: $ => choice(
      ...commonMembers($),
      // NOTE: $.associated_type is intentionally absent here.
    ),

    // ── Param ───────────────────────────────────────────────
    param_declaration: $ => seq(
      optional('priv'),
      'param',
      field('name', $.identifier),
      optional(seq(':', field('type', $.type_expr))),
      optional(seq('=', field('default', $._binding_value))),
      optional(field('guard', $.where_clause)),
    ),

    // ── Auto keyword (for solver-determined params) ───────
    // Accepts bare `auto`, `auto(free)`, or the parameterized
    // `auto(name = value, …)` form (geometric-relations δ, task 4384).
    // The presence of the `modifier` field child indicates the `free` modifier;
    // an `auto_param_list` child carries the `seed`/component-fix params.
    //
    // Precedence ordering (highest first) resolves the shift-reduce conflict
    // that arises when `(` immediately follows `auto`:
    //   - `auto(free)` (prec 2): `free` is an anonymous string token, so by
    //     tree-sitter's string-vs-regex tie-break it wins over `identifier` on
    //     the text "free"; the higher prec keeps this arm preferred.
    //   - `auto(name = value, …)` (prec 1): any other `(`-arm; `name` lexes as
    //     `identifier` and the required `=` distinguishes it from `auto(free)`.
    //   - bare `auto` (prec 0).
    //
    // δ only PRESERVES the seed/component-fix params in the CST; consuming them
    // (root selection, partial-fix) is ζ's relate-solve.
    //
    // Uses $._auto_token (external scanner token) instead of the string
    // literal 'auto' so that the lexer-level reservation via the external
    // scanner is enforced.  _auto_token is leading-underscore hidden so the
    // CST shape remains (auto_keyword) / (auto_keyword (modifier)) — no
    // (auto_keyword (auto_token)) wrapper node.
    auto_keyword: $ => choice(
      prec(2, seq($._auto_token, '(', field('modifier', 'free'), ')')),
      prec(1, seq($._auto_token, '(', $.auto_param_list, ')')),
      $._auto_token,
    ),

    // Parameterized-auto argument list: `name = value, …` (trailing comma OK).
    // Mirrors named_argument_list's comma-separated shape.
    auto_param_list: $ => seq(
      $.auto_param,
      repeat(seq(',', $.auto_param)),
      optional(','),
    ),

    // A single `name = value` parameterized-auto entry (`seed = …`, `x = …`,
    // `orientation = …`).  `value` is a full `_expression` (e.g. `5mm`,
    // `self.frame`, `orient_identity()`).
    auto_param: $ => seq(
      field('name', $.identifier),
      '=',
      field('value', $._expression),
    ),

    // ── auto(seed) in positional call-argument position ─────
    // PRD v0.6 constrained-2d-sketch §5 D6, implementing the 2026-07-25
    // OPTION B decision: `auto(<expr>)` is admitted grammar-generally in CALL
    // position (any `callTail($)` consumer — function_call, namespaced_call,
    // ad_hoc_selector, trait_method_call), so `point(auto(10mm), 0mm)` means
    // "solve for this point, seeded at 10mm".
    //
    // WHY A DISTINCT NODE RATHER THAN A FOURTH `auto_keyword` ARM.
    // `auto_keyword` includes the bare `$._auto_token` arm, so admitting
    // `auto_keyword` into `argument_list` would ALSO admit bare `auto` as a
    // positional argument and thereby fully reverse task 3808's
    // operand-position rejection. The OPTION B decision authorises only the
    // parenthesized-seed form, so only that form gets a rule. The distinct
    // node kind is also what lets `lower_expr` route it on kind alone,
    // without re-inspecting children to tell a seed from a modifier.
    //
    // WHY NO AMBIGUITY / NO `conflicts` ENTRY. The three `argument_list`
    // alternatives have disjoint FIRST sets: `named_argument` starts
    // `identifier ':'`; `auto_seed` starts AUTO_TOKEN; and `_expression` can
    // never start with AUTO_TOKEN, because the external scanner emits
    // AUTO_TOKEN regardless of valid_symbols (src/scanner.c's
    // `auto_token_block` label — cited by LABEL, not by line range, because
    // the previous `src/scanner.c:437-505` citation rotted within ten days:
    // task 5784's U+00B7 unit-operator work shifted that block to 459-529) — the
    // very mechanism that makes `auto` an ERROR at operand positions. So
    // `auto` never lexes as an `identifier` here and the arms cannot collide.
    // `tree-sitter generate` reports no new conflict for this rule (measured);
    // if that ever changes, resolve it and record the ACTUAL cause here rather
    // than leaving this claim stale.
    //
    // PARTIAL-REVERSAL BREADCRUMB. Task 3808 rejected `auto` at operand
    // positions. This widens ONLY `auto( <expr> )` in positional call args.
    // Measured on the generated parser, positionally: bare `auto` stays a
    // parse error (`f(auto)` → ERROR) and so does the named-parameter form
    // (`f(auto(seed = 5mm))` → ERROR, since `seed = 5mm` is not an
    // `_expression`); and `auto(<expr>)` is still NOT admitted at a binding
    // site in v1 (`_binding_value` is untouched, so `let x : Length =
    // auto(5mm)` → ERROR). Pinned by tests/sketch_grammar_tests.rs's
    // `bare_auto_stays_rejected_in_positional_operand_position`,
    // `named_argument_auto_forms_unchanged` and
    // `auto_seed_is_not_admitted_at_binding_sites_in_v1`.
    //
    // CONSEQUENCE OF THE GENERALITY, called out so no reader mistakes it for a
    // special case: `auto(free)` in POSITIONAL argument position does NOT stay
    // an error — it parses as an `auto_seed` whose `seed` is the plain
    // identifier `free` (measured), NOT as `auto_keyword`'s free-modifier arm,
    // which is unreachable there. The modifier reading is still the one that
    // wins wherever `auto_keyword` IS reachable — a binding site, and a NAMED
    // argument, which reaches `auto_keyword` through `_binding_value`
    // (`f(x: auto(free))` → `named_argument` / `auto_keyword`, measured). So
    // the two readings are position-DISJOINT: no single token sequence
    // acquires two readings, which is what INV-SF-7 actually forbids.
    //
    // Admitting a form in the GRAMMAR is not accepting it in the LANGUAGE.
    // Once `auto_seed` lowers to the existing `ExprKind::Auto` (α's lowering
    // step), every one of these positional forms — seeded or `free` — hits
    // `reject_auto_in_arg_list` in reify-compiler/src/expr.rs, which emits the
    // coded E_AUTO_NOT_AT_BINDING_SITE diagnostic for the first offending arg.
    // That is what OPTION B's "typed semantic rejection outside sketch scope,
    // loud + coded, never silent-accept" buys, and γ/η are what relax it
    // INSIDE sketch scope.
    auto_seed: $ => seq(
      $._auto_token,
      '(',
      field('seed', $._expression),
      ')',
    ),

    // ── Let ─────────────────────────────────────────────────
    let_declaration: $ => seq(
      optional(choice('pub', 'priv')),
      optional('aux'),
      'let',
      field('name', $.identifier),
      optional(seq(':', field('type', $.type_expr))),
      '=',
      field('value', $._binding_value),
      optional(field('guard', $.where_clause)),
    ),

    // ── Constraint ──────────────────────────────────────────
    // Note: optional label support deferred — M1 constraints have no labels.
    // Label syntax would need disambiguation (e.g., `constraint "label" expr`).
    constraint_declaration: $ => seq(
      optional('priv'),
      'constraint',
      field('expr', $._expression),
      optional(field('guard', $.where_clause)),
    ),

    // ── Minimize ───────────────────────────────────────────
    minimize_declaration: $ => seq(
      'minimize',
      field('expr', $._expression),
      optional(field('guard', $.where_clause)),
    ),

    // ── Maximize ──────────────────────────────────────────
    maximize_declaration: $ => seq(
      'maximize',
      field('expr', $._expression),
      optional(field('guard', $.where_clause)),
    ),

    // ── Relate block (member-level) ─────────────────────────
    // `relate { concentric(a, b)  flush(c, d) }` — a member-level block of
    // geometric DRIVE relations (geometric-relations v0_6, PRD §1/§4/§7.3;
    // design §4/§5; task δ 4384).  Each body member is a bare relation
    // expression; the Relation-vs-Bool routing is enforced at type-check time
    // (E_RELATE_EXPECTS_RELATION, step-14) — the block is the routing signal,
    // not a name heuristic.
    //
    // `relate` is a PLAIN string token (contextual keyword), mirroring the
    // proven `default`/`undef`/`unit`/`type` pattern: tree-sitter makes it a lex
    // candidate ONLY where the parse state admits it (member-start positions via
    // commonMembers()).  No member alternative begins with a bare identifier, so
    // `'relate'` and `identifier` are never both valid at one state — everywhere
    // else (operands, names, args) `relate` keeps lexing as `identifier`.
    //
    // Body shape mirrors constraint_def_predicate (repeat of bare expressions):
    // GLR separates newline- and `;`-separated members with no explicit
    // separator token.  Empty `relate { }` is admitted (repeat = zero-or-more).
    relate_block: $ => seq(
      'relate',
      '{',
      repeat($.relation_member),
      '}',
    ),

    // A single relation entry inside a `relate { }` block or an inline
    // `at … where { }` block (sub_relate_block).  Named node so the lowering
    // code can identify it by kind; `expr` is the full relation expression.
    relation_member: $ => field('expr', $._expression),

    // ── Inline sub relate-block (`at … where { }`) ──────────
    // The trailing inline form on a sub placement: `sub … at <pose> where {
    // concentric(…)  flush(…) }` (geometric-relations v0_6, design §4/§5; task
    // δ 4384).  Distinct from the sub's `where <expr>` guard (a where_clause,
    // positionally BEFORE `at`) and from a member-level `where <expr> { }`
    // guarded_block: a sub_relate_block has NO condition expression between
    // `where` and `{`.  Because guarded_block REQUIRES a condition, a
    // conditionless `where {` after a pose can ONLY be a sub_relate_block — the
    // GLR keeps the error-free parse.  Body reuses relation_member (step-6).
    sub_relate_block: $ => seq(
      'where',
      '{',
      repeat($.relation_member),
      '}',
    ),

    // ── Sketch block (member-level) ─────────────────────────
    // `sketch profile { aux let cl = line(…)  let a = point(…)  fix(a) }` — a
    // member-level constrained 2D sketch (constrained-2d-sketch v0_6, PRD §7
    // C1; §5 D2/D11/D12; task α 5506).  The block binds `name` as a member
    // whose value is the assembled profile region, so `extrude(profile, …)`
    // consumes it through the ordinary member-reference path (D11) with no
    // new call surface.
    //
    // `sketch` is a PLAIN string token (contextual keyword), mirroring
    // `relate`'s proven pattern (see relate_block above): tree-sitter makes it
    // a lex candidate ONLY where the parse state admits a member start (via
    // commonMembers()).  No member alternative begins with a bare identifier,
    // so `'sketch'` and `identifier` are never both valid at one state —
    // everywhere else (operands, names, args, let bindings) `sketch` keeps
    // lexing as `identifier`.
    //
    // The body deliberately REUSES two existing node kinds rather than
    // introducing a `sketch_member` wrapper:
    //   • `let_declaration` — its existing `optional('aux')` already delivers
    //     PRD §5 D12's construction geometry with ZERO new grammar, and its
    //     `optional(seq(':', type))` gives an annotated sketch entity for free.
    //   • `relation_member` — the same bare-expression shape as
    //     `relate_block`/`sub_relate_block`, so `lower_relation_members` stays
    //     single-implementation across all three blocks.
    // Body shape therefore mirrors relate_block's: GLR separates newline- and
    // `;`-separated members with no explicit separator token, and empty
    // `sketch s { }` is admitted (repeat = zero-or-more), matching `relate { }`.
    //
    // PRD §5 D2's `on <expr>` datum-plane clause is DELIBERATELY ABSENT in v1
    // (every sketch is implicitly on the structure's XY datum).  The slot
    // between `name` and `{` is reserved for it: adding
    // `optional(seq('on', field('plane', $._expression)))` there is a
    // non-breaking widening, because no v1 source can occupy that slot.
    //
    // ── INV-SF-7 `parse-is-value-faithful` ──
    // (docs/legibility/design-invariants.md:247-273.)  This body is the FIRST
    // place in the language where a `let_declaration` and a bare expression are
    // siblings with no separator token, so the adjacency readings were MEASURED
    // rather than assumed.  All five are pinned by
    // `tests/sketch_grammar_tests.rs`; each inherits an existing precedent
    // rather than inventing a reading:
    //
    //   • `let d = 5mm` ⏎ `fix(a)` stays TWO members — the quantity literal
    //     does not absorb the following line.  (The relation_member's exact
    //     text is asserted, not just its kind.)
    //   • `5mm` is one quantity_literal; `5 mm` is a parse ERROR and no
    //     quantity_literal may span the whitespace.  Inherited law, pinned by
    //     `test/corpus/unit_expr.txt` — a diagnostic, never a quiet pick.
    //   • `let x = a.b` ⏎ `(c)` collapses into ONE member: the `(c)` becomes a
    //     namespaced_call argument list.  This is the ITEM-BOUNDARY reading
    //     `test/corpus/namespaced_ref.txt` already commits for `relate { a.b ⏎
    //     (x) }` ("namespaced_ref item boundary" case).  `fix(c)` on that line
    //     does NOT join — only a `(`-led line does.
    //   • `fix(a)` ⏎ `horizontal(ab)` stays two relation_members (relate-block
    //     parity).
    //
    // The join above, and the `let d = 5mm` ⏎ `- 3mm` leading-operator
    // continuation, both reproduce with NO sketch block anywhere — they belong
    // to `let_declaration`'s `value:` being a full `$._expression`, which is
    // the seam INV-SF-7's evidence task #5392 describes.  So they are NOT
    // narrowed here: doing so would fork this body away from every other member
    // body in the language.  Instead
    // `sketch_body_item_boundary_matches_a_plain_member_body` asserts this body
    // reads them IDENTICALLY to a plain member body, so a future fix at that
    // seam propagates here automatically and the test reds if the two diverge.
    // Recorded at greater length in escalation esc-5506-1.
    sketch_block: $ => seq(
      'sketch',
      field('name', $.identifier),
      '{',
      repeat(choice($.let_declaration, $.relation_member)),
      '}',
    ),

    // ── Joint definition ─────────────────────────────────────
    // `joint revolute(a: Axis, b: Axis, stop: Plane) with angle: Angle in 0deg..120deg = { coaxial(a, b)  on(a.point, stop) }`
    // Top-level module-scope definition (not a structure/trait member).
    // Grammar producer only (task α 4395); semantics (DOF self-check, body
    // type-check) are deferred to task β.
    //
    // `joint` and `with` are PLAIN string tokens (contextual keywords), mirroring
    // the proven `relate`/`default`/`undef` pattern. No top-level declaration
    // alternative begins with the same keyword — zero regression: `joint` and
    // `with` continue to lex as identifiers at all other parse positions.
    joint_definition: $ => seq(
      optional('pub'),
      'joint',
      field('name', $.identifier),
      optional($.type_parameters),
      '(',
      optional($.fn_param_list),
      ')',
      'with',
      field('dof', $.joint_dof),
      '=',
      field('body', $.joint_body),
    ),

    // The DOF specification following `with`.
    // Single form: `with angle: Angle in 0deg..120deg` — bare joint_dof_field.
    // Record form: `with { angle: Angle, travel: Length }` — braced, comma-separated.
    // The braced arm mirrors enum_variant's named-field payload grammar.
    joint_dof: $ => choice(
      $.joint_dof_field,
      seq('{', $.joint_dof_field, repeat(seq(',', $.joint_dof_field)), optional(','), '}'),
    ),

    // A single DOF field: `name: TypeExpr` with an optional `in <range>` clause.
    // `'in'` is a contextual keyword here — valid only at this parse position.
    joint_dof_field: $ => seq(
      field('name', $.identifier),
      ':',
      field('type', $.type_expr),
      optional(seq('in', field('range', $._expression))),
    ),

    // The body of a joint definition, introduced by `=` in joint_definition.
    // Block form: `{ relation_member* }` — reuses δ's relation_member node so
    // each body expression lowers via lower_relation_members (same as relate_block).
    // Single-expr form: `result: _expression` — a single relation expression.
    // `{` unambiguously selects the block arm (no _expression starts with bare `{`).
    joint_body: $ => choice(
      seq('{', repeat($.relation_member), '}'),
      field('result', $._expression),
    ),

    // ── Sub ─────────────────────────────────────────────────
    sub_declaration: $ => choice(
      // Instantiation form: sub name = StructName<TypeArgs>(args)
      seq(
        optional('priv'),
        optional('aux'),
        'sub',
        field('name', $.identifier),
        // Indexer clause: `sub idlers[i in 0..4] = Pulley(…)`
        // (indexed-sub-instantiation.md §3.1, task α). Accepted on THIS arm
        // only — the collection and specialization arms below deliberately
        // omit it, pinned by the negative controls in
        // `tests/indexed_sub_grammar_tests.rs`.
        //
        // PRD §9.1 Open Q1 is decided here as: NO binder-omission form. There
        // is exactly one surface syntax; an unused binder is a matter for the
        // usual `W_UNUSED` conventions, not a second form. So `[in 0..4]` and
        // `[4]` are both parse errors (the binder slot is `$.identifier`).
        //
        // Arm disambiguation is single-token lookahead after `sub <identifier>`
        // and needs NO new `conflicts` entry and no `prec(...)`:
        //   `[` → indexed instantiation (this arm)
        //   `=` → bare instantiation (this arm, indexer absent)
        //   `:` → collection / specialization, which then separate by the
        //         existing `'List'` lexer rule #1 / rule #2 mechanism
        //         documented at length on the specialization arm below.
        // The pre-existing `conflicts: [$.sub_declaration]` entry already
        // covers the shared-prefix GLR split.
        //
        // `list_literal` and `index_access` also begin with `[`, but neither is
        // reachable at this position: the `sub` name slot is `$.identifier`,
        // not `$._expression`, so no expression rule is live here.
        //
        // Shape reuse: the `'in'` contextual keyword + `field(…, $._expression)`
        // pair mirrors `joint_dof_field`'s `optional(seq('in', field('range',
        // …)))` and `forall_statement`. `'in'` stays an anonymous contextual
        // keyword — grammar.js declares no `word:` rule, so `in` is NOT
        // reserved and `identifier` still matches it elsewhere. Naming a
        // `field()` over the hidden `$._expression` rule is the same pattern
        // already used by `field('pose', …)` on all three arms, and
        // `range_expression` is already a member of `$._expression`, so the
        // `0..4` domain needs zero new grammar.
        optional(seq('[', field('binder', $.identifier), 'in', field('domain', $._expression), ']')),
        '=',
        // `$.namespaced_name` admits `sub p = pp.Pulley()` (task 5495 μ).
        field('structure_name', choice($.identifier, $.namespaced_name)),
        optional(field('type_args', seq('<', $.type_arg_list, '>'))),
        '(',
        optional($.named_argument_list),
        ')',
        optional(field('guard', $.where_clause)),
        optional(seq('at', field('pose', choice($._expression, $.auto_keyword)), optional(field('relations', $.sub_relate_block)))),
      ),
      // Collection form: sub name : List<StructName>
      // The bare `'List'` token is reached only on exact-length matches —
      // see the long comment on the specialization arm below for the full
      // tree-sitter rule #1 / rule #2 reasoning and the regression lock.
      //
      // NOTE: `at <pose>` is grammatically accepted on the collection form
      // for uniformity with the other two arms, but per-element collection
      // placement is semantically out-of-scope (PRD §10). The compiler (T2,
      // sub-placement lowering) is responsible for emitting a diagnostic when
      // `pose_expr.is_some()` on a collection-form `SubDecl`; this grammar
      // deliberately does not enforce that restriction at parse time.
      seq(
        optional('priv'),
        optional('aux'),
        'sub',
        field('name', $.identifier),
        ':',
        'List',
        '<',
        // `$.namespaced_name` admits `sub i : List<pp.Pulley>` (task 5495 μ).
        field('structure_name', choice($.identifier, $.namespaced_name)),
        '>',
        optional(field('guard', $.where_clause)),
        optional(seq('at', field('pose', choice($._expression, $.auto_keyword)), optional(field('relations', $.sub_relate_block)))),
      ),
      // Specialization form: sub name : StructName <typeargs>? where? { body }?
      //
      // Disambiguation from the collection arm above relies on tree-sitter's
      // documented lexer rules — NOT on choice-arm order or on `prec(...)`:
      //
      //   Rule #1 (longest match, evaluated FIRST): the lexer picks the token
      //   whose match consumes the most characters. For `Listicle<Foo>`, the
      //   $.identifier regex matches 8 chars while the bare string `'List'`
      //   matches only 4 — so the identifier wins and this specialization arm
      //   is taken with structure_name == "Listicle".
      //
      //   Rule #2 (string-vs-regex tie-break, on equal-length matches): an
      //   anonymous string/keyword token wins over a regex token of the same
      //   length. For `List<Foo>`, both `'List'` and $.identifier match exactly
      //   4 chars on "List", so `'List'` wins and the collection arm above is
      //   taken — leaving "Foo" to be matched as structure_name.
      //
      // Together these two rules give: `List<X>` → collection arm; everything
      // else (`Foo<X>`, `Listicle<X>`, `MyList<X>`, …) → this specialization
      // arm. The invariant is pinned by four tests in
      // `crates/reify-syntax/tests/sub_decl_specialization_body_parser_tests.rs`:
      //   - `sub_decl_collection_form_regression`: AST-level positive case —
      //     `List<Foo>` → collection arm (rule #2 win, pre-existing regression pin)
      //   - `sub_decl_non_list_specialization_arm`: rule #2 negative control —
      //     `Foo<Bar>` must NOT be captured by the collection arm
      //   - `sub_decl_listicle_longest_match`: rule #1 longest-match guard —
      //     `Listicle<Foo>` must reach this specialization arm (not collection)
      //   - `sub_decl_cst_shape_for_list_collection`: CST-level pin — confirms
      //     `List` is consumed as the collection keyword (not as structure_name)
      //
      // History: an earlier plan proposed `token(prec(1, 'List'))` here to make
      // the precedence "explicit" in the grammar. That mechanism does NOT
      // respect rule #1 — `token(prec(...))` causes the lexer to emit 'List'
      // even when 'Listicle' would be a longer match, breaking Case 3.
      // Bare `'List'` (relying on rules #1 + #2) is the correct mechanism.
      // See escalation esc-3712-201 for the empirical evidence.
      seq(
        optional('priv'),
        optional('aux'),
        'sub',
        field('name', $.identifier),
        ':',
        // `$.namespaced_name` admits `sub h : pp.Pulley` (task 5495 μ).  The
        // dotted form cannot collide with the `List<…>` collection arm above
        // (which requires `<` immediately after `List`), so the lexer rule-#1 /
        // rule-#2 discipline documented above is untouched — pinned by
        // `list_vs_listicle_lexer_discipline_unchanged` in
        // tree-sitter-reify/tests/qualified_ref_grammar_tests.rs.
        field('structure_name', choice($.identifier, $.namespaced_name)),
        optional(field('type_args', seq('<', $.type_arg_list, '>'))),
        optional(field('guard', $.where_clause)),
        optional(field('body', choice($.specialization_body, $.keyed_member_block))),
        optional(seq('at', field('pose', choice($._expression, $.auto_keyword)), optional(field('relations', $.sub_relate_block)))),
      ),
      // Derived form: sub name = mirror of <proto> across <plane> { body }
      //              sub name = image  of <proto> under  <transform> { body }
      //
      // Leaf A-alpha of `docs/prds/v0_6/assembly-derivation-toolbox.md`
      // (task #6615). A-alpha is SYNTAX + LOWERING only; every compile-scope
      // rejection (unknown / non-sibling / cyclic prototype, disposition-path
      // resolution, let-override rules, auto-prototype) belongs to A-beta
      // (#6616).
      //
      // (i) CONTEXTUAL KEYWORDS, not reserved words. `mirror`, `image`, `of`,
      //     `across`, `under`, `keep`, `exclude` and `using` are plain
      //     anonymous string tokens. grammar.js declares NO `word:` rule, so
      //     none of them is reserved and `$.identifier` still matches them
      //     everywhere else — the same mechanism `relate`, `joint`, `priv`
      //     and `default` already rely on. This is load-bearing: MEASURED
      //     occurrences of each word in the 673 committed `.ri` files are
      //     mirror 65, image 15, across 64, under 143, keep 21, symmetry 5,
      //     exclude 0 (`of` 937). Reserving any of them would un-pin
      //     committed source.
      //
      // (ii) UNLIKE `relate`, these two lead tokens sit at a state where
      //     `$.identifier` is ALSO valid: after `sub <name> =` the
      //     instantiation arm expects `field('structure_name', $.identifier)`.
      //     So `'mirror'` / `'image'` are separated from a structure name by
      //     tree-sitter's documented LEXER rules, exactly like the `'List'`
      //     collection arm above (see the long rule #1 / rule #2 note at the
      //     specialization arm):
      //       Rule #1 (longest match): `mirrored` is 8 chars vs `'mirror'`'s
      //         6, so `sub y = mirrored(a: 1mm)` still reaches the
      //         instantiation arm with structure_name == "mirrored".
      //       Rule #2 (string beats regex on an EQUAL-length match): on the
      //         exact text `mirror`, both `'mirror'` and $.identifier match 6
      //         chars, so `'mirror'` wins and this arm is taken.
      //     MEASURED CONSEQUENCE, deliberate: `sub x = mirror(a: 1mm)` and
      //     `sub y = image(a: 1mm)` parsed on the base commit and are a LOUD
      //     parse error from here on. ZERO committed `.ri` is affected — the
      //     only `sub <name> = mirror|image` occurrence in the tree is the
      //     A-alpha target fixture itself. Pinned by the negative controls in
      //     `tests/derived_sub_grammar_tests.rs`.
      //
      // (iii) The body brace is REQUIRED (not `optional`), upholding
      //     INV-SF-7: a derivation clause ends in `field('plane'|'transform',
      //     $._expression)`, so an optional body would leave a dangling
      //     right-edge expression free to absorb the following line's tokens
      //     (`across plane_yz` + a newline + `55mm` juxtaposing into one
      //     expression). Requiring `{` closes that seam by construction, and
      //     omitting the body is a loud parse error.
      //
      // (iv) `at <pose>` is deliberately ACCEPTED here. Placement of a
      //     derived sub is DERIVED, so an explicit `at` is an error — but it
      //     is a COMPILE-scope error, `E_DERIVED_SUB_EXPLICIT_AT` (T8), owned
      //     by A-beta per the D3-adversary ownership ruling. Same shape as
      //     the collection arm's `at` note above: the grammar accepts it for
      //     uniformity and the compiler rejects it with a good message.
      //
      // (v)  `keep <path> using <plane>` is RESERVED syntax for v2 (PRD
      //     §3.3 / §11). It parses and lowers into a stored slot; it carries
      //     NO v1 meaning and no lowering consequence.
      //
      // (vi) `symmetry` is RESERVED as a future contextual keyword (PRD §8
      //     contract item ii). It gets NO production here on purpose — a
      //     production would start capturing the 5 committed occurrences.
      //     The reservation is documentation-only; that `symmetry` still
      //     lexes as an ordinary identifier is asserted at runtime by the
      //     contextual-keyword battery in `tests/derived_sub_grammar_tests.rs`.
      //
      // (vii) `xs[<element>]` element addressing inside a disposition path is
      //     RESERVED (PRD §8 contract item iii) — no implementation here.
      //     `disposition_path` is a dotted identifier chain only.
      //
      // Arm disambiguation costs NOTHING: MEASURED, `tree-sitter generate`
      // reports zero new conflicts, so this arm adds no `conflicts:` entry
      // and no `prec(...)`. The pre-existing `conflicts: [$.sub_declaration]`
      // entry already covers the shared `priv? aux? sub <name>` prefix.
      seq(
        optional('priv'),
        optional('aux'),
        'sub',
        field('name', $.identifier),
        '=',
        field('derivation', $.sub_derivation),
        field('body', $.derived_body),
        optional(seq('at', field('pose', choice($._expression, $.auto_keyword)), optional(field('relations', $.sub_relate_block)))),
      ),
    ),

    // ── Sub derivation clause ─────────────────────────────────
    // The derivation itself: which prototype, and under which transform.
    //
    // Modelled as ONE rule with two alternatives (rather than two sibling
    // rules) because PRD §6 D1 makes the derivation an ELEMENT type with
    // several constructors: Layer-3 group elements become FURTHER
    // alternatives here, and consumers should switch on the constructor, not
    // on which of two node kinds appeared.
    //
    // `prototype` is `$.identifier`, NOT `$.import_path` and not
    // `$._expression`: the PRD names a bare sibling-sub identifier. A dotted
    // `mirror of a.child across P` is therefore a loud parse error rather
    // than a silently-accepted path that A-beta would have to reject later.
    sub_derivation: $ => choice(
      seq('mirror', 'of', field('prototype', $.identifier), 'across', field('plane', $._expression)),
      seq('image', 'of', field('prototype', $.identifier), 'under', field('transform', $._expression)),
    ),

    // ── Derived body ─────────────────────────────────────────
    // Body of a derived sub: overrides, dispositions, and local members.
    //
    // Deliberately NOT `specialization_body`: that rule admits the full
    // `$._member` set (param / port / sub / connect / …), whereas a derived
    // body admits exactly param overrides, `keep`/`exclude` dispositions,
    // `let` and `constraint`. Reusing `specialization_body` would have
    // widened the derived surface to member kinds the PRD does not define
    // and pushed their rejection into A-beta for no benefit.
    //
    // `repeat` (not `repeat1`) so an empty `{ }` body is legal — the
    // derivation alone is a complete specification.
    derived_body: $ => seq(
      '{',
      repeat(choice(
        $.derived_param_assignment,
        $.keep_disposition,
        $.exclude_disposition,
        $.let_declaration,
        $.constraint_declaration,
      )),
      '}',
    ),

    // A param override inside a derived body: `name = value where?`.
    //
    // Distinct from `param_assignment` (specialization bodies) ONLY because
    // of `default_reset`: `<param> = default` resets an inherited value to
    // the prototype's declared default, which is meaningless in a
    // specialization body. Everything else — the `where` guard, the
    // `_binding_value` value slot (so `auto` / `auto(free)` overrides lower
    // to ExprKind::Auto exactly as on the specialization arm) — is the same
    // shape, and the distinct name keeps the two contexts unconfusable, the
    // same rationale `connect_param_assignment` records.
    derived_param_assignment: $ => seq(
      field('name', $.identifier),
      '=',
      field('value', choice($.default_reset, $._binding_value)),
      optional(field('guard', $.where_clause)),
    ),

    // `default` in value position: reset an inherited param to its default.
    // A named node (not a bare anonymous token) so lowering can discriminate
    // a reset from an override without re-inspecting source text.
    default_reset: $ => 'default',

    // Dispositions: which of the prototype's features survive derivation.
    //
    // `keep <path> using <plane>` — the `using` tail is RESERVED (PRD §3.3 /
    // §11), stored but meaningless in v1. See note (v) on the arm above.
    keep_disposition: $ => seq(
      'keep',
      field('path', $.disposition_path),
      optional(seq('using', field('plane', $._expression))),
    ),

    exclude_disposition: $ => seq(
      'exclude',
      field('path', $.disposition_path),
    ),

    // A dotted feature path: `web`, `web.hub`, `a.b.c`.
    //
    // Deliberately the `import_path` dotted-identifier SHAPE rather than
    // `$._expression`. This is the second INV-SF-7 seam closed by
    // construction: a `$._expression` path would end at a right edge that
    // could absorb the next newline-separated body item (`keep drum` +
    // newline + `w = 2mm` juxtaposing), whereas a dotted identifier chain
    // cannot continue past its last identifier. It also makes the reserved
    // `xs[<element>]` addressing of PRD §8 item (iii) a parse error today
    // rather than something silently accepted with no meaning.
    disposition_path: $ => seq(
      $.identifier,
      repeat(seq('.', $.identifier)),
    ),

    // ── Specialization body ──────────────────────────────────
    // Body of a specialization-scope sub: `{ repeat(param_assignment | _member) }`.
    // Accepts both permitted (let, constraint, connect, where) and forbidden
    // (param, port, sub) member kinds — rejection is deferred to the validator
    // (task 3571/3573) per spec §8.7 and triage-log §B3.
    specialization_body: $ => seq(
      '{',
      repeat(choice($.param_assignment, $._member)),
      '}',
    ),

    // ── Keyed sub-member block (task 3929, PRD §2.2) ─────────────────────────
    // Keyed sub-member block: `{ "key" => { overrides }  ... }`.
    // Used as the body of `sub name : Keyed<T> { "k" => { overrides } }`.
    //
    // Disambiguation from `specialization_body`:
    //   Both block forms open with `{`.  `keyed_member_block` requires at
    //   least ONE entry (`repeat1`), so an empty `{}` is unambiguously a
    //   `specialization_body` (which uses `repeat`, i.e. zero-or-more).
    //   When the block is non-empty, the first token after `{` determines
    //   the winner: a `string_literal` leads to `keyed_member_block`; an
    //   identifier or member-keyword leads to `specialization_body`.
    //   A `conflicts` entry is added only if `tree-sitter generate` reports
    //   an unresolved conflict between the two rules.
    //
    // Scope note: the grammar accepts a keyed block after ANY `structure_name<…>`,
    // not only after `Keyed<…>`.  Restricting the keyed block to the Keyed
    // collection kind is a resolution/compiler concern (PRD task β), mirroring
    // the established pattern where `at <pose>` is grammatically accepted on
    // the collection form but semantically rejected by the compiler (PRD §10).
    keyed_member_block: $ => seq(
      '{',
      repeat1($.keyed_member_entry),
      '}',
    ),

    // A single keyed entry: `"key" => { overrides }`.
    // The `overrides` specialization_body is reused verbatim (PRD §2.2/§9-Q4)
    // so override blocks inside a keyed sub parse identically to a
    // standalone specialization-scope body.
    keyed_member_entry: $ => seq(
      field('key', $.string_literal),
      '=>',
      field('overrides', $.specialization_body),
    ),

    // ── Param assignment (specialization body only) ──────────
    // Bare `name = expr where?` parameter assignments permitted in §8.7.
    // Scoped to specialization_body only — not added to _member — because
    // no existing _member starts with bare `identifier =`, so scoping avoids
    // widening the general member grammar.
    // Related: `connect_param_assignment` (below, line ~600) has the same
    // `name = value` shape but is scoped to connect-body and has no `where`
    // guard.  The distinct names prevent confusion between the two contexts.
    param_assignment: $ => seq(
      field('name', $.identifier),
      '=',
      field('value', $._binding_value),
      optional(field('guard', $.where_clause)),
    ),

    // ── Port ─────────────────────────────────────────────────
    port_declaration: $ => seq(
      optional('priv'),
      'port',
      field('name', $.identifier),
      ':',
      optional(field('direction', $.port_direction_keyword)),
      field('type', $.identifier),
      optional(field('body', $.port_body)),
      optional(field('guard', $.where_clause)),
    ),

    port_direction_keyword: $ => choice('in', 'out', 'bidi'),

    port_body: $ => seq(
      '{',
      repeat(choice(
        $.param_declaration,
        $.let_declaration,
        $.constraint_declaration,
        $.port_direction_setting,
        $.port_frame_setting,
      )),
      '}',
    ),

    port_direction_setting: $ => seq(
      'direction',
      '=',
      field('value', $.port_direction_keyword),
    ),

    port_frame_setting: $ => seq(
      'frame',
      '=',
      field('value', $._expression),
    ),

    // ── Connect ───────────────────────────────────────────────
    connect_statement: $ => seq(
      'connect',
      field('left', $.port_ref),
      field('operator', $.connect_operator),
      field('right', $.port_ref),
      optional(seq(':', field('connector_type', $.identifier))),
      optional(field('body', $.connect_body)),
    ),

    connect_operator: $ => choice('->', '<-', '<->'),

    port_ref: $ => $._expression,

    connect_body: $ => seq(
      '{',
      commaSep(choice(
        $.port_mapping,
        $.connect_param_assignment,
      )),
      '}',
    ),

    port_mapping: $ => seq(
      field('from', $.identifier),
      '->',
      field('to', $.identifier),
    ),

    connect_param_assignment: $ => seq(
      field('name', $.identifier),
      '=',
      field('value', $._binding_value),
    ),

    // ── Chain ─────────────────────────────────────────────────
    chain_statement: $ => seq(
      'chain',
      field('first', $._expression),
      repeat1(seq('->', $._expression)),
    ),

    named_argument_list: $ => seq(
      $.named_argument,
      repeat(seq(',', $.named_argument)),
      optional(','),
    ),

    named_argument: $ => seq(
      field('name', $.identifier),
      ':',
      field('value', $._binding_value),
    ),

    // ── Types ───────────────────────────────────────────────
    // type_expr admits three forms (task 3971 ιₐ adds qualified_type):
    //   - bare identifier:      `Steel`, `T`, `Int`
    //   - parameterized type:   `Box<T>`, `Tensor<2, 3, Force>`
    //   - qualified type:       `Beam::Material`, `T::Material`,
    //                           `Beam::(HasMaterial::Material)` (FORK-G disambiguator)
    //
    // All three share the `identifier` prefix; the lookahead token disambiguates:
    //   '<'  → parameterized_type
    //   '::' → qualified_type
    //   else → bare identifier
    // The existing [$.type_expr, $.parameterized_type] conflict (line 71) is
    // sufficient.  `qualified_type` uses '::' as its second token, which is
    // unambiguous from '<' and any identifier suffix, so tree-sitter does NOT
    // request a new conflict entry for it.  (Confirmed: `tree-sitter generate`
    // runs clean with no new unresolved-conflict errors after adding this rule.)
    // The `$.namespaced_name` arm (task 5495 μ) adds the dotted qualified-ref
    // form `pp.Pulley`.  Placing it here — rather than at each of the 23
    // `$.type_expr` use sites — covers every type position plus `type_arg_list`
    // (`List<pp.Pulley>`) with a single arm.  It is unambiguous against the
    // three arms above: `.` is not `<` (parameterized), not `::` (qualified),
    // and not `(` (function).
    type_expr: $ => choice(
      $.function_type,
      $.parameterized_type,
      $.qualified_type,
      $.namespaced_name,
      $.identifier,
    ),

    // Arrow / function type: `(T) -> U`, `(A, B) -> C`, `() -> U` (task 4595).
    // The leading `(` is unique among the type forms (parameterized=`Name<`,
    // qualified=`Name::`, bare=identifier), so this production is unambiguous
    // and needs no precedence hacks.  Param types are positional `type_expr`
    // children; the return is the only named field (`return_type`), mirroring
    // qualified_type's base/member field discipline so the lowering pass can
    // distinguish the return from the params via child_by_field_name.  The
    // existing `commaSep` helper (grammar.js:8) cleanly supports 0+ params.
    function_type: $ => seq(
      '(',
      commaSep($.type_expr),
      ')',
      '->',
      field('return_type', $.type_expr),
    ),

    // Qualified type-expr: `Beam::Material` or `Beam::(HasMaterial::Material)`.
    // Type-side analogue of value-side `qualified_access` (grammar.js:1312-1329).
    // The parenthesized form encodes the FORK-G trait disambiguator (PRD §3.5 Phase 8).
    //
    // Base is widened to `choice($.identifier, $.parameterized_type)` (task 4601 α)
    // to support applied-base projection: `Coupling<Prismatic>::MotionValue` and
    // `Coupling<Prismatic>::(HasMotion::MotionValue)`.  The widening is controlled:
    // restricting to $.parameterized_type (not full $.type_expr) avoids recursive
    // qualified_type-in-base ambiguity.  `tree-sitter generate` (v0.26.8) runs clean
    // with NO new "Add a conflict" request — the pre-existing conflict
    // [$.type_expr, $.parameterized_type] at grammar.js:107 already covers the
    // shift-`::`-vs-reduce-parameterized_type ambiguity (confirmed by prototype).
    // Bare-base forms (`Beam::Material`, `T::Material`) are byte-identical in the
    // CST: the base still resolves to `(identifier)` since a bare identifier cannot
    // match `$.parameterized_type` (which requires the `<` token).
    qualified_type: $ => seq(
      field('base', choice($.identifier, $.parameterized_type)),
      '::',
      choice(
        field('member', $.identifier),
        seq(
          '(',
          field('trait', $.identifier),
          '::',
          field('member', $.identifier),
          ')',
        ),
      ),
    ),

    // Namespaced (qualified) reference through an import binding: `pp.Pulley`,
    // where `pp` comes from `import parts as pp`.  PRD
    // `docs/prds/v0_6/stdlib-namespace.md` §3.3 NS-Q2 / D-7 (task 5495 μ).
    //
    // ONE shared rule serves BOTH type position (via the `$.type_expr` arm
    // above) and `sub_declaration`'s `structure_name` (all three arms), so the
    // two positions cannot drift.  Expression position deliberately does NOT
    // get a node of this kind: bare `pp.Pulley` is indistinguishable from
    // `self.width` at parse time (the `identifier` rule is a single
    // case-agnostic regex), so it keeps parsing as `member_access` and the
    // resolution phase (task ν) performs the fixup — the same deferral the
    // `Foo.Bar` enum-access form already relies on (resolution-unification D-9).
    // The call form is handled separately by `namespaced_call`.
    //
    // Exactly two segments, and NO `optional(type_args)`: qualified GENERIC
    // types (`pp.Box<T>`) are out of scope for μ.  Adding a `type_args` option
    // here is the one formulation that produces an unresolved LR conflict
    // (`namespaced_name … • '<'`) — verified during planning; do not add it.
    namespaced_name: $ => seq(
      field('binding', $.identifier),
      '.',
      field('name', $.identifier),
    ),

    // A type with type arguments: `Box<T>`, `Map<String, Int>`
    parameterized_type: $ => seq(
      field('name', $.identifier),
      '<',
      field('type_args', $.type_arg_list),
      '>',
    ),

    // type_arg_list: comma-separated list of type arguments. Each element is either
    // a type expression (`Box<T>`, `Vec3<Force>`), an integer literal — required
    // for parametric types like `Tensor<rank, n, quantity>` and `Matrix<m, n, q>` —
    // or an auto type-arg (`auto: Seal`, `auto(free): Seal`).
    // The integer-vs-float / non-negative-integer constraint is enforced at type
    // resolution, not at parse time.
    type_arg_list: $ => seq(
      choice($.type_expr, $.number_literal, $.auto_type_arg),
      repeat(seq(',', choice($.type_expr, $.number_literal, $.auto_type_arg))),
      optional(','),
    ),

    // auto_type_arg: solver-determined type argument with a trait/kind bound.
    // `Bearing<auto: Seal>` and `Bearing<auto(free): Seal>` — the auto_keyword
    // child carries the strict-vs-free flag via its `modifier` field (same
    // mechanism used at param-default position, grammar.js:430-433).
    // The `bound` field is the trait or kind identifier the candidate must
    // satisfy. Composite bounds (`auto: A + B`) and parametric bounds
    // (`auto: Container<T>`) are deferred — start with a bare identifier,
    // widen to `$.trait_bound_list` in a follow-up when the PRD AC criterion
    // 9 work needs it.
    auto_type_arg: $ => seq(
      $.auto_keyword,
      ':',
      field('bound', $.identifier),
    ),

    // Dimensional type expression: supports `*`, `/` binary ops on types.
    // Used in type alias RHS to express dimensional analysis (e.g., `Force / Area`).
    dimensional_type_expr: $ => choice(
      prec.left(1, seq(field('left', $.dimensional_type_expr), field('op', '*'), field('right', $.dimensional_type_expr))),
      prec.left(1, seq(field('left', $.dimensional_type_expr), field('op', '/'), field('right', $.dimensional_type_expr))),
      $.type_expr,
    ),

    // ── Binding-site value ──────────────────────────────────
    // Shared value rule for the five binding-site slots:
    //   param_declaration.default, let_declaration.value,
    //   param_assignment.value, named_argument.value,
    //   connect_param_assignment.value.
    //
    // Admits an `auto_keyword` (solver-delegated value, strict or free)
    // OR any `_expression` (ordinary value expression).
    //
    // Design invariant: `auto_keyword` is intentionally NOT a member of
    // `_expression`, so operand positions (arithmetic, function-call args,
    // constraint bodies, list literals, etc.) reject `auto` as a parse
    // error once the external scanner reservation lands in step-12.
    _binding_value: $ => choice(
      $.auto_keyword,
      $._expression,
    ),

    // ── Expressions ─────────────────────────────────────────
    // Precedence (low → high):
    //  -16: trailing bodies (lambda, quantifier, conditional else) — see TRAILING_BODY_PREC
    //  -15: implies (keyword, right-assoc) — loosest in language
    //  -14: or  (keyword, left-assoc)
    //  -13: and (keyword, left-assoc)
    //  -12: not (keyword, unary prefix)   ─╮ keyword logical-operator band
    //         NOTE: tree-sitter prec is higher=tighter, the INVERSE of spec §16's
    //         "1 (highest) … 15 (lowest)" numbering. Spec levels 12–15 are negated
    //         here so the ordering not(−12) > and(−13) > or(−14) > implies(−15)
    //         matches the spec exactly. The whole band sits below range(0) and the
    //         symbol forms (||=1, &&=2), making keyword ops the outermost layer.
    //         Keyword `not`(−12) is intentionally LOOSER than symbol `!`(7) per
    //         spec §16: `not a == b` → not(a==b), `!a == b` → (!a)==b.
    //   0: range (.., ..<, single-sided)
    //   1: || (or)
    //   2: && (and)
    //   3: ==, != (equality)
    //   4: <, >, <=, >= (comparison)
    //   5: +, - (additive)
    //   6: *, /, % (multiplicative)
    //   7: unary -, ! (unary)
    //   8: ^ exponentiation (right-assoc)
    //   9: postfix index access ([]), qualified access (::)
    //  10: postfix ad-hoc selector (@)
    //  11: postfix member access (.), function call
    //  12: namespaced call (`pp.Pulley()`) — one level above member access so
    //      the `(` SHIFTS into namespaced_call rather than reducing the
    //      `pp.Pulley` prefix to a bare member_access (task 5495 μ)

    _expression: $ => choice(
      $.range_expression,
      $.binary_expression,
      $.unary_expression,
      $.conditional_expression,
      $.match_expression,
      $.lambda_expression,
      $.quantifier_expression,
      $.ad_hoc_selector,
      $.index_access,
      $.trait_method_call,
      $.namespaced_call,
      $.qualified_access,
      $.instance_qualified_access,
      $._primary_expression,
    ),

    // ── Lambda expression ─────────────────────────────────
    // |params| body — body extends as far right as possible (lowest precedence)
    lambda_expression: $ => prec.right(TRAILING_BODY_PREC, seq(
      '|',
      commaSep($.lambda_param),
      '|',
      field('body', $._expression),
    )),

    lambda_param: $ => seq(
      field('name', $.identifier),
      optional(seq(':', field('type', $.type_expr))),
    ),

    // ── Forall statement (member-level) ──────────────────────
    // forall x in collection: connect ...
    // forall x in collection: constraint ...
    // forall x in collection: chain ...
    // Disambiguation: token after ':' must be 'connect', 'constraint', or 'chain'.
    // Reachable only through _member (not through _expression), so there is
    // no GLR conflict with quantifier_expression.
    //
    // Note: collection is $._expression, which syntactically includes
    // quantifier_expression (i.e. a nested forall is valid grammar).
    // Pinned by the 'nested-quantifier collection' corpus test in
    // test/corpus/forall_statement.txt; GLR resolves cleanly because the
    // outer body still requires a leading 'connect', 'chain', or 'constraint'
    // keyword.
    forall_statement: $ => seq(
      'forall',
      field('variable', $.identifier),
      'in',
      field('collection', $._expression),
      ':',
      field('body', choice(
        $.connect_statement,
        $.chain_statement,
        $.constraint_declaration,
        $.constraint_instantiation,
      )),
    ),

    // ── Quantifier expression ─────────────────────────────
    // forall x in collection: predicate
    // exists x in collection: predicate
    quantifier_expression: $ => prec.right(TRAILING_BODY_PREC, seq(
      field('quantifier', choice('forall', 'exists')),
      field('variable', $.identifier),
      'in',
      field('collection', $._expression),
      ':',
      field('predicate', $._expression),
    )),

    // ── Match expression ────────────────────────────────────
    match_expression: $ => prec.right(0, seq(
      'match',
      field('discriminant', $._expression),
      '{',
      seq($.match_arm, repeat(seq(',', $.match_arm)), optional(',')),
      '}',
    )),

    match_arm: $ => seq(
      field('pattern', $.match_pattern),
      '=>',
      field('body', $._expression),
    ),

    match_pattern: $ => choice(
      $.variant_binding_pattern,
      seq($.identifier, repeat(seq('|', $.identifier))),
      '_',
    ),

    // Named-field payload-binding pattern: `Circle { radius: r }` or
    // `Rect { width: w, height: h }`.  The variant name is followed by a
    // brace-delimited, comma-separated list of field_binding entries.
    // A trailing comma is permitted (optional(',')).
    // PRD §4.4 / task β (data-carrying-enums).
    variant_binding_pattern: $ => seq(
      field('variant', $.identifier),
      '{',
      $.field_binding,
      repeat(seq(',', $.field_binding)),
      optional(','),
      '}',
    ),

    // A single `field: binder` pair inside a variant_binding_pattern.
    field_binding: $ => seq(
      field('field', $.identifier),
      ':',
      field('binder', $.identifier),
    ),

    // ── Decl-level match block (B2, tasks 3563 + 3564) ──────────────────────
    // `match <discriminant> { Pattern => sub head : StructName, ... }` reachable
    // from `_member`. Parallel to `match_expression` (grammar.js above) but the
    // arm body is a declaration (sub form), not an expression. Lowering to
    // `MemberDecl::MatchArmDeclGroup` is wired via `lower_match_arm_decl_group`
    // in `crates/reify-syntax/src/ts_parser.rs` (task 3564).
    match_arm_decl_block: $ => seq(
      'match',
      field('discriminant', $._expression),
      '{',
      seq($.match_arm_decl_arm, repeat(seq(',', $.match_arm_decl_arm)), optional(',')),
      '}',
    ),

    match_arm_decl_arm: $ => seq(
      field('pattern', $.match_pattern),
      '=>',
      field('member', $.match_arm_sub_decl),
    ),

    // Restricted arm-body form: `sub head : HexHead`. Audit M-006 (compiler
    // entity.rs:2506-2521) explicitly rejects bodies and where clauses inside
    // match-arm sub decls today, so the grammar matches that constraint. Body
    // form `sub head : T { ... }` is deferred to B3 chain (task 3569).
    match_arm_sub_decl: $ => seq(
      'sub',
      field('name', $.identifier),
      ':',
      field('structure_name', $.identifier),
    ),

    binary_expression: $ => choice(
      // ── Keyword logical-operator band (spec §16 levels 13–15, negated for tree-sitter) ──
      prec.left(-13, seq(field('left', $._expression), field('op', 'and'), field('right', $._expression))),
      prec.left(-14, seq(field('left', $._expression), field('op', 'or'), field('right', $._expression))),
      prec.right(-15, seq(field('left', $._expression), field('op', 'implies'), field('right', $._expression))),
      // ── Symbol logical operators (kept for back-compat; deprecation deferred per PRD §10 Q3) ──
      prec.left(1, seq(field('left', $._expression), field('op', '||'), field('right', $._expression))),
      prec.left(2, seq(field('left', $._expression), field('op', '&&'), field('right', $._expression))),
      prec.left(3, seq(field('left', $._expression), field('op', '=='), field('right', $._expression))),
      prec.left(3, seq(field('left', $._expression), field('op', '!='), field('right', $._expression))),
      prec.left(4, seq(field('left', $._expression), field('op', '>'), field('right', $._expression))),
      prec.left(4, seq(field('left', $._expression), field('op', '<'), field('right', $._expression))),
      prec.left(4, seq(field('left', $._expression), field('op', '>='), field('right', $._expression))),
      prec.left(4, seq(field('left', $._expression), field('op', '<='), field('right', $._expression))),
      prec.left(5, seq(field('left', $._expression), field('op', '+'), field('right', $._expression))),
      prec.left(5, seq(field('left', $._expression), field('op', '-'), field('right', $._expression))),
      prec.left(6, seq(field('left', $._expression), field('op', '*'), field('right', $._expression))),
      prec.left(6, seq(field('left', $._expression), field('op', '/'), field('right', $._expression))),
      prec.left(6, seq(field('left', $._expression), field('op', '%'), field('right', $._expression))),
      // ── Exponentiation (right-associative, prec 8 — tighter than unary (7) and multiplicative (6)) ──
      // PRD §3.3/§4.3: value-level ^ is right-associative; -2^2 = -(2^2), 2*3^2 = 2*(3^2).
      // Disambiguated from unit_expr pow by whitespace: unit_expr uses token.immediate('^')
      // (no whitespace), while this value-level ^ fires in the normal (whitespace-permitted) context.
      prec.right(8, seq(field('left', $._expression), field('op', '^'), field('right', $._expression))),
    ),

    // ── Range expressions ───────────────────────────────────
    // Precedence 0: lower than all other binary operators so that
    // `2mm + 1mm .. 10mm - 1mm` parses as `(2mm+1mm) .. (10mm-1mm)`.
    range_expression: $ => choice(
      // Two-sided inclusive: lower..upper
      prec.left(0, seq(field('lower', $._expression), '..', field('upper', $._expression))),
      // Two-sided exclusive upper: lower..<upper
      prec.left(0, seq(field('lower', $._expression), '..<', field('upper', $._expression))),
      // Single-sided prefix forms: >expr, >=expr, <expr, <=expr
      // op:    named field on anonymous token — accessible via childByFieldName('op').text,
      //        but NOT rendered in the S-expression (tree-sitter's named-node-only convention;
      //        matches binary_expression's op: field treatment).
      // bound: named field for the bound expression — rendered in S-expression as bound: (...).
      // Downstream ζ discriminates single-sided from two-sided by absence of lower/upper fields;
      // presence of 'bound' does not defeat that discriminator.
      prec.left(0, seq(field('op', choice('>', '>=', '<', '<=')), field('bound', $._expression))),
    ),

    unary_expression: $ => choice(
      // ── Keyword logical-operator band (spec §16 level 12, negated for tree-sitter) ──
      prec(-12, seq(field('op', 'not'), field('operand', $._expression))),
      // ── Symbol unary operators (kept for back-compat; `!` deprecation deferred per PRD §10 Q3) ──
      prec(7, seq(field('op', '-'), field('operand', $._expression))),
      prec(7, seq(field('op', '!'), field('operand', $._expression))),
    ),

    conditional_expression: $ => prec.right(TRAILING_BODY_PREC, seq(
      'if',
      field('condition', $._expression),
      'then',
      field('then', $._expression),
      'else',
      field('else', $._expression),
    )),

    _primary_expression: $ => choice(
      $.imaginary_literal,
      $.quantity_literal,
      // alias($._radix_literal, $.number_literal): makes hex/binary literals (0xFF,
      // 0b1010) appear as number_literal nodes in the CST.  number_literal is kept
      // as a plain token() rule so error recovery inserts a MISSING leaf (is_missing=true)
      // rather than a degenerate rule node — preserving task-3725's auto_type_arg
      // span-narrowing behaviour.  The standalone alias here handles expression context
      // (let x = 0xFF); the quantity_literal radix arm handles the unit-suffix case
      // (0xFFmm).
      alias($._radix_literal, $.number_literal),
      $.number_literal,
      $.string_literal,
      $.interpolated_string,
      $.bool_literal,
      $.undef_literal,
      $.function_call,
      $.member_access,
      $.list_literal,
      $.set_literal,
      $.map_literal,
      $.identifier,
      $.parenthesized_expression,
      // Named-field brace construction: `Name { field: value, ... }` (≥1 field).
      // Symmetric with variant_binding_pattern.  Disambiguated from
      // match/where bodies by GLR (see conflicts entry above).
      // PRD §4.4 / task α (data-carrying-enums, step-6).
      $.variant_construction,
    ),

    // ── Variant brace construction ──────────────────────────────
    // `Rect { width: 20mm, height: 10mm }` — named-field variant construction.
    // ≥1 field required (no empty-brace form).  Symmetric with variant_binding_pattern
    // (pattern side) and variant_field_decl (declaration side).
    // PRD §4.4 / task α, F2-a (brace form, Leo-ratified 2026-05-27).
    variant_construction: $ => seq(
      field('name', $.identifier),
      '{',
      $.variant_construction_field,
      repeat(seq(',', $.variant_construction_field)),
      optional(','),
      '}',
    ),

    // A single `field: value` pair inside a variant_construction.
    variant_construction_field: $ => seq(
      field('field', $.identifier),
      ':',
      field('value', $._expression),
    ),

    // Imaginary literal: a decimal/scientific number immediately followed by the
    // lowercase letter `j` with NO whitespace and NO further word characters.
    // Examples: 4.1j, 2j, 1.5e-3j.
    //
    // The scanner's UNIT_EXPR_START block (src/scanner.c) special-cases bare `j`:
    // when the lookahead is `j` and the char AFTER it is NOT a word character
    // [A-Za-z0-9_], the scanner refuses to emit UNIT_EXPR_START, allowing
    // token.immediate('j') to match instead.  Multi-char j-units (`jk`, `joule`)
    // and capital-J (Joule) are unaffected — they fall through to quantity_literal.
    //
    // CST shape: (imaginary_literal value: (number_literal))
    // PRD v0_6 complex-literals-and-stdmath, slice 1, D1 — `j` suffix only (not `i`).
    imaginary_literal: $ => seq(
      field('value', $.number_literal),
      token.immediate('j'),
    ),

    // Quantity literal: number immediately followed by a unit expression (e.g. 80mm, 9.81m/s^2)
    // _unit_expr_start (external scanner) fires only when next char is a unit-start char
    // with no whitespace, enforcing the contiguity invariant from PRD §3.1.
    //
    // Two arms handle radix literals (0xFFmm) and decimal literals (5mm) separately.
    // alias($._radix_literal, $.number_literal) makes the radix prefix appear in the CST
    // as a number_literal node (same as the decimal arm) so callers see a uniform
    // quantity_literal { value: (number_literal), unit: (unit_expr) } structure.
    quantity_literal: $ => choice(
      // Radix arm: 0xFFmm → quantity_literal(value: number_literal "0xFF", unit: unit_expr "mm")
      seq(
        field('value', alias($._radix_literal, $.number_literal)),
        $._unit_expr_start,
        field('unit', $.unit_expr),
      ),
      // Decimal arm: 5mm → quantity_literal(value: number_literal "5", unit: unit_expr "mm")
      seq(
        field('value', $.number_literal),
        $._unit_expr_start,
        field('unit', $.unit_expr),
      ),
    ),

    // Unit expression: composite unit with mul (*), div (/), and pow (^) operators.
    // */  use external scanner tokens (_unit_mul_op, _unit_div_op) that peek one
    // character ahead and only fire when the operator is immediately adjacent AND the
    // next character is a valid unit-start ([A-Za-z_(]).  This prevents `25USD/1kg`
    // from greedily attempting the div arm when `/` is followed by a digit.
    // Both external tokens are aliased to anonymous `*` / `/`, so
    // `child_by_field_name("op")` exposes the operator; U+00B7 lexes as `*`.
    // ^ uses token.immediate to disambiguate from the value-level binary `^` operator in
    // binary_expression (prec.right 8): unit_expr pow fires only when ^ is adjacent (no
    // whitespace), while value-level ^ fires in the normal whitespace-permitted context.
    // PRD §3.2: ^ binds tighter than */; */ are left-associative.
    unit_expr: $ => choice(
      prec.left(1, seq(
        field('left', $.unit_expr),
        field('op', choice(alias($._unit_mul_op, '*'), alias($._unit_div_op, '/'))),
        field('right', $.unit_expr),
      )),
      // NOTE: `field('base', $.unit_expr)` technically allows another pow expression
      // as base (e.g. `m^2^3`), producing Pow(Pow(m,2),3) deterministically (left-to-
      // right, since token.immediate('^') greedy-matches the second ^ immediately after
      // the exponent).  PRD §3.2 does not address nested-pow in unit_expr; this
      // grammar accepts it without ambiguity.  If future PRD revisions restrict pow-base
      // to atoms only, replace `$.unit_expr` here with a narrower hidden rule (_unit_atom:
      // alias(immediate_identifier, unit_name) | paren-unit_expr) and update corpus tests.
      prec(2, seq(
        field('base', $.unit_expr),
        field('op', token.immediate('^')),
        field('exponent', $.unit_exponent),
      )),
      seq(token.immediate('('), $.unit_expr, token.immediate(')')),
      alias($.immediate_identifier, $.unit_name),
    ),

    // Exponent for the unit_expr pow arm: an integer (^2, ^-1) or a rational
    // (^1/2, ^-1/2). token.immediate enforces contiguity with the preceding ^.
    // The token is only valid after the unit-pow ^, so its greedy match makes a
    // contiguous ^p/q ONE rational exponent. The spelling rules this token does
    // not express are PRD docs/prds/unit-expressions.md §3.2.
    unit_exponent: $ => token.immediate(/-?\d+(\/\d+)?/),

    // An identifier that must immediately follow the previous token (no whitespace)
    immediate_identifier: $ => token.immediate(/[a-zA-Z_][a-zA-Z0-9_]*/),

    function_call: $ => prec(11, seq(
      field('name', $.identifier),
      callTail($),
    )),

    // Call through an import binding: `pp.Pulley()`, `pp.compute(1)`
    // (task 5495 μ; PRD docs/prds/v0_6/stdlib-namespace.md §3.3 NS-Q2 / D-7).
    //
    // `prec(12)` sits exactly one level above `member_access`'s `prec.left(11)`
    // so that on `pp.Pulley` followed by `(` the parser SHIFTS the `(` into
    // this rule instead of reducing to a bare `member_access` — see the
    // precedence table above, level 12.
    //
    // The callee is a full `$.member_access`, mirroring the shape the
    // `trait_method_call` rule uses for its `qualified_access` callee.  Two
    // reasons: (1) restricting it to an inline `identifier '.' identifier`
    // collides with `member_access` as a reduce-reduce ambiguity, whereas
    // this generates conflict-free; (2) the callee node is then IDENTICAL to
    // the call-less form, so ν's resolution-phase fixup sees one uniform base.
    //
    // Consequence: a 3+-segment callee (`a.b.c()`) is syntactically accepted
    // here.  Bare full-path qualification is out of scope (D-7 / PRD §9) and is
    // rejected in LOWERING with a specific diagnostic — a far better message
    // than a bare ERROR node, and the user-facing outcome is unchanged in kind
    // (`a.b.c()` is an error before and after μ).
    //
    // `callTail($)` is reused verbatim so the argument syntax cannot drift from
    // `function_call`'s.
    //
    // ITEM-BOUNDARY CONSEQUENCE, measured and pinned rather than left latent.
    // In a body whose repeat has NO separator — `constraint_def_predicate` and
    // `relate_block`'s `relation_member` — greedy shift joins an item ending in
    // `.name` with a following item opening `(`: `constraint def C { a.b ⏎ (x)
    // > 0 }` is ONE predicate, not two. The hazard CLASS predates μ, because
    // `function_call`'s prec 11 already joins a BARE trailing `ident` with a
    // following `(` the same way — so μ widens an accepted trade rather than
    // inventing one — and it stays latent: no committed `.ri` under examples/
    // or tests/prd-gate/fixtures/ has a line ending in `.ident` directly above
    // a line opening with `(`. All three joined readings are pinned in
    // test/corpus/namespaced_ref.txt ("item boundary") and mirrored on the
    // lezer surface in gui/src/__tests__/reifyGrammarQualifiedRef.test.ts.
    namespaced_call: $ => prec(12, seq(
      field('callee', $.member_access),
      callTail($),
    )),

    // `$.auto_seed` is a positional-argument ALTERNATIVE, not a wrapper: an
    // `auto(<expr>)` argument is an ordinary member of the list and keeps its
    // position among the other arguments. It appears in BOTH choices (head and
    // repeat) so `f(auto(1mm), x)` and `f(x, auto(1mm))` are equally admitted.
    //
    // Deliberately NOT added to `_expression` / `_primary_expression` /
    // `_binding_value`: scoping the widening to this one rule is what keeps
    // task 3808's operand-position rejection intact everywhere else. See the
    // `auto_seed` rule for the full partial-reversal rationale and for why the
    // three arms need no `conflicts` entry (disjoint FIRST sets — only
    // `auto_seed` can begin with the external scanner's AUTO_TOKEN).
    argument_list: $ => seq(
      choice($.named_argument, $.auto_seed, $._expression),
      repeat(seq(',', choice($.named_argument, $.auto_seed, $._expression))),
      optional(','),
    ),

    member_access: $ => prec.left(11, seq(
      field('object', $._expression),
      '.',
      field('member', $.identifier),
    )),

    parenthesized_expression: $ => seq('(', $._expression, ')'),

    // ── Collection literals ─────────────────────────────────
    list_literal: $ => seq('[', commaSep($._expression), ']'),

    set_literal: $ => seq('set', '{', commaSep($._expression), '}'),

    map_literal: $ => seq('map', '{', commaSep($.map_entry), '}'),

    map_entry: $ => seq(
      field('key', $._expression),
      '=>',
      field('value', $._expression),
    ),

    // ── Ad-hoc port selector ────────────────────────────────
    // expr @ ident(args) — selects a port on a substructure using a named selector
    // Binds tighter than index_access (prec 9) but looser than member_access (prec 11)
    // The `@` must be on its base's line; an `@` that begins a line is an annotation.
    ad_hoc_selector: $ => prec.left(10, seq(
      field('base', $._expression),
      alias($._selector_at, '@'),
      field('selector', $.identifier),
      callTail($),
    )),

    // ── Index access ────────────────────────────────────────
    index_access: $ => prec.left(9, seq(
      field('object', $._expression),
      '[',
      field('index', $._expression),
      ']',
    )),

    // ── Qualified access ─────────────────────────────────────
    // Foo::bar — qualified name access (e.g. module/type member lookup)
    qualified_access: $ => prec.left(9, seq(
      field('qualifier', $._expression),
      '::',
      field('member', $.identifier),
    )),

    // obj.(Foo::bar) — instance-qualified access (e.g. trait-qualified method call)
    // Inner 'qualified' field accepts any expression; lowering validates it's a
    // qualified_access and emits a specific diagnostic if not.
    instance_qualified_access: $ => prec.left(9, seq(
      field('object', $._expression),
      '.',
      '(',
      field('qualified', $._expression),
      ')',
    )),

    // Trait::fn(args) or obj.(Trait::fn)(args) — callable qualified path
    trait_method_call: $ => prec(11, seq(
      field('callee', choice($.qualified_access, $.instance_qualified_access)),
      callTail($),
    )),

    // ── Literals ────────────────────────────────────────────
    //
    // number_literal is kept as a PLAIN token() (not a choice) so that
    // tree-sitter's error recovery inserts a MISSING leaf node rather than a
    // degenerate rule node.  A plain-token MISSING node has is_missing()=true
    // which is detectable by first_error_or_missing_descendant; a choice-rule
    // MISSING node gets has_error()=true but is_missing()=false with no children
    // — invisible to that function — and breaks task-3725's auto_type_arg
    // span-narrowing test.
    //
    // Radix literals (hex/binary) are integrated via alias($._radix_literal,
    // $.number_literal) at each call site (_primary_expression and
    // quantity_literal) so they appear as number_literal in the CST without
    // modifying this token rule.
    number_literal: $ => token(/\d(_?\d)*(\.\d(_?\d)*)?([eE][+-]?\d(_?\d)*)?/),

    // Plain (brace-free) string literal — kept as an atomic token for the fast
    // path.  The char class is narrowed from /[^"\\]/ to /[^"\\{}]/ so that any
    // unescaped brace (`{` or `}`) makes this token fail and the parser falls
    // through to `interpolated_string`.  Escaped braces (`\{`, `\}`) are still
    // handled by the `seq('\\', /./)` arm, so `"a\{b\}"` still matches here.
    // REGRESSION SAFETY: a grep of all .ri files and corpus fixtures found ZERO
    // string literals containing a bare brace, so the narrowing causes zero CST
    // churn for the existing corpus (PRD §4.8 fast-path premise).
    string_literal: $ => token(seq(
      '"',
      repeat(choice(
        /[^"\\{}]/,
        seq('\\', /./),
      )),
      '"',
    )),

    // Interpolated string: `"hello {name}!"` — produced by the external scanner
    // (scanner.c STRING_CONTENT block) and used by lower_interpolated_string in
    // reify-syntax.  The grammar task α; render-then-concat fold is deferred to γ.
    //
    // A string reaches this rule only when it contains at least one unescaped
    // `{` or `}` that caused the `string_literal` token() to fail.  Doubled
    // braces `{{`/`}}` are content (the scanner consumes them as a unit); a
    // single `{` stops the content-run and starts an `interpolation` hole.
    interpolated_string: $ => seq(
      '"',
      repeat(choice(
        // Alias hides the internal `_string_content` name; the CST node is
        // `string_chunk` so it matches the corpus fixtures and lowering dispatch.
        alias($._string_content, $.string_chunk),
        $.interpolation,
      )),
      '"',
    ),

    // An expression hole inside an interpolated string: `{expr}`.
    // `$._expression` is reused directly — holes are full expressions (PRD §4.4).
    // Empty `{}` is a parse error for free (no `$._expression` can match nothing).
    interpolation: $ => seq(
      '{',
      field('expr', $._expression),
      '}',
    ),

    bool_literal: $ => choice('true', 'false'),

    // Undef literal: first-class `undef` expression token (task γ, §5.12).
    // Plain string token — beats same-length identifier by tree-sitter lexer
    // rule #2 (string token wins over regex of equal length).  Only reserves
    // `undef` where grammatically valid (expression positions via
    // _primary_expression); `param undef : Length` still parses `undef` as an
    // identifier NAME.
    undef_literal: $ => 'undef',

    identifier: $ => /[a-zA-Z_][a-zA-Z0-9_]*/,

    // ── Pragma ──────────────────────────────────────────────
    // `#optimize` or `#config(level=3, name="test")`
    // '#' must be immediately followed by the name (no whitespace allowed).
    pragma: $ => seq(
      '#',
      field('name', alias($.immediate_identifier, $.identifier)),
      optional(seq('(', commaSep($.pragma_arg), ')')),
    ),

    // A pragma argument: either `key=value` or a bare value.
    pragma_arg: $ => choice(
      seq(field('key', $.identifier), '=', field('value', $._pragma_value)),
      field('value', $._pragma_value),
    ),

    // Pragma values are restricted to compile-time constants.
    _pragma_value: $ => choice(
      $.quantity_literal,
      $.number_literal,
      $.string_literal,
      $.bool_literal,
      $.identifier,
    ),

    // ── Annotation ──────────────────────────────────────────
    // `@test` or `@deprecated("use NewS")` — attaches to the next declaration.
    // '@' must be immediately followed by the name (no whitespace allowed).
    annotation: $ => seq(
      '@',
      field('name', alias($.immediate_identifier, $.identifier)),
      optional(seq('(', commaSep($._expression), ')')),
    ),

    // ── Comments ────────────────────────────────────────────
    line_comment: $ => token(seq('//', /.*/)),

    block_comment: $ => token(seq(
      '/*',
      /[^*]*\*+([^/*][^*]*\*+)*/,
      '/',
    )),
  },
});
