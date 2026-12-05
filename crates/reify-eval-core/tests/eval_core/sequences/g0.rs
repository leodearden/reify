//! The G0 gate: random sequences of host events, edits among them, over
//! every toy kind registered so far (cells that divide, scopes, guards,
//! collections, shapes and measures on the toy kernel, and calls whose
//! runs declare children, on a branch and in a loop, and solves whose
//! trials read through a view, with the solved parts reading them, found
//! again in the store after an edit by what their trials rested on, what a
//! call dropped as it declared a child a trial read had read included, and
//! the solves of two sibling instances over one members source, declared
//! otherwise, demanded one after the other in requests of their own, and
//! solves met inside another solve's trials, which follow them or are
//! deferred to the snapshot, and pairs of solves reading each other's
//! unknowns through their views, and a call whose run declares a child
//! adding nothing to its sum while a flag reads true, which an edit flips,
//! so that an inherited declarer answering alike comes to declare a child
//! or stops declaring one, drawn by `child_draws`, and probes, which log
//! what each read through their views gave and whether it depended on that
//! view's own substitution, a probe met inside another's trials included)
//! in
//! designs that may hold rings of waits and limit settings, with
//! evaluations that may be given a paths budget, and requests left live on
//! a snapshot an edit is then evaluated on, so that the new snapshot
//! inherits what is kept there (contract 4.4), at the gate's fixed seeds,
//! pass check 1, check 2, check 3 (the debug mode re-derives every final
//! answer told from its snapshot's index and agrees), the order check and
//! the budget check, and together reach every shape the census names, so
//! the run is not vacuous.
//! REIFY_EVAL_CORE_SEQUENCES=N widens the run to seeds 1..=N outside the
//! gate (PRD 5.5).

use std::env::{self, VarError};
use std::ops::RangeInclusive;

use super::case::Case;
use super::generator::{GATE_SEEDS, gate_case};
use super::mismatch::Mismatch;
use super::print::{Expectation, print_test};
use super::reach::Reach;
use super::reduce::{candidates, size};
use super::session::{check, toy_core};
use super::shrink::shrink;

/// Widens the run to seeds 1..=N outside the gate.
const WIDEN: &str = "REIFY_EVAL_CORE_SEQUENCES";

/// The seeds to run: the gate's, unless `WIDEN` names a number of seeds.
fn seeds() -> RangeInclusive<u64> {
    match env::var(WIDEN) {
        Err(VarError::NotPresent) => GATE_SEEDS,
        Ok(text) => {
            let last = text
                .parse()
                .unwrap_or_else(|_| panic!("{WIDEN}={text:?} is not a number of seeds"));
            1..=last
        }
        Err(unreadable) => panic!("{WIDEN} cannot be read: {unreadable}"),
    }
}

/// `case`, failing with `mismatch`, shrunk while the honest core fails it
/// the same way and printed as a named regression to paste in and fix.
fn regression(seed: u64, case: Case, mismatch: &Mismatch) -> String {
    let kind = mismatch.kind();
    let fails_alike = |case: &Case| check(case, &toy_core).is_err_and(|found| found.kind() == kind);
    let shrunk = shrink(case, candidates, size, fails_alike);
    let name = format!("g0_case_from_seed_{seed}");
    let printed = print_test(&shrunk, seed, &name, Expectation::PassesWithToyKinds);
    format!("shrunk and printed as a regression to paste in and fix:\n{printed}")
}

#[test]
fn random_sequences_with_edits_over_every_toy_kind_satisfy_g0() {
    let mut reach = Reach::default();
    for seed in seeds() {
        let case = gate_case(seed);
        match check(&case, &toy_core) {
            Ok(found) => reach.add(&found),
            Err(mismatch) => panic!(
                "seed {seed}: {mismatch}\n{}",
                regression(seed, case, &mismatch)
            ),
        }
    }
    assert_eq!(
        reach.missing(),
        [],
        "shapes the seeds never reached: {reach:?}"
    );
}
