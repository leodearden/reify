//! What a forall block of the second output ranges over
//! (docs/prds/instances-on-the-core.md sections 5.2 and 5.4), and the unit
//! its variable is read in, seen through its one entry, `compile_entry`.

use std::path::Path;

use reify_core::{DiagnosticCode, PathName, PathStep, Severity, Type};
use reify_eval_source::{
    CollectionMember, CollectionRoot, Definition, ForallOver, Member, MemberKind, MemberTable,
    ReferenceRoot, SourceOutput,
};

mod common;
use common::{entry_definition, name};

fn accepted(source: &str) -> SourceOutput {
    common::accepted(Path::new("forall.ri"), source)
}

fn definition<'o>(output: &'o SourceOutput, name: &str) -> &'o Definition {
    output
        .definitions
        .get(&entry_definition(name))
        .unwrap_or_else(|| panic!("`{name}` is not in the list"))
}

fn member<'t>(table: &'t MemberTable, member: &str) -> &'t Member {
    table
        .iter()
        .find(|m| m.name.as_ref().is_some_and(|n| n.as_str() == member))
        .unwrap_or_else(|| panic!("no member `{member}` in {table:#?}"))
}

/// The members of `table` of kind `kind`, in order.
fn of_kind(table: &MemberTable, kind: MemberKind) -> Vec<&Member> {
    table.iter().filter(|m| m.kind == kind).collect()
}

/// Each member's kind and name, in order.
fn shape(table: &MemberTable) -> Vec<(MemberKind, Option<&str>)> {
    table
        .iter()
        .map(|m| (m.kind, m.name.as_ref().map(PathName::as_str)))
        .collect()
}

fn error_codes(output: &SourceOutput) -> Vec<Option<DiagnosticCode>> {
    output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code)
        .collect()
}

/// The `(root, steps)` of each reference the unit of `member` reads.
fn reads(definition: &Definition, member: &Member) -> Vec<(ReferenceRoot, Vec<PathStep>)> {
    let unit = member
        .unit
        .unwrap_or_else(|| panic!("the member has a unit: {member:#?}"));
    definition
        .units
        .get(unit)
        .references
        .iter()
        .map(|reference| (reference.root.clone(), reference.steps.clone()))
        .collect()
}

/// What a forall block over the collection `collection`, reached from
/// `root`, says of collections.
fn over_collection(root: CollectionRoot, collection: &str) -> Option<CollectionMember> {
    Some(CollectionMember::Forall {
        over: Some(ForallOver::Collection {
            root,
            steps: vec![PathStep::Member(name(collection))],
        }),
    })
}

/// A forall block has a `Bool` unit whose variable reads what the block
/// ranges over: over a collection path, the element (its members are read
/// below it); over a range of `Int`, the value itself, the range being a
/// unit of its own.
#[test]
fn a_forall_block_has_a_unit_about_its_element_or_value() {
    let output = accepted(
        r#"
structure def Vent { param w : Length = 2mm }
structure def Asm {
    param n : Int = 2
    sub vents : List<Vent>
    constraint vents.count == n * 2
    forall v in vents : constraint v.w > 5mm
    forall i in 0..3 : constraint i < n
}
"#,
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "{:#?}",
        output.diagnostics
    );
    let asm = definition(&output, "Asm");
    let [over_vents, over_range] = of_kind(&asm.members, MemberKind::ForallConstraint)[..] else {
        panic!("`Asm` writes two forall blocks: {:#?}", asm.members);
    };

    assert_eq!(
        over_vents.collection,
        over_collection(CollectionRoot::Instance, "vents")
    );
    assert_eq!(
        reads(asm, over_vents),
        vec![(ReferenceRoot::Element, vec![PathStep::Member(name("w"))])]
    );
    let unit = asm
        .units
        .get(over_vents.unit.expect("the block has a unit"));
    assert_eq!(unit.tree.result_type, Type::Bool);

    let Some(CollectionMember::Forall {
        over: Some(ForallOver::Values(range)),
    }) = &over_range.collection
    else {
        panic!("the block over `0..3` ranges over values: {over_range:#?}");
    };
    assert_eq!(
        asm.units.get(*range).tree.result_type,
        Type::Range(Box::new(Type::Int))
    );
    assert_eq!(
        reads(asm, over_range),
        vec![
            (ReferenceRoot::Element, vec![]),
            (ReferenceRoot::Instance, vec![PathStep::Member(name("n"))]),
        ]
    );
    let body = asm
        .units
        .get(over_range.unit.expect("the block has a unit"));
    assert_eq!(body.tree.result_type, Type::Bool);
}

