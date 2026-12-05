//! The families the gate walks. Each is one small design whose inputs
//! vary in the ways a class of stored-result fault needs.

use reify_eval_core::{Binding, Declaration, Input, InputKey, Kind, Limit, Ref, Step};

use super::family::{Family, Holds, Varied};
use crate::toy;

/// The problem of one int unknown tried at each of `values` in order,
/// with `constraints` constraints.
fn ints(values: impl IntoIterator<Item = i64>, constraints: u64) -> Input {
    let candidates = values.into_iter().map(|value| vec![toy::Part::Int(value)]);
    toy::input_of(toy::problem(candidates, constraints))
}

/// A toy solve of the problem at input "problem" over the sibling
/// `unknown`, whose constraints are the siblings `constraints`.
fn solve_over(unknown: &str, constraints: &[&str]) -> Declaration {
    toy::solve(
        toy::input("problem"),
        [toy::sibling(&[unknown])],
        constraints
            .iter()
            .map(|constraint| toy::sibling(&[constraint])),
    )
}

/// The input `name`, taking each of `values` under its label.
fn varied(name: &str, values: Vec<(&'static str, Option<Input>)>) -> Varied {
    Varied {
        key: InputKey::named(name),
        values,
    }
}

/// The input "unrelated", which no node of any family reads: absent, or
/// set.
fn unrelated() -> Varied {
    varied(
        "unrelated",
        vec![("absent", None), ("1", Some(toy::input_of(1_i64)))],
    )
}

/// The step of the child a call declares at its site `site`.
fn child_at(site: u64) -> Step {
    toy::call_step(&[site], None)
}

/// The members of a solve over k whose constraint c0 reads the child at
/// site 1 of a call over k: under each trial the call reads k and then
/// its sites, declares its children, and is dropped as c0 stops waiting
/// for it (contract 10). c0 = that child - 3. With `and_the_call`, a
/// second constraint c1 reads the call itself, which then answers under
/// each trial that c0 holds in.
fn members_over_a_call_s_child(and_the_call: bool) -> toy::Members {
    let child = Binding::Declarer(vec![Step::named("call"), child_at(1)]);
    let constraints: &[&str] = match and_the_call {
        true => &["c0", "c1"],
        false => &["c0"],
    };
    toy::members([
        ("solve", solve_over("k", constraints)),
        ("k", toy::solved_int(toy::sibling(&["solve"]), 0)),
        (
            "call",
            toy::call([toy::sibling(&["k"])], toy::input("calls")),
        ),
        ("c0", toy::cell_over([toy::constant(-3), child])),
        ("c1", toy::cell_over([toy::sibling(&["call"])])),
    ])
}

/// A call's sites 1 to `sites`, each declaring a toy cell given the
/// call's sum plus `offset`.
fn calls(sites: u64, offset: i64) -> Option<Input> {
    let site = |at| toy::site(&[at], false, offset, Declaration::new(toy::Cell::ID));
    Some(toy::input_of(toy::Calls((1..=sites).map(site).collect())))
}

/// A solve over a call's child, the child being k + offset. The sites'
/// offset, the candidates of k and the unrelated input vary.
pub fn a_constraint_over_a_call_s_child() -> Family {
    let [members, root] = toy::root_scope("root", members_over_a_call_s_child(false));
    Family {
        name: "a constraint over a call's child",
        fixed: vec![members, root],
        varied: vec![
            varied(
                "calls",
                vec![
                    ("child = k + 0", calls(1, 0)),
                    ("child = k - 5", calls(1, -5)),
                ],
            ),
            varied(
                "problem",
                vec![
                    ("k in 1..=4", Some(ints(1..=4, 1))),
                    ("k in 3..=4", Some(ints(3..=4, 1))),
                ],
            ),
            unrelated(),
        ],
        asked: vec![toy::member("solve"), toy::member("call")],
        never_asked: vec![
            toy::member("k"),
            toy::member("c0"),
            toy::member("call").child(child_at(1)),
            toy::member("nothing"),
        ],
        places: Vec::new(),
        holds: Holds::ASolve,
    }
}

/// A limit setting, unset or `bound`.
fn limit(limit: Limit, bound: u64) -> Varied {
    Varied {
        key: InputKey::limit(limit),
        values: vec![("unset", None), ("set", Some(toy::input_of(bound)))],
    }
}

/// A solve over a call and its child one scope down, the call declaring
/// five children: a depth setting of 2 makes each child too deep, and a
/// children setting of 4 gives the call too many, so each changes what
/// the trials read of a node that depended (contract 6, 7.6). The two
/// settings and the unrelated input vary.
pub fn limits_on_a_call_and_its_child_under_a_trial() -> Family {
    let inner = |name: &str| toy::below("root", &["inner", name]);
    Family {
        name: "limits on a call and its child under a trial",
        fixed: vec![
            toy::root("root", toy::scope("root.members")),
            toy::named(
                "root.members",
                toy::members([("inner", toy::scope("inner.members"))]),
            ),
            toy::named("inner.members", members_over_a_call_s_child(true)),
            (InputKey::named("problem"), ints(1..=4, 2)),
            (InputKey::named("calls"), calls(5, 0).expect("a value")),
        ],
        varied: vec![
            limit(Limit::Depth, 2),
            limit(Limit::ChildrenPerNode, 4),
            unrelated(),
        ],
        asked: vec![inner("solve")],
        never_asked: vec![inner("k"), inner("call"), inner("call").child(child_at(1))],
        places: Vec::new(),
        holds: Holds::ASolve,
    }
}

/// A solve over a call's child, instantiated at two depths: at root/a,
/// and one scope down at root/deep/a. The child is one step below its
/// solve, so under a depth setting of 3 it answers at root/a and is too
/// deep at root/deep/a: a result stored at the one place applies at the
/// other only where every node its trials reached is within the setting
/// there too (contract 6, 7.6). The depth setting and the unrelated
/// input vary.
pub fn a_solve_over_a_call_s_child_at_two_depths() -> Family {
    let instance = || toy::scope("instance.members");
    let depth = |bound: u64| Some(toy::input_of(bound));
    let below = |place: &[&str], member: &str| toy::below("root", &[place, &[member]].concat());
    let (shallow, deep): (&[&str], &[&str]) = (&["a"], &["deep", "a"]);
    Family {
        name: "a solve over a call's child at two depths",
        fixed: vec![
            toy::root("root", toy::scope("root.members")),
            toy::named(
                "root.members",
                toy::members([("a", instance()), ("deep", toy::scope("deep.members"))]),
            ),
            toy::named("deep.members", toy::members([("a", instance())])),
            toy::named("instance.members", members_over_a_call_s_child(false)),
            (InputKey::named("problem"), ints(1..=4, 1)),
            (InputKey::named("calls"), calls(1, 0).expect("a value")),
        ],
        varied: vec![
            Varied {
                key: InputKey::limit(Limit::Depth),
                values: vec![("unset", None), ("3", depth(3)), ("4", depth(4))],
            },
            unrelated(),
        ],
        asked: vec![below(shallow, "solve"), below(deep, "solve")],
        never_asked: vec![below(shallow, "k"), below(deep, "k"), below(deep, "c0")],
        places: vec![toy::below("root", shallow), toy::below("root", deep)],
        holds: Holds::ASolveAtEachOfTwoPlaces,
    }
}

/// A solve over k whose constraint c0 reads the child of a call that
/// never reads k: the call's run does not depend on a trial, and the
/// child it declares does, reading k through the call's binding "x". The
/// child is 1 + offset + k and c0 = child - 3. Nothing a member can pin
/// holds the child's declaration, so the solve is filed nowhere (contract
/// 6); were it filed, an edit to the sites would not make it miss. The
/// sites' offset, the candidates of k and the unrelated input vary.
pub fn a_constraint_over_a_child_an_independent_call_declared() -> Family {
    let child = Binding::Declarer(vec![Step::named("call"), child_at(1)]);
    let call = toy::call([toy::constant(1)], toy::input("calls")).bind("x", toy::sibling(&["k"]));
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("solve", solve_over("k", &["c0"])),
            ("k", toy::solved_int(toy::sibling(&["solve"]), 0)),
            ("call", call),
            ("c0", toy::cell_over([toy::constant(-3), child])),
        ]),
    );
    let reading_x = Declaration::new(toy::Cell::ID).bind("1", Binding::Passed(Ref::binding("x")));
    let sites = |offset| {
        let site = toy::site(&[1], false, offset, reading_x.clone());
        Some(toy::input_of(toy::Calls(vec![site])))
    };
    Family {
        name: "a constraint over a child an independent call declared",
        fixed: vec![members, root],
        varied: vec![
            varied(
                "calls",
                vec![("child = 1 + k", sites(0)), ("child = k - 4", sites(-5))],
            ),
            varied(
                "problem",
                vec![
                    ("k in 1..=4", Some(ints(1..=4, 1))),
                    ("k in 3..=4", Some(ints(3..=4, 1))),
                ],
            ),
            unrelated(),
        ],
        asked: vec![toy::member("solve"), toy::member("call")],
        never_asked: vec![toy::member("k"), toy::member("c0")],
        places: Vec::new(),
        holds: Holds::ASolveNeverFiled,
    }
}

