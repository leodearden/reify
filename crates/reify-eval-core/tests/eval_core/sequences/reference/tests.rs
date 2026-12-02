use std::any::type_name;

use reify_eval_core::{Declaration, Failure, Kind, Ref};

use super::super::case::{HostEvent, Then};
use super::super::design::*;
use super::*;
use crate::probe::{Log, Saw, Sight};
use crate::toy;

fn answer(inputs: &Inputs, at: &ModelPath) -> Result<Expected, Invalid> {
    Reference::new(inputs.clone()).answer(at)
}

fn value(node: ToyKind, out: Out) -> Result<Expected, Invalid> {
    Ok(Expected {
        node: Some(node),
        outcome: Expect::Value(out),
    })
}

fn int_of(node: ToyKind, sum: i64) -> Result<Expected, Invalid> {
    value(node, Out::Int(sum))
}

fn absent(node: Option<ToyKind>) -> Result<Expected, Invalid> {
    Ok(Expected {
        node,
        outcome: Expect::Absent,
    })
}

fn failed(
    node: Option<ToyKind>,
    expected: &'static str,
    found: &'static str,
) -> Result<Expected, Invalid> {
    Ok(Expected {
        node,
        outcome: Expect::Failure(Failure::WrongType { expected, found }),
    })
}

fn at(root: &str, steps: &[&str]) -> ModelPath {
    path(root, steps.iter().map(|name| step(name)))
}

/// Root scope `r` over the members input "r.m" holding `held`, with the
/// named ints `ints`.
fn scope_r(held: Val, ints: &[(&str, i64)]) -> Inputs {
    let mut all = inputs([(root("r"), declaration(scope("r.m"))), (named("r.m"), held)]);
    all.extend(ints.iter().map(|(name, value)| (named(name), int(*value))));
    all
}

#[test]
fn a_root_cell_over_two_named_ints_sums_them() {
    let design = inputs([
        (root("c"), declaration(cell([input("a"), input("b")]))),
        (named("a"), int(2)),
        (named("b"), int(3)),
    ]);
    assert_eq!(answer(&design, &at("c", &[])), int_of(ToyKind::Cell, 5));
}

#[test]
fn a_missing_root_is_absent() {
    let design = inputs([(named("a"), int(2))]);
    assert_eq!(answer(&design, &at("nothing", &[])), absent(None));
}

#[test]
fn a_root_whose_input_is_not_a_declaration_fails_naming_both_types() {
    let design = inputs([(root("c"), int(1))]);
    assert_eq!(
        answer(&design, &at("c", &[])),
        failed(None, type_name::<Declaration>(), type_name::<i64>())
    );
}

#[test]
fn a_member_cell_reads_an_earlier_sibling_through_its_declarer() {
    let held = members([
        (step("a"), cell([input("x")])),
        (step("b"), cell([declarer([step("a")]), input("y")])),
    ]);
    let design = scope_r(held.clone(), &[("x", 4), ("y", 1)]);
    assert_eq!(answer(&design, &at("r", &["b"])), int_of(ToyKind::Cell, 5));
    let Val::Members(held) = held else {
        unreachable!("members() makes members")
    };
    assert_eq!(
        answer(&design, &at("r", &[])),
        value(ToyKind::Scope, Out::Members(held))
    );
}

#[test]
fn a_path_below_a_cell_is_absent() {
    let design = inputs([
        (root("c"), declaration(cell([input("a")]))),
        (named("a"), int(2)),
    ]);
    assert_eq!(answer(&design, &at("c", &["x"])), absent(None));
}

#[test]
fn a_step_below_a_snapshot_input_is_absent() {
    let held = members([
        (step("a"), cell([input("x")])),
        (
            step("b"),
            cell([input("y"), passed("members", [step("a")]), input("y")]),
        ),
    ]);
    let design = scope_r(held, &[("x", 4), ("y", 1)]);
    assert_eq!(answer(&design, &at("r", &["b"])), int_of(ToyKind::Cell, 1));
}

#[test]
fn a_declarer_and_a_passed_binding_on_a_root_read_absent() {
    let design = inputs([
        (
            root("d"),
            declaration(cell([input("a"), declarer([]), input("b")])),
        ),
        (
            root("e"),
            declaration(cell([input("a"), passed("0", []), input("b")])),
        ),
        (root("p"), declaration(picker(input("zero"), declarer([])))),
        (named("a"), int(2)),
        (named("b"), int(3)),
        (named("zero"), int(0)),
    ]);
    assert_eq!(answer(&design, &at("d", &[])), int_of(ToyKind::Cell, 2));
    assert_eq!(answer(&design, &at("e", &[])), int_of(ToyKind::Cell, 2));
    assert_eq!(answer(&design, &at("p", &[])), absent(Some(ToyKind::Cell)));
}

#[test]
fn a_guard_on_a_false_flag_is_absent_and_so_is_a_path_under_it() {
    let held = members([(step("a"), cell([input("x")]))]);
    let design = inputs([
        (root("g"), declaration(guard(input("off"), "g.m"))),
        (root("h"), declaration(guard(input("on"), "g.m"))),
        (named("g.m"), held.clone()),
        (named("off"), flag(false)),
        (named("on"), flag(true)),
        (named("x"), int(7)),
    ]);
    assert_eq!(answer(&design, &at("g", &[])), absent(Some(ToyKind::Guard)));
    assert_eq!(answer(&design, &at("g", &["a"])), absent(None));
    let Val::Members(held) = held else {
        unreachable!("members() makes members")
    };
    assert_eq!(
        answer(&design, &at("h", &[])),
        value(ToyKind::Guard, Out::Members(held))
    );
    assert_eq!(answer(&design, &at("h", &["a"])), int_of(ToyKind::Cell, 7));
}

#[test]
fn a_guard_on_an_absent_condition_is_absent() {
    let design = inputs([
        (root("g"), declaration(guard(input("missing"), "g.m"))),
        (named("g.m"), members([(step("a"), cell([]))])),
    ]);
    assert_eq!(answer(&design, &at("g", &[])), absent(Some(ToyKind::Guard)));
}

#[test]
fn a_collection_declares_its_element_below_its_count_and_nothing_else() {
    let element = cell([passed("count", []), input("x")]);
    let design = inputs([
        (
            root("col"),
            declaration(collection(input("n"), input("el"))),
        ),
        (
            root("none"),
            declaration(collection(input("neg"), input("el"))),
        ),
        (named("el"), declaration(element.clone())),
        (named("n"), int(3)),
        (named("neg"), int(-1)),
        (named("x"), int(10)),
    ]);
    let elements = |count| Out::Elements {
        count,
        element: element.clone(),
    };
    assert_eq!(
        answer(&design, &at("col", &[])),
        value(ToyKind::Collection, elements(3))
    );
    let col = |i| path("col", [index(i)]);
    assert_eq!(answer(&design, &col(0)), int_of(ToyKind::Cell, 13));
    assert_eq!(answer(&design, &col(2)), int_of(ToyKind::Cell, 13));
    assert_eq!(answer(&design, &col(3)), absent(None));
    assert_eq!(
        answer(&design, &at("none", &[])),
        value(ToyKind::Collection, elements(0))
    );
    assert_eq!(answer(&design, &path("none", [index(0)])), absent(None));
}

#[test]
fn a_picker_reads_the_picked_element_of_a_sibling_collection() {
    let held = members([
        (step("col"), collection(input("n"), input("el"))),
        (step("p"), picker(input("one"), declarer([step("col")]))),
        (step("q"), picker(input("five"), declarer([step("col")]))),
        (step("s"), picker(input("neg"), declarer([step("col")]))),
    ]);
    let mut design = scope_r(
        held,
        &[("n", 3), ("x", 10), ("one", 1), ("five", 5), ("neg", -1)],
    );
    design.insert(named("el"), declaration(cell([input("x")])));
    assert_eq!(answer(&design, &at("r", &["p"])), int_of(ToyKind::Cell, 10));
    assert_eq!(
        answer(&design, &at("r", &["q"])),
        absent(Some(ToyKind::Cell))
    );
    assert_eq!(
        answer(&design, &at("r", &["s"])),
        absent(Some(ToyKind::Cell))
    );
}