/// A forall block written in a sub's braces ranges over the collection its
/// path names by the braces' rule: a bare name is the sub's definition's
/// member, `self` the writer.
#[test]
fn in_braces_a_forall_ranges_over_the_collection_its_path_names() {
    let output = accepted(
        r#"
structure def Vent { param w : Length = 2mm }
structure def Rack {
    sub vents : List<Vent>
    constraint vents.count == 2
}
structure def Asm {
    sub xs : List<Vent>
    constraint xs.count == 1
    sub r : Rack {
        forall v in vents : constraint v.w > 1mm
        forall u in self.xs : constraint u.w > 1mm
    }
}
"#,
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "{:#?}",
        output.diagnostics
    );
    let asm = &definition(&output, "Asm").members;
    let braces = member(asm, "r").braces.as_ref().expect("`r` writes braces");
    assert_eq!(
        shape(braces),
        vec![
            (MemberKind::ForallConstraint, None),
            (MemberKind::ForallConstraint, None),
        ]
    );
    let [over_vents, over_xs] = braces.iter().collect::<Vec<_>>()[..] else {
        panic!("the braces hold two members: {braces:#?}");
    };
    assert_eq!(
        over_vents.collection,
        over_collection(CollectionRoot::Instance, "vents"),
        "a bare name in `r`'s braces is `Rack`'s member"
    );
    assert!(over_vents.unit.is_some(), "{over_vents:#?}");
    assert_eq!(
        over_xs.collection,
        over_collection(CollectionRoot::Writer, "xs"),
        "`self` in `r`'s braces is the writer, `Asm`"
    );
    assert!(over_xs.unit.is_some(), "{over_xs:#?}");
}

/// A count constraint is recognised against every list collection the table
/// writes, one in a group's branch or inherited from a trait included, since
/// the count rules hold for each. What a forall block ranges over is read
/// from its compile, whose scope holds neither: there the block's compile
/// reports the name unresolved, and the block ranges over nothing.
#[test]
fn a_forall_over_a_collection_no_unit_can_name_is_reported_while_its_count_still_counts() {
    for (written, source) in [
        (
            "in a branch",
            "structure def Vent { param w : Length = 2mm }\n\
             structure def Asm {\n    \
                 param on : Bool = true\n    \
                 where on { sub xs : List<Vent> }\n    \
                 constraint xs.count == 2\n    \
                 forall v in xs : constraint v.w > 1mm\n\
             }\n",
        ),
        (
            "inherited",
            "structure def Vent { param w : Length = 2mm }\n\
             trait HasVents { sub xs : List<Vent> }\n\
             structure def Asm : HasVents {\n    \
                 constraint xs.count == 2\n    \
                 forall v in xs : constraint v.w > 1mm\n\
             }\n",
        ),
    ] {
        let output = accepted(source);
        assert_eq!(
            error_codes(&output),
            vec![Some(DiagnosticCode::UnresolvedName)],
            "{written}: {:#?}",
            output.diagnostics
        );
        let asm = &definition(&output, "Asm").members;
        let [count] = of_kind(asm, MemberKind::CountConstraint)[..] else {
            panic!("{written}: `Asm` writes one count constraint: {asm:#?}");
        };
        assert_eq!(
            count.collection,
            Some(CollectionMember::Count {
                collection: name("xs")
            }),
            "{written}"
        );
        let [block] = of_kind(asm, MemberKind::ForallConstraint)[..] else {
            panic!("{written}: `Asm` writes one forall block: {asm:#?}");
        };
        assert_eq!(
            block.collection,
            Some(CollectionMember::Forall { over: None }),
            "{written}"
        );
        assert_eq!(block.unit, None, "{written}");
    }
}
