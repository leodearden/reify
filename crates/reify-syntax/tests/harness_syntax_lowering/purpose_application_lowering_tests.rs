//! CST → AST lowering of the member line `purpose Name(args)` (instances-on-the-core
//! γ₁, PRD `docs/prds/instances-on-the-core.md` decision D2).
//!
//! AST-level companion to `tree-sitter-reify/tests/purpose_application_grammar_tests.rs`.
//! The line lowers to `MemberDecl::PurposeApplication` in every member list it can be
//! written in, with its arguments lowered exactly as a constructor call's are.

use reify_ast::*;
use reify_core::{ContentHash, ModulePath};

fn parse_clean(source: &str) -> ParsedModule {
    let module = reify_syntax::parse(source, ModulePath::single("test"));
    assert!(
        module.errors.is_empty(),
        "expected no parse errors: {:?}",
        module.errors
    );
    module
}

fn applications(members: &[MemberDecl]) -> Vec<&PurposeApplicationDecl> {
    members
        .iter()
        .filter_map(|member| match member {
            MemberDecl::PurposeApplication(application) => Some(application),
            _ => None,
        })
        .collect()
}

fn structure<'m>(module: &'m ParsedModule, name: &str) -> &'m StructureDef {
    module
        .declarations
        .iter()
        .find_map(|declaration| match declaration {
            Declaration::Structure(s) if s.name == name => Some(s),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no structure {name}"))
}

fn the_sub<'m>(members: &'m [MemberDecl], name: &str) -> &'m SubDecl {
    members
        .iter()
        .find_map(|member| match member {
            MemberDecl::Sub(sub) if sub.name == name => Some(sub),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no sub {name}"))
}

fn the_guarded_group(members: &[MemberDecl]) -> &GuardedGroupDecl {
    members
        .iter()
        .find_map(|member| match member {
            MemberDecl::GuardedGroup(group) => Some(group),
            _ => None,
        })
        .expect("a guarded group")
}

/// The one application written in a structure `Rig`'s own body as `line`.
fn the_application_in_rig(line: &str) -> PurposeApplicationDecl {
    let source = format!("structure def Rig {{\n  {line}\n}}\n");
    let module = parse_clean(&source);
    let found = applications(&structure(&module, "Rig").members);
    assert_eq!(found.len(), 1, "{line}: one application");
    found[0].clone()
}

fn assert_robust(application: &PurposeApplicationDecl) {
    assert_eq!(application.name, "robust");
}

#[test]
fn a_structure_and_an_occurrence_body_carry_the_line() {
    let module = parse_clean(
        "structure def Rig {\n  purpose robust(self)\n}\noccurrence def Run {\n  purpose robust(self)\n}\n",
    );
    let in_structure = applications(&structure(&module, "Rig").members);
    assert_eq!(in_structure.len(), 1);
    assert_robust(in_structure[0]);
    let Some(Declaration::Occurrence(occurrence)) = module.declarations.get(1) else {
        panic!("expected the occurrence second");
    };
    let in_occurrence = applications(&occurrence.members);
    assert_eq!(in_occurrence.len(), 1);
    assert_robust(in_occurrence[0]);
}

#[test]
fn both_arms_of_a_where_block_carry_the_line() {
    let module = parse_clean(
        "structure def Rig {\n  param thick : Bool = true\n  where thick {\n    purpose robust(self)\n  } else {\n    purpose quiet(self)\n  }\n}\n",
    );
    let group = the_guarded_group(&structure(&module, "Rig").members);
    let in_where = applications(&group.members);
    assert_eq!(in_where.len(), 1);
    assert_robust(in_where[0]);
    let in_else = applications(&group.else_members);
    assert_eq!(in_else.len(), 1);
    assert_eq!(in_else[0].name, "quiet");
}

#[test]
fn a_subs_braces_carry_the_line_beside_an_assignment() {
    let module = parse_clean(
        "structure def Rig {\n  sub bracket : Bracket {\n    t = 6mm\n    purpose robust(self)\n  }\n}\n",
    );
    let sub = the_sub(&structure(&module, "Rig").members, "bracket");
    let body = sub.body.as_ref().expect("the sub has braces");
    let found = applications(body);
    assert_eq!(found.len(), 1);
    assert_robust(found[0]);
    let overridden: Vec<&str> = sub
        .spec_param_overrides
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(overridden, ["t"]);
}

#[test]
fn a_keyed_entry_carries_the_line() {
    let module = parse_clean(
        "structure def Rig {\n  sub vents : Keyed<Vent> {\n    \"intake\" => { purpose robust(self) }\n  }\n}\n",
    );
    let sub = the_sub(&structure(&module, "Rig").members, "vents");
    assert_eq!(sub.keyed_members.len(), 1);
    let found = applications(&sub.keyed_members[0].overrides);
    assert_eq!(found.len(), 1);
    assert_robust(found[0]);
}

#[test]
fn a_purpose_body_and_a_structure_nested_in_it_carry_the_line() {
    let module = parse_clean(
        "purpose outer(subject : Structure) {\n  purpose robust(subject)\n  structure def Inner {\n    purpose robust(self)\n  }\n}\n",
    );
    let Some(Declaration::Purpose(purpose)) = module.declarations.first() else {
        panic!("expected a purpose");
    };
    let in_body = applications(&purpose.members);
    assert_eq!(in_body.len(), 1);
    assert_robust(in_body[0]);
    assert_eq!(purpose.structures.len(), 1);
    let in_nested = applications(&purpose.structures[0].members);
    assert_eq!(in_nested.len(), 1);
    assert_robust(in_nested[0]);
}

#[test]
fn a_trait_body_carries_the_line() {
    let module = parse_clean("trait T {\n  param t : Length\n  purpose robust(self)\n}\n");
    let Some(Declaration::Trait(trait_decl)) = module.declarations.first() else {
        panic!("expected a trait");
    };
    let found = applications(&trait_decl.members);
    assert_eq!(found.len(), 1);
    assert_robust(found[0]);
}

#[test]
fn a_positional_argument_is_lowered_as_in_a_call() {
    let application = the_application_in_rig("purpose robust(self.vents[2])");
    assert_eq!(application.args.len(), 1);
    assert!(
        matches!(application.args[0].kind, ExprKind::IndexAccess { .. }),
        "got {:?}",
        application.args[0].kind
    );
    assert_eq!(application.arg_names, [None]);
}

#[test]
fn named_and_positional_arguments_keep_their_names() {
    let named = the_application_in_rig("purpose thin_below(subject: self.b, limit: 6mm)");
    assert_eq!(named.name, "thin_below");
    assert_eq!(named.args.len(), 2);
    assert_eq!(
        named.arg_names,
        [Some("subject".to_string()), Some("limit".to_string())]
    );

    let positional = the_application_in_rig("purpose thin_below(self.b, 4mm)");
    assert_eq!(positional.args.len(), 2);
    assert_eq!(positional.arg_names, [None, None]);
}

#[test]
fn an_empty_argument_list_is_empty() {
    let application = the_application_in_rig("purpose impossible()");
    assert_eq!(application.name, "impossible");
    assert!(application.args.is_empty());
    assert!(application.arg_names.is_empty());
}

#[test]
fn a_trailing_where_is_the_guard() {
    let guarded = the_application_in_rig("purpose quiet(self.fan) where needs_fan");
    let guard = guarded.where_clause.expect("a guard");
    assert!(
        matches!(&guard.condition.kind, ExprKind::Ident(name) if name == "needs_fan"),
        "got {:?}",
        guard.condition.kind
    );

    let unguarded = the_application_in_rig("purpose quiet(self.fan)");
    assert!(unguarded.where_clause.is_none());
}

#[test]
fn the_span_and_hash_cover_exactly_the_line() {
    let line = "purpose quiet(self.fan) where needs_fan";
    let source = format!("structure def Rig {{\n  {line}\n}}\n");
    let module = parse_clean(&source);
    let found = applications(&structure(&module, "Rig").members);
    let application = found[0];
    let text = &source[application.span.start as usize..application.span.end as usize];
    assert_eq!(text, line);
    assert_eq!(application.content_hash, ContentHash::of_str(line));
}

#[test]
fn a_faulty_application_is_reported_not_dropped() {
    let module = reify_syntax::parse(
        "structure def Rig {\n  purpose robust(self.)\n}\n",
        ModulePath::single("test"),
    );
    assert!(
        !module.errors.is_empty(),
        "a faulty application must be reported (INV-SF-7)"
    );
}