#[test]
fn a_cell_reading_a_scope_fails_naming_both_types() {
    let design = scope_r(members([(step("a"), cell([declarer([])]))]), &[]);
    let (int, scope) = (type_name::<i64>(), type_name::<toy::Members>());
    assert_eq!(
        answer(&design, &at("r", &["a"])),
        failed(Some(ToyKind::Cell), int, scope)
    );
}

fn failure(failure: Failure) -> Result<Expected, Invalid> {
    Ok(Expected {
        node: Some(ToyKind::Cell),
        outcome: Expect::Failure(failure),
    })
}

fn blocked_at(binding: &str) -> Result<Expected, Invalid> {
    failure(Failure::BlockedBy {
        at: Ref::binding(binding),
    })
}

#[test]
fn a_dividing_cell_truncates_toward_zero() {
    for (sum, quotient) in [(7, 3), (-7, -3)] {
        let design = inputs([
            (
                root("q"),
                declaration(divided(cell([input("a")]), input("d"))),
            ),
            (named("a"), int(sum)),
            (named("d"), int(2)),
        ]);
        assert_eq!(
            answer(&design, &at("q", &[])),
            int_of(ToyKind::Cell, quotient)
        );
    }
}

#[test]
fn a_cell_dividing_by_zero_fails_in_the_cell_s_own_terms() {
    let design = inputs([
        (
            root("q"),
            declaration(divided(cell([input("a")]), input("d"))),
        ),
        (named("a"), int(7)),
        (named("d"), int(0)),
    ]);
    let by_zero = Failure::OfKind {
        kind: toy::Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    };
    assert_eq!(answer(&design, &at("q", &[])), failure(by_zero));
}

#[test]
fn a_cell_reading_a_failed_node_is_blocked_by_the_ref_it_read() {
    let held = members([
        (step("z"), divided(cell([input("a")]), input("zero"))),
        (step("r"), cell([input("a"), declarer([step("z")])])),
        (
            step("s"),
            divided(cell([input("a")]), declarer([step("z")])),
        ),
        (step("t"), cell([declarer([step("r")])])),
    ]);
    let design = scope_r(held, &[("a", 7), ("zero", 0)]);
    assert_eq!(answer(&design, &at("r", &["r"])), blocked_at("1"));
    assert_eq!(answer(&design, &at("r", &["s"])), blocked_at("divisor"));
    assert_eq!(answer(&design, &at("r", &["t"])), blocked_at("0"));
}

/// Root scope `r` whose members are a shape "s" over the side "side",
/// a cell "z" dividing by zero and `others`.
fn kernel_r(others: impl IntoIterator<Item = (Step, Decl)>, side: Val) -> Inputs {
    let held = [
        (step("s"), shape(input("side"))),
        (step("z"), divided(cell([input("a")]), input("zero"))),
    ];
    let mut design = scope_r(
        members(held.into_iter().chain(others)),
        &[("a", 7), ("zero", 0)],
    );
    design.insert(named("side"), side);
    design.insert(named("on"), flag(true));
    design
}

#[test]
fn a_shape_is_a_box_of_its_side_cubed_passing_absent_and_a_failure_through() {
    let held = [
        (step("n"), shape(input("missing"))),
        (step("w"), shape(input("on"))),
        (step("f"), shape(declarer([step("z")]))),
    ];
    let design = kernel_r(held, int(3));
    assert_eq!(
        answer(&design, &at("r", &["s"])),
        value(ToyKind::Shape, Out::Shape { volume: 27 })
    );
    assert_eq!(
        answer(&kernel_r([], int(-2)), &at("r", &["s"])),
        value(ToyKind::Shape, Out::Shape { volume: -8 })
    );
    assert_eq!(
        answer(&design, &at("r", &["n"])),
        absent(Some(ToyKind::Shape))
    );
    let (int, bool) = (type_name::<i64>(), type_name::<bool>());
    assert_eq!(
        answer(&design, &at("r", &["w"])),
        failed(Some(ToyKind::Shape), int, bool)
    );
    let by_zero = Failure::OfKind {
        kind: toy::Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    };
    assert_eq!(
        answer(&design, &at("r", &["f"])),
        Ok(Expected {
            node: Some(ToyKind::Shape),
            outcome: Expect::Failure(by_zero),
        })
    );
}

#[test]
fn a_measure_of_a_sibling_shape_is_its_volume_and_a_cell_reads_it_as_an_int() {
    let held = [
        (step("m"), measure(declarer([step("s")]))),
        (step("c"), cell([declarer([step("m")]), input("a")])),
        (step("n"), measure(declarer([step("none")]))),
    ];
    let design = kernel_r(held, int(2));
    assert_eq!(
        answer(&design, &at("r", &["m"])),
        int_of(ToyKind::Measure, 8)
    );
    assert_eq!(answer(&design, &at("r", &["c"])), int_of(ToyKind::Cell, 15));
    assert_eq!(
        answer(&design, &at("r", &["n"])),
        absent(Some(ToyKind::Measure))
    );
}

#[test]
fn a_measure_of_what_is_not_a_shape_fails_naming_both_types() {
    let held = [
        (step("i"), measure(input("side"))),
        (step("f"), measure(declarer([step("z")]))),
        (step("k"), cell([declarer([step("s")])])),
    ];
    let design = kernel_r(held, int(2));
    let (int, shape) = (type_name::<i64>(), type_name::<toy::BoxShape>());
    assert_eq!(
        answer(&design, &at("r", &["i"])),
        failed(Some(ToyKind::Measure), shape, int)
    );
    let by_zero = Failure::OfKind {
        kind: toy::Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    };
    assert_eq!(
        answer(&design, &at("r", &["f"])),
        Ok(Expected {
            node: Some(ToyKind::Measure),
            outcome: Expect::Failure(by_zero),
        })
    );
    assert_eq!(
        answer(&design, &at("r", &["k"])),
        failed(Some(ToyKind::Cell), int, shape)
    );
}

#[test]
fn a_child_of_a_failed_node_answers_that_failure() {
    let mut design = scope_r(members([(step("a"), cell([declarer([])]))]), &[]);
    design.insert(root("bad"), int(1));
    let (int, scope) = (type_name::<i64>(), type_name::<toy::Members>());
    assert_eq!(
        answer(&design, &at("r", &["a", "z"])),
        failed(None, int, scope)
    );
    let declaration = type_name::<Declaration>();
    assert_eq!(
        answer(&design, &at("bad", &["x"])),
        failed(None, declaration, int)
    );
}

/// The answer of a node on a ring of waits, declared a `node`, if any.
fn cycle(node: Option<ToyKind>) -> Result<Expected, Invalid> {
    Ok(Expected {
        node,
        outcome: Expect::Failure(Failure::Cycle),
    })
}

#[test]
fn a_cell_whose_term_is_below_its_own_path_is_a_cycle() {
    let design = scope_r(
        members([(step("a"), cell([declarer([step("a"), step("x")])]))]),
        &[],
    );
    assert_eq!(
        answer(&design, &at("r", &["a"])),
        cycle(Some(ToyKind::Cell))
    );
    assert_eq!(answer(&design, &at("r", &["a", "x"])), cycle(None));
}

/// Root scope `r` with the cells a, over its sibling b, and b, over a,
/// and `more` beside them.
fn two_cell_ring(more: impl IntoIterator<Item = (Step, Decl)>) -> Inputs {
    let over = |other: &str| cell([declarer([step(other)])]);
    let mut held = vec![(step("a"), over("b")), (step("b"), over("a"))];
    held.extend(more);
    scope_r(members(held), &[])
}

#[test]
fn a_two_cell_ring_answers_cycle_whichever_member_is_asked_first() {
    let design = two_cell_ring([]);
    for order in [["a", "b"], ["b", "a"]] {
        let mut reference = Reference::new(design.clone());
        for name in order {
            assert_eq!(
                reference.answer(&at("r", &[name])),
                cycle(Some(ToyKind::Cell)),
                "{name} in order {order:?}"
            );
        }
    }
}

