//! The one map between a typed path's steps and the core's steps
//! (docs/prds/instances-on-the-core.md section 15 item 2), both ways.
//!
//! The spaces: a member by its name in space `member`; an instance's fixed
//! children by their word in space `fixed`; a definition's member table
//! below `defs` in space `definition`, keyed by the definition's path text;
//! an instance's constraint by its position `k` in space `constraint`; an
//! instance's guard cell by its `k` in space `guard`; what a sub's
//! declarer wrote in its braces: a member by its name in space
//! `braces-member`, a constraint by its position `k` among the braces'
//! constraints in space `braces-constraint`, and a guard cell by its `k`
//! among the braces' guards in space `braces-guard`; an element of a
//! collection, or of a forall block's constraint, in space `element`, a
//! position as an index and a key as a name (a collection is a list or
//! keyed, never both); and a list collection's count cell, by the
//! collection's name, in space `count`, apart from the members, so a member
//! and a count of one name never collide. An instance's value, `/as-value`,
//! is a fixed child, apart from a member called `as_value`. An instance's
//! member lists, `children`, `members` and `descendants`, and a
//! collection's `descendants`, are in space `query`, apart from members of
//! those names; no typed step names them, so a host cannot ask for one, and
//! the reader reaches them only through a structural query. There is no
//! `/braces` node: a typed `/braces` and the step after it are one core
//! step, so the typed steps are mapped as a list.
//! So a typed `/defs[Name]` is two core steps, `fixed:defs` then
//! `definition:Name`. A kind reads a core step back to a typed name here,
//! never by matching its text.
//!
//! Only the steps a kind of this crate declares are mapped. A leaf that
//! declares another kind of step adds its space and its arm of
//! `core_steps` here.

use std::str::FromStr;

use reify_core::{DefinitionName, InstancePath, PathElement, PathKey, PathName, PathStep};
use reify_eval_core::{Root, Space, Step, StepKey};
use reify_eval_source::InstanceQuery;

const MEMBER: Space = Space::Named("member");
const FIXED: Space = Space::Named("fixed");
const DEFINITION: Space = Space::Named("definition");
const CONSTRAINT: Space = Space::Named("constraint");
const GUARD: Space = Space::Named("guard");
const BRACES_MEMBER: Space = Space::Named("braces-member");
const BRACES_CONSTRAINT: Space = Space::Named("braces-constraint");
const BRACES_GUARD: Space = Space::Named("braces-guard");
const ELEMENT: Space = Space::Named("element");
const COUNT: Space = Space::Named("count");
const QUERY: Space = Space::Named("query");

/// The fixed child holding the definition table, by the word a typed path
/// prints for it.
const DEFS_WORD: &str = "defs";
/// The fixed child holding an instance's summary.
const SUMMARY_WORD: &str = "summary";
/// The fixed child holding the built-in verdict on an instance's arguments.
const ARGUMENTS_WORD: &str = "arguments";
/// The fixed child holding an instance read as a value.
const AS_VALUE_WORD: &str = "as-value";

/// The member called `name`.
pub(crate) fn member(name: &PathName) -> Step {
    Step::new(MEMBER, StepKey::Name(name.as_str().into()))
}

/// The member name `step` is the step of; none for a step of another space.
pub(crate) fn member_name(step: &Step) -> Option<PathName> {
    match (step.space(), step.key()) {
        (MEMBER, StepKey::Name(text)) => PathName::new(&**text).ok(),
        _ => None,
    }
}

/// The fixed child holding the definition table.
pub(crate) fn defs() -> Step {
    Step::new(FIXED, StepKey::Name(DEFS_WORD.into()))
}

/// The fixed child holding an instance's summary.
pub(crate) fn summary() -> Step {
    Step::new(FIXED, StepKey::Name(SUMMARY_WORD.into()))
}

/// The fixed child holding the built-in verdict on an instance's arguments.
pub(crate) fn arguments() -> Step {
    Step::new(FIXED, StepKey::Name(ARGUMENTS_WORD.into()))
}

/// The fixed child holding an instance read as a value.
pub(crate) fn as_value() -> Step {
    Step::new(FIXED, StepKey::Name(AS_VALUE_WORD.into()))
}

/// The list a structural query `query` reads of an instance, or, for
/// descendants, of a collection.
pub(crate) fn structural_query(query: InstanceQuery) -> Step {
    let word = match query {
        InstanceQuery::Children => "children",
        InstanceQuery::Members => "members",
        InstanceQuery::Descendants => "descendants",
    };
    Step::new(QUERY, StepKey::Name(word.into()))
}

