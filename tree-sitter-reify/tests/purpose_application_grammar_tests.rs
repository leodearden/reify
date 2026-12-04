//! Grammar (CST-level) tests for the member line `purpose Name(args)`, which
//! applies a purpose to the entity it is written in (PRD
//! `docs/prds/instances-on-the-core.md`, decision D2; task γ₁).
//!
//! The line is a `purpose_application` member wherever a member list is
//! written: structure and occurrence bodies, both arms of a `where` block, a
//! sub's braces and a keyed entry's overrides, a purpose's body, a trait's
//! body. Its arguments are a call's arguments (`callTail`), and an optional
//! trailing `where` is its guard.
//!
//! Every positive case pins the node's shape as well as the absence of
//! ERROR/MISSING nodes: an error count alone says nothing about which reading
//! the grammar chose.

use tree_sitter::{Node, Parser, Tree};
use tree_sitter_reify::language;

fn make_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&language().into())
        .expect("Error loading Reify grammar");
    parser
}

fn parse(source: &str) -> Tree {
    make_parser().parse(source, None).expect("parse failed")
}

fn collect_kinds(node: Node) -> Vec<String> {
    let mut kinds = vec![node.kind().to_string()];
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        kinds.extend(collect_kinds(child));
    }
    kinds
}

fn nodes_of_kind<'t>(node: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut found = Vec::new();
    if node.kind() == kind {
        found.push(node);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        found.extend(nodes_of_kind(child, kind));
    }
    found
}

fn text<'s>(node: Node, source: &'s str) -> &'s str {
    node.utf8_text(source.as_bytes()).expect("utf8 source")
}

fn assert_parses_clean(label: &str, source: &str) {
    let tree = parse(source);
    let root = tree.root_node();
    let bad: Vec<String> = collect_kinds(root)
        .into_iter()
        .filter(|k| k == "ERROR" || k == "MISSING")
        .collect();
    assert!(
        !root.has_error() && bad.is_empty(),
        "{label}: expected 0 ERROR/MISSING nodes, got {bad:?}\n{}",
        root.to_sexp()
    );
}

fn assert_has_error(label: &str, source: &str) {
    let tree = parse(source);
    assert!(
        tree.root_node().has_error(),
        "{label}: expected the parse to ERROR, but it parsed cleanly.\n{}",
        tree.root_node().to_sexp()
    );
}

/// Parse `source` cleanly and return its one `purpose_application` node,
/// asserting that its text is exactly `line`.
fn the_application<'t>(label: &str, tree: &'t Tree, source: &str, line: &str) -> Node<'t> {
    assert_parses_clean(label, source);
    let applications = nodes_of_kind(tree.root_node(), "purpose_application");
    assert_eq!(
        applications.len(),
        1,
        "{label}: expected exactly one purpose_application\n{}",
        tree.root_node().to_sexp()
    );
    let application = applications[0];
    assert_eq!(text(application, source), line, "{label}: node text");
    application
}

fn parent_kind(node: Node) -> String {
    node.parent()
        .expect("a member has a parent")
        .kind()
        .to_string()
}

fn argument_kinds(application: Node) -> Vec<String> {
    let mut cursor = application.walk();
    let Some(arguments) = application
        .children(&mut cursor)
        .find(|child| child.kind() == "argument_list")
    else {
        return Vec::new();
    };
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .map(|argument| argument.kind().to_string())
        .collect()
}

fn argument_texts<'s>(application: Node, source: &'s str) -> Vec<&'s str> {
    let mut cursor = application.walk();
    let Some(arguments) = application
        .children(&mut cursor)
        .find(|child| child.kind() == "argument_list")
    else {
        return Vec::new();
    };
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .map(|argument| text(argument, source))
        .collect()
}

const LINE: &str = "purpose robust(self)";

