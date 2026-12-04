//! The member tables of the second output (docs/prds/instances-on-the-core.md
//! section 5.2), seen through its one entry, `compile_entry`.

use std::collections::BTreeMap;
use std::path::Path;

use reify_core::{
    DefinitionName, DiagnosticCode, DimensionVector, ModuleName, PathKey, PathName, PathStep,
    Severity, Type,
};
use reify_eval_source::{
    ArgumentScope, CollectionMember, CollectionRoot, DeclaredType, ForallOver, Guard, Member,
    MemberKind, MemberOrigin, MemberTable, ReferenceRoot, SourceOutput, Visibility, compile_entry,
};

fn name(text: &str) -> PathName {
    PathName::new(text).unwrap_or_else(|e| panic!("`{text}` is not a name: {e:?}"))
}

fn entry_definition(text: &str) -> DefinitionName {
    DefinitionName::new(None, name(text))
}

fn module_definition(dotted: &str, text: &str) -> DefinitionName {
    let module = ModuleName::new(dotted.split('.').map(name).collect())
        .unwrap_or_else(|e| panic!("`{dotted}` is not a module: {e:?}"));
    DefinitionName::new(Some(module), name(text))
}

fn accepted(source: &str) -> SourceOutput {
    compile_entry(Path::new("tables.ri"), source)
        .unwrap_or_else(|refusal| panic!("the source was refused: {refusal:?}\n{source}"))
}

fn table<'o>(output: &'o SourceOutput, definition: &str) -> &'o MemberTable {
    &output
        .definitions
        .get(&entry_definition(definition))
        .unwrap_or_else(|| panic!("`{definition}` is not in the list"))
        .members
}

fn member<'t>(table: &'t MemberTable, member: &str) -> &'t Member {
    table
        .iter()
        .find(|m| m.name.as_ref().is_some_and(|n| n.as_str() == member))
        .unwrap_or_else(|| panic!("no member `{member}` in {table:#?}"))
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

const EVERY_MEMBER_FORM: &str = r#"
trait Flow {}
constraint def Positive {
    param v : Real
    v > 0
}
structure def Plate { param t : Length = 3mm   port face : out Flow {} }
enum Mode { A, B }
structure def Forms {
    param t : Length = 3mm
    param on : Bool = true
    param mode : Mode = Mode.A
    let w = t * 2
    constraint t > 1mm
    constraint Positive(v: 1)
    sub p : Plate
    sub ps : List<Plate>
    sub ks : Keyed<Plate> {
        "a" => { t = 1mm }
    }
    minimize t
    maximize w
    where on {
        param g : Length = 1mm
    } else {
        param h : Length = 2mm
        constraint h > 0mm
    }
    match mode {
        A => sub q : Plate,
        B => sub q : Plate
    }
    port inlet : in Flow {}
    connect p.face -> inlet
    chain p -> ps
    relate { concentric(p, p) }
    sketch profile {
        let a = point(0mm, 0mm)
    }
    meta { owner = "me" }
    forall v in ps: constraint v.t > 0mm
    forall v in ps: connect v.face -> inlet
    fn twice(self) -> Length { t * 2 }
    param z : Length = 1mm where on
}
"#;

#[test]
fn every_member_form_is_in_the_table_with_its_kind() {
    let output = accepted(EVERY_MEMBER_FORM);
    let forms = table(&output, "Forms");
    assert_eq!(
        shape(forms),
        vec![
            (MemberKind::Cell, Some("t")),
            (MemberKind::Cell, Some("on")),
            (MemberKind::Cell, Some("mode")),
            (MemberKind::Cell, Some("w")),
            (MemberKind::Constraint, None),
            (MemberKind::AppliedConstraintDefinition, None),
            (MemberKind::Sub, Some("p")),
            (MemberKind::Collection, Some("ps")),
            (MemberKind::Collection, Some("ks")),
            (MemberKind::Objective, None),
            (MemberKind::Objective, None),
            (MemberKind::GuardedGroup, None),
            (MemberKind::MatchGroup, None),
            (MemberKind::Port, Some("inlet")),
            (MemberKind::Connect, None),
            (MemberKind::Chain, None),
            (MemberKind::Relate, None),
            (MemberKind::Sketch, Some("profile")),
            (MemberKind::Meta, None),
            (MemberKind::ForallConstraint, None),
            (MemberKind::ForallConnect, None),
            (MemberKind::AssociatedFunction, Some("twice")),
            (MemberKind::Cell, Some("z")),
        ],
        "every member, once, in source order, with its kind: {forms:#?}"
    );

    let guarded: Vec<&str> = forms
        .iter()
        .filter(|m| m.guard.is_some())
        .filter_map(|m| m.name.as_ref().map(PathName::as_str))
        .collect();
    assert_eq!(
        guarded,
        vec!["z"],
        "only `z` is written with a trailing `where`"
    );
    assert!(
        forms.iter().all(|m| m.origin == MemberOrigin::Own),
        "Forms conforms to no trait, so every member is its own"
    );

    let group = forms
        .iter()
        .find(|m| m.kind == MemberKind::GuardedGroup)
        .expect("the guarded group is listed");
    let branches: Vec<_> = group.branches.iter().map(shape).collect();
    assert_eq!(
        branches,
        vec![
            vec![(MemberKind::Cell, Some("g"))],
            vec![
                (MemberKind::Cell, Some("h")),
                (MemberKind::Constraint, None)
            ],
        ],
        "a guarded group holds its then- and else-members as two branches"
    );
    assert_eq!(
        [
            group.branch_is_alternative(0),
            group.branch_is_alternative(1)
        ],
        [false, true],
        "a guarded group's else branch is an alternative, and its then-branch is not"
    );

    let matched = forms
        .iter()
        .find(|m| m.kind == MemberKind::MatchGroup)
        .expect("the match group is listed");
    let arms: Vec<_> = matched.branches.iter().map(shape).collect();
    assert_eq!(
        arms,
        vec![
            vec![(MemberKind::Sub, Some("q"))],
            vec![(MemberKind::Sub, Some("q"))],
        ],
        "a match group holds one branch per arm"
    );
    assert!(
        (0..arms.len()).all(|arm| matched.branch_is_alternative(arm)),
        "every arm of a match is an alternative"
    );

    for leaf in ["inlet", "profile", "p", "ks"] {
        assert!(
            member(forms, leaf).branches.is_empty(),
            "what `{leaf}` holds is lowered by its own leaf, not here"
        );
    }
    let no_branches = forms
        .iter()
        .filter(|m| !matches!(m.kind, MemberKind::GuardedGroup | MemberKind::MatchGroup))
        .all(|m| m.branches.is_empty());
    assert!(no_branches, "only a guarded or match group has branches");

    let plate = table(&output, "Plate");
    assert_eq!(
        shape(plate),
        vec![
            (MemberKind::Cell, Some("t")),
            (MemberKind::Port, Some("face"))
        ]
    );
}

const APPLIED_PURPOSES: &str = r#"
purpose robust(subject : Structure) {
    constraint subject.t >= 3mm
}

structure def Bracket {
    param t : Length = 2mm
}

structure def Rig {
    sub bracket : Bracket
    param thick : Bool = true
    purpose robust(self.bracket)
    purpose robust(self.bracket) where thick
    where thick {
        purpose robust(self)
    }
}
"#;