/// The member table of `definition`, below `defs`.
pub(crate) fn definition(definition: &DefinitionName) -> Step {
    Step::new(
        DEFINITION,
        StepKey::Name(definition_text(definition).into()),
    )
}

/// The definition `step` is the step of; none for a step of another space.
pub(crate) fn definition_name(step: &Step) -> Option<DefinitionName> {
    match (step.space(), step.key()) {
        (DEFINITION, StepKey::Name(text)) => InstancePath::from_str(text)
            .ok()
            .filter(|path| path.steps().is_empty())
            .map(|path| path.root().clone()),
        _ => None,
    }
}

/// A definition's text: the path text of the definition alone, which
/// `definition_name` parses back.
pub(crate) fn definition_text(definition: &DefinitionName) -> String {
    InstancePath::new(definition.clone()).to_string()
}

/// The constraint at position `k` among an instance's constraints.
pub(crate) fn constraint(k: u64) -> Step {
    Step::new(CONSTRAINT, StepKey::Index(k))
}

/// The position of the constraint `step` is the step of; none for a step
/// of another space.
pub(crate) fn constraint_index(step: &Step) -> Option<u64> {
    match (step.space(), step.key()) {
        (CONSTRAINT, StepKey::Index(k)) => Some(*k),
        _ => None,
    }
}

/// The guard cell `k` of an instance.
pub(crate) fn guard(k: u64) -> Step {
    Step::new(GUARD, StepKey::Index(k))
}

/// The `k` of the guard cell `step` is the step of; none for a step of
/// another space.
pub(crate) fn guard_index(step: &Step) -> Option<u64> {
    match (step.space(), step.key()) {
        (GUARD, StepKey::Index(k)) => Some(*k),
        _ => None,
    }
}

/// The member called `name` written in a sub's braces.
pub(crate) fn braces_member(name: &PathName) -> Step {
    Step::new(BRACES_MEMBER, StepKey::Name(name.as_str().into()))
}

/// The braces member name `step` is the step of; none for a step of
/// another space.
pub(crate) fn braces_member_name(step: &Step) -> Option<PathName> {
    match (step.space(), step.key()) {
        (BRACES_MEMBER, StepKey::Name(text)) => PathName::new(&**text).ok(),
        _ => None,
    }
}

/// The constraint at position `k` among those written in a sub's braces.
pub(crate) fn braces_constraint(k: u64) -> Step {
    Step::new(BRACES_CONSTRAINT, StepKey::Index(k))
}

/// The position of the braces constraint `step` is the step of; none for a
/// step of another space.
pub(crate) fn braces_constraint_index(step: &Step) -> Option<u64> {
    match (step.space(), step.key()) {
        (BRACES_CONSTRAINT, StepKey::Index(k)) => Some(*k),
        _ => None,
    }
}

/// The guard cell `k` among the guards written in a sub's braces, an
/// argument's or a member's.
pub(crate) fn braces_guard(k: u64) -> Step {
    Step::new(BRACES_GUARD, StepKey::Index(k))
}

/// The `k` of the braces guard cell `step` is the step of; none for a step
/// of another space.
pub(crate) fn braces_guard_index(step: &Step) -> Option<u64> {
    match (step.space(), step.key()) {
        (BRACES_GUARD, StepKey::Index(k)) => Some(*k),
        _ => None,
    }
}

/// The element `element` of a collection, or of a forall block's
/// constraint.
pub(crate) fn element(element: &PathElement) -> Step {
    let key = match element {
        PathElement::Index(position) => StepKey::Index(*position),
        PathElement::Key(key) => StepKey::Name(key.as_str().into()),
    };
    Step::new(ELEMENT, key)
}

/// The element `step` is the step of; none for a step of another space.
pub(crate) fn element_of(step: &Step) -> Option<PathElement> {
    match (step.space(), step.key()) {
        (ELEMENT, StepKey::Index(position)) => Some(PathElement::Index(*position)),
        (ELEMENT, StepKey::Name(key)) => Some(PathElement::Key(PathKey::new(&**key))),
        _ => None,
    }
}

/// The count cell of the list collection `collection`.
pub(crate) fn count(collection: &PathName) -> Step {
    Step::new(COUNT, StepKey::Name(collection.as_str().into()))
}

/// The collection the count cell `step` is the step of; none for a step of
/// another space.
pub(crate) fn count_name(step: &Step) -> Option<PathName> {
    match (step.space(), step.key()) {
        (COUNT, StepKey::Name(text)) => PathName::new(&**text).ok(),
        _ => None,
    }
}

