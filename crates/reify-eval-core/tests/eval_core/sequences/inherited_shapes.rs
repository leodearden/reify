//! The census of what a new snapshot inherits (contract 4.4, 7.1, leaves
//! μ₁ and μ₂), from what the reference interpreter read answering the
//! snapshot edited from and the new one, with no code shared with the core.
//! A node is kept in a snapshot where a live request demanded it, or a
//! demanded answer reads it, directly or through what it reads. Once a
//! request that inherited is answered in full, the census looks for the two
//! shapes the order of confirming turns on, a change that stops at a node
//! answering the same and a reader that leaves a place it read before, and
//! for the two that inheriting a declarer turns on: a node answering alike
//! whose run comes to declare a child it did not, or stops declaring one.

use std::collections::BTreeSet;

use super::design::{Inputs, Key, ModelPath};
use super::reach::Shape;
use super::reference::{Reached, Reference};

/// One of the two snapshots: its inputs, the reference that answers it,
/// and the paths demanded of it. On the snapshot edited from, those are
/// the live requests' the new one inherits from; on the new one, the
/// request's that inherited.
pub struct Side<'a> {
    pub inputs: &'a Inputs,
    pub reference: &'a mut Reference,
    pub demanded: &'a [ModelPath],
}

/// The shapes a request on `later`, which inherited from `earlier`,
/// reached.
pub fn shapes(earlier: Side<'_>, later: Side<'_>) -> BTreeSet<Shape> {
    let changed = changed_keys(earlier.inputs, later.inputs);
    let read_before = read_from(earlier.reference, earlier.demanded);
    let read_after = read_from(later.reference, later.demanded);
    let mut reached = BTreeSet::new();
    let stopped = read_before.intersection(&read_after).any(|node| {
        reads_any(later.reference, node, &changed)
            && answers_alike(earlier.reference, later.reference, node)
    });
    if stopped {
        reached.insert(Shape::InheritedChangeStoppedAtUnchanged);
    }
    let kept = with_demand(read_before, earlier.demanded);
    let answered = with_demand(read_after, later.demanded);
    let left = kept
        .intersection(&answered)
        .any(|node| left_a_place(earlier.reference, later.reference, node));
    if left {
        reached.insert(Shape::InheritedReaderLeftBranch);
    }
    for node in kept.intersection(&answered) {
        if !answers_alike(earlier.reference, later.reference, node) {
            continue;
        }
        let before = earlier.reference.steps_declared_by(node);
        let after = later.reference.steps_declared_by(node);
        if before.iter().any(|step| !after.contains(step)) {
            reached.insert(Shape::InheritedChildDisappeared);
        }
        if after.iter().any(|step| !before.contains(step)) {
            reached.insert(Shape::InheritedChildAppeared);
        }
    }
    reached
}

/// Every input the answers at `demanded` read in `reference`, directly
/// or through what they read.
pub fn inputs_read(reference: &mut Reference, demanded: &[ModelPath]) -> BTreeSet<Key> {
    for path in demanded {
        let _judged_by_the_case_check = reference.answer(path);
    }
    let places = with_demand(read_from(reference, demanded), demanded);
    let read = places
        .iter()
        .flat_map(|place| reference.inputs_read_by(place));
    read.cloned().collect()
}

/// Each of `paths` whose work in `reference` reaches a place, with the
/// first it reaches, in the order of the paths.
pub fn readers(reference: &mut Reference, paths: &[ModelPath]) -> Vec<(ModelPath, ModelPath)> {
    let distinct: BTreeSet<&ModelPath> = paths.iter().collect();
    let mut readers = Vec::new();
    for path in distinct {
        let _judged_by_the_case_check = reference.answer(path);
        if let Some(first) = reference.reached_by(path).first() {
            readers.push((path.clone(), first.path().clone()));
        }
    }
    readers
}

/// The keys whose input differs between `earlier` and `later`, set,
/// changed or removed.
fn changed_keys(earlier: &Inputs, later: &Inputs) -> BTreeSet<Key> {
    let keys = earlier.keys().chain(later.keys());
    keys.filter(|key| earlier.get(*key) != later.get(*key))
        .cloned()
        .collect()
}

/// The places `from`'s answers read, directly or through what they read:
/// each reached by at least one read.
fn read_from(reference: &Reference, from: &[ModelPath]) -> BTreeSet<ModelPath> {
    let mut read = BTreeSet::new();
    let mut pending: Vec<&ModelPath> = from.iter().collect();
    while let Some(node) = pending.pop() {
        for place in reference.reached_by(node).iter().map(Reached::path) {
            if read.insert(place.clone()) {
                pending.push(place);
            }
        }
    }
    read
}

fn with_demand(mut places: BTreeSet<ModelPath>, demanded: &[ModelPath]) -> BTreeSet<ModelPath> {
    places.extend(demanded.iter().cloned());
    places
}