#[test]
fn a_reader_of_a_ring_is_blocked_by_it() {
    let design = two_cell_ring([(step("c"), cell([declarer([step("a")])]))]);
    for order in [["c", "a"], ["a", "c"]] {
        let mut reference = Reference::new(design.clone());
        for name in order {
            let expected = match name {
                "c" => blocked_at("0"),
                _ => cycle(Some(ToyKind::Cell)),
            };
            let found = reference.answer(&at("r", &[name]));
            assert_eq!(found, expected, "{name} in order {order:?}");
        }
    }
}

#[test]
fn a_ring_through_a_collection_s_element_answers_cycle_on_each_path_of_it() {
    let held = members([
        (step("m0"), cell([declarer([step("m1"), index(0)])])),
        (
            step("m1"),
            collection(declarer([step("m0")]), input("element")),
        ),
    ]);
    let mut design = scope_r(held, &[]);
    design.insert(named("element"), declaration(cell([])));
    assert_eq!(
        answer(&design, &at("r", &["m0"])),
        cycle(Some(ToyKind::Cell))
    );
    assert_eq!(
        answer(&design, &at("r", &["m1"])),
        cycle(Some(ToyKind::Collection))
    );
    let element = at("r", &["m1"]).child(index(0));
    assert_eq!(answer(&design, &element), cycle(None));
}

#[test]
fn first_invalid_finds_an_overflow_an_edit_makes_at_a_demanded_path() {
    let a_over = |terms: Vec<Bind>| members([(step("a"), cell(terms))]);
    let ints = [("x", 1), ("big", i64::MAX)];
    let mut case = Case {
        inputs: scope_r(a_over(vec![input("x")]), &ints),
        events: vec![HostEvent::Evaluate {
            on: 0,
            paths: vec![at("r", &["a"])],
            budget: None,
            then: Then::End,
        }],
    };
    assert_eq!(first_invalid(&case), None);
    let edit = |held| HostEvent::Edit {
        from: 0,
        changes: vec![(named("r.m"), Some(held))],
    };
    let below_itself = a_over(vec![declarer([step("a"), step("x")])]);
    case.events.push(edit(below_itself));
    assert_eq!(first_invalid(&case), None, "a cycle is an answer");
    let past_i64 = a_over(vec![input("big"), input("big")]);
    case.events.push(edit(past_i64));
    assert_eq!(
        first_invalid(&case),
        Some(Invalid::Overflow {
            path: at("r", &["a"])
        })
    );
}

#[test]
fn each_path_is_worked_out_once_however_often_it_is_read() {
    let name = |k: usize| format!("c{k}");
    let chain = (0..20).map(|k| {
        let terms = if k == 0 {
            vec![input("unit")]
        } else {
            vec![declarer([step(&name(k - 1))]); 2]
        };
        (step(&name(k)), cell(terms))
    });
    let design = scope_r(members(chain), &[("unit", 3)]);
    let mut reference = Reference::new(design);
    let last = reference.answer(&at("r", &["c19"]));
    assert_eq!(last, int_of(ToyKind::Cell, 3 << 19));
    assert_eq!(reference.work_outs(), 21, "the root and its twenty members");
}

#[test]
fn a_sum_past_i64_is_an_overflow() {
    let design = inputs([
        (root("c"), declaration(cell([input("big"), input("big")]))),
        (named("big"), int(i64::MAX)),
    ]);
    assert_eq!(
        answer(&design, &at("c", &[])),
        Err(Invalid::Overflow { path: at("c", &[]) })
    );
}

/// Root scope `r` whose member `inner` is a scope over "inner.m"
/// holding the cell c over "x", beside the cell `reader` over inner/c;
/// under the depth setting `depth`, if any.
fn nested_r(depth: Option<u64>) -> Inputs {
    let mut design = scope_r(
        members([
            (step("inner"), scope("inner.m")),
            (step("reader"), cell([declarer([step("inner"), step("c")])])),
        ]),
        &[("x", 4)],
    );
    design.insert(named("inner.m"), members([(step("c"), cell([input("x")]))]));
    design.extend(depth.map(|depth| (depth_limit(), bound(depth))));
    design
}

fn settled(failure: Failure) -> Result<Expected, Invalid> {
    Ok(Expected {
        node: None,
        outcome: Expect::Failure(failure),
    })
}

#[test]
fn under_a_depth_setting_a_member_answers_and_a_member_of_its_scope_is_too_deep() {
    let design = nested_r(Some(1));
    let inner = answer(&design, &at("r", &["inner"])).map(|expected| expected.outcome);
    assert!(
        matches!(inner, Ok(Expect::Value(Out::Members(_)))),
        "{inner:?}"
    );
    assert_eq!(
        answer(&design, &at("r", &["inner", "c"])),
        settled(Failure::TooDeep { limit: 1 })
    );
}

#[test]
fn a_path_past_the_depth_setting_that_nothing_declares_is_absent() {
    let design = nested_r(Some(1));
    assert_eq!(
        answer(&design, &at("r", &["inner", "missing"])),
        absent(None)
    );
}

#[test]
fn a_path_below_a_too_deep_node_answers_its_failure() {
    let design = nested_r(Some(1));
    assert_eq!(
        answer(&design, &at("r", &["inner", "c", "x"])),
        settled(Failure::TooDeep { limit: 1 })
    );
}

#[test]
fn a_cell_reading_a_too_deep_member_is_blocked_by_it() {
    let design = nested_r(Some(1));
    assert_eq!(answer(&design, &at("r", &["reader"])), blocked_at("0"));
}

#[test]
fn with_no_limit_setting_nothing_is_bounded() {
    let design = nested_r(None);
    assert_eq!(
        answer(&design, &at("r", &["inner", "c"])),
        int_of(ToyKind::Cell, 4)
    );
}

#[test]
fn a_children_setting_fails_a_scope_holding_more_members_and_each_member() {
    let held = members([
        (step("a"), cell([input("x")])),
        (step("b"), cell([input("x")])),
    ]);
    let mut design = scope_r(held, &[("x", 4)]);
    design.insert(children_limit(), bound(1));
    let too_many = Failure::TooManyChildren { limit: 1 };
    assert_eq!(
        answer(&design, &at("r", &[])),
        Ok(Expected {
            node: Some(ToyKind::Scope),
            outcome: Expect::Failure(too_many.clone()),
        })
    );
    assert_eq!(answer(&design, &at("r", &["a"])), settled(too_many));
}

#[test]
fn a_children_setting_fails_a_collection_past_it_and_answers_one_at_it() {
    for (count, fails) in [(2, true), (1, false)] {
        let design = inputs([
            (
                root("list"),
                declaration(collection(input("n"), input("e"))),
            ),
            (named("n"), int(count)),
            (named("e"), declaration(cell([input("x")]))),
            (children_limit(), bound(1)),
        ]);
        let found = answer(&design, &at("list", &[])).map(|expected| expected.outcome);
        if fails {
            assert_eq!(
                found,
                Ok(Expect::Failure(Failure::TooManyChildren { limit: 1 }))
            );
        } else {
            assert!(
                matches!(found, Ok(Expect::Value(Out::Elements { count: 1, .. }))),
                "{found:?}"
            );
        }
    }
}

/// How many paths a fresh reference works out the declaration of to
/// answer `at`.
fn paths_resolved_for(design: &Inputs, at: &ModelPath) -> usize {
    let mut reference = Reference::new(design.clone());
    reference.answer(at).expect("the design is valid");
    reference.paths_resolved()
}

#[test]
fn the_paths_resolved_are_the_ancestors_and_the_read_targets_of_a_demand() {
    let held = members([
        (step("a"), cell([input("x")])),
        (step("b"), cell([declarer([step("a")])])),
    ]);
    let design = scope_r(held, &[("x", 4)]);
    assert_eq!(paths_resolved_for(&design, &at("r", &["b"])), 3);
}

#[test]
fn a_path_waiting_on_a_ring_is_answered_without_being_resolved() {
    let design = scope_r(
        members([(step("c"), cell([declarer([step("c"), step("x")])]))]),
        &[],
    );
    assert_eq!(paths_resolved_for(&design, &at("r", &["c"])), 2);
}

#[test]
fn a_path_off_a_ring_below_it_is_resolved_to_the_ring_s_cycle() {
    let design = two_cell_ring([]);
    assert_eq!(paths_resolved_for(&design, &at("r", &["a", "x"])), 4);
}