/// The members of an instance: a solve over u with u >= 0 and
/// u + other >= 10, other being the instance's own binding.
fn instance_members() -> Input {
    let other = Binding::Passed(Ref::binding("other"));
    toy::input_of(toy::members([
        ("solve", solve_over("u", &["c0", "c1"])),
        ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
        ("c0", toy::cell_over([toy::sibling(&["u"])])),
        (
            "c1",
            toy::cell_over([toy::sibling(&["u"]), other, toy::constant(-10)]),
        ),
    ]))
}

/// How a root of two instances binds each one's other.
enum Given {
    Constants([i64; 2]),
    /// Root's cells w1 and w2 over these constants.
    Cells([i64; 2]),
}

/// The members of a root holding the instances a1 and a2, both scopes
/// over the input "instance.members", each given its other as `given`.
fn root_of_two_instances(given: Given) -> Option<Input> {
    let instance = |other| toy::scope("instance.members").bind("other", other);
    let members = match given {
        Given::Constants([first, second]) => toy::members([
            ("a1", instance(toy::constant(first))),
            ("a2", instance(toy::constant(second))),
        ]),
        Given::Cells([first, second]) => toy::members([
            ("w1", toy::cell_over([toy::constant(first)])),
            ("w2", toy::cell_over([toy::constant(second)])),
            ("a1", instance(toy::sibling(&["w1"]))),
            ("a2", instance(toy::sibling(&["w2"]))),
        ]),
    };
    Some(toy::input_of(members))
}