#[test]
fn an_applied_purpose_is_in_the_table_with_its_kind() {
    let output = accepted(APPLIED_PURPOSES);
    let rig = table(&output, "Rig");
    assert_eq!(
        shape(rig),
        vec![
            (MemberKind::Sub, Some("bracket")),
            (MemberKind::Cell, Some("thick")),
            (MemberKind::AppliedPurpose, None),
            (MemberKind::AppliedPurpose, None),
            (MemberKind::GuardedGroup, None),
        ],
        "{rig:#?}"
    );

    let applied: Vec<&Member> = rig
        .iter()
        .filter(|m| m.kind == MemberKind::AppliedPurpose)
        .collect();
    let guarded: Vec<bool> = applied.iter().map(|m| m.guard.is_some()).collect();
    assert_eq!(
        guarded,
        [false, true],
        "only the second has a trailing `where`"
    );
    for application in &applied {
        assert_eq!(
            application.declared_type,
            DeclaredType::Written(name("robust"))
        );
        assert_eq!(application.origin, MemberOrigin::Own);
        assert!(application.branches.is_empty());
    }

    let group = rig
        .iter()
        .find(|m| m.kind == MemberKind::GuardedGroup)
        .expect("the guarded group is listed");
    assert_eq!(
        shape(&group.branches[0]),
        vec![(MemberKind::AppliedPurpose, None)]
    );

    assert!(
        !error_codes(&output).contains(&Some(DiagnosticCode::PurposeApplicationNeedsNewEngine)),
        "the existing compile's refusal is not the second output's error: {:?}",
        output.diagnostics
    );
}

#[test]
fn declared_types_come_from_the_written_type() {
    let output = accepted(
        "
structure def Plate { param t : Length = 3mm }
structure def Typed {
    param t : Length = 3mm
    let w : Area = t * t
    sub p : Plate
    sub ps : List<Plate>
    sub ks : Keyed<Plate> {
        \"a\" => { t = 1mm }
    }
    sub d : DimensionalTolerance
}
",
    );
    let typed = table(&output, "Typed");
    assert_eq!(
        member(typed, "t").declared_type,
        DeclaredType::Value(Type::length())
    );
    assert_eq!(
        member(typed, "w").declared_type,
        DeclaredType::Value(Type::Scalar {
            dimension: DimensionVector::AREA
        })
    );
    assert_eq!(member(typed, "w").kind, MemberKind::Cell);
    let plate = DeclaredType::Definition(entry_definition("Plate"));
    assert_eq!(member(typed, "p").declared_type, plate);
    assert_eq!(member(typed, "p").kind, MemberKind::Sub);
    for collection in ["ps", "ks"] {
        assert_eq!(member(typed, collection).kind, MemberKind::Collection);
        assert_eq!(
            member(typed, collection).declared_type,
            plate,
            "a collection names its element definition"
        );
    }
    assert_eq!(
        member(typed, "d").declared_type,
        DeclaredType::Definition(module_definition("std.tolerancing", "DimensionalTolerance")),
        "a sub naming a stdlib definition names it under its std module"
    );
}

#[test]
fn a_sub_naming_no_definition_is_reported() {
    let output = accepted("structure def A { sub p : Nope }\n");
    let a = table(&output, "A");
    assert_eq!(
        shape(a),
        vec![(MemberKind::Sub, Some("p"))],
        "the member is kept"
    );
    assert_eq!(member(a, "p").declared_type, DeclaredType::None);
    assert!(
        error_codes(&output).contains(&Some(DiagnosticCode::UnknownSubStructure)),
        "a sub naming no definition is an UnknownSubStructure error: {:#?}",
        output.diagnostics
    );
}

/// The output of compiling `main.ri` of a program whose other file is
/// `lib.ri`, both written to a fresh directory.
fn accepted_with_lib(main_source: &str, lib_source: &str) -> SourceOutput {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let main = dir.path().join("main.ri");
    std::fs::write(&main, main_source).expect("main.ri written");
    std::fs::write(dir.path().join("lib.ri"), lib_source).expect("lib.ri written");
    compile_entry(&main, main_source)
        .unwrap_or_else(|refusal| panic!("the program was refused: {refusal:?}\n{main_source}"))
}

#[test]
fn a_sub_naming_an_imports_private_definition_is_reported() {
    let output = accepted_with_lib(
        "module main\nimport lib\nstructure def Main { sub h : Hidden  sub m : Motor }\n",
        "module lib\npub structure def Motor { param p : Real = 1 }\n\
         structure def Hidden { param q : Real = 2 }\n",
    );
    let main = table(&output, "Main");
    assert_eq!(
        shape(main),
        vec![(MemberKind::Sub, Some("h")), (MemberKind::Sub, Some("m"))],
        "the member is kept"
    );
    assert_eq!(member(main, "h").declared_type, DeclaredType::None);
    assert_eq!(
        member(main, "m").declared_type,
        DeclaredType::Definition(module_definition("lib", "Motor"))
    );
    let unknown: Vec<&str> = output
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && d.code == Some(DiagnosticCode::UnknownSubStructure)
        })
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        unknown.len(),
        1,
        "one UnknownSubStructure error: {:#?}",
        output.diagnostics
    );
    assert!(
        unknown[0].contains("`h`"),
        "the error is the one for `h`: {unknown:?}"
    );
}

#[test]
fn an_imports_private_definition_never_shadows_a_visible_one() {
    let output = accepted_with_lib(
        "module main\nimport lib\nstructure def Main { sub t : DimensionalTolerance }\n",
        "module lib\nstructure def DimensionalTolerance { param q : Length = 1mm }\n",
    );
    assert_eq!(
        member(table(&output, "Main"), "t").declared_type,
        DeclaredType::Definition(module_definition("std.tolerancing", "DimensionalTolerance")),
        "an import's private definition is skipped and the standard library's binds"
    );
    assert!(
        !error_codes(&output).contains(&Some(DiagnosticCode::UnknownSubStructure)),
        "the sub names a visible definition: {:#?}",
        output.diagnostics
    );
}

#[test]
fn an_untyped_let_reads_a_member_of_a_stdlib_occurrence_sub() {
    let output = accepted(
        "
structure def S { sub o : STLOutput  let res = o.resolution }
structure def T { sub o : STLOutput }
",
    );
    let res = member(table(&output, "S"), "res");
    assert_eq!(res.kind, MemberKind::Cell);
    assert_eq!(
        res.declared_type,
        DeclaredType::Value(Type::length()),
        "a sub's members are typed from the sub's own target, an occurrence"
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "{:#?}",
        output.diagnostics
    );
    assert_eq!(
        member(table(&output, "T"), "o").declared_type,
        DeclaredType::Definition(module_definition("std.io", "STLOutput")),
        "the occurrence is found under its own module"
    );
}

#[test]
fn an_unresolved_written_type_is_reported() {
    let output = accepted("structure def A { param x : Nonsuch }\n");
    let a = table(&output, "A");
    assert_eq!(
        shape(a),
        vec![(MemberKind::Cell, Some("x"))],
        "the member is kept"
    );
    assert_eq!(
        member(a, "x").declared_type,
        DeclaredType::Value(Type::Error),
        "never a defaulted type"
    );
    assert!(
        error_codes(&output).contains(&Some(DiagnosticCode::UnresolvedType)),
        "an unresolved written type is an UnresolvedType error: {:#?}",
        output.diagnostics
    );
}

