//! What this crate's unit tests share: a source compiled by the second
//! output, and the kind contract's rule for `steps`, that a result's steps
//! are exactly those `declares` gives a declaration for, each once.

use std::collections::BTreeSet;
use std::path::Path;

use reify_core::{DefinitionName, PathName};
use reify_eval_core::{Kind, Step};
use reify_eval_source::{DefinitionList, Member, MemberKind, Unit, compile_entry};

use crate::step_map;

/// The definition list of `source`, compiled as an entry file.
pub(crate) fn compiled(source: &str) -> DefinitionList {
    compile_entry(Path::new("/nonexistent/unit-test.ri"), source)
        .unwrap_or_else(|refusal| panic!("the second output lowers {source:?}: {refusal:?}"))
        .definitions
}

/// The definition `name` of the entry module.
pub(crate) fn in_entry(name: &str) -> DefinitionName {
    DefinitionName::new(None, PathName::new(name).expect("an identifier"))
}

/// The core step of the member `name`.
pub(crate) fn member_step(name: &str) -> Step {
    step_map::member(&PathName::new(name).expect("an identifier"))
}

/// The member `member` of the entry definition `definition`.
pub(crate) fn member_of<'d>(
    definitions: &'d DefinitionList,
    definition: &str,
    member: &str,
) -> &'d Member {
    definitions
        .get(&in_entry(definition))
        .unwrap_or_else(|| panic!("the source defines {definition}"))
        .members
        .iter()
        .find(|written| written.name.as_ref().map(PathName::as_str) == Some(member))
        .unwrap_or_else(|| panic!("{definition} declares {member}"))
}

/// The unit of the member `member` of the entry definition `definition`.
pub(crate) fn member_unit<'d>(
    definitions: &'d DefinitionList,
    definition: &str,
    member: &str,
) -> &'d Unit {
    let unit = member_of(definitions, definition, member)
        .unit
        .unwrap_or_else(|| panic!("{definition}.{member} has a unit"));
    unit_of(definitions, definition, unit)
}

/// The unit of the argument for `parameter` written on the sub `sub` of
/// the entry definition `definition`.
pub(crate) fn argument_unit<'d>(
    definitions: &'d DefinitionList,
    definition: &str,
    sub: &str,
    parameter: &str,
) -> &'d Unit {
    let unit = member_of(definitions, definition, sub)
        .arguments
        .iter()
        .find(|argument| argument.parameter.as_str() == parameter)
        .and_then(|argument| argument.unit)
        .unwrap_or_else(|| panic!("{definition}.{sub} writes {parameter} with a unit"));
    unit_of(definitions, definition, unit)
}

/// The unit of the first forall block of the entry definition `definition`.
pub(crate) fn forall_unit<'d>(definitions: &'d DefinitionList, definition: &str) -> &'d Unit {
    let unit = definitions
        .get(&in_entry(definition))
        .unwrap_or_else(|| panic!("the source defines {definition}"))
        .members
        .iter()
        .find(|member| member.kind == MemberKind::ForallConstraint)
        .and_then(|block| block.unit)
        .unwrap_or_else(|| panic!("{definition} writes a forall block with a unit"));
    unit_of(definitions, definition, unit)
}

fn unit_of<'d>(
    definitions: &'d DefinitionList,
    definition: &str,
    unit: reify_eval_source::UnitId,
) -> &'d Unit {
    definitions
        .get(&in_entry(definition))
        .expect("the definition was found above")
        .units
        .get(unit)
}

/// The steps of `out`, each asserted to have a declaration and to occur
/// once.
pub(crate) fn declared_steps<K: Kind>(out: &K::Out) -> Vec<Step> {
    let steps: Vec<Step> = K::steps(out).collect();
    for step in &steps {
        assert!(
            K::declares(out, step).is_some(),
            "{step:?} is a step with no declaration"
        );
    }
    let distinct: BTreeSet<&Step> = steps.iter().collect();
    assert_eq!(distinct.len(), steps.len(), "a step repeats: {steps:?}");
    steps
}