/// The core root of the instance of `definition`.
pub(crate) fn root(definition: &DefinitionName) -> Root {
    Root::named(definition_text(definition))
}

/// The core steps of a typed path's `steps`, in order; or the first typed
/// step at which no kind of this crate declares a child. `/braces` is read
/// with the step after it, as one core step ([`braces_child`]); `/braces`
/// alone names no node.
pub(crate) fn core_steps(steps: &[PathStep]) -> Result<Vec<Step>, &PathStep> {
    let mut core = Vec::new();
    let mut rest = steps;
    while let Some((step, after)) = rest.split_first() {
        rest = after;
        if *step == PathStep::Braces {
            let Some((child, after)) = after.split_first() else {
                return Err(step);
            };
            core.push(braces_child(child).ok_or(step)?);
            rest = after;
            continue;
        }
        core.extend(step_steps(step).ok_or(step)?);
    }
    Ok(core)
}

/// The core step of `/braces` followed by `after`: `.name`, a braces
/// member; `/constraint[k]`, a braces constraint; `/guard[k]`, a braces
/// guard cell; none after any other step.
pub(crate) fn braces_child(after: &PathStep) -> Option<Step> {
    match after {
        PathStep::Member(name) => Some(braces_member(name)),
        PathStep::Constraint(k) => Some(braces_constraint(*k)),
        PathStep::Guard(k) => Some(braces_guard(*k)),
        PathStep::Element(_)
        | PathStep::AsValue
        | PathStep::Defs(_)
        | PathStep::Summary
        | PathStep::Arguments
        | PathStep::Braces
        | PathStep::Purpose(_)
        | PathStep::Count(_)
        | PathStep::At(_)
        | PathStep::Auto(_)
        | PathStep::MadeList
        | PathStep::Made(_)
        | PathStep::Open(_)
        | PathStep::Problem
        | PathStep::Solves => None,
    }
}

/// The core steps of one typed step read alone; none where no kind of this
/// crate declares a child at such a step.
fn step_steps(step: &PathStep) -> Option<Vec<Step>> {
    match step {
        PathStep::Member(name) => Some(vec![member(name)]),
        PathStep::Defs(d) => Some(vec![defs(), definition(d)]),
        PathStep::Constraint(k) => Some(vec![constraint(*k)]),
        PathStep::Summary => Some(vec![summary()]),
        PathStep::Arguments => Some(vec![arguments()]),
        PathStep::Guard(k) => Some(vec![guard(*k)]),
        PathStep::Element(e) => Some(vec![element(e)]),
        PathStep::Count(collection) => Some(vec![count(collection)]),
        PathStep::AsValue => Some(vec![as_value()]),
        PathStep::Braces
        | PathStep::Purpose(_)
        | PathStep::At(_)
        | PathStep::Auto(_)
        | PathStep::MadeList
        | PathStep::Made(_)
        | PathStep::Open(_)
        | PathStep::Problem
        | PathStep::Solves => None,
    }
}

#[cfg(test)]
mod tests {
    use reify_core::{
        DefinitionName, InstancePath, ModuleName, PathElement, PathKey, PathName, PathStep,
    };

    use super::{
        arguments, as_value, braces_constraint, braces_constraint_index, braces_guard,
        braces_guard_index, braces_member, braces_member_name, constraint, constraint_index,
        core_steps, count, count_name, definition, definition_name, defs, element, element_of,
        guard, guard_index, member, member_name, root, summary,
    };

    fn name(text: &str) -> PathName {
        PathName::new(text).expect("a test name is an identifier")
    }

    fn in_entry(text: &str) -> DefinitionName {
        DefinitionName::new(None, name(text))
    }

    fn qualified() -> DefinitionName {
        let module =
            ModuleName::new(vec![name("std"), name("units")]).expect("a module of two segments");
        DefinitionName::new(Some(module), name("Plate"))
    }

    /// Member names, including those that read like a fixed child's word.
    fn member_names() -> Vec<PathName> {
        [
            "t",
            "body",
            "summary",
            "arguments",
            "defs",
            "as_value",
            "_x9",
        ]
        .into_iter()
        .map(name)
        .collect()
    }

    fn definitions() -> Vec<DefinitionName> {
        vec![in_entry("Plate"), qualified()]
    }

    const POSITIONS: [u64; 3] = [0, 1, 7];