/// Two instances of one members source, each a solve whose constraint
/// reads the instance's argument: a result stored at one is found at the
/// other only where their declarations agree (contract 6). What each is
/// given, how it is given, and the unrelated input vary.
pub fn sibling_instances_of_one_source() -> Family {
    let instance = |name: &str, member: &str| toy::below("root", &[name, member]);
    Family {
        name: "sibling instances of one source",
        fixed: vec![
            toy::root("root", toy::scope("root.members")),
            (InputKey::named("problem"), ints(0..=10, 2)),
            (InputKey::named("instance.members"), instance_members()),
        ],
        varied: vec![
            varied(
                "root.members",
                vec![
                    (
                        "a1 given 5, a2 given 2",
                        root_of_two_instances(Given::Constants([5, 2])),
                    ),
                    (
                        "a1 given 5, a2 given 5",
                        root_of_two_instances(Given::Constants([5, 5])),
                    ),
                    (
                        "a1 given the cell w1 = 5, a2 given the cell w2 = 2",
                        root_of_two_instances(Given::Cells([5, 2])),
                    ),
                ],
            ),
            unrelated(),
        ],
        asked: vec![instance("a1", "u"), instance("a2", "u")],
        never_asked: vec![
            toy::member("a2"),
            instance("a1", "solve"),
            instance("a2", "solve"),
            instance("a1", "c1"),
            instance("a2", "c1"),
            toy::member("w2"),
        ],
        places: vec![toy::member("a1"), toy::member("a2")],
        holds: Holds::ASolveAtEachOfTwoPlaces,
    }
}

/// Which of its two candidate constraints a solve over plain cells reads.
#[derive(Clone, Copy)]
enum Reads {
    /// c0 = t + bias.
    C0,
    /// c1 = t + bias + 1.
    C1,
}

/// A solve over t with one constraint, c0 or c1 as `reads`, each reading
/// the input "bias" through the plain cell b; c0 = t + bias + `slack`.
fn members_over_plain_cells(reads: Reads, slack: i64) -> Option<Input> {
    let over_bias = |more| {
        toy::cell_over([
            toy::sibling(&["t"]),
            toy::sibling(&["b"]),
            toy::constant(more),
        ])
    };
    let constraint = match reads {
        Reads::C0 => "c0",
        Reads::C1 => "c1",
    };
    Some(toy::input_of(toy::members([
        ("solve", solve_over("t", &[constraint])),
        ("t", toy::solved_int(toy::sibling(&["solve"]), 0)),
        ("b", toy::cell(&["bias"])),
        ("c0", over_bias(slack)),
        ("c1", over_bias(1)),
    ])))
}

