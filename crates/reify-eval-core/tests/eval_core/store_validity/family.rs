//! A family of snapshots of one small design: the inputs every snapshot
//! holds, the inputs that vary with the values each takes, and the paths
//! a session asks for and a check compares. A state is one snapshot of
//! the family: one value chosen for each varied input.

use reify_eval_core::{Input, InputKey, Path, StepKey};

/// An input that varies, with each value it takes under a label; a value
/// of none is the input removed.
pub struct Varied {
    pub key: InputKey,
    pub values: Vec<(&'static str, Option<Input>)>,
}

pub struct Family {
    pub name: &'static str,
    pub fixed: Vec<(InputKey, Input)>,
    pub varied: Vec<Varied>,
    /// The paths a session asks for.
    pub asked: Vec<Path>,
    /// The paths nobody asks for, compared all the same.
    pub never_asked: Vec<Path>,
    /// The places one source of members is instantiated at, if at several.
    pub places: Vec<Path>,
    pub holds: Holds,
}

/// What a family holds that a stored result can be of.
#[derive(Clone, Copy, PartialEq)]
pub enum Holds {
    NoSolve,
    /// A solve whose result the core files nowhere.
    ASolveNeverFiled,
    ASolve,
    ASolveAtEachOfTwoPlaces,
}

/// One snapshot of a family: for each varied input in order, which of its
/// values it holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct State(Vec<usize>);

/// One request of a session: `path` alone, on the snapshot `state` is.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub state: State,
    pub path: Path,
}

impl Family {
    /// Every state: each choice of one value per varied input.
    pub fn states(&self) -> Vec<State> {
        self.varied
            .iter()
            .fold(vec![State(Vec::new())], |states, varied| {
                states
                    .iter()
                    .flat_map(|state| {
                        (0..varied.values.len()).map(|value| {
                            let mut chosen = state.0.clone();
                            chosen.push(value);
                            State(chosen)
                        })
                    })
                    .collect()
            })
    }

    /// Every path a check compares: the asked ones, then the others.
    pub fn compared(&self) -> impl Iterator<Item = &Path> {
        self.asked.iter().chain(&self.never_asked)
    }

    /// The inputs of the snapshot `state` is.
    pub fn inputs(&self, state: &State) -> Vec<(InputKey, Input)> {
        let chosen = self
            .chosen(state)
            .filter_map(|(key, _, value)| Some((key.clone(), value.clone()?)));
        self.fixed.iter().cloned().chain(chosen).collect()
    }

    /// The edit that turns the snapshot `from` is into the one `to` is.
    pub fn edit(&self, from: &State, to: &State) -> Vec<(InputKey, Option<Input>)> {
        self.chosen(to)
            .zip(&from.0)
            .zip(&to.0)
            .filter(|((_, was), now)| was != now)
            .map(|(((key, _, value), _), _)| (key.clone(), value.clone()))
            .collect()
    }

    /// Every ask a session can make: each asked path on each state.
    pub fn asks(&self) -> Vec<Ask> {
        let states = self.states().into_iter();
        states
            .flat_map(|state| {
                self.asked.iter().map(move |path| Ask {
                    state: state.clone(),
                    path: path.clone(),
                })
            })
            .collect()
    }

    /// `ask` in words.
    pub fn described_ask(&self, ask: &Ask) -> String {
        let Ask { state, path } = ask;
        format!(
            "{} on the snapshot [{}]",
            shown(path),
            self.described(state)
        )
    }

    /// `state` in words: each varied input with the label of its value.
    pub fn described(&self, state: &State) -> String {
        let chosen: Vec<_> = self
            .chosen(state)
            .map(|(key, label, _)| format!("{} = {label}", shown_key(key)))
            .collect();
        chosen.join(", ")
    }

    /// Each varied input with the label and value `state` holds of it.
    fn chosen<'a>(
        &'a self,
        state: &'a State,
    ) -> impl Iterator<Item = (&'a InputKey, &'static str, &'a Option<Input>)> {
        self.varied.iter().zip(&state.0).map(|(varied, value)| {
            let (label, value) = &varied.values[*value];
            (&varied.key, *label, value)
        })
    }
}

/// `path` as its root and steps, each by its key, joined by "/".
pub fn shown(path: &Path) -> String {
    let steps = path.steps().iter().map(|step| match step.key() {
        StepKey::Name(name) => name.to_string(),
        other => format!("{other:?}"),
    });
    let root = path.root_name().name().to_owned();
    [root]
        .into_iter()
        .chain(steps)
        .collect::<Vec<_>>()
        .join("/")
}

/// `key` by its name, or as the limit setting it is.
fn shown_key(key: &InputKey) -> String {
    match key {
        InputKey::Root(root) => format!("root {}", root.name()),
        InputKey::Named(name) => name.to_string(),
        InputKey::Limit(limit) => format!("the {limit:?} setting"),
    }
}

mod tests {
    use super::{Family, Holds, Varied};
    use crate::toy;

    fn two_by_two() -> Family {
        let values = |a, b| vec![("first", Some(toy::input_of(a))), ("second", b)];
        Family {
            name: "two by two",
            fixed: vec![toy::named("fixed", 0_i64)],
            varied: vec![
                Varied {
                    key: toy::named("x", 0_i64).0,
                    values: values(1_i64, Some(toy::input_of(2_i64))),
                },
                Varied {
                    key: toy::named("y", 0_i64).0,
                    values: values(3_i64, None),
                },
            ],
            asked: Vec::new(),
            never_asked: Vec::new(),
            places: Vec::new(),
            holds: Holds::NoSolve,
        }
    }

    #[test]
    fn a_family_has_a_state_for_each_choice_of_values() {
        assert_eq!(two_by_two().states().len(), 4);
    }

    #[test]
    fn a_state_holds_the_fixed_inputs_and_each_chosen_value_that_is_not_removed() {
        let family = two_by_two();
        let held: Vec<_> = family
            .states()
            .iter()
            .map(|state| family.inputs(state).len())
            .collect();
        assert_eq!(held, [3, 2, 3, 2]);
    }

    #[test]
    fn an_edit_names_only_the_inputs_whose_value_differs() {
        let family = two_by_two();
        let states = family.states();
        let keys = |from: usize, to: usize| -> Vec<_> {
            let edit = family.edit(&states[from], &states[to]);
            edit.into_iter()
                .map(|(key, value)| (key, value.is_some()))
                .collect()
        };
        let (x, y) = (toy::named("x", 0_i64).0, toy::named("y", 0_i64).0);
        assert_eq!(keys(0, 0), []);
        assert_eq!(keys(0, 1), [(y.clone(), false)]);
        assert_eq!(keys(1, 2), [(x, true), (y, true)]);
    }

    #[test]
    fn a_state_is_described_by_the_label_of_each_value() {
        let family = two_by_two();
        let described = family.described(&family.states()[1]);
        assert_eq!(described, "x = first, y = second");
    }
}