#[test]
fn a_read_through_a_constant_answers_its_value_and_a_step_below_it_absent() {
    let design = inputs([
        (root("c"), declaration(cell([constant(int(5)), input("a")]))),
        (
            root("p"),
            declaration(picker(input("zero"), constant(int(9)))),
        ),
        (named("a"), int(2)),
        (named("zero"), int(0)),
    ]);
    assert_eq!(answer(&design, &at("c", &[])), int_of(ToyKind::Cell, 7));
    assert_eq!(answer(&design, &at("p", &[])), absent(Some(ToyKind::Cell)));
}

/// Root scope `r` whose member p is `call`, beside the input "calls"
/// holding `calls` and the named ints `ints`.
fn call_r(call: Decl, calls: Val, ints: &[(&str, i64)]) -> Inputs {
    let mut design = scope_r(members([(step("p"), call)]), ints);
    design.insert(named("calls"), calls);
    design
}

/// A call over the inputs "a" and "b" whose sites are at "calls".
fn over_a_and_b() -> Decl {
    call([input("a"), input("b")], input("calls"))
}

fn p_child(step: Step) -> ModelPath {
    at("r", &["p"]).child(step)
}

fn of_call(outcome: Expect) -> Result<Expected, Invalid> {
    Ok(Expected {
        node: Some(ToyKind::Call),
        outcome,
    })
}

#[test]
fn a_call_answers_its_sum_plus_its_child_and_the_child_s_path_answers_the_child() {
    let calls = calls_value([site(&[1], false, 1, cell([]))]);
    let design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    let child = p_child(call_step(&[1], None));
    assert_eq!(answer(&design, &at("r", &["p"])), int_of(ToyKind::Call, 11));
    assert_eq!(answer(&design, &child), int_of(ToyKind::Cell, 6));
}

#[test]
fn a_looping_site_s_children_answer_at_their_iteration_paths_and_one_past_is_absent() {
    let plus_a = decl(ToyKind::Cell, [("1", input("a"))]);
    let calls = calls_value([site(&[1], true, 0, plus_a)]);
    let design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    let child = |index| p_child(call_step(&[1], Some(index)));
    assert_eq!(answer(&design, &at("r", &["p"])), int_of(ToyKind::Call, 14));
    assert_eq!(answer(&design, &child(0)), int_of(ToyKind::Cell, 4));
    assert_eq!(answer(&design, &child(1)), int_of(ToyKind::Cell, 5));
    assert_eq!(answer(&design, &child(2)), absent(None));
}

#[test]
fn a_false_when_declares_nothing_and_the_child_s_path_is_absent() {
    let calls = calls_value([site(&[1], false, 1, cell([]))]);
    let mut when = over_a_and_b();
    when.bindings.insert(String::from("when"), input("off"));
    let mut design = call_r(when, calls, &[("a", 2), ("b", 3)]);
    design.insert(named("off"), flag(false));
    assert_eq!(answer(&design, &at("r", &["p"])), int_of(ToyKind::Call, 5));
    assert_eq!(
        answer(&design, &p_child(call_step(&[1], None))),
        absent(None)
    );
}

#[test]
fn a_child_path_asked_before_its_parent_answers_the_child_and_is_resolved_once() {
    let calls = calls_value([site(&[1], false, 1, cell([]))]);
    let design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    let child = p_child(call_step(&[1], None));
    let mut reference = Reference::new(design);
    assert_eq!(reference.answer(&child), int_of(ToyKind::Cell, 6));
    assert_eq!(reference.paths_resolved(), 3, "r, r/p and the child");
    assert_eq!(
        reference.answer(&at("r", &["p"])),
        int_of(ToyKind::Call, 11)
    );
}

#[test]
fn a_call_stops_at_the_child_asked_before_it_ran_and_runs_again_for_its_value() {
    let calls = calls_value([
        site(&[1], false, 1, cell([])),
        site(&[2], false, 2, cell([])),
    ]);
    let design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    let p = at("r", &["p"]);
    let mut reference = Reference::new(design.clone());
    assert_eq!(
        reference.answer(&p_child(call_step(&[1], None))),
        int_of(ToyKind::Cell, 6)
    );
    assert_eq!(
        reference.paths_resolved(),
        3,
        "r, r/p and the child; not r/p/[2], as the call stops once it has declared the child"
    );
    assert_eq!(reference.answer(&p), answer(&design, &p));
    assert_eq!(
        reference.paths_resolved(),
        4,
        "the call's second run adds only r/p/[2]"
    );
}

/// A site [1] declaring `callee`, its argument bound at "given", which
/// the cell reads nowhere.
fn given(callee: Decl) -> Site {
    let mut given = site(&[1], false, 0, callee);
    given.argument = String::from("given");
    given
}

#[test]
fn a_child_reading_its_declarer_answers_cycle_and_so_does_the_declarer() {
    let calls = calls_value([given(cell([declarer([])]))]);
    let design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    let (p, child) = (at("r", &["p"]), p_child(call_step(&[1], None)));
    for first in [&p, &child] {
        let mut reference = Reference::new(design.clone());
        reference.answer(first).expect("the design is valid");
        assert_eq!(
            reference.answer(&p),
            cycle(Some(ToyKind::Call)),
            "{first:?}"
        );
        assert_eq!(
            reference.answer(&child),
            cycle(Some(ToyKind::Cell)),
            "{first:?}"
        );
    }
}

#[test]
fn a_ring_through_a_child_and_its_declarer_s_sibling_leaves_the_declarer_off_it() {
    let s = call_step(&[1], None);
    let mut p = call([], input("calls"));
    p.bindings.insert(String::from("x"), declarer([step("x")]));
    let held = members([
        (step("x"), cell([declarer([step("p"), s.clone()])])),
        (step("p"), p),
    ]);
    let mut design = scope_r(held, &[]);
    design.insert(
        named("calls"),
        calls_value([given(cell([passed("x", [])]))]),
    );
    let (x, p, child) = (at("r", &["x"]), at("r", &["p"]), p_child(s.clone()));
    for first in [&x, &p, &child] {
        let mut reference = Reference::new(design.clone());
        reference.answer(first).expect("the design is valid");
        assert_eq!(
            reference.answer(&x),
            cycle(Some(ToyKind::Cell)),
            "{first:?}"
        );
        assert_eq!(
            reference.answer(&child),
            cycle(Some(ToyKind::Cell)),
            "{first:?}"
        );
        assert_eq!(
            reference.answer(&p),
            of_call(Expect::Failure(toy::blocked_by_child(s.clone()))),
            "{first:?}"
        );
    }
}

#[test]
fn a_child_past_the_depth_setting_is_too_deep_and_its_call_blocked_by_it() {
    let s = call_step(&[1], None);
    let calls = calls_value([site(&[1], false, 1, cell([]))]);
    let mut design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    design.insert(depth_limit(), bound(1));
    assert_eq!(
        answer(&design, &p_child(s.clone())),
        settled(Failure::TooDeep { limit: 1 })
    );
    assert_eq!(
        answer(&design, &at("r", &["p"])),
        of_call(Expect::Failure(toy::blocked_by_child(s)))
    );
}

#[test]
fn two_declarations_at_one_step_in_one_run_fail_the_call() {
    let s = call_step(&[1], None);
    let calls = calls_value([
        site(&[1], false, 0, cell([])),
        site(&[1], false, 1, cell([])),
    ]);
    let design = call_r(over_a_and_b(), calls, &[("a", 2), ("b", 3)]);
    assert_eq!(
        answer(&design, &at("r", &["p"])),
        of_call(Expect::Failure(Failure::ConflictingChild {
            step: s.clone()
        }))
    );
    assert_eq!(answer(&design, &p_child(s)), int_of(ToyKind::Cell, 5));
}