/// A solve over plain cells: a stored solve is found after an edit only
/// where nothing its trials read changed and the solve is declared the
/// same (contract 6). The input a trial reads through a cell, the source
/// of the constraint, which constraint the solve names, and the unrelated
/// input vary.
pub fn a_solve_over_plain_cells() -> Family {
    Family {
        name: "a solve over plain cells",
        fixed: vec![
            toy::root("root", toy::scope("root.members")),
            (InputKey::named("problem"), ints(1..=8, 1)),
        ],
        varied: vec![
            varied(
                "bias",
                vec![
                    ("-3", Some(toy::input_of(-3_i64))),
                    ("-5", Some(toy::input_of(-5_i64))),
                ],
            ),
            varied(
                "root.members",
                vec![
                    (
                        "solve reads c0 = t + bias",
                        members_over_plain_cells(Reads::C0, 0),
                    ),
                    (
                        "solve reads c0 = t + bias + 2",
                        members_over_plain_cells(Reads::C0, 2),
                    ),
                    (
                        "solve reads c1 = t + bias + 1",
                        members_over_plain_cells(Reads::C1, 0),
                    ),
                ],
            ),
            unrelated(),
        ],
        asked: vec![toy::member("solve")],
        never_asked: vec![toy::member("t"), toy::member("c0"), toy::member("b")],
        places: Vec::new(),
        holds: Holds::ASolve,
    }
}

/// Cells behind a guard: b = 1 + y, and a guard g on the input "on",
/// given b, declares d = b + 1 and e = d. The term y, the guard's
/// condition and the depth setting (at 1, d and e are too deep) vary.
pub fn cells_behind_a_guard() -> Family {
    let guard = toy::guard(toy::input("on"), "g.members").bind("outer", toy::sibling(&["b"]));
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("b", toy::cell_over([toy::constant(1), toy::input("y")])),
            ("g", guard),
        ]),
    );
    let outer = Binding::Passed(Ref::binding("outer"));
    let guarded = toy::members([
        ("d", toy::cell_over([outer, toy::constant(1)])),
        ("e", toy::cell_over([toy::sibling(&["d"])])),
    ]);
    let guarded_member = |name: &str| toy::below("root", &["g", name]);
    Family {
        name: "cells behind a guard",
        fixed: vec![members, root, toy::named("g.members", guarded)],
        varied: vec![
            varied(
                "y",
                vec![
                    ("2", Some(toy::input_of(2_i64))),
                    ("5", Some(toy::input_of(5_i64))),
                ],
            ),
            varied(
                "on",
                vec![
                    ("true", Some(toy::input_of(true))),
                    ("false", Some(toy::input_of(false))),
                ],
            ),
            limit(Limit::Depth, 1),
        ],
        asked: vec![toy::member("b"), guarded_member("e")],
        never_asked: vec![
            toy::at("root"),
            toy::member("g"),
            guarded_member("d"),
            guarded_member("nothing"),
            toy::at("nothing"),
            toy::member("g").child(Step::index(0)),
        ],
        places: Vec::new(),
        holds: Holds::NoSolve,
    }
}

/// A scope over the members at the input "shared.members" that binds k as
/// `k`.
fn sharing_k(k: Binding) -> Declaration {
    toy::scope("shared.members").bind("k", k)
}

