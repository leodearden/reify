//! INV-SF-7 `parse-is-value-faithful` (docs/legibility/design-invariants.md), safety half, at
//! the public seam: whenever the Rust tree-sitter CST of a source has an ERROR or MISSING
//! node, `reify_syntax::parse(..).errors` is non-empty, with an error located at the fault
//! (docs/prds/v0_6/syntax-lowering-contract.md D1, D2).
//!
//! The CST is read only to check each case's premise, so a stale case reds as a stale case
//! rather than passing or failing for the wrong reason. Sources are inlined: a fixture is
//! named by its stem only.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use reify_ast::ParsedModule;
use reify_core::ModulePath;
use reify_test_support::workspace_root::workspace_root;
use tree_sitter::Node;

fn parse(source: &str) -> ParsedModule {
    reify_syntax::parse(source, ModulePath::single("fault_backstop_test"))
}

fn with_cst<R>(source: &str, f: impl FnOnce(Node<'_>) -> R) -> R {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_reify::language().into())
        .expect("Error loading Reify grammar");
    let tree = parser
        .parse(source, None)
        .expect("tree-sitter returned no tree");
    f(tree.root_node())
}

fn cst_has_error(source: &str) -> bool {
    with_cst(source, |root| root.has_error())
}

/// Does some ERROR or MISSING node strictly below `root` contain `offset`, inclusive at both
/// ends so a zero-width MISSING node counts? The root is excluded: an ERROR root covers every
/// offset, so counting it would make every row of an ERROR-root source look current.
fn fault_node_covers(root: Node<'_>, offset: usize) -> bool {
    let mut cursor = root.walk();
    let mut pending: Vec<_> = root.children(&mut cursor).collect();
    while let Some(node) = pending.pop() {
        // A lexer ERROR leaf has error cost 0, so `has_error()` alone would prune it.
        if !(node.has_error() || node.is_error() || node.is_missing()) {
            continue;
        }
        if (node.is_error() || node.is_missing())
            && node.start_byte() <= offset
            && offset <= node.end_byte()
        {
            return true;
        }
        let mut cursor = node.walk();
        pending.extend(node.children(&mut cursor));
    }
    false
}

// ── The tree-sitter corpus ──────────────────────────────────────────────────

/// One entry of a `tree-sitter-reify/test/corpus/*.txt` file.
struct CorpusEntry {
    file: String,
    name: String,
    source: String,
    /// The expected tree (tree-sitter CLI output) has an `(ERROR` or `(MISSING` node.
    expects_fault: bool,
}

impl CorpusEntry {
    fn label(&self) -> String {
        format!("{}: {}", self.file, self.name)
    }
}

fn is_rule(line: &str, ch: char) -> bool {
    line.len() >= 3 && line.chars().all(|c| c == ch)
}

/// The lines before the next `ch` rule, consuming the rule, and whether one was found.
fn take_through_rule<'t>(
    lines: &mut impl Iterator<Item = &'t str>,
    ch: char,
) -> (Vec<&'t str>, bool) {
    let mut taken = Vec::new();
    for line in lines.by_ref() {
        if is_rule(line, ch) {
            return (taken, true);
        }
        taken.push(line);
    }
    (taken, false)
}

/// Each entry is an `=` rule, its name line(s), an `=` rule, the source, a `-` rule, and the
/// expected tree up to the next entry's opening `=` rule. Leading `;` comments are skipped,
/// and `;` lines inside an expected tree are comments, not tree.
fn parse_corpus_file(file: &str, text: &str) -> Vec<CorpusEntry> {
    let mut lines = text.lines().skip_while(|line| !is_rule(line, '='));
    let mut entries = Vec::new();
    if lines.next().is_none() {
        return entries;
    }
    loop {
        let (name, closed) = take_through_rule(&mut lines, '=');
        assert!(closed, "{file}: entry {name:?} has no closing `=` rule");
        let (source, closed) = take_through_rule(&mut lines, '-');
        assert!(
            closed,
            "{file}: entry {name:?} has no `-` rule after its source"
        );
        let (tree, more) = take_through_rule(&mut lines, '=');
        let expects_fault = tree
            .iter()
            .filter(|line| !line.starts_with(';'))
            .any(|line| line.contains("(ERROR") || line.contains("(MISSING"));
        entries.push(CorpusEntry {
            file: file.to_string(),
            name: name.join(" "),
            source: source.join("\n").trim_matches('\n').to_string(),
            expects_fault,
        });
        if !more {
            return entries;
        }
    }
}

