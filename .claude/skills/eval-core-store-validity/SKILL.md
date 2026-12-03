---
name: eval-core-store-validity
description: "Check a change to the store, lookup or rested-on record code of the new evaluation core (crates/reify-eval-core) against store validity: a stored result is found only where a fresh computation would give it. Use when a change touches src/store.rs, key.rs, lookup.rs, rested_on.rs, recorder.rs, record.rs, dependence.rs, finish.rs, the lookup, record-check, finish, withdraw or view-opening paths of executor.rs, or tests/eval_core/store_validity/; when that test fails; or when asked whether the core can serve a stale answer after an edit. NOT for: what a new snapshot inherits (confirm.rs, kept.rs; tests/eval_core/inheritance.rs), a view inside a view (tests/eval_core/nested_views.rs), the old engine (crates/reify-eval), the instance layer, schedules, or results that are not deterministic."
---

# Store validity of the evaluation core

**The property.** A stored result is found only where a fresh computation would give it.

**The harm when it breaks.** After an edit, the engine serves a stale answer and reports nothing.

The check is a bounded exhaustive test of the real crate, with its toy kinds, through its public interface. It is not a model and not a proof: a pass covers the families and bounds below and nothing else. No verifier that runs on Rust is installed on this host, and the question is about the built crate's behaviour, so a hand model of the store would only show that the model is right.

## Run it

```
cargo test -p reify-eval-core --test eval_core store_validity -- --nocapture
```

About 13 s after the build on an idle host (about 30 s at a load average of 140), in the dev profile. `cargo` is the trampoline on PATH (see `CLAUDE.md`, "Canonical build path"). `--nocapture` prints one line per family and setting with what the walk reached.

The wider walk, for a change to the covered code that you want checked harder (about 4 minutes at 3; not in the gate):

```
REIFY_EVAL_CORE_STORE_VALIDITY=3 cargo test -p reify-eval-core --test eval_core store_validity -- --nocapture
```

## What it does

Code: `crates/reify-eval-core/tests/eval_core/store_validity/`.

For each family (`families.rs`) and each setting of `Builder::rested_on_alternatives`:

1. It enumerates every session of one to N asks, shortest first (`walk.rs`). An ask is one path, alone in a request, on one snapshot of the family, run to rest and ended. A family is one small design with a few inputs that each take two or three values; a snapshot is one choice of value for each. The session makes each new snapshot by `Snapshot::edit` from the one it asked on before (`session.rs`).
2. After each session, for every snapshot of the family (asked on or not) it builds a second core on `Core::selected_store` of the session's core and asks it for every path of the family in turn, each alone in a request (`probe.rs`). The paths include ones no session asks for.
3. Each answer must equal the answer of a core on an empty store asked for that one path alone.
4. It counts what was found in the store (`reached.rs`) and fails if a count that should be above zero is zero, so a walk that found nothing does not pass.

The gate walks N = 2 at the settings unset and 1. With `REIFY_EVAL_CORE_STORE_VALIDITY=N` it walks sessions of up to N asks at the settings unset, 0, 1 and 2.

One sequence of host calls is one schedule: `Executor::turn` runs every ready body in arrival order. The check does not vary schedules.

## Families and what each is for