#[test]
fn an_untyped_let_has_the_type_of_its_expression() {
    let output = accepted(
        "
structure def Plate { param t : Length = 3mm }
structure def Lets {
    param t : Length = 1mm
    let w = t * 2
    let c = Plate()
    let kids = self.children
}
",
    );
    let lets = table(&output, "Lets");
    assert_eq!(member(lets, "w").kind, MemberKind::Cell);
    assert_eq!(
        member(lets, "w").declared_type,
        DeclaredType::Value(Type::length())
    );
    assert_eq!(
        member(lets, "c").declared_type,
        DeclaredType::Value(Type::StructureRef("Plate".into()))
    );
    assert_eq!(
        member(lets, "kids").declared_type,
        DeclaredType::Value(Type::List(Box::new(Type::StructureRef("Structure".into())))),
        "a structural query is typed as the new mode types it: a list of instances"
    );
}

#[test]
fn a_let_whose_expression_does_not_compile_is_reported() {
    let output = accepted("structure def A { let x = nonesuch + 1 }\n");
    let a = table(&output, "A");
    assert_eq!(
        shape(a),
        vec![(MemberKind::Cell, Some("x"))],
        "the member is kept"
    );
    assert_eq!(
        member(a, "x").declared_type,
        DeclaredType::Value(Type::Error)
    );
    assert!(
        error_codes(&output).contains(&Some(DiagnosticCode::UnresolvedName)),
        "the expression compiler's coded error is carried: {:#?}",
        output.diagnostics
    );
}

#[test]
fn a_geometry_typed_member_is_a_geometry_member_never_a_cell() {
    let output = accepted(
        "
structure def Held {
    param w : Length = 1mm
    pub let body = box(w, w, w)
}
structure def Shapes {
    param w : Length = 10mm
    param feature : Geometry = box(1mm, 1mm, 1mm)
    let body = box(w, w, w)
    pub let measured = translate(body, 0.5mm, 0mm, 0mm)
    sub held : Held
    let b = self.held.body
    let v = volume(body)
}
",
    );
    let shapes = table(&output, "Shapes");
    for geometry in ["feature", "body", "measured", "b"] {
        assert_eq!(
            member(shapes, geometry).kind,
            MemberKind::GeometryMember,
            "`{geometry}` holds geometry: {:#?}",
            member(shapes, geometry)
        );
    }
    assert_eq!(member(shapes, "v").kind, MemberKind::Cell);
    assert_eq!(member(shapes, "w").kind, MemberKind::Cell);
    assert_eq!(
        member(table(&output, "Held"), "body").kind,
        MemberKind::GeometryMember
    );
}

/// Each member's name, kind and origin, in order.
fn provenance(table: &MemberTable) -> Vec<(Option<&str>, MemberKind, MemberOrigin)> {
    table
        .iter()
        .map(|m| {
            (
                m.name.as_ref().map(PathName::as_str),
                m.kind,
                m.origin.clone(),
            )
        })
        .collect()
}

fn inherited_from(definition: DefinitionName) -> MemberOrigin {
    MemberOrigin::Inherited(definition)
}

#[test]
fn inherited_members_come_first_in_the_order_the_traits_are_listed() {
    let output = accepted(
        "
trait Weighted { param mass : Mass = 1kg   constraint mass > 0kg }
trait Sized { param size : Length = 1mm }
trait Tagged : Sized { param tag : Int = 0 }
structure def Plank : Weighted + Tagged { param t : Length = 1mm   constraint t > 2mm }

trait Base { param base : Length = 1mm }
trait Left : Base { param left : Length = 1mm }
trait Right : Base { param right : Length = 1mm }
structure def Both : Left + Right { param own : Length = 1mm }

structure def Hot : TemperatureDependent { param t : Length = 1mm }
",
    );
    let plank = table(&output, "Plank");
    let weighted = inherited_from(entry_definition("Weighted"));
    assert_eq!(
        provenance(plank),
        vec![
            (Some("mass"), MemberKind::Cell, weighted.clone()),
            (None, MemberKind::Constraint, weighted),
            (
                Some("size"),
                MemberKind::Cell,
                inherited_from(entry_definition("Sized"))
            ),
            (
                Some("tag"),
                MemberKind::Cell,
                inherited_from(entry_definition("Tagged"))
            ),
            (Some("t"), MemberKind::Cell, MemberOrigin::Own),
            (None, MemberKind::Constraint, MemberOrigin::Own),
        ],
        "a listed trait's refinements come before it, and the traits before the own members"
    );
    assert_eq!(
        member(plank, "mass").declared_type,
        DeclaredType::Value(Type::Scalar {
            dimension: DimensionVector::MASS
        })
    );

    let both = table(&output, "Both");
    assert_eq!(
        provenance(both),
        vec![
            (
                Some("base"),
                MemberKind::Cell,
                inherited_from(entry_definition("Base"))
            ),
            (
                Some("left"),
                MemberKind::Cell,
                inherited_from(entry_definition("Left"))
            ),
            (
                Some("right"),
                MemberKind::Cell,
                inherited_from(entry_definition("Right"))
            ),
            (Some("own"), MemberKind::Cell, MemberOrigin::Own),
        ],
        "a trait reached twice contributes its members once, at its first position"
    );

    let hot = table(&output, "Hot");
    assert_eq!(
        provenance(hot),
        vec![
            (
                Some("reference_temperature"),
                MemberKind::Cell,
                inherited_from(module_definition(
                    "std.materials.mechanical",
                    "TemperatureDependent"
                ))
            ),
            (Some("t"), MemberKind::Cell, MemberOrigin::Own),
        ],
        "a stdlib trait's members are inherited, naming the trait under its std module"
    );
}

#[test]
fn a_bound_naming_no_trait_is_reported_and_the_other_traits_still_inherited() {
    let output = accepted(
        "
trait Sized { param size : Length = 1mm }
structure def Odd : Nonsuch + Sized { param t : Length = 1mm }
",
    );
    assert_eq!(
        provenance(table(&output, "Odd")),
        vec![
            (
                Some("size"),
                MemberKind::Cell,
                inherited_from(entry_definition("Sized"))
            ),
            (Some("t"), MemberKind::Cell, MemberOrigin::Own),
        ],
        "a bound naming no trait contributes nothing, and the walk goes on"
    );
    assert!(
        error_codes(&output).contains(&Some(DiagnosticCode::UnresolvedTrait)),
        "a bound naming no trait is an UnresolvedTrait error: {:#?}",
        output.diagnostics
    );
}

