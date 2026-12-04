//! The gate: each family walked at every setting of how many alternative
//! records the store keeps, with every count of what the walk reached
//! above zero wherever the family and the setting let a stored result be
//! found; then walked once more with each request left live until the
//! next, every record kept, with something told from what a snapshot
//! inherited. REIFY_EVAL_CORE_STORE_VALIDITY=N walks sessions of up to N
//! asks in place of the gate's, at every setting.

use std::env::{self, VarError};

use reify_eval_core::{Core, Store};

use super::families::{
    a_call_declaring_its_child_only_when_on, a_constraint_over_a_call_s_child,
    a_constraint_over_a_child_an_independent_call_declared,
    a_grandchild_under_a_call_declaring_its_child_only_when_on,
    a_solve_over_a_call_s_child_at_two_depths, a_solve_over_plain_cells, cells_behind_a_guard,
    limits_on_a_call_and_its_child_under_a_trial, roots_of_one_source_binding_k,
    sibling_instances_of_one_source, slots_reading_their_arguments,
};
use super::family::Family;
use super::inheriting;
use super::walk::walk;
use crate::toy;

/// Sets the longest session walked, in asks, and walks every setting.
const WIDEN: &str = "REIFY_EVAL_CORE_STORE_VALIDITY";

/// The longest session the gate walks, in asks.
const GATE_ASKS: u32 = 2;

/// A setting of `Builder::rested_on_alternatives`; none is it left unset.
type Alternatives = Option<usize>;

/// The settings that differ over sessions of `GATE_ASKS` asks: every
/// record kept, and a second record displacing the first.
const GATE_ALTERNATIVES: [Alternatives; 2] = [None, Some(1)];

const EVERY_ALTERNATIVES: [Alternatives; 4] = [None, Some(0), Some(1), Some(2)];

/// How far a walk goes.
struct Extent {
    /// The longest session, in asks.
    longest: u32,
    alternatives: &'static [Alternatives],
}

/// The gate's extent, unless `WIDEN` names a number of asks.
fn extent() -> Extent {
    match env::var(WIDEN) {
        Err(VarError::NotPresent) => Extent {
            longest: GATE_ASKS,
            alternatives: &GATE_ALTERNATIVES,
        },
        Ok(text) => Extent {
            longest: text
                .parse()
                .unwrap_or_else(|_| panic!("{WIDEN}={text:?} is not a number of asks")),
            alternatives: &EVERY_ALTERNATIVES,
        },
        Err(unreadable) => panic!("{WIDEN} cannot be read: {unreadable}"),
    }
}

/// A core with every toy kind on `store`, keeping `alternatives`
/// alternative records. It has no toy kernel: no family holds a shape.
fn toy_core(alternatives: Alternatives, store: Store) -> Core {
    let builder = toy::with_every_kind().on_store(store);
    match alternatives {
        Some(count) => builder.rested_on_alternatives(count).build(),
        None => builder.build(),
    }
}

/// What a family holds that a stored result can be of.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    NoSolve,
    /// A solve whose result the core files nowhere.
    ASolveNeverFiled,
    ASolve,
    ASolveAtEachOfTwoPlaces,
}

/// The counts of solves: all of them, and the one that needs two places.
const ANOTHER_PLACE: &str = "stored solves found at another place";
const OF_SOLVES: [&str; 4] = [
    "stored solves found",
    "stored solves found on another snapshot",
    ANOTHER_PLACE,
    "solves run past a stored one",
];

/// Whether `unreached`, the counts a walk left at zero, are those a walk
/// of a family that `holds` must leave there when the store keeps
/// `alternatives` alternative records. With a solve filed, every count is
/// reached but that of another place where the family has one place. With
/// no solve, or none filed, the counts of solves are zero; and with none
/// filed nothing is claimed of the others, since every path of a family
/// may then need a solve run.
fn is_as_expected(unreached: &[&str], holds: Holds, alternatives: Alternatives) -> bool {
    match (holds, alternatives) {
        (Holds::NoSolve | Holds::ASolveNeverFiled, _) => unreached == OF_SOLVES,
        (_, Some(0)) => OF_SOLVES.iter().all(|count| unreached.contains(count)),
        (Holds::ASolve, _) => unreached == [ANOTHER_PLACE],
        (Holds::ASolveAtEachOfTwoPlaces, _) => unreached.is_empty(),
    }
}