#[test]
fn the_line_is_a_member_of_a_structure_and_an_occurrence_body() {
    for (label, source, parent) in [
        (
            "structure body",
            "structure def Rig {\n  purpose robust(self)\n}\n",
            "structure_definition",
        ),
        (
            "occurrence body",
            "occurrence def Run {\n  purpose robust(self)\n}\n",
            "occurrence_definition",
        ),
    ] {
        let tree = parse(source);
        let application = the_application(label, &tree, source, LINE);
        assert_eq!(parent_kind(application), parent, "{label}");
    }
}

#[test]
fn the_line_is_a_member_of_both_arms_of_a_where_block() {
    let where_arm = "structure def Rig {\n  param thick : Bool = true\n  where thick {\n    purpose robust(self)\n  }\n}\n";
    let tree = parse(where_arm);
    let application = the_application("where arm", &tree, where_arm, LINE);
    assert_eq!(parent_kind(application), "guarded_block");

    let else_arm = "structure def Rig {\n  param thick : Bool = true\n  where thick {\n    param a : Real = 1\n  } else {\n    purpose robust(self)\n  }\n}\n";
    let tree = parse(else_arm);
    let application = the_application("else arm", &tree, else_arm, LINE);
    let block = application.parent().expect("parent");
    assert_eq!(block.kind(), "guarded_block");
    let mut cursor = block.walk();
    let else_keyword = block
        .children(&mut cursor)
        .find(|child| child.kind() == "else")
        .expect("the guarded block has an else arm");
    assert!(
        application.start_byte() > else_keyword.end_byte(),
        "the application is in the else arm"
    );
}

#[test]
fn the_line_is_a_member_of_a_subs_braces_and_a_keyed_entry() {
    let braces = "structure def Rig {\n  sub b : Bracket { purpose robust(self) }\n}\n";
    let tree = parse(braces);
    let application = the_application("sub braces", &tree, braces, LINE);
    let body = application.parent().expect("parent");
    assert_eq!(body.kind(), "specialization_body");
    assert_eq!(parent_kind(body), "sub_declaration");

    let keyed =
        "structure def Rig {\n  sub bs : Keyed<Bracket> { \"k\" => { purpose robust(self) } }\n}\n";
    let tree = parse(keyed);
    let application = the_application("keyed entry", &tree, keyed, LINE);
    let body = application.parent().expect("parent");
    assert_eq!(body.kind(), "specialization_body");
    assert_eq!(parent_kind(body), "keyed_member_entry");
}

#[test]
fn the_line_is_a_member_of_a_purpose_body_and_a_trait_body() {
    let purpose_body = "purpose outer(subject : Structure) {\n  purpose robust(subject)\n}\n";
    let tree = parse(purpose_body);
    let application = the_application(
        "purpose body",
        &tree,
        purpose_body,
        "purpose robust(subject)",
    );
    let member = application.parent().expect("parent");
    assert_eq!(member.kind(), "purpose_member");
    assert_eq!(parent_kind(member), "purpose_declaration");

    let trait_body = "trait T {\n  param t : Length\n  purpose robust(self)\n}\n";
    let tree = parse(trait_body);
    let application = the_application("trait body", &tree, trait_body, LINE);
    let member = application.parent().expect("parent");
    assert_eq!(member.kind(), "trait_member");
    assert_eq!(parent_kind(member), "trait_declaration");
}

#[test]
fn the_line_is_a_member_of_a_structure_nested_in_a_purpose() {
    let source = "purpose outer(subject : Structure) {\n  structure def Inner {\n    purpose robust(self)\n  }\n}\n";
    let tree = parse(source);
    let application = the_application("nested structure", &tree, source, LINE);
    let structure = application.parent().expect("parent");
    assert_eq!(structure.kind(), "structure_definition");
    assert_eq!(parent_kind(structure), "purpose_member");
}

#[test]
fn the_name_field_is_the_purposes_identifier() {
    let source = "structure def Rig {\n  purpose robust(self)\n}\n";
    let tree = parse(source);
    let application = the_application("name", &tree, source, LINE);
    let name = application
        .child_by_field_name("name")
        .expect("a name field");
    assert_eq!(name.kind(), "identifier");
    assert_eq!(text(name, source), "robust");
    assert!(application.child_by_field_name("guard").is_none());
}