#[test]
fn a_trait_member_the_definition_writes_is_listed_once_as_its_own() {
    let output = accepted(
        "
trait Weighted { param mass : Mass = 1kg   constraint mass > 0kg }
trait Toleranced { param tolerance : Length   param grade : Int = 7 }
structure def Plank : Weighted + Toleranced {
    param mass : Mass = 2kg
    param tolerance : Length = 1mm
    param t : Length = 1mm
}
",
    );
    let plank = table(&output, "Plank");
    assert_eq!(
        provenance(plank),
        vec![
            (
                None,
                MemberKind::Constraint,
                inherited_from(entry_definition("Weighted"))
            ),
            (
                Some("grade"),
                MemberKind::Cell,
                inherited_from(entry_definition("Toleranced"))
            ),
            (Some("mass"), MemberKind::Cell, MemberOrigin::Own),
            (Some("tolerance"), MemberKind::Cell, MemberOrigin::Own),
            (Some("t"), MemberKind::Cell, MemberOrigin::Own),
        ],
        "an overridden default and a met requirement are listed once, as the definition's \
         own, in its own place; a trait's constraint and a default the definition does not \
         write are still inherited"
    );
    assert_eq!(
        member(plank, "mass").declared_type,
        DeclaredType::Value(Type::Scalar {
            dimension: DimensionVector::MASS
        })
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "overriding a default and meeting a requirement are not errors: {:#?}",
        output.diagnostics
    );
}

#[test]
fn a_cell_two_traits_declare_alike_is_listed_once_with_the_default_in_either_order() {
    let output = accepted(
        "
trait A { param x : Real = 1.0   constraint x > 0 }
trait C { param x : Real   constraint x < 2 }
structure def S : A + C {}
structure def T : C + A {}
trait P { param q : Real = 1.0 }
trait Q { param q : Real = 2.0 }
structure def R : P + Q {}
",
    );
    let a = inherited_from(entry_definition("A"));
    let c = inherited_from(entry_definition("C"));
    let s = table(&output, "S");
    let t = table(&output, "T");
    assert_eq!(
        provenance(s),
        vec![
            (Some("x"), MemberKind::Cell, a.clone()),
            (None, MemberKind::Constraint, a.clone()),
            (None, MemberKind::Constraint, c.clone()),
        ],
        "one `x`, from A, which supplies the default; both traits' constraints apply"
    );
    assert_eq!(
        provenance(t),
        vec![
            (Some("x"), MemberKind::Cell, a.clone()),
            (None, MemberKind::Constraint, c),
            (None, MemberKind::Constraint, a),
        ],
        "one `x`, at its first declaration's place, lowered from A's, which supplies the default"
    );
    assert!(
        member(s, "x").unit.is_some(),
        "S's `x` has A's default: {s:#?}"
    );
    assert!(
        member(t, "x").unit.is_some(),
        "T's `x` has A's default: {t:#?}"
    );
    assert_eq!(
        provenance(table(&output, "R")),
        vec![(
            Some("q"),
            MemberKind::Cell,
            inherited_from(entry_definition("P"))
        )],
        "of two defaults of one type, the first in bound order supplies it"
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "a default meeting another trait's requirement is not an error: {:#?}",
        output.diagnostics
    );
}

#[test]
fn a_refining_traits_value_overrides_the_refined_traits_in_the_member_table() {
    let output = accepted(
        "
trait Base { param x : Real = 1.0   let y : Real = 1.0 }
trait Child : Base { param x : Real = 2.0   let y : Real = 2.0 }
structure def S : Child {}
trait Mid : Base {}
trait Leaf : Mid { param x : Real = 3.0 }
structure def L : Leaf {}
trait Req : Base { param x : Real }
structure def R : Req {}
structure def B : Base + Child {}
trait Other { param x : Real = 5.0 }
structure def U : Other + Child {}
structure def W : Child + Other {}
",
    );
    let from = |name: &str| inherited_from(entry_definition(name));
    assert_eq!(
        provenance(table(&output, "S")),
        vec![
            (Some("x"), MemberKind::Cell, from("Child")),
            (Some("y"), MemberKind::Cell, from("Child")),
        ],
        "a refining trait's default and let override its parent's, at the parent's place"
    );
    assert_eq!(
        provenance(table(&output, "L")),
        vec![
            (Some("x"), MemberKind::Cell, from("Leaf")),
            (Some("y"), MemberKind::Cell, from("Base")),
        ],
        "a refinement through another trait overrides too"
    );
    let r = table(&output, "R");
    assert_eq!(
        provenance(r),
        vec![
            (Some("x"), MemberKind::Cell, from("Base")),
            (Some("y"), MemberKind::Cell, from("Base")),
        ],
        "a refinement that only requires the cell keeps its parent's default"
    );
    assert!(
        member(r, "x").unit.is_some(),
        "R's `x` has Base's default: {r:#?}"
    );
    assert_eq!(
        provenance(table(&output, "B")),
        vec![
            (Some("x"), MemberKind::Cell, from("Child")),
            (Some("y"), MemberKind::Cell, from("Child")),
        ],
        "a refining trait overrides a parent the bounds reached first"
    );
    assert_eq!(
        provenance(table(&output, "U")),
        vec![
            (Some("x"), MemberKind::Cell, from("Other")),
            (Some("y"), MemberKind::Cell, from("Child")),
        ],
        "a trait the refining one does not refine keeps the value, first in bound order"
    );
    assert_eq!(
        provenance(table(&output, "W")),
        vec![
            (Some("x"), MemberKind::Cell, from("Child")),
            (Some("y"), MemberKind::Cell, from("Child")),
        ],
        "between siblings the first in bound order keeps the value"
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "a refinement overriding its parent's default is not an error: {:#?}",
        output.diagnostics
    );
}

#[test]
fn trait_cells_of_one_name_that_differ_in_type_form_or_guard_are_each_listed() {
    let output = accepted(
        "
trait D { param z : Real = 1.0 }
trait E { param z : Length }
structure def V : D + E {}
trait G { param w : Real }
trait H { let w : Real = 2.0 }
structure def W : G + H {}
trait K { param on : Bool = true   param g : Real = 1.0 where on }
trait M { param g : Real }
structure def N : M + K {}
",
    );
    let from = |name: &str| inherited_from(entry_definition(name));
    assert_eq!(
        provenance(table(&output, "V")),
        vec![
            (Some("z"), MemberKind::Cell, from("D")),
            (Some("z"), MemberKind::Cell, from("E")),
        ],
        "cells of different types are not one member"
    );
    assert_eq!(
        provenance(table(&output, "W")),
        vec![
            (Some("w"), MemberKind::Cell, from("G")),
            (Some("w"), MemberKind::Cell, from("H")),
        ],
        "a `param` and a `let` are not one member"
    );
    assert_eq!(
        provenance(table(&output, "N")),
        vec![
            (Some("g"), MemberKind::Cell, from("M")),
            (Some("on"), MemberKind::Cell, from("K")),
            (Some("g"), MemberKind::Cell, from("K")),
        ],
        "a cell declared under its own guard is rule E's, not merged"
    );
}

#[test]
fn a_hidden_trait_member_reports_nothing() {
    const SPACED: &str = "trait Spaced { let w = nonesuch + 1 }\n";
    let listed = accepted(&format!(
        "{SPACED}structure def Unwritten : Spaced {{ param t : Length = 1mm }}\n"
    ));
    assert!(
        error_codes(&listed).contains(&Some(DiagnosticCode::UnresolvedName)),
        "the trait's `w`, listed, is reported: {:#?}",
        listed.diagnostics
    );

    let output = accepted(&format!(
        "{SPACED}structure def S : Spaced {{ let w = 1mm }}\n"
    ));
    assert_eq!(
        provenance(table(&output, "S")),
        vec![(Some("w"), MemberKind::Cell, MemberOrigin::Own)]
    );
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "a trait member the table does not list is never lowered, so it reports nothing: {:#?}",
        output.diagnostics
    );
}