    /// Elements by position and by key, keys that read like path text and
    /// the empty key included.
    fn elements() -> Vec<PathElement> {
        let keys = ["intake", "a.b/c]", "", "0"]
            .into_iter()
            .map(|key| PathElement::Key(PathKey::new(key)));
        POSITIONS
            .into_iter()
            .map(PathElement::Index)
            .chain(keys)
            .collect()
    }

    #[test]
    fn an_element_step_reads_back_as_its_element() {
        for e in elements() {
            assert_eq!(element_of(&element(&e)), Some(e.clone()), "{e:?}");
        }
        assert_ne!(
            element(&PathElement::Index(0)),
            element(&PathElement::Key(PathKey::new("0")))
        );
    }

    #[test]
    fn a_count_step_reads_back_as_its_collection() {
        for n in member_names() {
            assert_eq!(count_name(&count(&n)), Some(n.clone()), "{n:?}");
        }
    }

    #[test]
    fn a_member_step_reads_back_as_its_name() {
        for n in member_names() {
            assert_eq!(member_name(&member(&n)), Some(n.clone()), "{n:?}");
        }
    }

    #[test]
    fn a_definition_step_reads_back_as_its_definition() {
        for d in definitions() {
            assert_eq!(definition_name(&definition(&d)), Some(d.clone()), "{d:?}");
        }
    }

    #[test]
    fn a_braces_member_step_reads_back_as_its_name() {
        for n in member_names() {
            assert_eq!(
                braces_member_name(&braces_member(&n)),
                Some(n.clone()),
                "{n:?}"
            );
        }
    }

    #[test]
    fn a_constraint_step_reads_back_as_its_position() {
        for k in POSITIONS {
            assert_eq!(constraint_index(&constraint(k)), Some(k));
            assert_eq!(braces_constraint_index(&braces_constraint(k)), Some(k));
        }
    }

    #[test]
    fn a_guard_step_reads_back_as_its_k() {
        for k in POSITIONS {
            assert_eq!(guard_index(&guard(k)), Some(k));
            assert_eq!(braces_guard_index(&braces_guard(k)), Some(k));
            assert_eq!(guard_index(&braces_guard(k)), None);
            assert_eq!(braces_guard_index(&guard(k)), None);
        }
    }

    #[test]
    fn the_spaces_are_disjoint() {
        for n in member_names() {
            assert_eq!(definition_name(&member(&n)), None, "{n:?}");
            assert_eq!(constraint_index(&member(&n)), None, "{n:?}");
        }
        for d in definitions() {
            assert_eq!(member_name(&definition(&d)), None, "{d:?}");
            assert_eq!(constraint_index(&definition(&d)), None, "{d:?}");
        }
        for k in POSITIONS {
            assert_eq!(member_name(&constraint(k)), None, "{k}");
            assert_eq!(definition_name(&constraint(k)), None, "{k}");
            assert_eq!(guard_index(&constraint(k)), None, "{k}");
            assert_eq!(constraint_index(&guard(k)), None, "{k}");
            assert_eq!(member_name(&guard(k)), None, "{k}");
        }
        for n in member_names() {
            let step = braces_member(&n);
            assert_eq!(member_name(&step), None, "{n:?}");
            assert_eq!(constraint_index(&step), None, "{n:?}");
            assert_eq!(guard_index(&step), None, "{n:?}");
            assert_eq!(braces_guard_index(&step), None, "{n:?}");
            assert_eq!(braces_constraint_index(&step), None, "{n:?}");
            assert_eq!(braces_member_name(&member(&n)), None, "{n:?}");
            assert_ne!(step, member(&n), "{n:?}");
        }
        for k in POSITIONS {
            let step = braces_constraint(k);
            assert_eq!(member_name(&step), None, "{k}");
            assert_eq!(constraint_index(&step), None, "{k}");
            assert_eq!(guard_index(&step), None, "{k}");
            assert_eq!(braces_guard_index(&step), None, "{k}");
            assert_eq!(braces_member_name(&step), None, "{k}");
            for other in [constraint(k), guard(k), braces_guard(k)] {
                assert_eq!(braces_constraint_index(&other), None, "{other:?}");
                assert_eq!(braces_member_name(&other), None, "{other:?}");
            }
        }
        for fixed in [defs(), summary(), arguments(), as_value()] {
            assert_eq!(member_name(&fixed), None, "{fixed:?}");
            assert_eq!(definition_name(&fixed), None, "{fixed:?}");
            assert_eq!(constraint_index(&fixed), None, "{fixed:?}");
            for n in member_names() {
                assert_ne!(member(&n), fixed, "{n:?}");
            }
        }
        assert_ne!(summary(), arguments());
        assert_ne!(as_value(), summary());
        assert_ne!(as_value(), arguments());
        let mut others = vec![defs(), summary(), arguments(), as_value()];
        others.extend(member_names().iter().map(member));
        others.extend(member_names().iter().map(braces_member));
        others.extend(definitions().iter().map(definition));
        for k in POSITIONS {
            others.extend([
                constraint(k),
                guard(k),
                braces_constraint(k),
                braces_guard(k),
            ]);
        }
        for other in &others {
            assert_eq!(element_of(other), None, "{other:?}");
            assert_eq!(count_name(other), None, "{other:?}");
        }
        for e in elements() {
            assert_eq!(member_name(&element(&e)), None, "{e:?}");
            assert_eq!(count_name(&element(&e)), None, "{e:?}");
            assert_eq!(constraint_index(&element(&e)), None, "{e:?}");
            assert_eq!(guard_index(&element(&e)), None, "{e:?}");
        }
        for n in member_names() {
            assert_ne!(count(&n), member(&n), "{n:?}");
            assert_eq!(member_name(&count(&n)), None, "{n:?}");
            assert_eq!(element_of(&count(&n)), None, "{n:?}");
        }
    }