/// Whether the node at `node`, or a place it reads directly or through
/// what it reads, reads one of `keys`.
fn reads_any(reference: &Reference, node: &ModelPath, keys: &BTreeSet<Key>) -> bool {
    let mut reaches = read_from(reference, std::slice::from_ref(node));
    reaches.insert(node.clone());
    reaches.iter().any(|place| {
        reference
            .inputs_read_by(place)
            .any(|key| keys.contains(key))
    })
}

/// Whether `node` answers alike in both references.
fn answers_alike(earlier: &mut Reference, later: &mut Reference, node: &ModelPath) -> bool {
    match (earlier.answer(node), later.answer(node)) {
        (Ok(before), Ok(after)) => before == after,
        _ => false,
    }
}

/// Whether the work of `node` in `earlier` reached a place its work in
/// `later` did not.
fn left_a_place(earlier: &Reference, later: &Reference, node: &ModelPath) -> bool {
    let after: BTreeSet<&ModelPath> = later.reached_by(node).iter().map(Reached::path).collect();
    let mut before = earlier.reached_by(node).iter().map(Reached::path);
    before.any(|place| !after.contains(place))
}

mod tests {
    use super::super::case::{Case, HostEvent, Then};
    use super::super::design::*;
    use super::super::reach::{Reach, Shape};
    use super::super::session::{check, toy_core};