#[test]
fn a_name_in_a_group_branch_hides_no_trait_member() {
    let output = accepted(
        "
trait Weighted { param mass : Mass = 1kg }
structure def Switched : Weighted {
    param on : Bool = true
    where on { param mass : Mass = 2kg }
}
structure def Plate { param t : Length = 3mm }
trait Headed { sub head : Plate }
enum Mode { A, B }
structure def Matched : Headed {
    param mode : Mode = Mode.A
    match mode {
        A => sub head : Plate,
        B => sub head : Plate
    }
}
",
    );
    assert_eq!(
        provenance(table(&output, "Switched")),
        vec![
            (
                Some("mass"),
                MemberKind::Cell,
                inherited_from(entry_definition("Weighted"))
            ),
            (Some("on"), MemberKind::Cell, MemberOrigin::Own),
            (None, MemberKind::GuardedGroup, MemberOrigin::Own),
        ],
        "a name declared under a guard hides no trait member"
    );
    assert_eq!(
        provenance(table(&output, "Matched")),
        vec![
            (
                Some("head"),
                MemberKind::Sub,
                inherited_from(entry_definition("Headed"))
            ),
            (Some("mode"), MemberKind::Cell, MemberOrigin::Own),
            (None, MemberKind::MatchGroup, MemberOrigin::Own),
        ],
        "a name declared in a match's arms hides no trait member"
    );
}

#[test]
fn an_own_member_hides_a_trait_member_of_another_form() {
    let output = accepted(
        "
trait Weighted { param mass : Mass = 1kg }
structure def Poured : Weighted { let mass = 2kg }
trait Doubling { fn twice(self) -> Length { 2mm } }
structure def Doubled : Doubling { fn twice(self) -> Length { 4mm } }
",
    );
    assert_eq!(
        provenance(table(&output, "Poured")),
        vec![(Some("mass"), MemberKind::Cell, MemberOrigin::Own)],
        "an own `let` hides a trait's `param` of its name"
    );
    assert_eq!(
        provenance(table(&output, "Doubled")),
        vec![(
            Some("twice"),
            MemberKind::AssociatedFunction,
            MemberOrigin::Own
        )],
        "an own `fn` hides the trait's default `fn` of its name"
    );
}

#[test]
fn no_standard_library_table_lists_a_name_twice() {
    let output = accepted("structure def Empty { param x : Real = 1.0 }\n");
    let mut repeated: Vec<(&DefinitionName, &str)> = Vec::new();
    for definition in output.definitions.iter() {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for name in definition.members.iter().filter_map(|m| m.name.as_ref()) {
            *counts.entry(name.as_str()).or_default() += 1;
        }
        repeated.extend(
            counts
                .into_iter()
                .filter(|&(_, count)| count > 1)
                .map(|(name, _)| (&definition.name, name)),
        );
    }
    assert_eq!(
        repeated,
        Vec::new(),
        "no table lists one top-level name twice"
    );

    let flatness = &output
        .definitions
        .get(&module_definition("std.tolerancing", "Flatness"))
        .expect("the standard library's Flatness is listed")
        .members;
    let tolerance_value: Vec<&MemberOrigin> = flatness
        .iter()
        .filter(|m| {
            m.name
                .as_ref()
                .is_some_and(|n| n.as_str() == "tolerance_value")
        })
        .map(|m| &m.origin)
        .collect();
    assert_eq!(
        tolerance_value,
        vec![&MemberOrigin::Own],
        "Flatness meets GeometricTolerance's `tolerance_value` with its own: {flatness:#?}"
    );
}

const GUARDS: &str = r#"
structure def Fan { param d : Length = 40mm }
structure def Plate { param t : Length = 3mm  param thin : Bool = false }
structure def Case {
    param on : Bool = true
    param n : Int = 2
    sub fan : Fan where on
    where n > 1 {
        let a = n * 2
        sub g : Fan where on
        where on { constraint a > 1 }
    } else {
        let b = 1
        where on { let c = 2 }
    }
    let k = 5mm where on
    sub p : Plate { where thin { constraint t > 1mm }  t = 6mm where on }
}
"#;

/// The one guarded group among `table`'s members.
fn group(table: &MemberTable) -> &Member {
    let mut groups = table.iter().filter(|m| m.kind == MemberKind::GuardedGroup);
    let group = groups.next().expect("a guarded group is listed");
    assert!(groups.next().is_none(), "one guarded group: {table:#?}");
    group
}

/// The guard's number, and whether its condition has a unit.
fn numbered(guard: Option<Guard>) -> Option<(u64, bool)> {
    guard.map(|guard| (guard.index, guard.unit.is_some()))
}

#[test]
fn every_guard_is_numbered_in_table_order_with_its_unit() {
    let output = accepted(GUARDS);
    assert_eq!(
        error_codes(&output),
        Vec::new(),
        "guards and the members under them lower with no error: {:#?}",
        output.diagnostics
    );
    let case = table(&output, "Case");

    assert_eq!(numbered(member(case, "fan").guard), Some((0, true)));

    let block = group(case);
    assert_eq!(
        numbered(block.guard),
        Some((1, true)),
        "a block's guard comes before the guards inside it"
    );
    let [then, otherwise] = block.branches.as_slice() else {
        panic!("a guarded group has a then- and an else-branch: {block:#?}");
    };

    let a = member(then, "a");
    assert_eq!(a.guard, None, "`a` has no guard of its own");
    assert!(a.unit.is_some(), "a then-branch member has its units");
    assert_eq!(numbered(member(then, "g").guard), Some((2, true)));
    let inner = group(then);
    assert_eq!(numbered(inner.guard), Some((3, true)));
    let constraint = inner.branches[0]
        .iter()
        .find(|m| m.kind == MemberKind::Constraint)
        .expect("the inner block holds its constraint");
    assert!(constraint.unit.is_some(), "{constraint:#?}");

    assert_eq!(
        member(otherwise, "b").unit,
        None,
        "an else-branch member is θ₂'s and has no unit"
    );
    let inner_else = group(otherwise);
    assert_eq!(
        numbered(inner_else.guard),
        Some((4, false)),
        "a guard in an else branch is numbered and has no unit"
    );
    assert_eq!(member(&inner_else.branches[0], "c").unit, None);

    assert_eq!(numbered(member(case, "k").guard), Some((5, true)));

    let p = member(case, "p");
    let [t] = p.arguments.as_slice() else {
        panic!("`p` writes one argument: {p:#?}");
    };
    assert_eq!(t.written, ArgumentScope::Braces);
    assert!(t.unit.is_some(), "a guarded braces assignment has its unit");
    assert_eq!(
        numbered(t.guard),
        Some((1, true)),
        "the braces' `where thin` block is braces guard 0: one sequence in source order"
    );
}