/// One source of members, a solve over u with u + k - 10 >= 0 that reads
/// k through a passed-along binding, at roots r1 and r2 and at q's member
/// x: r2 binds k to the input "k1" = 4, and x binds k to q's j passed
/// along, which q binds to "k1". A solve stored at one root is found at the other only
/// where their declarations agree (contract 6, "How a member is named"),
/// and one stored at r1 is never found at x, which is no root. What r1
/// binds k to, and the unrelated input, vary: k1 as r2 does, the input
/// "k2" = 7, or j passed along, which names nothing on a root, so that k
/// reads absent.
pub fn roots_of_one_source_binding_k() -> Family {
    let passed = |name: &str| Binding::Passed(Ref::binding(name));
    let r1 = |k: Binding| Some(toy::root("r1", sharing_k(k)).1);
    let shared = toy::members([
        ("solve", solve_over("u", &["c"])),
        ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
        (
            "c",
            toy::cell_over([toy::sibling(&["u"]), passed("k"), toy::constant(-10)]),
        ),
    ]);
    Family {
        name: "roots of one source binding k",
        fixed: vec![
            toy::named("shared.members", shared),
            (InputKey::named("problem"), ints(0..=10, 1)),
            toy::root("r2", sharing_k(toy::input("k1"))),
            toy::root("q", toy::scope("q.members").bind("j", toy::input("k1"))),
            toy::named("q.members", toy::members([("x", sharing_k(passed("j")))])),
            toy::named("k1", 4_i64),
            toy::named("k2", 7_i64),
        ],
        varied: vec![
            Varied {
                key: InputKey::root("r1"),
                values: vec![
                    ("r1 binds k to k1, as r2 does", r1(toy::input("k1"))),
                    ("r1 binds k to k2", r1(toy::input("k2"))),
                    (
                        "r1 binds k to j passed along, which names nothing on a root",
                        r1(passed("j")),
                    ),
                ],
            },
            unrelated(),
        ],
        asked: vec![toy::below("r1", &["u"]), toy::below("r2", &["u"])],
        never_asked: vec![
            toy::below("q", &["x", "u"]),
            toy::below("r1", &["solve"]),
            toy::below("q", &["x", "solve"]),
            toy::below("r1", &["c"]),
        ],
        places: vec![toy::at("r1"), toy::at("r2")],
        holds: Holds::ASolveAtEachOfTwoPlaces,
    }
}

/// The members of a slot whose solve over u has one constraint, the
/// argument limit, read through a passed-along binding.
fn slot_constrained_by_its_argument_limit() -> Option<Input> {
    let limit = Binding::Passed(Ref::binding("limit"));
    Some(toy::input_of(toy::members([
        (
            "solve",
            toy::solve(toy::input("problem"), [toy::sibling(&["u"])], [limit]),
        ),
        ("u", toy::solved_int(toy::sibling(&["solve"]), 0)),
    ])))
}

/// The members of a slot whose solve's unknown is the argument x, read
/// through a passed-along binding, under c = z - 6, with cells z and w
/// of 0.
fn slot_solving_for_its_argument_x() -> Option<Input> {
    let x = Binding::Passed(Ref::binding("x"));
    Some(toy::input_of(toy::members([
        (
            "solve",
            toy::solve(toy::input("problem"), [x], [toy::sibling(&["c"])]),
        ),
        ("z", toy::cell_over([toy::constant(0)])),
        ("w", toy::cell_over([toy::constant(0)])),
        (
            "c",
            toy::cell_over([toy::sibling(&["z"]), toy::constant(-6)]),
        ),
    ])))
}

/// Sibling slots of root over one source of members, slot1 binding limit
/// to c1 = slot1/u - 6 and x to its own z, slot2 binding limit to c2 =
/// slot2/u - 3 and x to its own w. Their solve's own read through its
/// view, or its substitution's ref, walks through its slot's declaration,
/// so a stored solve is found at the other slot nowhere (contract 6). The
/// source, whose solve reads limit (slot1 solves at 6, slot2 at 3) or
/// supposes x (slot1 solves at 6, and slot2's c reads its own z, 0, on
/// every trial, so no candidate holds), and the unrelated input vary.
pub fn slots_reading_their_arguments() -> Family {
    let slot = |limit: &str, x: [&str; 2]| {
        toy::scope("slot.members")
            .bind("limit", toy::sibling(&[limit]))
            .bind("x", toy::sibling(&x))
    };
    let below_the_root = |steps: &[&str]| toy::below("root", steps);
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("slot1", slot("c1", ["slot1", "z"])),
            ("slot2", slot("c2", ["slot2", "w"])),
            (
                "c1",
                toy::cell_over([toy::sibling(&["slot1", "u"]), toy::constant(-6)]),
            ),
            (
                "c2",
                toy::cell_over([toy::sibling(&["slot2", "u"]), toy::constant(-3)]),
            ),
        ]),
    );
    Family {
        name: "sibling slots whose solve reads its arguments",
        fixed: vec![members, root, (InputKey::named("problem"), ints(0..=10, 1))],
        varied: vec![
            varied(
                "slot.members",
                vec![
                    (
                        "the solve's constraint is the argument limit",
                        slot_constrained_by_its_argument_limit(),
                    ),
                    (
                        "the solve's unknown is the argument x",
                        slot_solving_for_its_argument_x(),
                    ),
                ],
            ),
            unrelated(),
        ],
        asked: vec![
            below_the_root(&["slot1", "solve"]),
            below_the_root(&["slot2", "solve"]),
        ],
        never_asked: vec![
            below_the_root(&["slot1", "u"]),
            below_the_root(&["slot2", "u"]),
            below_the_root(&["c1"]),
            below_the_root(&["slot1", "c"]),
        ],
        places: Vec::new(),
        holds: Holds::ASolve,
    }
}