    #[test]
    fn a_typed_step_maps_to_the_core_steps_its_kinds_declare() {
        for n in member_names() {
            assert_eq!(
                core_steps(&[PathStep::Member(n.clone())]),
                Ok(vec![member(&n)])
            );
        }
        for d in definitions() {
            assert_eq!(
                core_steps(&[PathStep::Defs(d.clone())]),
                Ok(vec![defs(), definition(&d)])
            );
        }
        for k in POSITIONS {
            assert_eq!(
                core_steps(&[PathStep::Constraint(k)]),
                Ok(vec![constraint(k)])
            );
            assert_eq!(core_steps(&[PathStep::Guard(k)]), Ok(vec![guard(k)]));
        }
        assert_eq!(core_steps(&[PathStep::Summary]), Ok(vec![summary()]));
        assert_eq!(core_steps(&[PathStep::Arguments]), Ok(vec![arguments()]));
        assert_eq!(core_steps(&[PathStep::AsValue]), Ok(vec![as_value()]));
        assert_ne!(as_value(), member(&name("as_value")));

        let vents = name("vents");
        assert_eq!(
            core_steps(&[PathStep::Count(vents.clone())]),
            Ok(vec![count(&vents)])
        );
        let second = PathElement::Index(2);
        assert_eq!(
            core_steps(&[
                PathStep::Member(vents.clone()),
                PathStep::Element(second.clone())
            ]),
            Ok(vec![member(&vents), element(&second)])
        );
        let intake = PathElement::Key(PathKey::new("intake"));
        assert_eq!(
            core_steps(&[PathStep::Constraint(0), PathStep::Element(intake.clone())]),
            Ok(vec![constraint(0), element(&intake)])
        );
    }

    #[test]
    fn braces_and_the_step_after_are_one_core_step_and_braces_otherwise_no_node() {
        let t = name("t");
        for n in member_names() {
            assert_eq!(
                core_steps(&[
                    PathStep::Member(t.clone()),
                    PathStep::Braces,
                    PathStep::Member(n.clone())
                ]),
                Ok(vec![member(&t), braces_member(&n)]),
                "{n:?}"
            );
        }
        for k in POSITIONS {
            assert_eq!(
                core_steps(&[PathStep::Braces, PathStep::Constraint(k)]),
                Ok(vec![braces_constraint(k)])
            );
            assert_eq!(
                core_steps(&[PathStep::Braces, PathStep::Guard(k)]),
                Ok(vec![braces_guard(k)])
            );
        }
        assert_eq!(core_steps(&[PathStep::Braces]), Err(&PathStep::Braces));
        for after in [
            PathStep::Summary,
            PathStep::Arguments,
            PathStep::Braces,
            PathStep::Element(PathElement::Index(0)),
        ] {
            assert_eq!(
                core_steps(&[PathStep::Braces, after.clone()]),
                Err(&PathStep::Braces),
                "{after:?}"
            );
        }
        assert_eq!(
            core_steps(&[PathStep::Problem, PathStep::Member(t)]),
            Err(&PathStep::Problem)
        );
    }

    #[test]
    fn a_root_is_named_by_its_definitions_path_text() {
        for d in definitions() {
            assert_eq!(
                root(&d).name(),
                InstancePath::new(d.clone()).to_string(),
                "{d:?}"
            );
        }
    }
}