/// Walks `family` at each setting, and then with each request left live
/// until the next, failing on a mismatch or on a count the walk should
/// have reached and did not.
fn walked(family: &Family, holds: Holds) {
    let Extent {
        longest,
        alternatives,
    } = extent();
    let alternatives = match holds {
        Holds::NoSolve => &[None],
        _ => alternatives,
    };
    for alternatives in alternatives {
        let make_core = |store| toy_core(*alternatives, store);
        let setting = format!("rested-on alternatives {alternatives:?}");
        let reached = walk(family, &make_core, longest)
            .unwrap_or_else(|mismatch| panic!("with {setting}: {mismatch}"));
        println!("{}, {setting}: {reached}", family.name);
        let unreached = reached.unreached();
        assert!(
            is_as_expected(&unreached, holds, *alternatives),
            "{}, {setting}: the walk left these counts at zero: {unreached:?}",
            family.name
        );
    }
    walked_inheriting(family, longest);
}

/// Walks `family` with each request left live until the next, every
/// record kept, failing on a mismatch or on a count left at zero.
fn walked_inheriting(family: &Family, longest: u32) {
    let make_core = |store| toy_core(None, store);
    let setting = "each request left live until the next";
    let reached = inheriting::walk(family, &make_core, longest)
        .unwrap_or_else(|mismatch| panic!("with {setting}: {mismatch}"));
    println!("{}, {setting}: {reached}", family.name);
    let unreached = reached.unreached();
    assert!(
        unreached.is_empty(),
        "{}, {setting}: the walk left these counts at zero: {unreached:?}",
        family.name
    );
}

#[test]
fn a_solve_stored_over_a_call_s_child_is_found_only_where_a_fresh_run_gives_it() {
    walked(&a_constraint_over_a_call_s_child(), Holds::ASolve);
}

#[test]
fn a_solve_stored_at_an_instance_is_found_only_where_a_fresh_run_gives_it() {
    walked(
        &sibling_instances_of_one_source(),
        Holds::ASolveAtEachOfTwoPlaces,
    );
}

#[test]
fn a_solve_stored_over_plain_cells_is_found_only_where_a_fresh_run_gives_it() {
    walked(&a_solve_over_plain_cells(), Holds::ASolve);
}

#[test]
fn a_solve_stored_under_limit_settings_is_found_only_where_a_fresh_run_gives_it() {
    walked(
        &limits_on_a_call_and_its_child_under_a_trial(),
        Holds::ASolve,
    );
}

#[test]
fn a_solve_stored_at_one_depth_is_found_at_another_only_where_a_fresh_run_gives_it() {
    walked(
        &a_solve_over_a_call_s_child_at_two_depths(),
        Holds::ASolveAtEachOfTwoPlaces,
    );
}

#[test]
fn a_solve_over_a_child_an_independent_call_declared_is_never_found_in_the_store() {
    walked(
        &a_constraint_over_a_child_an_independent_call_declared(),
        Holds::ASolveNeverFiled,
    );
}

#[test]
fn cells_stored_behind_a_guard_are_found_only_where_a_fresh_run_gives_them() {
    walked(&cells_behind_a_guard(), Holds::NoSolve);
}

#[test]
fn a_solve_stored_under_roots_declared_alike_is_found_only_where_a_fresh_run_gives_it() {
    walked(
        &roots_of_one_source_binding_k(),
        Holds::ASolveAtEachOfTwoPlaces,
    );
}

#[test]
fn a_solve_stored_over_its_slot_s_arguments_is_found_only_where_a_fresh_run_gives_it() {
    walked(&slots_reading_their_arguments(), Holds::ASolve);
}

#[test]
fn a_child_inherited_with_its_call_is_found_only_where_a_fresh_run_gives_it() {
    walked(&a_call_declaring_its_child_only_when_on(), Holds::NoSolve);
}

#[test]
fn a_grandchild_inherited_under_its_call_is_found_only_where_a_fresh_run_gives_it() {
    walked(
        &a_grandchild_under_a_call_declaring_its_child_only_when_on(),
        Holds::NoSolve,
    );
}