/// A call over x = 2 whose "when" is the input "when": true declares its
/// child at site 1, a cell given the call's sum - 2 = 0, and false
/// declares nothing. Either way the call answers 2, and so does r, which
/// reads the call and its child (2 + 0, or 2 with the child absent), so
/// the call's record of the children its run declared changes between
/// two snapshots while its content does not. Its fault class: an
/// inherited child left at its old answer when its declarer answers alike
/// and declares it otherwise (contract 7.1). r keeps the child besides
/// its declarer, and asking the child alone leaves its declarer unkept,
/// so a next snapshot inherits the child without it. "when" and the
/// unrelated input vary.
pub fn a_call_declaring_its_child_only_when_on() -> Family {
    let child = Binding::Declarer(vec![Step::named("call"), child_at(1)]);
    let call = toy::call([toy::input("x")], toy::input("calls")).bind("when", toy::input("when"));
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("call", call),
            ("r", toy::cell_over([toy::sibling(&["call"]), child])),
        ]),
    );
    Family {
        name: "a call declaring its child only when on",
        fixed: vec![
            members,
            root,
            toy::named("x", 2_i64),
            (InputKey::named("calls"), calls(1, -2).expect("a value")),
        ],
        varied: vec![
            varied(
                "when",
                vec![
                    ("true", Some(toy::input_of(true))),
                    ("false", Some(toy::input_of(false))),
                ],
            ),
            unrelated(),
        ],
        asked: vec![
            toy::member("r"),
            toy::member("call"),
            toy::member("call").child(child_at(1)),
        ],
        never_asked: vec![toy::member("nothing")],
        places: Vec::new(),
        holds: Holds::NoSolve,
    }
}

/// As `a_call_declaring_its_child_only_when_on`, one level deeper: the
/// call's child at site 1 is itself a call, given the call's sum - 2 = 0,
/// whose own child at site 1 is a cell given 0. Either way the call
/// answers 2, and so does r, which reads the call and that grandchild
/// (2 + 0, or 2 with the grandchild absent). Its fault class: an inherited
/// entry left at its old answer when the node it back-reads leaves the
/// index unconfirmed (contract 7.1, 4.4). r keeps the grandchild, and only
/// the call keeps its child, so the call answered again with "when" false
/// drops the child from the index before the walk could make it dirty.
/// "when" and the unrelated input vary.
pub fn a_grandchild_under_a_call_declaring_its_child_only_when_on() -> Family {
    let grandchild = Binding::Declarer(vec![Step::named("call"), child_at(1), child_at(1)]);
    let call = toy::call([toy::input("x")], toy::input("calls")).bind("when", toy::input("when"));
    let middle = toy::call([], toy::input("inner"));
    let outer = toy::Calls(vec![toy::site(&[1], false, -2, middle)]);
    let [members, root] = toy::root_scope(
        "root",
        toy::members([
            ("call", call),
            ("r", toy::cell_over([toy::sibling(&["call"]), grandchild])),
        ]),
    );
    Family {
        name: "a grandchild under a call declaring its child only when on",
        fixed: vec![
            members,
            root,
            toy::named("x", 2_i64),
            toy::named("calls", outer),
            (InputKey::named("inner"), calls(1, 0).expect("a value")),
        ],
        varied: vec![
            varied(
                "when",
                vec![
                    ("true", Some(toy::input_of(true))),
                    ("false", Some(toy::input_of(false))),
                ],
            ),
            unrelated(),
        ],
        asked: vec![
            toy::member("r"),
            toy::member("call"),
            toy::member("call").child(child_at(1)).child(child_at(1)),
        ],
        never_asked: vec![toy::member("nothing")],
        places: Vec::new(),
        holds: Holds::NoSolve,
    }
}