#[test]
fn a_call_declaring_more_children_than_the_setting_fails_and_its_children_answer() {
    let calls = calls_value([site(&[1], true, 0, cell([]))]);
    let looping = call([input("a"), input("b"), input("c")], input("calls"));
    let mut design = call_r(looping, calls, &[("a", 2), ("b", 3), ("c", 4)]);
    design.insert(children_limit(), bound(2));
    assert_eq!(
        answer(&design, &at("r", &["p"])),
        of_call(Expect::Failure(Failure::TooManyChildren { limit: 2 }))
    );
    for (index, value) in [(0, 2), (1, 3), (2, 4)] {
        let child = p_child(call_step(&[1], Some(index)));
        assert_eq!(answer(&design, &child), int_of(ToyKind::Cell, value));
    }
    design.insert(children_limit(), bound(3));
    assert_eq!(answer(&design, &at("r", &["p"])), int_of(ToyKind::Call, 18));
}

/// Root scope `r` whose members are `held`, beside the input "problem"
/// holding `problem` and the named ints `ints`.
fn solve_r(held: Val, problem: Val, ints: &[(&str, i64)]) -> Inputs {
    let mut design = scope_r(held, ints);
    design.insert(named("problem"), problem);
    design
}

/// A solve of the problem at "problem" whose unknowns and constraints
/// are the siblings named.
fn solve_over(unknowns: &[&str], constraints: &[&str]) -> Decl {
    let sibling = |name: &&str| declarer([step(name)]);
    solve(
        input("problem"),
        unknowns.iter().map(sibling),
        constraints.iter().map(sibling),
    )
}

/// The sibling solve s.
fn sibling_s() -> Bind {
    declarer([step("s")])
}

/// Root scope `r` holding the solve s of the int unknown n, whose
/// constraint k is n - 3, over the candidates n = 1, 4 and 7, beside
/// the parts `wrong`, part 0 read as a flag, and `past`, part 1.
fn first_holding_r() -> Inputs {
    let held = members([
        (step("s"), solve_over(&["n"], &["k"])),
        (step("n"), solved_int(sibling_s(), 0)),
        (step("k"), cell([declarer([step("n")]), input("minus")])),
        (step("wrong"), solved_flag(sibling_s(), 0)),
        (step("past"), solved_int(sibling_s(), 1)),
    ]);
    let candidates = [1, 4, 7].map(|n| vec![Part::Int(n)]);
    solve_r(held, problem(candidates, 1), &[("minus", -3)])
}

const SOLVED_INT: ToyKind = ToyKind::Solved(PartType::Int);

#[test]
fn a_solve_answers_its_first_holding_candidate_and_each_solved_part_reads_it() {
    let design = first_holding_r();
    assert_eq!(
        answer(&design, &at("r", &["s"])),
        value(ToyKind::Solve, Out::Solution(vec![Part::Int(4)]))
    );
    assert_eq!(answer(&design, &at("r", &["n"])), int_of(SOLVED_INT, 4));
    assert_eq!(answer(&design, &at("r", &["k"])), int_of(ToyKind::Cell, 1));
    assert_eq!(
        answer(&design, &at("r", &["wrong"])),
        failed(
            Some(ToyKind::Solved(PartType::Flag)),
            type_name::<bool>(),
            type_name::<i64>()
        )
    );
    assert_eq!(
        answer(&design, &at("r", &["past"])),
        absent(Some(SOLVED_INT))
    );
}

/// What `trial` answered at `path`, if it answered there.
fn in_trial(trial: &Trial, path: &ModelPath) -> Option<Expected> {
    trial
        .answers()
        .find(|(at, _)| *at == path)
        .map(|(_, expected)| expected.clone())
}

#[test]
fn a_trial_sees_its_substitution_and_structure_follows_it() {
    let m = [step("g"), step("m")];
    let unknowns = [
        declarer([step("n")]),
        declarer([step("f")]),
        declarer(m.clone()),
    ];
    let constraints = [
        declarer(m.clone()),
        declarer([step("col"), index(2)]),
        declarer([step("k")]),
    ];
    let held = members([
        (step("s"), solve(input("problem"), unknowns, constraints)),
        (step("n"), solved_int(sibling_s(), 0)),
        (step("f"), solved_flag(sibling_s(), 1)),
        (step("g"), guard(declarer([step("f")]), "g.m")),
        (step("col"), collection(declarer([step("n")]), input("el"))),
        (step("k"), cell([declarer([step("n")]), input("minus")])),
    ]);
    let candidates =
        [(2, false), (3, true)].map(|(n, f)| vec![Part::Int(n), Part::Flag(f), Part::Int(9)]);
    let mut design = solve_r(held, problem(candidates.clone(), 3), &[("minus", -3)]);
    design.insert(named("g.m"), members([(step("m"), cell([input("minus")]))]));
    design.insert(named("el"), declaration(cell([])));
    let s = at("r", &["s"]);
    let mut reference = Reference::new(design);
    assert_eq!(
        reference.answer(&s),
        value(ToyKind::Solve, Out::Solution(candidates[1].clone()))
    );
    let [first, second] = reference.trials(&s) else {
        panic!("the first candidate fails its last constraint, the second holds")
    };
    let (g, col) = (at("r", &["g"]), at("r", &["col"]));
    let (m, element) = (g.child(step("m")), col.child(index(2)));
    assert_eq!(in_trial(first, &g), absent(Some(ToyKind::Guard)).ok());
    assert_eq!(
        in_trial(first, &m),
        absent(None).ok(),
        "under an absent guard"
    );
    let present = in_trial(second, &g).map(|expected| expected.outcome);
    assert!(
        matches!(present, Some(Expect::Value(Out::Members(_)))),
        "{present:?}"
    );
    assert_eq!(in_trial(second, &m), int_of(ToyKind::Cell, 9).ok());
    let count = |trial| match in_trial(trial, &col).map(|expected| expected.outcome) {
        Some(Expect::Value(Out::Elements { count, .. })) => count,
        other => panic!("the collection answered {other:?}"),
    };
    assert_eq!((count(first), count(second)), (2, 3));
    assert_eq!(in_trial(first, &element), absent(None).ok());
    assert_eq!(in_trial(second, &element), int_of(ToyKind::Cell, 0).ok());
}

#[test]
fn a_constraint_reading_its_own_solve_makes_the_solve_a_cycle_and_is_blocked_by_it() {
    let held = members([
        (step("s"), solve_over(&["n"], &["k"])),
        (step("n"), solved_int(sibling_s(), 0)),
        (step("k"), cell([sibling_s()])),
    ]);
    let design = solve_r(held, problem([vec![Part::Int(1)]], 1), &[]);
    for first in ["s", "k"] {
        let mut reference = Reference::new(design.clone());
        reference
            .answer(&at("r", &[first]))
            .expect("the design is valid");
        assert_eq!(
            reference.answer(&at("r", &["s"])),
            cycle(Some(ToyKind::Solve)),
            "{first} first"
        );
        assert_eq!(
            reference.answer(&at("r", &["k"])),
            blocked_at("0"),
            "{first} first"
        );
    }
}

#[test]
fn a_solve_s_own_path_in_a_trial_follows_the_structure_its_unknowns_give() {
    let mut gate = guard(declarer([step("f")]), "g.m");
    gate.bindings
        .insert(String::from("c"), declarer([step("c")]));
    let held = members([
        (step("t"), solve(input("pt"), [], [])),
        (step("f"), solved_flag(declarer([step("t")]), 0)),
        (step("g"), gate),
        (step("c"), cell([declarer([step("g"), step("s")])])),
    ]);
    let s = solve(
        input("problem"),
        [passed("condition", [])],
        [passed("c", [])],
    );
    let mut design = solve_r(held, problem([vec![Part::Flag(false)]], 1), &[]);
    design.insert(named("pt"), problem([vec![Part::Flag(true)]], 0));
    design.insert(named("g.m"), members([(step("s"), s)]));
    let s = at("r", &["g", "s"]);
    let mut reference = Reference::new(design);
    assert_eq!(
        reference.answer(&s),
        value(ToyKind::Solve, Out::Solution(vec![Part::Flag(false)])),
        "f, which g reads, is the solve's unknown"
    );
    let [trial] = reference.trials(&s) else {
        panic!("one candidate, one trial")
    };
    let g = at("r", &["g"]);
    assert_eq!(in_trial(trial, &g), absent(Some(ToyKind::Guard)).ok());
    assert_eq!(
        in_trial(trial, &s),
        absent(None).ok(),
        "the solve's own path is under the trial's absent guard"
    );
}

