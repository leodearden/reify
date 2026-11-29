//! The second output's definition list, as the snapshot inputs the kinds
//! read.

use reify_core::DefinitionName;
use reify_eval_core::{Input, InputKey, Limit};
use reify_eval_source::DefinitionList;

use super::Settings;
use crate::content::{content_of, member_table_content};
use crate::declarations::{self, AtRoot};
use crate::definition_table::DefinitionNames;
use crate::member_kinds::MemberKinds;
use crate::{step_map, unit_key};

/// The table of member kinds, the root marker, the definition names, one
/// member table and one input per unit of source for each definition, one
/// root declaration for each of `roots` in the list, and the core's depth
/// setting where `settings` bound the path depth. A root not in the list
/// gets no input, so it answers absent.
pub(crate) fn inputs(
    definitions: &DefinitionList,
    member_kinds: &MemberKinds,
    roots: &[DefinitionName],
    settings: &Settings,
) -> Vec<(InputKey, Input)> {
    let mut inputs = vec![
        (
            declarations::member_kinds_key(),
            Input::of(member_kinds.clone(), member_kinds.content()),
        ),
        (
            declarations::at_root_key(),
            Input::of(AtRoot, content_of(&AtRoot)),
        ),
        (declarations::definition_names_key(), {
            let names = DefinitionNames::of(definitions);
            let content = content_of(&names);
            Input::of(names, content)
        }),
    ];
    inputs.extend(definitions.iter().map(|definition| {
        let content = member_table_content(&definition.members);
        (
            declarations::member_table_key(&definition.name),
            Input::of(definition.members.clone(), content),
        )
    }));
    inputs.extend(definitions.iter().flat_map(|definition| {
        definition.units.iter().map(|(id, unit)| {
            (
                unit_key::of(&definition.name, id),
                Input::of(unit.clone(), content_of(&unit.content)),
            )
        })
    }));
    inputs.extend(
        roots
            .iter()
            .filter(|root| definitions.get(root).is_some())
            .map(|root| {
                let declaration = declarations::root_instance(root);
                let content = declaration.content();
                (
                    InputKey::Root(step_map::root(root)),
                    Input::of(declaration, content),
                )
            }),
    );
    inputs.extend(settings.path_depth.map(|depth| {
        let depth = u64::from(depth);
        (
            InputKey::Limit(Limit::Depth),
            Input::of(depth, content_of(&depth)),
        )
    }));
    inputs
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use reify_eval_core::{Input, InputKey};
    use reify_eval_source::DefinitionList;

    use super::inputs;
    use crate::Settings;
    use crate::content::content_of;
    use crate::member_kinds::MemberKinds;
    use crate::test_support::{compiled, in_entry, member_of};
    use crate::{declarations, unit_key};

    fn loaded(source: &str) -> (DefinitionList, HashMap<InputKey, Input>) {
        let definitions = compiled(source);
        let inputs = inputs(
            &definitions,
            &MemberKinds::built(),
            &[],
            &Settings::default(),
        )
        .into_iter()
        .collect();
        (definitions, inputs)
    }

    const TWINS: &str = "structure def A { param t : Length = 1mm  let u = t * 3 }\n\
                         structure def B { param t : Length = 1mm  let u = t * 3 }\n";

    #[test]
    fn every_unit_is_an_input_under_its_definition_and_index() {
        let (definitions, inputs) = loaded(TWINS);
        let mut entry_units = 0;
        for definition in &definitions {
            for (id, unit) in definition.units.iter() {
                if [in_entry("A"), in_entry("B")].contains(&definition.name) {
                    entry_units += 1;
                }
                assert_eq!(
                    inputs.get(&unit_key::of(&definition.name, id)),
                    Some(&Input::of(unit.clone(), content_of(&unit.content))),
                    "unit {} of {:?}",
                    id.index(),
                    definition.name
                );
            }
        }
        assert_eq!(
            entry_units, 4,
            "each entry definition has a unit per value written"
        );
    }

    #[test]
    fn identical_definitions_give_equal_contents_under_distinct_keys() {
        let (definitions, inputs) = loaded(TWINS);
        let u = |name: &str| {
            let unit = member_of(&definitions, name, "u")
                .unit
                .expect("`u` has a unit");
            unit_key::of(&in_entry(name), unit)
        };
        let (a, b) = (u("A"), u("B"));
        assert_ne!(a, b);
        assert_eq!(inputs[&a], inputs[&b]);
    }

    #[test]
    fn editing_one_literal_changes_one_unit_input_and_not_the_member_table() {
        let (definitions, before) = loaded(TWINS);
        let (_, after) = loaded(&TWINS.replacen("t * 3", "t * 4", 1));
        let a = in_entry("A");
        let changed: Vec<&InputKey> = before
            .iter()
            .filter(|(key, input)| after.get(*key) != Some(*input))
            .map(|(key, _)| key)
            .collect();
        let edited = member_of(&definitions, "A", "u")
            .unit
            .expect("`u` has a unit");
        assert_eq!(changed, [&unit_key::of(&a, edited)]);
        assert_eq!(
            before[&declarations::member_table_key(&a)],
            after[&declarations::member_table_key(&a)]
        );
    }
}
