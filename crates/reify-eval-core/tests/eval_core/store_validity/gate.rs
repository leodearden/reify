//! The gate: each family walked at the settings of how many alternative
//! records the store keeps that differ over sessions of two asks, with
//! every count of what the walk reached above zero wherever the family and
//! the setting let a stored result be found; then walked once more with
//! each request left live until the next, every record kept, with
//! something told from what a snapshot inherited. The wider walk
//! (`store_validity_wider`) walks the same families further.

use reify_eval_core::{Core, Store};

use super::families::{
    a_call_declaring_its_child_only_when_on, a_constraint_over_a_call_s_child,
    a_constraint_over_a_child_an_independent_call_declared,
    a_grandchild_under_a_call_declaring_its_child_only_when_on,
    a_solve_over_a_call_s_child_at_two_depths, a_solve_over_plain_cells, cells_behind_a_guard,
    limits_on_a_call_and_its_child_under_a_trial, roots_of_one_source_binding_k,
    sibling_instances_of_one_source, slots_reading_their_arguments,
};
use super::family::{Family, Holds};
use super::inheriting;
use super::walk::walk;
use crate::toy;

/// A setting of `Builder::rested_on_alternatives`; none is it left unset.
type Alternatives = Option<usize>;

/// How far a walk goes.
pub struct Extent {
    /// The longest session, in asks.
    longest: u32,
    /// The settings the store walk is made at.
    alternatives: &'static [Alternatives],
}

impl Extent {
    /// The gate's: sessions of two asks, at the settings that differ over
    /// them, every record kept and a second record displacing the first.
    pub const GATE: Extent = Extent {
        longest: 2,
        alternatives: &[None, Some(1)],
    };

    /// The wider walk's: sessions of three asks, at every setting.
    pub const WIDER: Extent = Extent {
        longest: 3,
        alternatives: &[None, Some(0), Some(1), Some(2)],
    };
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

/// Walks `family` as far as `extent` says, at each of its settings, and
/// then with each request left live until the next, failing on a mismatch
/// or on a count the walk should have reached and did not.
pub fn walked(family: &Family, extent: &Extent) {
    let alternatives = match family.holds {
        Holds::NoSolve => &[None],
        _ => extent.alternatives,
    };
    for alternatives in alternatives {
        let make_core = |store| toy_core(*alternatives, store);
        let setting = format!("rested-on alternatives {alternatives:?}");
        let reached = walk(family, &make_core, extent.longest)
            .unwrap_or_else(|mismatch| panic!("with {setting}: {mismatch}"));
        println!("{}, {setting}: {reached}", family.name);
        let unreached = reached.unreached();
        assert!(
            is_as_expected(&unreached, family.holds, *alternatives),
            "{}, {setting}: the walk left these counts at zero: {unreached:?}",
            family.name
        );
    }
    walked_inheriting(family, extent.longest);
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
    walked(&a_constraint_over_a_call_s_child(), &Extent::GATE);
}

#[test]
fn a_solve_stored_at_an_instance_is_found_only_where_a_fresh_run_gives_it() {
    walked(&sibling_instances_of_one_source(), &Extent::GATE);
}

#[test]
fn a_solve_stored_over_plain_cells_is_found_only_where_a_fresh_run_gives_it() {
    walked(&a_solve_over_plain_cells(), &Extent::GATE);
}

#[test]
fn a_solve_stored_under_limit_settings_is_found_only_where_a_fresh_run_gives_it() {
    walked(
        &limits_on_a_call_and_its_child_under_a_trial(),
        &Extent::GATE,
    );
}

#[test]
fn a_solve_stored_at_one_depth_is_found_at_another_only_where_a_fresh_run_gives_it() {
    walked(&a_solve_over_a_call_s_child_at_two_depths(), &Extent::GATE);
}

#[test]
fn a_solve_over_a_child_an_independent_call_declared_is_never_found_in_the_store() {
    walked(
        &a_constraint_over_a_child_an_independent_call_declared(),
        &Extent::GATE,
    );
}

#[test]
fn cells_stored_behind_a_guard_are_found_only_where_a_fresh_run_gives_them() {
    walked(&cells_behind_a_guard(), &Extent::GATE);
}

#[test]
fn a_solve_stored_under_roots_declared_alike_is_found_only_where_a_fresh_run_gives_it() {
    walked(&roots_of_one_source_binding_k(), &Extent::GATE);
}

#[test]
fn a_solve_stored_over_its_slot_s_arguments_is_found_only_where_a_fresh_run_gives_it() {
    walked(&slots_reading_their_arguments(), &Extent::GATE);
}

#[test]
fn a_child_inherited_with_its_call_is_found_only_where_a_fresh_run_gives_it() {
    walked(&a_call_declaring_its_child_only_when_on(), &Extent::GATE);
}

#[test]
fn a_grandchild_inherited_under_its_call_is_found_only_where_a_fresh_run_gives_it() {
    walked(
        &a_grandchild_under_a_call_declaring_its_child_only_when_on(),
        &Extent::GATE,
    );
}