/// A solve's one constraint reads its call, or its own path below the
/// call, so that its trial resolves the path only once the call's run
/// declares it, or first, the call taking it over.
#[test]
fn a_call_in_a_trial_declaring_the_trial_s_solve_again_reaches_the_solve() {
    let site_step = call_step(&[1], None);
    for (constraint, reads) in [
        (declarer([]), "the call"),
        (declarer([site_step.clone()]), "itself"),
    ] {
        let solve = solve(input("problem"), [passed("0", [])], [constraint]);
        let held = members([
            (step("x"), cell([input("x0")])),
            (step("call"), call([declarer([step("x")])], input("calls"))),
        ]);
        let mut design = solve_r(held, problem([vec![Part::Int(2)]], 1), &[("x0", 1)]);
        design.insert(named("calls"), calls_value([site(&[1], false, 0, solve)]));
        let s = at("r", &["call"]).child(site_step.clone());
        let mut reference = Reference::new(design);
        assert_eq!(
            reference.answer(&s),
            cycle(Some(ToyKind::Solve)),
            "reading {reads}"
        );
        assert!(
            reference
                .every_trial()
                .all(|trial| in_trial(trial, &s).is_none()),
            "reading {reads}: the solve's own path in its trial is the solve, outside it"
        );
    }
}

#[test]
fn a_solve_none_of_whose_candidates_holds_fails_and_its_parts_are_blocked_by_it() {
    let no_candidate = Ok(Expected {
        node: Some(ToyKind::Solve),
        outcome: Expect::Failure(Failure::OfKind {
            kind: toy::Solve::ID,
            code: toy::NO_CANDIDATE_HOLDS,
        }),
    });
    let blocked = Ok(Expected {
        node: Some(SOLVED_INT),
        outcome: Expect::Failure(Failure::BlockedBy {
            at: Ref::binding("solve"),
        }),
    });
    let mut design = first_holding_r();
    for candidates in [vec![1, 2], vec![]] {
        let candidates = candidates.into_iter().map(|n| vec![Part::Int(n)]);
        design.insert(named("problem"), problem(candidates, 1));
        assert_eq!(answer(&design, &at("r", &["s"])), no_candidate);
        assert_eq!(answer(&design, &at("r", &["n"])), blocked);
    }
}

#[test]
fn a_substitution_naming_no_place_of_its_own_fails_the_solve_once_a_trial_reads() {
    let n = || declarer([step("n")]);
    let k = || declarer([step("k")]);
    let cases = [
        (vec![input("x")], "u0"),
        (vec![n(), n()], "u1"),
        (vec![n()], "u1"),
    ];
    for (unknowns, at_ref) in cases {
        let held = members([
            (step("s"), solve(input("problem"), unknowns, [k()])),
            (step("n"), solved_int(sibling_s(), 0)),
            (step("k"), cell([n()])),
        ]);
        let candidate = vec![Part::Int(1), Part::Int(2)];
        let mut design = solve_r(held, problem([candidate.clone()], 1), &[("x", 0)]);
        assert_eq!(
            answer(&design, &at("r", &["s"])),
            Ok(Expected {
                node: Some(ToyKind::Solve),
                outcome: Expect::Failure(Failure::NotSupposable {
                    at: Ref::binding(at_ref),
                }),
            }),
            "{at_ref}"
        );
        design.insert(named("problem"), problem([candidate.clone()], 0));
        assert_eq!(
            answer(&design, &at("r", &["s"])),
            value(ToyKind::Solve, Out::Solution(candidate)),
            "with no constraint no trial reads, and no view opens"
        );
    }
}

/// A case evaluating `paths` of `design` on its one snapshot.
fn evaluating(design: &Inputs, paths: impl IntoIterator<Item = ModelPath>) -> Case {
    Case {
        inputs: design.clone(),
        events: vec![HostEvent::Evaluate {
            on: 0,
            paths: paths.into_iter().collect(),
            budget: None,
            then: Then::End,
        }],
    }
}

/// The path of the element `index` of r's collection elems, then `steps`.
fn in_element(element: u64, steps: &[&str]) -> ModelPath {
    let element = at("r", &["elems"]).child(index(element));
    steps
        .iter()
        .fold(element, |path, name| path.child(step(name)))
}

/// Root scope `r` holding the solve s of the int unknown n over the
/// candidates 4, 3 and 2, whose constraint k is elems/[0]/m - 2, beside
/// elems, a collection counting n. Each element is a scope passing the
/// count and s on, holding the solve t of its int unknown m over the
/// candidates 0 to 5, whose constraint q is m + count - 5, and then each
/// of `more` as a further constraint of t, the element's members.
fn solve_in_elements_r(more: impl IntoIterator<Item = (Step, Decl)>) -> Inputs {
    let more: Vec<_> = more.into_iter().collect();
    let constraints = std::iter::once(declarer([step("q")]))
        .chain(more.iter().map(|(member, _)| declarer([member.clone()])));
    let inner = solve(input("pt"), [declarer([step("m")])], constraints);
    let mut element_members = vec![
        (step("t"), inner),
        (step("m"), solved_int(declarer([step("t")]), 0)),
        (
            step("q"),
            cell([declarer([step("m")]), passed("count", []), input("off")]),
        ),
    ];
    element_members.extend(more.iter().cloned());
    let mut element = scope("el.m");
    element
        .bindings
        .insert(String::from("count"), passed("count", []));
    element
        .bindings
        .insert(String::from("outer"), passed("outer", []));
    let mut elems = collection(declarer([step("n")]), input("el"));
    elems.bindings.insert(String::from("outer"), sibling_s());
    let held = members([
        (step("s"), solve_over(&["n"], &["k"])),
        (step("n"), solved_int(sibling_s(), 0)),
        (step("elems"), elems),
        (
            step("k"),
            cell([
                declarer([step("elems"), index(0), step("m")]),
                input("minus"),
            ]),
        ),
    ]);
    let outer = [4, 3, 2].map(|n| vec![Part::Int(n)]);
    let mut design = solve_r(held, problem(outer, 1), &[("minus", -2), ("off", -5)]);
    let inner = (0..=5).map(|m| vec![Part::Int(m)]);
    let constraints = 1 + u64::try_from(more.len()).expect("a few constraints");
    design.insert(named("pt"), problem(inner, constraints));
    design.insert(named("el"), declaration(element));
    design.insert(named("el.m"), members(element_members));
    design
}

/// The paths of `solve_in_elements_r` a test demands.
fn solve_in_elements_paths() -> [ModelPath; 4] {
    [
        at("r", &["s"]),
        at("r", &["k"]),
        in_element(0, &["t"]),
        in_element(0, &["m"]),
    ]
}

#[test]
fn an_inner_solve_declared_under_an_outer_trial_follows_each_outer_trial() {
    let design = solve_in_elements_r([]);
    let (s, t, m) = (
        at("r", &["s"]),
        in_element(0, &["t"]),
        in_element(0, &["m"]),
    );
    let mut reference = Reference::new(design.clone());
    assert_eq!(
        reference.answer(&s),
        value(ToyKind::Solve, Out::Solution(vec![Part::Int(3)])),
        "under n = 4 the element's m is 1, under n = 3 it is 2"
    );
    let [four, three] = reference.trials(&s) else {
        panic!("n = 4 fails, n = 3 holds")
    };
    for (trial, (n, solved, inner_trials)) in [(four, (4, 1, 2)), (three, (3, 2, 3))] {
        assert_eq!(
            in_trial(trial, &m),
            int_of(SOLVED_INT, solved).ok(),
            "n = {n}"
        );
        assert_eq!(
            in_trial(trial, &t),
            value(ToyKind::Solve, Out::Solution(vec![Part::Int(solved)])).ok(),
            "n = {n}"
        );
        assert_eq!(
            trial.reference().trials(&t).len(),
            inner_trials,
            "under n = {n} t tries each m up to {solved} in a trial of its own"
        );
        let tried: Vec<_> = trial.reference().openers_tried().map(|(at, _)| at).collect();
        assert_eq!(tried, [&t], "n = {n}");
        assert!(trial.deferrals().is_empty(), "n = {n}: t follows");
    }
    assert_eq!(reference.answer(&m), int_of(SOLVED_INT, 2));
    assert_eq!(
        reference.trials(&t).len(),
        3,
        "in the snapshot n is 3, and t tries m = 0, 1 and 2 there"
    );
    assert_eq!(
        first_invalid(&evaluating(&design, solve_in_elements_paths())),
        None
    );
}