/// Recursion with no guard (decision D13 item 13). Each sub on a cycle of
/// sub edges that no guard holds is reported, an indirect cycle's included;
/// the guard of a `where` block holds every sub written in it; and a sub
/// whose definition never reaches back is no recursion.
#[test]
fn a_sub_recursing_with_no_guard_is_reported() {
    let output = accepted(
        "structure def A { sub b : B }\n\
         structure def B { sub a : A }\n\
         structure def T { param n : Int = 2  where n > 0 { sub t : T { n = self.n - 1 } } }\n\
         structure def Leaf { param w : Length = 1mm }\n\
         structure def Mid { sub l : Leaf }\n\
         structure def Top { sub m : Mid  sub again : Mid }\n",
    );
    assert_eq!(
        error_codes(&output),
        vec![Some(DiagnosticCode::RecursiveSubWithoutGuard); 2],
        "{:#?}",
        output.diagnostics
    );
    let reported: Vec<&str> = output
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    for sub in ["`b`", "`a`"] {
        assert!(
            reported.iter().any(|message| message.contains(sub)),
            "the sub {sub} of the cycle A, B is reported: {reported:?}"
        );
    }
}

const COLLECTIONS: &str = r#"
structure def Vent { param w : Length = 2mm }
structure def Asm {
    param n : Int = 2
    sub vents : List<Vent>
    constraint vents.count == n * 2
    constraint 7 < vents.count
    sub ducts : Keyed<Vent> { "a.b/c]" => { w = 3mm }  "a" => { w = 4mm } }
    forall v in vents : constraint v.w > 5mm
    forall i in 0..3 : constraint i < n
}
structure def Right {
    param n : Int = 2
    sub vents : List<Vent>
    constraint n * 2 == vents.count
}
structure def Own {
    param n : Int = 2
    sub vents : List<Vent>
    constraint self.vents.count == n
}
structure def Guarded {
    param use_list : Bool = true
    sub xs : List<Vent>
    constraint xs.count == 2 where use_list
}
"#;

fn definition<'o>(output: &'o SourceOutput, name: &str) -> &'o reify_eval_source::Definition {
    output
        .definitions
        .get(&entry_definition(name))
        .unwrap_or_else(|| panic!("`{name}` is not in the list"))
}

/// The members of `definition`'s table of kind `kind`, in order.
fn of_kind(table: &MemberTable, kind: MemberKind) -> Vec<&Member> {
    table.iter().filter(|m| m.kind == kind).collect()
}

/// The `(root, steps)` of each reference the unit of `member` reads.
fn reads(
    definition: &reify_eval_source::Definition,
    member: &Member,
) -> Vec<(ReferenceRoot, Vec<PathStep>)> {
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

fn count_of(collection: &str) -> Option<CollectionMember> {
    Some(CollectionMember::Count {
        collection: name(collection),
    })
}

/// A count constraint (`xs.count == n`, decision D13 item 2) is the source of
/// a list collection's count cell, not a constraint giving a verdict: its unit
/// is the count side, an `Int`. A read of the count anywhere else is a step
/// to the count cell.
#[test]
fn a_count_constraint_is_the_source_of_its_collections_count() {
    let output = accepted(COLLECTIONS);
    let asm = definition(&output, "Asm");

    let [count] = of_kind(&asm.members, MemberKind::CountConstraint)[..] else {
        panic!("`Asm` writes one count constraint: {:#?}", asm.members);
    };
    assert_eq!(count.name, None);
    assert_eq!(count.collection, count_of("vents"));
    assert_eq!(count.visibility, Visibility::Private);
    assert_eq!(
        reads(asm, count),
        vec![(ReferenceRoot::Instance, vec![PathStep::Member(name("n"))])],
        "the unit is the count side, `n * 2`"
    );
    let unit = asm.units.get(count.unit.expect("the count has a unit"));
    assert_eq!(unit.tree.result_type, Type::Int);

    let [read] = of_kind(&asm.members, MemberKind::Constraint)[..] else {
        panic!("`Asm` writes one other constraint: {:#?}", asm.members);
    };
    assert_eq!(read.collection, None);
    assert_eq!(
        reads(asm, read),
        vec![(
            ReferenceRoot::Instance,
            vec![PathStep::Count(name("vents"))]
        )]
    );

    for (written, count_side) in [("Right", "n"), ("Own", "n")] {
        let definition = definition(&output, written);
        let [count] = of_kind(&definition.members, MemberKind::CountConstraint)[..] else {
            panic!("`{written}` writes one count constraint: {definition:#?}");
        };
        assert_eq!(count.collection, count_of("vents"), "{written}");
        assert_eq!(
            reads(definition, count),
            vec![(
                ReferenceRoot::Instance,
                vec![PathStep::Member(name(count_side))]
            )],
            "{written}"
        );
        assert!(
            of_kind(&definition.members, MemberKind::Constraint).is_empty(),
            "{written}"
        );
    }
}

/// A collection member says whether it is a list, or keyed with its entries:
/// each entry's key, in source order, and the arguments its braces write.
#[test]
fn a_collection_member_says_list_or_keyed_with_its_entries() {
    let output = accepted(COLLECTIONS);
    let asm = &definition(&output, "Asm").members;
    assert_eq!(
        member(asm, "vents").collection,
        Some(CollectionMember::List)
    );

    let Some(CollectionMember::Keyed(entries)) = &member(asm, "ducts").collection else {
        panic!("`ducts` is keyed: {:#?}", member(asm, "ducts"));
    };
    let keys: Vec<&PathKey> = entries.iter().map(|entry| &entry.key).collect();
    assert_eq!(keys, [&PathKey::new("a.b/c]"), &PathKey::new("a")]);
    for entry in entries {
        let [w] = entry.arguments.as_slice() else {
            panic!("each entry writes one argument: {entry:#?}");
        };
        assert_eq!(w.parameter, name("w"));
        assert_eq!(w.written, ArgumentScope::Braces);
        assert_eq!(w.guard, None);
        assert!(w.unit.is_some(), "{entry:#?}");
    }

    for member in asm.iter() {
        let says = member.collection.is_some();
        let should = matches!(
            member.kind,
            MemberKind::Collection | MemberKind::CountConstraint | MemberKind::ForallConstraint
        );
        assert_eq!(says, should, "{member:#?}");
    }
}

/// A key written twice in one keyed sub is an error labelled at the repeat
/// and at the first, and only the first entry of the key is lowered, so the
/// collection never has two elements at one step.
#[test]
fn a_key_written_twice_is_reported_and_only_its_first_entry_lowered() {
    let output = accepted(
        r#"
structure def Vent { param w : Length = 2mm }
structure def Asm {
    sub ducts : Keyed<Vent> { "a" => { w = 1mm  constraint w > 2mm }  "b" => { w = 3mm }  "a" => { w = 5mm } }
}
"#,
    );
    let repeats: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::DuplicateMemberKey))
        .collect();
    let [repeat] = repeats.as_slice() else {
        panic!(
            "one repeated key is reported once: {:#?}",
            output.diagnostics
        );
    };
    assert_eq!(repeat.severity, Severity::Error);
    assert_eq!(repeat.labels.len(), 2, "{repeat:#?}");
    assert!(
        repeat.labels[0].span.start > repeat.labels[1].span.start,
        "the repeat is labelled before the first: {repeat:#?}"
    );

    let asm = definition(&output, "Asm");
    let Some(CollectionMember::Keyed(entries)) = &member(&asm.members, "ducts").collection else {
        panic!("`ducts` is keyed: {:#?}", member(&asm.members, "ducts"));
    };
    let keys: Vec<&PathKey> = entries.iter().map(|entry| &entry.key).collect();
    assert_eq!(keys, [&PathKey::new("a"), &PathKey::new("b")]);
    assert!(
        entries[0].braces.is_some(),
        "the first `a` is the one lowered: {entries:#?}"
    );
}