| Family (`families.rs`) | Varies | The fault class it reaches |
|---|---|---|
| `a_constraint_over_a_call_s_child` | the call's sites; the solve's candidates; an input nothing reads | what a call dropped under a trial read (contract 10 with 6) |
| `sibling_instances_of_one_source` | what each of two instances is given and how; an input nothing reads | a record found at a sibling declared otherwise |
| `a_solve_over_plain_cells` | an input a trial reads; the constraint's source; which constraint the solve names; an input nothing reads | a record member left out or not compared |
| `limits_on_a_call_and_its_child_under_a_trial` | the depth setting; the children setting; an input nothing reads | a record applied under another limit setting |
| `cells_behind_a_guard` | a term; the guard's condition; the depth setting | a plain stored result found after its reads changed; a path fact travelling by content |
| `roots_of_one_source_binding_k` | what root r1 binds k to: what root r2 binds it to, another input, or a binding passed along, which names nothing on a root; an input nothing reads | a record found under a root declared otherwise, or where its node's root-ness differs (r1's record at q's member x, declared as r1 is) |
| `slots_reading_their_arguments` | whether the two slots' shared solve reads its argument as its constraint or supposes it as its unknown; an input nothing reads | a record found at a sibling whose own read through its view, or whose substitution's ref, walks another argument |
| `a_solve_over_a_call_s_child_at_two_depths` | the depth setting (unset, 3, 4); an input nothing reads | a record found at a place one scope deeper, where a node its trials reached is past the depth setting |
| `a_constraint_over_a_child_an_independent_call_declared` | the call's sites; the solve's candidates; an input nothing reads | a solve filed although a run that did not depend declared a child its trials read (it must be filed nowhere) |

## Coverage record

Last confirmed against the code at main `5441597e93` (2026-12-03). The check describes these, in `crates/reify-eval-core/src/`:

| File | What |
|---|---|
| `store.rs` | `Store`, `StoredResult`, what `selected` keeps |
| `key.rs` | `Key::then`, `Key::through_view` |
| `lookup.rs` | `Lookup`, `Check`, `CheckStep`; the entry `Lookup::found` makes |
| `rested_on.rs` | `Frame::holds`, `Member::read_from`, `RestedOn`, `Recording::answered`, `Recording::dropped`, `Recording::rested_on`, `Recording::declared_by_independent_run`, `Recording::finish` |
| `recorder.rs`, `record.rs` | what a run's reads become |
| `dependence.rs` | `Dependence::is_own`, for a view opened in a snapshot only |
| `finish.rs` | `filed` |
| `executor.rs` | `step_lookup`, `follow`, `step_check`, `open_check`, `next_record`, `found`, `miss`, `finish`, `withdraw`, `open_view` (what a substitution's refs walked through), `work_out_declared_by_run`, `selected_store` |
| `builder.rs`, `host.rs` | `Builder::rested_on_alternatives`, `Builder::on_store`, `Core::selected_store` |

To see whether the covered code moved since the sync commit:

```
git diff --stat 5441597e93 -- crates/reify-eval-core/src/{store,key,lookup,rested_on,recorder,record,dependence,finish,executor,builder,host}.rs
```

If it prints anything, read the diff against this record before trusting a pass. Move the sync commit forward only after you have confirmed, at the new commit, that the families still reach the code that changed: the check passes, the counts are above zero, and for a change to a rule the mutant for that rule below still fails. Use `/maintain-formal-verification-skill` to do that as a pass of its own.

## Shown to fail

Each of these was applied to the source as a scratch change at the sync commit, the command above was run, and the change was dropped. A family is said to catch a variant by a wrong answer unless the row says it was by its counts.

| Broken variant | Caught by |
|---|---|
| `Executor::withdraw` does not call `recorder::dropped` (what the fix of task 10879, `733c26f4be`, added: a node dropped after it depended counts as answered for its opener's record) | call's-child family, in one ask |
| `step_check`: a member's content is not compared with the recorded one | call's-child and plain-cells families |
| `step_check`: a declaration member is not compared | sibling-instances, roots and slots families |
| `Recording::answered`: only a node's first read becomes a member | the call's-child, plain-cells, sibling-instances and roots families |
| `Frame::holds`: the depth setting is not compared | limits and two-depths families |
| `Key::then`: the contents read do not enter the key | every family: six by a wrong answer, the limits, slots and two-depths families by their counts |
| `recorder::reads`: a root declarer's declaration is not noted, and the read is not refused either | roots family, in one ask: r1's record for k1 is found under r1 bound to k2 |
| `Member::read_from`: a declaration member's `root` flag is ignored | roots family, in one ask: r1's record is found at q's member x, declared as r1 is |
| `recorder::read_through_view`: the declarations the opener's own read through its view walked through are not noted | slots family, in one ask, where the solve's constraint is the argument: slot1's record is found at slot2 |
| `Executor::open_view`: the declarations its substitution's refs walked through are not noted | slots family, in one ask, where the solve's unknown is the argument: slot1's record is found at slot2 |
| `Frame::holds`: `depth + most` as `depth - most` or `depth * most`, or its `&&` as `||` | two-depths family: root/a's record under depth setting 3 is found at root/deep/a |
| `Recording::declared_by_independent_run` or `recorder::declared_by_independent_run` does nothing, or `Recording::answered` needs an unpinned read as well as an independent declarer before it refuses | independent-call family: the solve is filed and found after an edit to the call's sites |
| `Dependence::is_own` always false, or `Answers::items` never marks an item depended (the level of #10563, which decides what depended on a view's own substitution) | by counts only, and no answer differs: with each, the two-depths family tells nothing from the store; with the first, the independent-call family's solve is filed and found; with the second, the limits family finds no stored solve. Counting every read as not depended makes a record pin more, so it changes what is reused and not what is answered |

**Not caught.** On 2026-12-02 cargo-mutants (27.1.0, `--in-place`) was run over `store.rs`, `key.rs`, `lookup.rs`, `rested_on.rs`, `recorder.rs`, `record.rs`, `finish.rs` and the lookup and record-check functions of `executor.rs` at main `932eb278e5`, against this check alone and then, for what it missed, against the crate's whole test binary. Of 226 mutants this check caught 109, 9 hung a lookup, 56 did not compile and 52 were missed; the whole binary caught 21 of those 52. The two families added afterwards catch 6 more. What is still not caught by this check, as its known blind spots:

- **Reach arithmetic that only loses reuse, or needs a shape no family has.** `Recording::finish` computing a node's reach with `+` or `/` in place of `-`; `Frame::holds` with `depth - least`, or with `>` in place of `<=`. In every family here these file less or change nothing. A reach understated at `finish` needs a node that depended two or more steps below its opener, and `depth + least` needs one above its opener; no family has either.
- **No-store rules no family reaches.** `Recording::note_unpinned` doing nothing, `is_declared_by_independent_run` answering false, the guard in `recorder::reads` removed (all three need a reader that reads a passed binding through a child an independent run declared), and `Recording::answered` not refusing a failure that is a fact about paths unless a read is unpinned too.
- **`Frame::holds` without `declaration == self.declaration`.** By reading, the opener's own declaration is also a member of every record whose trials read one of its bindings (`step_check`, the `path == key.path` arm), so the two checks cover each other in every family here.
- **`Frame::holds` without the children-setting comparison.** Which member covers it was not established.
- **The record's hash and member order.** `Member::encode` or `Frame::encode` doing nothing; `Recording::next` constant; `named` with `>=`. Whether any of these can change an answer was not established.
- **What the check does not observe.** Fields of an index entry (`reads`, `children_declared`, `opened_view`, `under_declared_child`, `touched`), `Lookup::children`, `Lookup::check_view`, `Chain::has_read_through_view`, `Store::clear`. The check compares answers; the whole binary catches some of these and not others.
- **Faults the oracle shares.** A fault that changes what a core on an empty store answers too, such as the children-limit failure not being applied.
- **Code the walk never reaches** (both shown at main `5441597e93`; see "Not covered"). `confirm::Walk::dirty_readers` dirtying nothing passes this check and fails six tests of `tests/eval_core/inheritance.rs`. `Executor::open_view` not calling `recorder::opened_inside`, so that a view opened inside a view leaves the enclosing openers' records fileable, passes this check and fails one test of `tests/eval_core/nested_views.rs`.

To repeat the measurement: `cargo mutants --in-place -p reify-eval-core -d . -F '<file or function regex>' --test-package reify-eval-core --cargo-test-arg=--test --cargo-test-arg=eval_core -- store_validity`, in a worktree with a warm `target/`. Check the `--list` count first: the name filters do not exclude the tool's "delete field" mutants. A run that is killed can leave one source file mutated; `git checkout -- crates` restores it.

## Reading a failure

A failure prints, in the code's words: the family, the asks of the session in order with each snapshot's values, then the snapshot and path at which a core built on that session's store answers one thing and a core on an empty store another. It is one of the shortest such sessions, because sessions are walked shortest first. To replay it by hand, build the family's inputs for the named snapshots and make the same asks; `tests/eval_core/rested_on.rs` has tests of that shape to copy.

Real fault or fault in the check:

- **Suspect the core** when the path's answer on an empty store is what you expect from the design, and the answer on the session's store is an answer that some earlier ask of the session got. That is a stale result.
- **Suspect the check** when both answers look wrong, when the empty-store answer changed after an edit to a toy kind in `tests/eval_core/toy.rs`, or when the failure is "the walk left these counts at zero". A zero count means a family no longer reaches a stored result (the core stores less, or a family's design no longer does what its comment says); it is not a wrong answer. Find out which before changing `is_as_expected` in `gate.rs`.
- The oracle is the same crate on an empty store. A fault that also changes what an empty-store core answers (a wrong toy kind, a wrong structure rule) can hide or show here for the wrong reason; `sequences/` (the random-sequence test against a reference interpreter) is the check for those.

**A finding stays a finding.** If the code on main breaks the property, do not weaken a family and do not fix the core in the same breath. Report the printed counterexample, search the task store for it (`search_tasks`, and `get_task` on ids you were given), and bring it to Leo. Only Leo changes `docs/evaluation-core-contract.md`.

## When a change is intended

- **The store may now find more or less** (a no-store case closed, a new one added): the answers must still agree. Expect counts to move. A count that drops to zero needs a family that reaches the new rule, not a relaxed assertion.
- **A new thing a record pins, or a new kind of read**: add a variation to a family, or a new small family, in which that one thing changes between two snapshots, and show that removing the new comparison from the source makes the check fail. Add the row to "Shown to fail".
- **Cost**: the walk grows with the cube of a family's number of snapshots at N = 2. Prefer a new family of four to eight snapshots over another varied input in an old one. Keep the gate run near its present time.
- **A family with a toy shape** needs the toy kernel on the core (`toy::ungated`), which `gate.rs::toy_core` leaves out. `Session::store` already keeps shapes out of the store handed over, because a shape holds a thing inside the first core's resource.

## Not covered

- Schedules: which ready body runs first, drops at chosen points, requests left live, budgets. One host sequence is one schedule today.
- Results that are not deterministic. Every result is deterministic until task #10571 lands; the second sentence of the property (the one live result per key) cannot fail before then, and the check will need a seeded oracle after.
- Trimming (not built).
- What a new snapshot inherits from the one it was edited from (#10564, contract 4.4). A snapshot inherits only from one with a live request on it (`kept::inherits`), and a session here ends each ask's request before it makes the next snapshot, so nothing is ever inherited. A view-opener's entry is never inherited (`Entry::is_inheritable`), so after an edit a stored solve is always looked up again; what inheritance serves is plain entries, confirmed outward from what changed (`confirm.rs`). Its checks are `tests/eval_core/inheritance.rs` and the sequences G0, which runs in the debug mode.
- A view inside a view (#10563): a view-opener evaluated under a trial either answers as its node does in the state the outer view was opened in (`Executor::defer`) or opens its view inside, which leaves every enclosing opener's record unfileable (`recorder::opened_inside`). No family evaluates a view-opener under a trial. Its checks are `tests/eval_core/nested_views.rs` and the sequences G0.
- Guards and collections under a trial, more than one unknown.
- Sessions longer than the bound, snapshots outside the families, and two edits apart except where a family's product of values gives them.
- The instance layer (`crates/reify-eval-instances`) and everything above it.
- Kind versions: a store made under another version of a kind (task #10882 holds the known gap).