#[test]
fn a_supposed_place_of_the_outer_trial_answers_its_candidate_inside_the_inner_trial() {
    let (s, n) = (at("r", &["s"]), at("r", &["n"]));
    let (t, m) = (in_element(0, &["t"]), in_element(0, &["m"]));
    let mut reference = Reference::new(solve_in_elements_r([]));
    reference.answer(&s).expect("the design is valid");
    for (outer, candidate) in reference.trials(&s).iter().zip([4, 3]) {
        let inner_trials = outer.reference().trials(&t);
        assert!(!inner_trials.is_empty(), "n = {candidate}");
        for (inner, own) in inner_trials.iter().zip(0..) {
            assert_eq!(
                in_trial(inner, &n),
                int_of(SOLVED_INT, candidate).ok(),
                "the inner trial of m = {own} under n = {candidate}"
            );
            assert_eq!(
                in_trial(inner, &m),
                int_of(SOLVED_INT, own).ok(),
                "the inner trial of m = {own} under n = {candidate}"
            );
            let supposed: Vec<_> = inner.supposed().collect();
            assert_eq!(supposed, [&m], "a trial's own places are its solve's");
        }
    }
}

/// Root scope `r` holding the solve s of the int unknown n over the
/// candidates 1, 2 and 3, whose constraint k is n + d/j - 5, beside the
/// scope d, which holds the solve t of its int unknown j over the
/// candidates 1, 2 and 3, whose constraint c is j - 2 and reads nothing
/// of n.
fn independent_r() -> Inputs {
    let held = members([
        (step("s"), solve_over(&["n"], &["k"])),
        (step("n"), solved_int(sibling_s(), 0)),
        (step("d"), scope("d.m")),
        (
            step("k"),
            cell([
                declarer([step("n")]),
                declarer([step("d"), step("j")]),
                input("minus"),
            ]),
        ),
    ]);
    let candidates = || [1, 2, 3].map(|n| vec![Part::Int(n)]);
    let mut design = solve_r(held, problem(candidates(), 1), &[("minus", -5)]);
    let inner = solve(
        input("pt"),
        [declarer([step("j")])],
        [declarer([step("c")])],
    );
    let d = members([
        (step("t"), inner),
        (step("j"), solved_int(declarer([step("t")]), 0)),
        (step("c"), cell([declarer([step("j")]), input("minus_j")])),
    ]);
    design.insert(named("d.m"), d);
    design.insert(named("pt"), problem(candidates(), 1));
    design.insert(named("minus_j"), int(-2));
    design
}

#[test]
fn an_inner_solve_independent_of_the_outer_trial_is_answered_in_the_snapshot() {
    let (s, t, j) = (at("r", &["s"]), at("r", &["d", "t"]), at("r", &["d", "j"]));
    let solved_t = value(ToyKind::Solve, Out::Solution(vec![Part::Int(2)]));
    for first in [&s, &t] {
        let mut reference = Reference::new(independent_r());
        reference.answer(first).expect("the design is valid");
        assert_eq!(
            reference.answer(&s),
            value(ToyKind::Solve, Out::Solution(vec![Part::Int(3)])),
            "{first:?} first"
        );
        assert_eq!(reference.answer(&t), solved_t, "{first:?} first");
        assert_eq!(
            reference.trials(&t).len(),
            2,
            "{first:?} first: t's trials are the snapshot's, j = 1 failing"
        );
        let outer = reference.trials(&s);
        assert_eq!(outer.len(), 3, "{first:?} first");
        for trial in outer {
            assert_eq!(
                in_trial(trial, &t),
                solved_t.clone().ok(),
                "{first:?} first"
            );
            assert_eq!(in_trial(trial, &j), int_of(SOLVED_INT, 2).ok());
            assert!(
                trial.reference().trials(&t).is_empty(),
                "{first:?} first: t ran no trial under s's"
            );
            let deferred: Vec<_> = trial
                .deferrals()
                .iter()
                .map(|deferral| (&deferral.path, deferral.answer.clone()))
                .collect();
            assert_eq!(deferred, [(&t, solved_t.clone().ok())], "{first:?} first");
        }
    }
    let case = evaluating(&independent_r(), [s, t, j]);
    assert_eq!(first_invalid(&case), None);
}

/// Root scope `r` holding the solves a and b, of the int unknowns au and
/// bu, the constraint of each reading the other's unknown.
fn mutual_r() -> Inputs {
    let pair = |own: &str, other: &str| {
        let (unknown, constraint) = (format!("{own}u"), format!("k{own}"));
        [
            (
                step(own),
                solve_over(&[unknown.as_str()], &[constraint.as_str()]),
            ),
            (step(&unknown), solved_int(declarer([step(own)]), 0)),
            (
                step(&constraint),
                cell([declarer([step(&format!("{other}u"))]), input("minus")]),
            ),
        ]
    };
    let held = members(pair("a", "b").into_iter().chain(pair("b", "a")));
    let candidates = [1, 2].map(|n| vec![Part::Int(n)]);
    solve_r(held, problem(candidates, 1), &[("minus", -1)])
}

#[test]
fn two_solves_each_reading_the_other_s_unknown_answer_cycle_whichever_is_asked_first() {
    let paths = ["a", "b", "au", "bu"].map(|name| at("r", &[name]));
    for first in &paths {
        let mut reference = Reference::new(mutual_r());
        reference.answer(first).expect("the design is valid");
        for solve in ["a", "b"] {
            assert_eq!(
                reference.answer(&at("r", &[solve])),
                cycle(Some(ToyKind::Solve)),
                "{solve}, {first:?} first"
            );
            let unknown = format!("{solve}u");
            assert_eq!(
                reference.answer(&at("r", &[unknown.as_str()])),
                Ok(Expected {
                    node: Some(SOLVED_INT),
                    outcome: Expect::Failure(Failure::BlockedBy {
                        at: Ref::binding("solve"),
                    }),
                }),
                "{unknown}, {first:?} first"
            );
        }
        for (solve, other) in [("a", "b"), ("b", "a")] {
            let deferred: Vec<_> = reference
                .trials(&at("r", &[solve]))
                .iter()
                .flat_map(Trial::deferrals)
                .map(|deferral| (&deferral.path, deferral.answer.is_some()))
                .collect();
            assert_eq!(
                deferred,
                [(&at("r", &[other]), false)],
                "{solve}'s trial defers {other}, whose working out halts \
                 on the ring, {first:?} first"
            );
        }
    }
    assert_eq!(first_invalid(&evaluating(&mutual_r(), paths)), None);
}

#[test]
fn an_inner_following_solve_s_constraint_reading_the_outer_solve_makes_it_a_cycle() {
    let reads_outer = (step("z"), cell([passed("outer", [])]));
    let design = solve_in_elements_r([reads_outer]);
    let (s, n) = (at("r", &["s"]), at("r", &["n"]));
    for first in [&s, &n] {
        let mut reference = Reference::new(design.clone());
        reference.answer(first).expect("the design is valid");
        assert_eq!(
            reference.answer(&s),
            cycle(Some(ToyKind::Solve)),
            "{first:?} first"
        );
        assert_eq!(
            reference.answer(&n),
            Ok(Expected {
                node: Some(SOLVED_INT),
                outcome: Expect::Failure(Failure::BlockedBy {
                    at: Ref::binding("solve"),
                }),
            }),
            "{first:?} first"
        );
    }
    assert_eq!(
        first_invalid(&evaluating(&design, solve_in_elements_paths())),
        None
    );
}

#[test]
fn the_paths_resolved_count_each_trial_s_resolutions_beside_the_snapshot_s() {
    let s = at("r", &["s"]);
    let mut reference = Reference::new(first_holding_r());
    reference.answer(&s).expect("the design is valid");
    let trials = reference.trials(&s);
    assert_eq!(trials.len(), 2, "n = 1 fails, n = 4 holds");
    for trial in trials {
        assert_eq!(trial.paths_resolved(), 3, "r, r/k and the supposed r/n");
    }
    assert_eq!(
        reference.paths_resolved(),
        2 + 3 + 3,
        "r and r/s, then the trials'"
    );
}