#[test]
fn the_arguments_are_a_calls_arguments() {
    for (line, kinds, texts) in [
        ("purpose robust(self)", vec!["identifier"], vec!["self"]),
        (
            "purpose robust(self.bracket)",
            vec!["member_access"],
            vec!["self.bracket"],
        ),
        (
            "purpose robust(self.frame.bracket)",
            vec!["member_access"],
            vec!["self.frame.bracket"],
        ),
        (
            "purpose robust(self.vents[2])",
            vec!["index_access"],
            vec!["self.vents[2]"],
        ),
        (
            "purpose thin_below(subject: self.b, limit: 6mm)",
            vec!["named_argument", "named_argument"],
            vec!["subject: self.b", "limit: 6mm"],
        ),
        (
            "purpose thin_below(self.b, limit: 6mm)",
            vec!["member_access", "named_argument"],
            vec!["self.b", "limit: 6mm"],
        ),
        ("purpose impossible()", vec![], vec![]),
    ] {
        let source = format!("structure def Rig {{\n  {line}\n}}\n");
        let tree = parse(&source);
        let application = the_application(line, &tree, &source, line);
        assert_eq!(argument_kinds(application), kinds, "{line}: argument kinds");
        assert_eq!(
            argument_texts(application, &source),
            texts,
            "{line}: argument texts"
        );
    }
}

#[test]
fn a_trailing_where_is_the_guard() {
    let line = "purpose quiet(self.fan) where needs_fan";
    let source = format!("structure def Rig {{\n  param needs_fan : Bool = true\n  {line}\n}}\n");
    let tree = parse(&source);
    let application = the_application("guard", &tree, &source, line);
    let guard = application
        .child_by_field_name("guard")
        .expect("a guard field");
    assert_eq!(guard.kind(), "where_clause");
    let condition = guard
        .child_by_field_name("condition")
        .expect("a condition field");
    assert_eq!(condition.kind(), "identifier");
    assert_eq!(text(condition, &source), "needs_fan");
}

#[test]
fn a_where_block_on_the_next_line_is_its_own_member() {
    let source = "structure def Rig {\n  param thick : Bool = true\n  purpose robust(self)\n  where thick { let x = 1 }\n}\n";
    let tree = parse(source);
    let application = the_application("GLR split", &tree, source, LINE);
    assert!(application.child_by_field_name("guard").is_none());
    let next = application
        .next_named_sibling()
        .expect("a member follows the application");
    assert_eq!(next.kind(), "guarded_block");
    assert_eq!(next.parent(), application.parent());
}

#[test]
fn a_let_on_the_line_before_stays_its_own_member() {
    let source = "structure def Rig {\n  let t = 5\n  purpose robust(self)\n}\n";
    let tree = parse(source);
    let application = the_application("line boundary", &tree, source, LINE);
    let previous = application
        .prev_named_sibling()
        .expect("a member precedes the application");
    assert_eq!(previous.kind(), "let_declaration");
    assert_eq!(text(previous, source), "let t = 5");
    assert_eq!(previous.parent(), application.parent());
}

#[test]
fn the_declaration_is_still_the_declaration() {
    let source = "purpose P(subject : Structure) { constraint subject.t > 1mm }\n";
    assert_parses_clean("declaration", source);
    let tree = parse(source);
    let root = tree.root_node();
    assert_eq!(nodes_of_kind(root, "purpose_declaration").len(), 1);
    assert!(nodes_of_kind(root, "purpose_application").is_empty());
}

#[test]
fn the_line_is_not_a_declaration_and_a_declaration_is_not_a_member() {
    assert_has_error("bodiless line at top level", "purpose robust(self)\n");
    assert_has_error(
        "declaration with a body written as a member",
        "structure def S {\n  purpose p(s : Structure) { }\n}\n",
    );
}