/// A keyed entry's braces are lowered as a single sub's are: their
/// assignments are the entry's arguments, their other members the entry's
/// braces table, and their guards are numbered among that entry's own.
#[test]
fn a_keyed_entrys_braces_are_lowered_as_a_single_subs_are() {
    let output = accepted(
        r#"
structure def Vent { param w : Length = 2mm  param wide : Bool = false }
structure def Asm {
    param base : Length = 1mm
    sub ducts : Keyed<Vent> {
        "a" => {
            let twice = base * 2
            w = twice where wide
            constraint w > base where wide
        }
        "b" => { w = base }
    }
}
"#,
    );
    assert!(
        error_codes(&output).is_empty(),
        "the braces report nothing: {:#?}",
        output.diagnostics
    );
    let asm = definition(&output, "Asm");
    let ducts = member(&asm.members, "ducts");
    assert_eq!(ducts.braces, None, "a keyed sub's braces are its entries'");
    let Some(CollectionMember::Keyed(entries)) = &ducts.collection else {
        panic!("`ducts` is keyed: {ducts:#?}");
    };
    let [a, b] = entries.as_slice() else {
        panic!("`ducts` writes two entries: {entries:#?}");
    };

    let [w] = a.arguments.as_slice() else {
        panic!("the entry `a` writes one argument: {a:#?}");
    };
    assert_eq!(numbered(w.guard), Some((0, true)));
    let assigned = asm.units.get(w.unit.expect("the assignment has a unit"));
    let read: Vec<(ReferenceRoot, Vec<PathStep>)> = assigned
        .references
        .iter()
        .map(|reference| (reference.root.clone(), reference.steps.clone()))
        .collect();
    assert_eq!(
        read,
        vec![(
            ReferenceRoot::Instance,
            vec![PathStep::Braces, PathStep::Member(name("twice"))]
        )],
        "the assignment reads the `let` of its own braces"
    );

    let braces = a.braces.as_ref().expect("an entry writes braces");
    assert_eq!(
        shape(braces),
        vec![
            (MemberKind::Cell, Some("twice")),
            (MemberKind::Constraint, None)
        ]
    );
    let twice = member(braces, "twice");
    assert_eq!(twice.declared_type, DeclaredType::Value(Type::length()));
    assert!(twice.unit.is_some(), "{twice:#?}");
    let [constraint] = of_kind(braces, MemberKind::Constraint)[..] else {
        panic!("the entry `a` writes one constraint: {braces:#?}");
    };
    assert!(constraint.unit.is_some(), "{constraint:#?}");
    assert_eq!(
        numbered(constraint.guard),
        Some((1, true)),
        "the entry's guards are one sequence in source order"
    );

    let [w] = b.arguments.as_slice() else {
        panic!("the entry `b` writes one argument: {b:#?}");
    };
    assert_eq!(w.guard, None);
    assert!(w.unit.is_some(), "{b:#?}");
    assert_eq!(
        b.braces.as_ref().map(MemberTable::len),
        Some(0),
        "braces of assignments alone hold no other member"
    );
}

/// In a sub's braces a count constraint is a constraint like any other, and
/// a collection is rejected with every other `sub`, so the writer's count
/// rules do not read them; a forall block there ranges over the collection
/// its path names by the braces' rule: a bare name is the sub's definition's
/// member, `self` the writer.
#[test]
fn in_braces_a_count_stays_a_constraint_and_a_forall_ranges_over_its_paths_collection() {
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
        constraint xs.count == 3
        forall v in vents : constraint v.w > 1mm
        forall u in self.xs : constraint u.w > 1mm
        sub more : List<Vent>
        sub keyed : Keyed<Vent> { "a" => { w = 1mm } }
    }
}
"#,
    );
    assert_eq!(
        error_codes(&output),
        vec![Some(DiagnosticCode::SpecializationForbiddenDecl); 2],
        "the two subs in the braces, and no count rule: {:#?}",
        output.diagnostics
    );
    let asm = table(&output, "Asm");
    assert_eq!(of_kind(asm, MemberKind::CountConstraint).len(), 1);
    let braces = member(asm, "r").braces.as_ref().expect("`r` writes braces");
    assert_eq!(
        shape(braces),
        vec![
            (MemberKind::Constraint, None),
            (MemberKind::ForallConstraint, None),
            (MemberKind::ForallConstraint, None),
            (MemberKind::Collection, Some("more")),
            (MemberKind::Collection, Some("keyed")),
        ]
    );
    let [count, over_vents, over_xs, more, keyed] = braces.iter().collect::<Vec<_>>()[..] else {
        panic!("the braces hold five members: {braces:#?}");
    };
    assert_eq!(count.collection, None);
    assert!(count.unit.is_some(), "{count:#?}");
    assert_eq!(
        over_vents.collection,
        Some(CollectionMember::Forall {
            over: Some(ForallOver::Collection {
                root: CollectionRoot::Instance,
                steps: vec![PathStep::Member(name("vents"))],
            })
        }),
        "a bare name in `r`'s braces is `Rack`'s member"
    );
    assert!(over_vents.unit.is_some(), "{over_vents:#?}");
    assert_eq!(
        over_xs.collection,
        Some(CollectionMember::Forall {
            over: Some(ForallOver::Collection {
                root: CollectionRoot::Writer,
                steps: vec![PathStep::Member(name("xs"))],
            })
        }),
        "`self` in `r`'s braces is the writer, `Asm`"
    );
    assert!(over_xs.unit.is_some(), "{over_xs:#?}");
    for rejected in [more, keyed] {
        assert!(rejected.rejected, "{rejected:#?}");
        assert_eq!(rejected.collection, None, "{rejected:#?}");
    }
}