    /// Root scope "r": h, the input g divided by 100; p, h plus the input
    /// "own"; c, a collection of two cells over "x" and "y"; "detailed", a
    /// cell over the input d; and the picker q, reading the element of c at
    /// what "detailed" answers. With g = 30 and d = 0, h is 0 and q reads
    /// c/[0].
    fn design() -> Inputs {
        let r = |steps: &[&str]| declarer(steps.iter().map(|name| step(name)));
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (
                named("r.m"),
                members([
                    (step("h"), divided(cell([input("g")]), input("hundred"))),
                    (step("p"), cell([r(&["h"]), input("own")])),
                    (step("c"), collection(input("two"), input("element"))),
                    (step("detailed"), cell([input("d")])),
                    (step("q"), picker(r(&["detailed"]), r(&["c"]))),
                ]),
            ),
            (named("element"), declaration(cell([input("x")]))),
            (named("g"), int(30)),
            (named("hundred"), int(100)),
            (named("own"), int(1)),
            (named("two"), int(2)),
            (named("d"), int(0)),
            (named("x"), int(5)),
        ])
    }

    fn r(steps: &[&str]) -> ModelPath {
        path("r", steps.iter().map(|name| step(name)))
    }

    /// p and q demanded and left `then`, the edit `changes`, and p and q
    /// demanded on the edit.
    fn left_then_edited(then: Then, changes: Vec<(Key, Option<Val>)>) -> Reach {
        let demand = || vec![r(&["p"]), r(&["q"])];
        let case = Case {
            inputs: design(),
            events: vec![
                HostEvent::Evaluate {
                    on: 0,
                    paths: demand(),
                    budget: None,
                    then,
                },
                HostEvent::Edit { from: 0, changes },
                HostEvent::Evaluate {
                    on: 1,
                    paths: demand(),
                    budget: None,
                    then: Then::End,
                },
            ],
        };
        check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"))
    }

    /// g goes to 31, which leaves h at 0, and d to 1, so q reads c/[1].
    fn g_and_d() -> Vec<(Key, Option<Val>)> {
        vec![(named("g"), Some(int(31))), (named("d"), Some(int(1)))]
    }

    #[test]
    fn an_edit_of_a_snapshot_with_a_live_answered_request_inherits_and_reaches_both_shapes() {
        let reach = left_then_edited(Then::Leave, g_and_d());
        let shapes = [
            Shape::Inherited,
            Shape::InheritedChangeStoppedAtUnchanged,
            Shape::InheritedReaderLeftBranch,
        ];
        for shape in shapes {
            assert_eq!(reach.count(shape), 1, "{shape:?}: {reach:?}");
        }
        assert!(reach.count(Shape::AnswerRederived) > 0, "{reach:?}");
    }

    #[test]
    fn an_edit_of_a_snapshot_whose_request_ended_inherits_nothing() {
        let reach = left_then_edited(Then::End, g_and_d());
        let shapes = [
            Shape::Inherited,
            Shape::InheritedChangeStoppedAtUnchanged,
            Shape::InheritedReaderLeftBranch,
        ];
        for shape in shapes {
            assert_eq!(reach.count(shape), 0, "{shape:?}: {reach:?}");
        }
    }

    #[test]
    fn an_edit_of_a_limit_setting_inherits_nothing() {
        let mut changes = g_and_d();
        changes.push((depth_limit(), Some(bound(5))));
        let reach = left_then_edited(Then::Leave, changes);
        assert_eq!(reach.count(Shape::Inherited), 0, "{reach:?}");
    }

    /// G0 at seed 126 of REIFY_EVAL_CORE_SEQUENCES=2000, shrunk: the
    /// first request on snapshot 2, given a budget of 8 paths, inherits
    /// what the live request on snapshot 1 keeps, so it resolves fewer
    /// paths than a fresh reference needs and is answered within the
    /// budget. The budget check must judge it as a request that shares its
    /// resolutions, not as one that must be ended.
    #[rustfmt::skip]
    #[test]
    fn g0_case_from_seed_126() {
        let case = Case {
            inputs: inputs([
            ]),
            events: vec![
                HostEvent::Edit { from: 0, changes: vec![(root("r0"), Some(declaration(scope("s18")))), (named("s18"), Some(members([(step("m2"), cell([declarer([step("m1"), index(0)])])), (step("m4"), cell([declarer([step("m3")])]))])))] },
                HostEvent::Evaluate { on: 1, paths: vec![path("r0", [])], budget: None, then: Then::Leave },
                HostEvent::Edit { from: 1, changes: vec![(named("pk6"), Some(calls_value([])))] },
                HostEvent::Evaluate { on: 2, paths: vec![path("r0", [step("m4")]), path("r0", []), path("r0", [step("m2"), reify_eval_core::Step::new(reify_eval_core::Space::Named("toy.solve"), reify_eval_core::StepKey::Name("nest".into())), step("elems"), index(0)])], budget: Some(8), then: Then::End },
            ],
        };
        if let Err(mismatch) = check(&case, &toy_core) { panic!("{mismatch}") }
    }

    /// Root scope "r" whose member k is a call over the input a, declaring
    /// its children while the input flag reads true: at its one site [1],
    /// a cell over the call's sum divided by the input big, so the child
    /// adds 0 and k answers a either way.
    fn a_call_on_a_flag(holds: bool) -> Inputs {
        let child = divided(cell([]), input("big"));
        let k = when(call([input("a")], input("calls")), input("flag"));
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), members([(step("k"), k)])),
            (named("calls"), calls_value([site(&[1], false, 0, child)])),
            (named("a"), int(3)),
            (named("big"), int(1000)),
            (named("flag"), flag(holds)),
        ])
    }

    /// k demanded on `a_call_on_a_flag(holds)` and left live, the edit
    /// `changes`, and k demanded on the edit.
    fn flag_flipped_from(holds: bool, changes: Vec<(Key, Option<Val>)>) -> Reach {
        let demand = || vec![r(&["k"])];
        let case = Case {
            inputs: a_call_on_a_flag(holds),
            events: vec![
                HostEvent::Evaluate {
                    on: 0,
                    paths: demand(),
                    budget: None,
                    then: Then::Leave,
                },
                HostEvent::Edit { from: 0, changes },
                HostEvent::Evaluate {
                    on: 1,
                    paths: demand(),
                    budget: None,
                    then: Then::End,
                },
            ],
        };
        check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"))
    }

    /// The edit that sets flag to `to`.
    fn flag_set(to: bool) -> (Key, Option<Val>) {
        (named("flag"), Some(flag(to)))
    }

    #[test]
    fn a_declarer_answering_alike_that_stops_declaring_a_child_reaches_disappeared() {
        let reach = flag_flipped_from(true, vec![flag_set(false)]);
        assert_eq!(reach.count(Shape::Inherited), 1, "{reach:?}");
        assert_eq!(
            reach.count(Shape::InheritedChildDisappeared),
            1,
            "{reach:?}"
        );
        assert_eq!(reach.count(Shape::InheritedChildAppeared), 0, "{reach:?}");
    }

    #[test]
    fn a_declarer_answering_alike_that_comes_to_declare_a_child_reaches_appeared() {
        let reach = flag_flipped_from(false, vec![flag_set(true)]);
        assert_eq!(reach.count(Shape::Inherited), 1, "{reach:?}");
        assert_eq!(reach.count(Shape::InheritedChildAppeared), 1, "{reach:?}");
        assert_eq!(
            reach.count(Shape::InheritedChildDisappeared),
            0,
            "{reach:?}"
        );
    }

    #[test]
    fn a_declarer_whose_answer_changes_reaches_neither_child_shape() {
        for from in [true, false] {
            let changes = vec![flag_set(!from), (named("a"), Some(int(4)))];
            let reach = flag_flipped_from(from, changes);
            assert_eq!(reach.count(Shape::Inherited), 1, "{reach:?}");
            let shapes = [
                Shape::InheritedChildDisappeared,
                Shape::InheritedChildAppeared,
            ];
            for shape in shapes {
                assert_eq!(reach.count(shape), 0, "{shape:?} from {from}: {reach:?}");
            }
        }
    }

    /// g goes to 250, which moves h to 2: the change does not stop at h,
    /// and q reads what it read before.
    #[test]
    fn an_edit_that_changes_every_answer_it_reaches_inherits_and_reaches_neither_shape() {
        let reach = left_then_edited(Then::Leave, vec![(named("g"), Some(int(250)))]);
        assert_eq!(reach.count(Shape::Inherited), 1, "{reach:?}");
        let shapes = [
            Shape::InheritedChangeStoppedAtUnchanged,
            Shape::InheritedReaderLeftBranch,
        ];
        for shape in shapes {
            assert_eq!(reach.count(shape), 0, "{shape:?}: {reach:?}");
        }
    }
}