#[test]
fn purpose_stays_usable_as_a_binding_name() {
    let probe = "structure S {\n    param purpose: Real = 1\n    let u0 = purpose\n    let u1 = purpose + 1\n    let u2 = 1 + purpose\n    let u3 = max(purpose, 2)\n    let u4 = [purpose, 1]\n    constraint purpose > 0\n}\n";
    assert_parses_clean("keyword binding probe", probe);
    let tree = parse(probe);
    assert!(nodes_of_kind(tree.root_node(), "purpose_application").is_empty());
}

#[test]
fn assigning_purpose_in_a_subs_braces_no_longer_parses() {
    assert_has_error(
        "D2's accepted cost",
        "structure def S {\n  sub b : Bracket { purpose = 5mm }\n}\n",
    );
}

// ── Corpus conformance: `test/corpus/purpose_application.txt` ──────────────
//
// The reader is a verbatim copy of the one in `sketch_grammar_tests.rs`, kept
// faithful so the copies can be diffed and folded into one shared helper.

/// One `tree-sitter test` corpus case: name, source, expected S-expression.
struct CorpusCase {
    name: String,
    source: String,
    expected_sexp: String,
}

/// True when `line` is a corpus rule line — three or more repetitions of `c`
/// and nothing else.
fn is_rule_line(line: &str, c: char) -> bool {
    let t = line.trim_end();
    t.len() >= 3 && t.chars().all(|ch| ch == c)
}

/// True when a `=` header block starts at `i` (`===` / name / `===`).
fn is_header_start(lines: &[&str], i: usize) -> bool {
    is_rule_line(lines[i], '=') && i + 2 < lines.len() && is_rule_line(lines[i + 2], '=')
}

/// Parse the `tree-sitter test` corpus format into cases, asserting on
/// anything malformed rather than skipping it. Leading `;` comment lines
/// before the first header are ignored, as `tree-sitter test` ignores them.
fn parse_corpus(text: &str) -> Vec<CorpusCase> {
    let lines: Vec<&str> = text.lines().collect();
    let mut cases = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !is_header_start(&lines, i) {
            i += 1;
            continue;
        }
        let name = lines[i + 1].trim().to_string();
        let mut j = i + 3;
        let mut source = String::new();
        while j < lines.len() && !is_rule_line(lines[j], '-') {
            source.push_str(lines[j]);
            source.push('\n');
            j += 1;
        }
        assert!(
            j < lines.len(),
            "corpus case `{name}` has no `---` divider between source and \
             expected S-expression"
        );
        j += 1; // consume the `---` divider
        let mut expected_sexp = String::new();
        while j < lines.len() && !is_header_start(&lines, j) {
            expected_sexp.push_str(lines[j]);
            expected_sexp.push('\n');
            j += 1;
        }
        assert!(
            !source.trim().is_empty(),
            "corpus case `{name}` has an empty source block"
        );
        assert!(
            !expected_sexp.trim().is_empty(),
            "corpus case `{name}` has an empty expected S-expression block"
        );
        cases.push(CorpusCase {
            name,
            source,
            expected_sexp,
        });
        i = j;
    }
    cases
}

/// Collapse all whitespace runs to single spaces so a multi-line corpus
/// S-expression compares equal to `Node::to_sexp()`'s single-line form.
fn normalize_sexp(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn corpus_cases_match_the_live_parser() {
    const CORPUS: &str = include_str!("../test/corpus/purpose_application.txt");
    let cases = parse_corpus(CORPUS);
    assert_eq!(
        cases.len(),
        4,
        "expected 4 corpus cases in test/corpus/purpose_application.txt \
         (structure body with a guard, a sub's braces, a purpose body, a \
         trait body), got {}: {:?}",
        cases.len(),
        cases.iter().map(|c| &c.name).collect::<Vec<_>>()
    );

    for case in &cases {
        let label = format!("corpus case `{}`", case.name);
        assert_parses_clean(&label, &case.source);
        let actual = normalize_sexp(&parse(&case.source).root_node().to_sexp());
        let expected = normalize_sexp(&case.expected_sexp);
        assert_eq!(
            actual, expected,
            "{label}: the corpus S-expression has drifted from the live parser.\n\
             expected (from the corpus file):\n{expected}\n\
             actual (from the grammar):\n{actual}"
        );
    }
}
