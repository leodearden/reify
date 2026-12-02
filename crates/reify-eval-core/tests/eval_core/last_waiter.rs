//! A body whose last waiter goes while it runs is dropped then (contract
//! 10; Leo's ruling of 2026-11-28, esc-10729-2). For a call, that is the
//! moment it declares the child its last waiter waited through, not when
//! that child is answered. Wanted again, its body runs again from the
//! start and its path is resolved again.

use reify_eval_core::{
    Answer, Binding, Budget, Core, Cx, Declaration, Hash128, Kind, KindId, Outcome, Produced,
    Space, Step, StepKey, Turn, Wanted,
};

use crate::toy::{self, Call, Calls, Cell, Contented};

/// The space of `DeclaresTwoChildren`'s child steps.
const TWO_CHILDREN: Space = Space::Named("test.last_waiter.declares_two_children");

/// `DeclaresTwoChildren`'s child step `name`.
fn child_step(name: &str) -> Step {
    Step::new(TWO_CHILDREN, StepKey::Name(name.into()))
}

/// A cell over the constant `value`.
fn constant_cell(value: i64) -> Declaration {
    toy::cell_over([Binding::Constant(toy::input_of(value))])
}

/// Declares, in one `read_all`, two cell children at steps of its own:
/// "first", over the constant 1, and "second", over the constant 2. It
/// answers their sum.
struct DeclaresTwoChildren;

impl Kind for DeclaresTwoChildren {
    type Out = i64;
    const ID: KindId = KindId("test.last_waiter.declares_two_children");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<i64> {
        let both = [
            Wanted::child(child_step("first"), constant_cell(1)),
            Wanted::child(child_step("second"), constant_cell(2)),
        ];
        let mut sum = 0;
        for read in cx.read_all::<i64>(&both).await {
            match read {
                Outcome::Value(value) => sum += *value,
                other => return Produced::Outcome(other),
            }
        }
        Produced::Outcome(Outcome::of(sum))
    }

    fn content(out: &i64) -> Option<Hash128> {
        Some(out.content())
    }
}

#[test]
fn a_body_is_dropped_as_it_declares_the_child_its_last_waiter_waited_through() {
    let mut core = toy::with_scope()
        .kind::<DeclaresTwoChildren>()
        .expect("a kind of the test's own")
        .build();
    let snapshot = core.snapshot(toy::root_scope(
        "R",
        toy::members([("parent", Declaration::new(DeclaresTwoChildren::ID))]),
    ));
    let first = toy::below("R", &["parent"]).child(child_step("first"));

    let answer = toy::answer_alone(&mut core, &snapshot, &first);
    assert_eq!(answer.downcast::<i64>(), Answer::Final(Outcome::of(1)));
    assert_eq!(
        core.counters().paths_resolved(),
        3,
        "R, R/parent and the first child: the second is never declared, as the parent \
         is dropped when it declares the first, before that child is answered"
    );
    assert_eq!(core.counters().body_runs(Cell::ID), 1);
}

#[test]
fn a_dropped_call_wanted_again_runs_its_body_again_and_resolves_its_path_again() {
    let mut core = toy::with_calls().build();
    let plain_cell = || Declaration::new(Cell::ID);
    let calls = Calls(vec![
        toy::site(&[1], false, 1, plain_cell()),
        toy::site(&[2], false, 2, plain_cell()),
    ]);
    let call = toy::call([toy::input("five")], toy::input("calls"));
    let mut inputs = vec![toy::named("five", 5_i64), toy::named("calls", calls)];
    inputs.extend(toy::root_scope("R", toy::members([("P", call)])));
    let snapshot = core.snapshot(inputs);
    let p = toy::below("R", &["P"]);
    let first = p.child(toy::call_step(&[1], None));
    let counts = |core: &Core| {
        let counters = core.counters();
        (
            counters.paths_resolved(),
            counters.body_runs(Call::ID),
            counters.body_runs(Cell::ID),
        )
    };

    let answer = toy::answer_alone(&mut core, &snapshot, &first);
    assert_eq!(answer.downcast::<i64>(), Answer::Final(Outcome::of(6)));
    assert_eq!(counts(&core), (3, 1, 1), "R, P and P/[1]");

    let request = core.evaluate(&snapshot, toy::demand([&p]), Budget::unlimited());
    assert_eq!(core.turn(), Turn::Idle);
    let answer = toy::the_answer(&core.take_events(), &request, &p);
    assert_eq!(answer.downcast::<i64>(), Answer::Final(Outcome::of(18)));
    assert_eq!(
        counts(&core),
        (5, 2, 2),
        "P resolved again and its body run again from the start, and P/[2] resolved; \
         P/[1] is reused"
    );
}