/// A probe's read that gave `sight`, flagged `depended`.
fn saw(sight: Sight, depended: bool) -> Saw {
    Saw { sight, depended }
}

/// A probe's read that gave the i64 `value`, flagged `depended`.
fn saw_int(value: i64, depended: bool) -> Saw {
    saw(Sight::Int(value), depended)
}

/// A read of another probe that gave its log of `trials`, flagged
/// `depended`.
fn saw_log(trials: Vec<Vec<Saw>>, depended: bool) -> Saw {
    saw(Sight::Log(Log(trials)), depended)
}

/// A probe's answer: its log of `trials`.
fn logged(trials: Vec<Vec<Saw>>) -> Result<Expected, Invalid> {
    value(ToyKind::Probe, Out::Log(Log(trials)))
}

/// A binding to r's member `name`, read relative to its declarer.
fn sibling(name: &str) -> Bind {
    declarer([step(name)])
}

/// Root scope r: n, a cell over "n0" = 2; a cell over n, a cell over "i0"
/// = 7 and a cell over n divided by zero; and the probe log over n,
/// trying 3 and 4, which reads those three and the member none, which
/// nothing declares.
fn probe_over_n_r() -> Inputs {
    let held = members([
        (step("n"), cell([input("n0")])),
        (step("over_n"), cell([sibling("n")])),
        (step("over_input"), cell([input("i0")])),
        (
            step("by_zero"),
            divided(cell([sibling("n")]), constant(int(0))),
        ),
        (
            step("log"),
            probe(
                input("problem"),
                [sibling("n")],
                ["over_n", "over_input", "none", "by_zero"].map(sibling),
            ),
        ),
    ]);
    let candidates = [3, 4].map(|n| vec![Part::Int(n)]);
    solve_r(held, problem(candidates, 4), &[("n0", 2), ("i0", 7)])
}

#[test]
fn a_probe_logs_each_read_of_each_trial_with_whether_it_depended_on_the_trial() {
    let by_zero = Sight::Failed(Failure::OfKind {
        kind: toy::Cell::ID,
        code: toy::DIVISION_BY_ZERO,
    });
    let under = |n: i64| {
        vec![
            saw_int(n, true),
            saw_int(7, false),
            saw(Sight::Absent, false),
            saw(by_zero.clone(), true),
        ]
    };
    assert_eq!(
        answer(&probe_over_n_r(), &at("r", &["log"])),
        logged(vec![under(3), under(4)])
    );
}

/// Root scope r: the outer unknown n, a cell over "n0" = 1; a collection
/// elems of n elements, each a scope passed arg = the count, whose probe q
/// over its own unknown k reads a cell over k, a cell over arg and a cell
/// over both; a scope d over inputs only, whose probe dq over its own
/// unknown dk reads a cell over dk; and the probe log over n, trying 1 and
/// 2, which reads elems/[0]/q and d/dq.
fn probes_inside_a_probe_r() -> Inputs {
    let mut element = scope("elem.m");
    element
        .bindings
        .insert(String::from("arg"), passed("count", []));
    let elem = members([
        (
            step("q"),
            probe(
                input("q.problem"),
                [sibling("k")],
                ["own", "outer", "both"].map(sibling),
            ),
        ),
        (step("k"), cell([input("k0")])),
        (step("own"), cell([sibling("k")])),
        (step("outer"), cell([passed("arg", [])])),
        (step("both"), cell([sibling("k"), passed("arg", [])])),
    ]);
    let d = members([
        (
            step("dq"),
            probe(input("dq.problem"), [sibling("dk")], [sibling("dc")]),
        ),
        (step("dk"), cell([input("dk0")])),
        (step("dc"), cell([sibling("dk")])),
    ]);
    let held = members([
        (step("n"), cell([input("n0")])),
        (step("elems"), collection(sibling("n"), input("elem"))),
        (step("d"), scope("d.m")),
        (
            step("log"),
            probe(
                input("problem"),
                [sibling("n")],
                [
                    declarer([step("elems"), index(0), step("q")]),
                    declarer([step("d"), step("dq")]),
                ],
            ),
        ),
    ]);
    let ints = |values: &[i64]| {
        values
            .iter()
            .map(|value| vec![Part::Int(*value)])
            .collect::<Vec<_>>()
    };
    let mut design = solve_r(
        held,
        problem(ints(&[1, 2]), 2),
        &[("n0", 1), ("k0", 0), ("dk0", 0)],
    );
    design.extend([
        (named("elem"), declaration(element)),
        (named("elem.m"), elem),
        (named("d.m"), d),
        (named("q.problem"), problem(ints(&[10, 20]), 3)),
        (named("dq.problem"), problem(ints(&[5]), 1)),
    ]);
    design
}

#[test]
fn a_probe_inside_a_probe_logs_flags_against_its_own_trial_and_a_deferred_one_its_snapshot_log() {
    let q_under = |count: i64| {
        [10, 20]
            .map(|k| {
                vec![
                    saw_int(k, true),
                    saw_int(count, false),
                    saw_int(k + count, true),
                ]
            })
            .to_vec()
    };
    let dq = vec![vec![saw_int(5, true)]];
    let under = |count: i64| vec![saw_log(q_under(count), true), saw_log(dq.clone(), false)];
    assert_eq!(
        answer(&probes_inside_a_probe_r(), &at("r", &["log"])),
        logged(vec![under(1), under(2)]),
        "q follows each outer trial and flags its reads against its own k; dq took in nothing \
         of the outer trial and answers its snapshot log"
    );
}

#[test]
fn a_probe_whose_problem_is_absent_is_absent_and_one_whose_unknown_names_no_place_fails() {
    let mut design = probe_over_n_r();
    design.remove(&named("problem"));
    assert_eq!(
        answer(&design, &at("r", &["log"])),
        absent(Some(ToyKind::Probe))
    );

    let held = members([
        (
            step("log"),
            probe(input("problem"), [input("x")], [sibling("k")]),
        ),
        (step("k"), cell([input("x")])),
    ]);
    let design = solve_r(held, problem([vec![Part::Int(1)]], 1), &[("x", 0)]);
    assert_eq!(
        answer(&design, &at("r", &["log"])),
        Ok(Expected {
            node: Some(ToyKind::Probe),
            outcome: Expect::Failure(Failure::NotSupposable {
                at: Ref::binding("u0"),
            }),
        }),
        "as the solve fails"
    );
}

/// Root scope r: n, a cell over "n0" = 1; a probe p over its own unknown
/// pk, a cell over "pk0" = 0, reading a cell over pk; a cell wrong over p,
/// which reads p's log as an i64; and the probe log over n, trying 1 and
/// 2, which reads wrong.
fn probe_reading_a_cell_over_a_probe_r() -> Inputs {
    let held = members([
        (step("n"), cell([input("n0")])),
        (step("pk"), cell([input("pk0")])),
        (step("pc"), cell([sibling("pk")])),
        (
            step("p"),
            probe(input("p.problem"), [sibling("pk")], [sibling("pc")]),
        ),
        (step("wrong"), cell([sibling("p")])),
        (
            step("log"),
            probe(input("problem"), [sibling("n")], [sibling("wrong")]),
        ),
    ]);
    let candidates = [1, 2].map(|n| vec![Part::Int(n)]);
    let mut design = solve_r(held, problem(candidates, 1), &[("n0", 1), ("pk0", 0)]);
    design.insert(named("p.problem"), problem([vec![Part::Int(5)]], 1));
    design
}

#[test]
fn a_probe_logs_a_node_that_answered_a_wrong_type_failure_naming_the_log_as_that_failure() {
    let wrong = Sight::Failed(Failure::WrongType {
        expected: type_name::<i64>(),
        found: type_name::<Log>(),
    });
    let trial = vec![saw(wrong, false)];
    assert_eq!(
        answer(&probe_reading_a_cell_over_a_probe_r(), &at("r", &["log"])),
        logged(vec![trial.clone(), trial]),
        "wrong answered the failure of reading p's log as an i64, and nothing it read \
         depended on n"
    );
}