/// A forall block has a `Bool` unit whose variable reads what the block
/// ranges over: over a collection path, the element (its members are read
/// below it); over a range of `Int`, the value itself, the range being a
/// unit of its own.
#[test]
fn a_forall_block_has_a_unit_about_its_element_or_value() {
    let output = accepted(COLLECTIONS);
    let asm = definition(&output, "Asm");
    let [over_vents, over_range] = of_kind(&asm.members, MemberKind::ForallConstraint)[..] else {
        panic!("`Asm` writes two forall blocks: {:#?}", asm.members);
    };

    let vents = vec![PathStep::Member(name("vents"))];
    assert_eq!(
        over_vents.collection,
        Some(CollectionMember::Forall {
            over: Some(ForallOver::Collection {
                root: CollectionRoot::Instance,
                steps: vents
            })
        })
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

#[test]
fn a_guarded_count_constraint_keeps_its_guard() {
    let output = accepted(COLLECTIONS);
    let guarded = definition(&output, "Guarded");
    let [count] = of_kind(&guarded.members, MemberKind::CountConstraint)[..] else {
        panic!("`Guarded` writes one count constraint: {guarded:#?}");
    };
    assert_eq!(count.collection, count_of("xs"));
    assert_eq!(numbered(count.guard), Some((0, true)));
}

/// Each error of one of the three count rules (decision D13 item 2), with
/// its message, in the order reported.
fn count_errors(output: &SourceOutput) -> Vec<(DiagnosticCode, String)> {
    let rules = [
        DiagnosticCode::CollectionCountReadsOwnElements,
        DiagnosticCode::CollectionCountHasNoSource,
        DiagnosticCode::CollectionCountHasSeveralSources,
    ];
    output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .filter_map(|d| Some((d.code?, d.message.clone())))
        .filter(|(code, _)| rules.contains(code))
        .collect()
}

/// A list collection's count is given by one count constraint, which does
/// not read the collection's own elements.
#[test]
fn a_count_reading_its_own_elements_is_reported() {
    let output = accepted(
        "import std.si_units\n\
         structure def Bolt { param rated_load : Force = 10kN }\n\
         structure def Rack {\n    \
             param load : Force = 35kN\n    \
             sub bolts : List<Bolt>\n    \
             constraint bolts.count == ceil(load / bolts[0].rated_load)\n\
         }\n",
    );
    assert_eq!(
        count_errors(&output),
        vec![(
            DiagnosticCode::CollectionCountReadsOwnElements,
            "the count of `bolts` reads its own elements; write `let proto = Bolt()` and read \
             `proto.rated_load`"
                .to_string()
        )]
    );
    let rack = table(&output, "Rack");
    assert_eq!(of_kind(rack, MemberKind::CountConstraint).len(), 1);
}

#[test]
fn a_list_collection_with_no_count_is_reported_and_a_keyed_one_is_not() {
    let output = accepted(
        "structure def Vent { param w : Length = 2mm }\n\
         structure def Asm {\n    \
             sub xs : List<Vent>\n    \
             sub ks : Keyed<Vent> { \"a\" => { w = 1mm } }\n\
         }\n",
    );
    assert_eq!(
        count_errors(&output),
        vec![(
            DiagnosticCode::CollectionCountHasNoSource,
            "nothing gives the count of `xs`; write `constraint self.xs.count == <n>`".to_string()
        )]
    );
    assert_eq!(
        member(table(&output, "Asm"), "xs").kind,
        MemberKind::Collection
    );
}

#[test]
fn a_list_collection_with_several_counts_is_reported_once() {
    let several = (
        DiagnosticCode::CollectionCountHasSeveralSources,
        "the count of `xs` is given by more than one count constraint; keep one".to_string(),
    );
    for counts in [
        "constraint xs.count == 2  constraint xs.count == 3",
        "constraint xs.count == 2 where on  constraint self.xs.count == 3 where !on  \
         constraint 4 == xs.count",
    ] {
        let source = format!(
            "structure def Vent {{ param w : Length = 2mm }}\n\
             structure def Asm {{ param on : Bool = true  sub xs : List<Vent>  {counts} }}\n"
        );
        let output = accepted(&source);
        assert_eq!(count_errors(&output), vec![several.clone()], "{counts}");
        let asm = table(&output, "Asm");
        assert!(
            of_kind(asm, MemberKind::CountConstraint).len() >= 2,
            "{counts}"
        );
    }
}

/// Two counts that read each other's elements, or a count that reads its
/// own count, are cycles the core reports at run time, not compile errors.
#[test]
fn counts_reading_each_other_or_their_own_count_are_not_reported() {
    for counts in [
        "sub ys : List<Bolt>  constraint xs.count == ys[0].rated  \
         constraint ys.count == xs[0].rated",
        "constraint xs.count == xs.count + 1",
    ] {
        let source = format!(
            "structure def Bolt {{ param rated : Int = 2 }}\n\
             structure def Asm {{ sub xs : List<Bolt>  {counts} }}\n"
        );
        let output = accepted(&source);
        assert_eq!(count_errors(&output), Vec::new(), "{counts}");
    }
}

/// The constraint members of `table`, in table order.
fn constraints(table: &MemberTable) -> Vec<&Member> {
    table
        .iter()
        .filter(|m| m.kind == MemberKind::Constraint)
        .collect()
}

/// Reproduces defect `explore:20261201T132751:2`: a constraint whose
/// expression is not a `Bool` was given a unit, and its verdict panicked.
#[test]
fn a_constraint_not_typed_bool_is_reported_and_has_no_unit() {
    let output = accepted(
        "structure def P { param t : Length = 1mm }\n\
         structure def A { param w : Length = 1mm  constraint w  constraint w > 0mm  \
         sub p : P { constraint t } }\n",
    );
    assert_eq!(
        error_codes(&output),
        vec![Some(DiagnosticCode::ConstraintExpressionNotBool); 2],
        "the constraint in the body and the one in the braces: {:#?}",
        output.diagnostics
    );
    let length = Type::length().to_string();
    for diagnostic in output
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::ConstraintExpressionNotBool))
    {
        assert!(
            diagnostic.message.contains(&length),
            "the error names the expression's type, {length}: {diagnostic:#?}"
        );
    }

    let a = table(&output, "A");
    let units: Vec<bool> = constraints(a).iter().map(|m| m.unit.is_some()).collect();
    assert_eq!(
        units,
        vec![false, true],
        "`constraint w` has no unit, `constraint w > 0mm` keeps its"
    );
    let braces = member(a, "p").braces.as_ref().expect("`p` writes braces");
    let braced = constraints(braces);
    assert_eq!(braced.len(), 1, "the braces write one constraint");
    assert_eq!(
        braced[0].unit, None,
        "the braces' `constraint t` has no unit"
    );
}

/// Reproduces defect `explore:20261201T132751:2` for the poison type: a
/// constraint whose expression does not compile has no unit, and the
/// expression compiler's error is the one report.
#[test]
fn a_constraint_whose_expression_does_not_compile_has_no_unit_and_no_second_error() {
    let output = accepted("structure def B { constraint nonesuch > 1 }\n");
    let codes = error_codes(&output);
    assert!(
        codes.contains(&Some(DiagnosticCode::UnresolvedName)),
        "the unknown name is reported: {:#?}",
        output.diagnostics
    );
    assert!(
        !codes.contains(&Some(DiagnosticCode::ConstraintExpressionNotBool)),
        "an expression that did not compile is not reported again: {:#?}",
        output.diagnostics
    );
    let b = table(&output, "B");
    let constraint = constraints(b);
    assert_eq!(constraint.len(), 1, "`B` writes one constraint");
    assert_eq!(constraint[0].unit, None, "the constraint has no unit");
}

/// A valid `RepresentationWithin` constraint is a `Bool`: the compiler types
/// the call through its registry row, not as its subject's structure, so the
/// constraint keeps its unit and reports nothing.
#[test]
fn a_representation_within_constraint_is_a_bool_and_keeps_its_unit() {
    let output = accepted(
        "structure def S { param r : Length = 1mm }\n\
         structure def C { param subject : S  constraint RepresentationWithin(subject, 1mm) }\n",
    );
    assert!(
        error_codes(&output).is_empty(),
        "a RepresentationWithin constraint reports nothing: {:#?}",
        output.diagnostics
    );
    let c = table(&output, "C");
    let constraint = constraints(c);
    assert_eq!(constraint.len(), 1, "`C` writes one constraint");
    assert!(
        constraint[0].unit.is_some(),
        "the RepresentationWithin constraint keeps its unit"
    );
}
