//! The second output's definition list, as the snapshot inputs the kinds
//! read.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use reify_core::DefinitionName;
use reify_eval_core::{Input, InputKey, Limit};
use reify_eval_source::DefinitionList;

use super::Settings;
use crate::content::{content_of, member_table_content};
use crate::declarations::{self, AtRoot};
use crate::definition_table::DefinitionNames;
use crate::member_kinds::MemberKinds;
use crate::{step_map, unit_key};

/// A program's snapshot inputs, by key.
pub(crate) type Inputs = BTreeMap<InputKey, Input>;

/// The table of member kinds, the root marker, the definition names, one
/// member table and one input per unit of source for each definition, one
/// root declaration for each of `roots` in the list, and the core's depth
/// and children-per-node settings where `settings` bound them. A root not
/// in the list gets no input, so it answers absent. Panics if two inputs
/// built from the list share a key.
pub(crate) fn inputs(
    definitions: &DefinitionList,
    member_kinds: &MemberKinds,
    roots: &[DefinitionName],
    settings: &Settings,
) -> Inputs {
    let mut inputs = Inputs::from([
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
    ]);
    for definition in definitions {
        let content = member_table_content(&definition.members);
        insert_once(
            &mut inputs,
            declarations::member_table_key(&definition.name),
            Input::of(definition.members.clone(), content),
        );
        for (id, unit) in definition.units.iter() {
            insert_once(
                &mut inputs,
                unit_key::of(&definition.name, id),
                Input::of(unit.clone(), content_of(&unit.content)),
            );
        }
    }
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
    let limits = [
        (Limit::Depth, settings.path_depth),
        (Limit::ChildrenPerNode, settings.children_per_node),
    ];
    inputs.extend(limits.into_iter().filter_map(|(limit, setting)| {
        let setting = u64::from(setting?);
        Some((
            InputKey::Limit(limit),
            Input::of(setting, content_of(&setting)),
        ))
    }));
    inputs
}

/// Sets `key` to `input` in `inputs`. Panics if `key` is already set: a
/// program's inputs set each key once, so no input overwrites another.
fn insert_once(inputs: &mut Inputs, key: InputKey, input: Input) {
    match inputs.entry(key) {
        Entry::Occupied(set) => panic!(
            "{:?} is set twice: a program's inputs set each key once, so a definition \
             named twice cannot overwrite another's input",
            set.key()
        ),
        Entry::Vacant(slot) => {
            slot.insert(input);
        }
    }
}

/// The changes that make `previous` into `next`: each input of `next` that
/// `previous` lacks, or holds unequal, is set, and each key of `previous`
/// that `next` lacks is removed. They come in the keys' order.
pub(crate) fn changes(previous: &Inputs, next: &Inputs) -> Vec<(InputKey, Option<Input>)> {
    let set = next
        .iter()
        .filter(|(key, input)| previous.get(*key) != Some(*input))
        .map(|(key, input)| (key.clone(), Some(input.clone())));
    let removed = previous
        .keys()
        .filter(|key| !next.contains_key(*key))
        .map(|key| (key.clone(), None));
    let mut changes: Vec<_> = set.chain(removed).collect();
    changes.sort_by(|(a, _), (b, _)| a.cmp(b));
    changes
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use reify_eval_core::{Input, InputKey};
    use reify_eval_source::{DefinitionList, MemberTable};

    use super::{Inputs, changes, inputs, insert_once};
    use crate::Settings;
    use crate::content::{content_of, member_table_content};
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

    const PEG_PAIR: &str = "structure def Peg { param w : Length = 10mm   let area = w * w }\n\
                            structure def Pair { sub a : Peg { w = 10mm }  sub b : Peg }\n";

    fn program(source: &str) -> (DefinitionList, Inputs) {
        let definitions = compiled(source);
        let inputs = inputs(
            &definitions,
            &MemberKinds::built(),
            &[],
            &Settings::default(),
        );
        (definitions, inputs)
    }

    fn changed(before: &Inputs, after: &Inputs) -> BTreeMap<InputKey, Option<Input>> {
        changes(before, after).into_iter().collect()
    }

    #[test]
    fn an_edit_changes_only_the_inputs_that_differ() {
        let (before_definitions, before) = program(PEG_PAIR);
        let (peg, pair) = (in_entry("Peg"), in_entry("Pair"));
        let unit_of = |definition: &str, member: &str| {
            member_of(&before_definitions, definition, member)
                .unit
                .expect("the member has a unit")
        };

        let (_, default_edited) = program(&PEG_PAIR.replacen("= 10mm", "= 12mm", 1));
        let w = unit_key::of(&peg, unit_of("Peg", "w"));
        assert_eq!(
            changed(&before, &default_edited),
            BTreeMap::from([(w.clone(), Some(default_edited[&w].clone()))])
        );

        let (argued_definitions, argued) =
            program(&PEG_PAIR.replacen("sub b : Peg", "sub b : Peg { w = 22mm }", 1));
        let argument = member_of(&argued_definitions, "Pair", "b").arguments[0]
            .unit
            .expect("the argument has a unit");
        let added = unit_key::of(&pair, argument);
        assert!(!before.contains_key(&added));
        let pair_table = declarations::member_table_key(&pair);
        assert_eq!(
            changed(&before, &argued),
            BTreeMap::from([
                (pair_table.clone(), Some(argued[&pair_table].clone())),
                (added.clone(), Some(argued[&added].clone())),
            ])
        );

        let (_, let_removed) = program(&PEG_PAIR.replacen("   let area = w * w", "", 1));
        let peg_table = declarations::member_table_key(&peg);
        assert_eq!(
            changed(&before, &let_removed),
            BTreeMap::from([
                (peg_table.clone(), Some(let_removed[&peg_table].clone())),
                (unit_key::of(&peg, unit_of("Peg", "area")), None),
            ])
        );
    }

    fn empty_table() -> Input {
        let table = MemberTable::default();
        let content = member_table_content(&table);
        Input::of(table, content)
    }

    #[test]
    #[should_panic(expected = "instances.member-table[A]")]
    fn an_input_key_set_twice_is_refused_naming_the_key() {
        let mut inputs = Inputs::new();
        let key = declarations::member_table_key(&in_entry("A"));
        insert_once(&mut inputs, key.clone(), empty_table());
        insert_once(&mut inputs, key, empty_table());
    }

    #[test]
    fn inputs_under_distinct_keys_each_land() {
        let mut inputs = Inputs::new();
        for name in ["A", "B"] {
            let key = declarations::member_table_key(&in_entry(name));
            insert_once(&mut inputs, key, empty_table());
        }
        assert_eq!(inputs.len(), 2);
    }
}