fn corpus_fault_entries() -> Vec<CorpusEntry> {
    let dir = workspace_root().join("tree-sitter-reify/test/corpus");
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.expect("corpus directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
        .collect();
    paths.sort();
    paths
        .iter()
        .flat_map(|path| {
            let text = fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            let file = path.file_name().expect("file name").to_string_lossy();
            parse_corpus_file(&file, &text)
        })
        .filter(|entry| entry.expects_fault)
        .collect()
}

#[test]
fn corpus_has_enough_fault_entries_to_test_anything() {
    let count = corpus_fault_entries().len();
    assert!(
        count >= 8,
        "found {count} corpus entries with an ERROR/MISSING expected tree, expected at least 8: \
         the corpus reader has probably stopped recognising entries",
    );
}

#[test]
fn corpus_fault_entries_fault_in_the_rust_runtime() {
    let divergent: Vec<String> = corpus_fault_entries()
        .iter()
        .filter(|entry| !cst_has_error(&entry.source))
        .map(CorpusEntry::label)
        .collect();
    assert!(
        divergent.is_empty(),
        "runtime disagrees with corpus (corpus trees are tree-sitter CLI output): these entries \
         expect a fault, but their Rust tree is clean: {divergent:#?}",
    );
}

#[test]
fn corpus_fault_entries_yield_parse_errors() {
    let silent: Vec<String> = corpus_fault_entries()
        .iter()
        .filter(|entry| cst_has_error(&entry.source) && parse(&entry.source).errors.is_empty())
        .map(CorpusEntry::label)
        .collect();
    assert!(
        silent.is_empty(),
        "these corpus entries have a CST fault but parse with no error: {silent:#?}",
    );
}

// ── Probes ──────────────────────────────────────────────────────────────────

/// A source with a CST fault at byte `fault_at`, which `parse` must report there.
struct Probe {
    origin: &'static str,
    source: &'static str,
    fault_at: usize,
    /// The exact error count, for a source whose fault the lowering already reports itself:
    /// the backstop must not add a second error for it.
    exact_errors: Option<usize>,
}

const SLC_ROOT_ERROR: &str =
    "param purpose field purpose occurrence enum : derived <\nstructure S { param a : Real = 1 }\n";

const ROOT_ERROR_7810: &str = "structure S {\n  param x: Real = 1\n  constraint x > 0 ) (\n    x < 10mm\n    x != 3mm ( (\n  let d = 1\n}\n";

const fn probe(origin: &'static str, source: &'static str, fault_at: usize) -> Probe {
    Probe {
        origin,
        source,
        fault_at,
        exact_errors: None,
    }
}

const fn probe_exact(origin: &'static str, source: &'static str, fault_at: usize) -> Probe {
    Probe {
        origin,
        source,
        fault_at,
        exact_errors: Some(1),
    }
}

const PROBES: &[Probe] = &[
    probe(
        "slc_purpose_param_missing (#8080)",
        "purpose P(x: ) { }\n",
        12,
    ),
    probe(
        "slc_purpose_body_error",
        "purpose P(x: Real) { param y: }\n",
        21,
    ),
    probe(
        "slc_trait_body_port",
        "trait T { param a : Length\n port p : out T }\n",
        33,
    ),
    probe(
        "slc_struct_header_fault",
        "structure S<T: > { param a : Real = 1 }\n",
        13,
    ),
    probe(
        "slc_annotation_arg_fault",
        "@foo(1 +)\nstructure S { param a : Real = 1 }\n",
        8,
    ),
    probe(
        "slc_field_analytical_fault (fk-653f242d7f93)",
        "field def F : Length -> Real { source = analytical { 1 + } }\n",
        56,
    ),
    probe(
        "slc_field_imported_fault",
        "field def F : Length -> Real { source = imported { path = \"a.vdb\" format = } }\n",
        74,
    ),
    probe("slc_root_error", SLC_ROOT_ERROR, 0),
    probe("#7810 root-ERROR fixture", ROOT_ERROR_7810, 47),
    probe(
        "decl_passes_purpose_body_sub_swallowed",
        "structure Plate {\n    param t : Length = 2mm\n}\n\npurpose Stiff(p: Plate) {\n    sub q = Plate()\n    constraint p.t > 1mm\n}\n",
        78,
    ),
    probe_exact("#8080 control", "purpose P(x: Real) { let y = }", 28),
    probe_exact(
        "#8275 structure type param",
        "structure S<T: > { param x: Real = 1 }",
        13,
    ),
    probe_exact(
        "#8275 structure type param default",
        "structure S<T = > { param x: Real = 1 }",
        14,
    ),
    probe_exact(
        "#8275 structure refinement args",
        "structure S : A<Real { param x: Real = 1 }",
        20,
    ),
    probe_exact(
        "#8275 occurrence type param",
        "occurrence O<T: > { param x: Real = 1 }",
        14,
    ),
    probe_exact(
        "#8275 constraint def type param",
        "constraint def C<T: > { param x: Real\n x > 0 }",
        18,
    ),
    probe_exact(
        "#8275 trait type param",
        "trait T<X: > { param x: Real }",
        9,
    ),
    probe_exact("#8275 trait refinement", "trait T : { param x: Real }", 8),
    probe_exact("#8275 control: enum type param", "enum E<T: > { A }", 8),
    probe_exact(
        "#8275 control: fn type param",
        "fn f<T: >(x: T) -> T { x }",
        6,
    ),
    probe_exact(
        "#8275 control: structure refinement",
        "structure S : { param x: Real = 1 }",
        12,
    ),
    probe(
        "#8081 annotation operand",
        "@foo(1 +)\nstructure S { param x: Real }",
        8,
    ),
    probe(
        "#8081 annotation empty argument",
        "@foo(1,, 2)\nstructure S { param x: Real }",
        6,
    ),
    probe(
        "#8081 pragma empty argument",
        "#version(0.1,,)\nimport a.b",
        12,
    ),
    probe_exact(
        "PRD §7: an attributed child is not doubled",
        "structure S { let y = }",
        21,
    ),
    probe(
        "unclosed body at end of input: the zero-width MISSING `}` after `{`",
        "structure S {\n",
        13,
    ),
];

#[test]
fn probe_table_is_not_vacuous() {
    assert!(
        PROBES.len() >= 20,
        "only {} probe rows; the table should hold at least 20",
        PROBES.len(),
    );
}

#[test]
fn every_probe_reports_a_parse_error_at_its_fault() {
    let mut stale = Vec::new();
    let mut failures = Vec::new();
    for probe in PROBES {
        if !with_cst(probe.source, |root| fault_node_covers(root, probe.fault_at)) {
            stale.push(format!(
                "{}: byte {} lies in no ERROR/MISSING node of {:?}",
                probe.origin, probe.fault_at, probe.source,
            ));
            continue;
        }
        let module = parse(probe.source);
        let located = module.errors.iter().any(|e| {
            (e.span.start as usize) <= probe.fault_at && probe.fault_at <= e.span.end as usize
        });
        let count_ok = probe.exact_errors.is_none_or(|n| module.errors.len() == n);
        if !located || !count_ok {
            failures.push(format!(
                "{}: expected {} error(s) with one at byte {}, got {:?} for {:?}",
                probe.origin,
                probe
                    .exact_errors
                    .map_or_else(|| "≥1".to_string(), |n| n.to_string()),
                probe.fault_at,
                module.render_errors(probe.source),
                probe.source,
            ));
        }
    }
    assert!(
        stale.is_empty(),
        "stale probe rows (the row's premise, not the parser, is wrong): {stale:#?}",
    );
    assert!(
        failures.is_empty(),
        "CST faults not reported at the fault: {failures:#?}",
    );
}

// ── An ERROR root (PRD D2) ──────────────────────────────────────────────────

fn assert_root_is_error(source: &str) {
    assert!(
        with_cst(source, |root| root.is_error()),
        "premise: the Rust CST root of {source:?} is an ERROR",
    );
}

fn unexpected_child_messages(module: &ParsedModule) -> Vec<&str> {
    module
        .errors
        .iter()
        .map(|e| e.message.as_str())
        .filter(|message| message.starts_with("unexpected '"))
        .collect()
}

/// Under an ERROR root the top-level children are recovery debris, not grammar drift, so
/// none of them earns an `unexpected '<kind>' in source file` report of its own.
#[test]
fn root_error_debris_gets_no_unexpected_child_diagnostic() {
    for (origin, source) in [
        ("slc_root_error", SLC_ROOT_ERROR),
        ("#7810 root-ERROR fixture", ROOT_ERROR_7810),
    ] {
        assert_root_is_error(source);
        let module = parse(source);
        assert!(!module.errors.is_empty(), "{origin}: no parse error at all");
        let unexpected = unexpected_child_messages(&module);
        assert!(
            unexpected.is_empty(),
            "{origin}: debris reported as unexpected children: {unexpected:#?}",
        );
    }
}

/// The normal state of a document mid-edit: a well-formed declaration, then one left
/// unclosed at end of input. The well-formed one still lowers, and the single error names
/// the broken construct, not the whole file from line 1.
#[test]
fn a_well_formed_declaration_under_an_error_root_still_lowers_and_the_break_is_located() {
    let source = "structure A { param a : Real = 1 }\nstructure S {\n  param x: Real = 1\n";
    assert_root_is_error(source);
    assert!(
        with_cst(source, |root| {
            let mut cursor = root.walk();
            root.children(&mut cursor).all(|child| !child.has_error())
        }),
        "premise: no root child of {source:?} has a fault",
    );

    let module = parse(source);
    assert!(
        module
            .declarations
            .iter()
            .any(|d| matches!(d, reify_ast::Declaration::Structure(s) if s.name == "A")),
        "the well-formed structure A must still lower, got {:?}",
        module.declarations,
    );
    assert!(
        unexpected_child_messages(&module).is_empty(),
        "debris reported as unexpected children: {:?}",
        module.render_errors(source),
    );
    assert_eq!(
        module.errors.len(),
        1,
        "expected exactly one error, got {:?}",
        module.render_errors(source),
    );
    let broken = source
        .find("structure S")
        .expect("fixture holds `structure S`");
    assert_eq!(
        module.errors[0].span.start as usize,
        broken,
        "the error must start at the broken `structure S`, got {:?}",
        module.render_errors(source),
    );
}

/// The root diagnosis runs after the declarations are dispatched, so a `module` line at the
/// top of such a file is still accepted as the file's module path.
#[test]
fn a_module_declaration_at_the_top_of_an_error_root_file_is_kept() {
    let source = "module a.b\nstructure S {\n  param x: Real = 1\n";
    assert_root_is_error(source);

    let module = parse(source);
    assert_eq!(
        module.declared_module_path,
        Some(ModulePath::from_dotted("a.b").expect("a.b is a module path")),
        "errors: {:?}",
        module.render_errors(source),
    );
    let rendered = module.render_errors(source);
    assert!(
        !rendered.iter().any(|e| e.contains("must be at the top")),
        "the leading module declaration was refused: {rendered:?}",
    );
    assert!(
        unexpected_child_messages(&module).is_empty(),
        "debris reported as unexpected children: {rendered:?}",
    );
}

/// Under an ERROR root, a `module` line that follows recovery debris is not at the top of the
/// file: it is refused, and the file declares no module path.
#[test]
fn a_module_declaration_after_debris_under_an_error_root_is_refused() {
    let source = "x )\nmodule a.b\nstructure S {\n  param x: Real = 1\n";
    assert_root_is_error(source);
    assert!(
        with_cst(source, |root| {
            let first = root.child(0).expect("premise: the root has a child");
            let second = root.child(1).expect("premise: the root has a second child");
            first.is_error() && second.kind() == "module_declaration" && !second.has_error()
        }),
        "premise: an ERROR child, then a clean module_declaration, opens {source:?}",
    );

    let module = parse(source);
    let rendered = module.render_errors(source);
    assert_eq!(
        module.declared_module_path, None,
        "a module path was declared after debris; errors: {rendered:?}",
    );
    assert!(
        !module
            .declarations
            .iter()
            .any(|d| matches!(d, reify_ast::Declaration::Module(_))),
        "a module declaration after debris was kept: {:?}",
        module.declarations,
    );
    assert!(
        rendered
            .iter()
            .any(|e| e.contains("module declaration must be at the top of the file")),
        "the misplaced module declaration was not reported: {rendered:?}",
    );
}

/// The root diagnosis reads only the recovery debris. A declaration that `lower_source_file`
/// dispatched is clean here, so nothing in it may be blamed: its well-formed `let` is not
/// the anchor of a separator report about the break that follows it.
#[test]
fn a_well_formed_function_before_an_error_root_break_is_never_blamed() {
    let source = format!("fn g(a: Int) -> Int {{\n  let b = a;\n  b\n}}\n{ROOT_ERROR_7810}");
    assert_root_is_error(&source);
    let fn_end = with_cst(&source, |root| {
        let first = root.child(0).expect("premise: the root has a child");
        assert!(
            first.kind() == "function_definition" && !first.has_error(),
            "premise: root child 0 is a clean function_definition, got {} (has_error {})",
            first.kind(),
            first.has_error(),
        );
        first.end_byte()
    });

    let module = parse(&source);
    let rendered = module.render_errors(&source);
    assert!(!module.errors.is_empty(), "no parse error at all");
    assert!(
        !module
            .errors
            .iter()
            .any(|e| e.message.contains("missing ';'")),
        "the well-formed fn's `let` was blamed: {rendered:#?}",
    );
    assert!(
        module
            .errors
            .iter()
            .all(|e| e.span.start as usize >= fn_end),
        "an error starts inside the well-formed fn (bytes 0..{fn_end}): {rendered:#?}",
    );
}

/// A faulty declaration under an ERROR root is reported by its own lowering, so the root
/// diagnosis must not report it a second time, and must still locate the construct the file
/// leaves open.
#[test]
fn a_faulty_declaration_under_an_error_root_is_reported_once_and_the_open_construct_too() {
    for source in [
        "structure A { param a : Real = }\nstructure S {\n  param x: Real = 1\n",
        "enum E<T: > { A }\nstructure S {\n  param x: Real = 1\n",
        "trait T : { param x: Real }\nstructure S {\n  param x: Real = 1\n",
    ] {
        assert_root_is_error(source);
        let (d_start, d_end) = with_cst(source, |root| {
            let first = root.child(0).expect("premise: the root has a child");
            assert!(
                !first.is_error() && first.has_error(),
                "premise: root child 0 of {source:?} is a faulty declaration, got {} \
                 (has_error {})",
                first.kind(),
                first.has_error(),
            );
            (first.start_byte(), first.end_byte())
        });

        let module = parse(source);
        let rendered = module.render_errors(source);
        let on_declaration = module
            .errors
            .iter()
            .filter(|e| e.span.start as usize <= d_end && d_start <= e.span.end as usize)
            .count();
        assert_eq!(
            on_declaration, 1,
            "{source:?}: the faulty declaration [{d_start}..{d_end}] must be reported exactly \
             once, got {rendered:#?}",
        );
        let open = source
            .find("structure S")
            .expect("fixture holds `structure S`");
        assert!(
            module.errors.iter().any(|e| e.span.start as usize == open),
            "{source:?}: the construct left open at byte {open} is not located: {rendered:#?}",
        );
    }
}

/// A function left open at the top of the file collapses into the root, so its absorbing
/// `let` is a SIBLING of the ERROR child that holds the fault. One walk over the root's
/// debris still pairs them; diagnosing each ERROR child on its own would not.
#[test]
fn a_function_left_open_at_the_top_of_an_error_root_file_keeps_its_let_anchor() {
    let source = "fn f(i: Int) -> Real {\n  let x0 = cos(0deg)\n  x0 * sgn(i, 0)\n}\nstructure S {\n  param x: Real = 1\n";
    assert_root_is_error(source);
    assert!(
        with_cst(source, |root| {
            let mut cursor = root.walk();
            root.children(&mut cursor)
                .any(|child| child.kind() == "let")
        }),
        "premise: a `let` keyword is a direct child of the root",
    );

    let module = parse(source);
    let let_at = source.find("let x0").expect("fixture holds `let x0`");
    assert!(
        module.errors.iter().any(|e| {
            e.message == "missing ';' after `let` binding in function body"
                && e.span.start as usize == let_at
        }),
        "expected the separator report anchored at `let x0` (byte {let_at}), got {:#?}",
        module.render_errors(source),
    );
}

// ── The backstop under an ERROR root keeps the root diagnosis's budget ──────

/// Mirrors `ts_parser::fault_diagnosis::MAX_DIAGNOSTICS`, which an integration test cannot
/// name: the reports one `ERROR` node may spend before its suppression note.
const MAX_DIAGNOSTICS: usize = 8;

/// An ERROR root's debris is diagnosed once, against one budget. A fault that diagnosis
/// left unreported because the budget was spent must stay unreported: the note says so.
#[test]
fn an_error_root_past_the_cap_reports_nothing_after_its_suppression_note() {
    let source = format!(
        "structure S {{\n  param x: Real = 1\n  constraint x > 0 ) (\n{}  let d = 1\n}}\n",
        "    x != 3mm ( (\n".repeat(15),
    );
    assert_root_is_error(&source);

    let module = parse(&source);
    let rendered = module.render_errors(&source);
    let note = module
        .errors
        .iter()
        .position(|e| e.message.contains("further errors suppressed"))
        .unwrap_or_else(|| panic!("premise: the root diagnosis hits its cap, got {rendered:#?}"));
    assert_eq!(
        note,
        module.errors.len() - 1,
        "an error follows the suppression note: {rendered:#?}",
    );
    assert!(
        module.errors.len() <= MAX_DIAGNOSTICS + 1,
        "the cap must bound the report, got {} errors: {rendered:#?}",
        module.errors.len(),
    );
}

/// The root diagnosis reports at most one fault per row, so the backstop must not add a
/// second report on a row the diagnosis already covered.
#[test]
fn error_root_fixtures_carry_at_most_one_error_per_row() {
    let mut violations = Vec::new();
    for (origin, source) in [
        ("slc_root_error", SLC_ROOT_ERROR),
        ("#7810 root-ERROR fixture", ROOT_ERROR_7810),
    ] {
        assert_root_is_error(source);
        let module = parse(source);
        let mut errors_per_row: BTreeMap<usize, usize> = BTreeMap::new();
        for error in &module.errors {
            let row = source[..error.span.start as usize].matches('\n').count();
            *errors_per_row.entry(row).or_default() += 1;
        }
        let doubled_rows: Vec<usize> = errors_per_row
            .into_iter()
            .filter(|&(_, count)| count > 1)
            .map(|(row, _)| row)
            .collect();
        if !doubled_rows.is_empty() {
            violations.push(format!(
                "{origin}: rows {doubled_rows:?} carry more than one error: {:#?}",
                module.render_errors(source),
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Debris whose fault the root diagnosis attributed to a `let` anchor is covered by that
/// report; re-reporting it by its CST kind names a token rather than the break.
#[test]
fn error_root_debris_the_diagnosis_attributed_is_not_re_reported_by_its_kind() {
    let source = "fn g(a: Int) -> Int {\n  let b = a;\n  b\n}\nfn h(a: Int) -> Int {\n  let c = a\n  c\n}\nstructure S {\n  param x: Real = 1\n";
    assert_root_is_error(source);

    let module = parse(source);
    let rendered = module.render_errors(source);
    let let_c = source.find("let c").expect("fixture holds `let c`");
    assert!(
        module.errors.iter().any(|e| {
            e.message == "missing ';' after `let` binding in function body"
                && e.span.start as usize == let_c
        }),
        "expected the separator report anchored at `let c` (byte {let_c}), got {rendered:#?}",
    );
    assert!(
        !module
            .errors
            .iter()
            .any(|e| e.message.contains("variant construction field")),
        "debris re-reported by its CST kind: {rendered:#?}",
    );
}
