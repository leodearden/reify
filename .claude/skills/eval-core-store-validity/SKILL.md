---
name: eval-core-store-validity
description: "Check a change to the store, lookup or rested-on record code of the new evaluation core (crates/reify-eval-core) against store validity: a stored result is found only where a fresh computation would give it. Use when a change touches src/store.rs, key.rs, lookup.rs, rested_on.rs, recorder.rs, record.rs, dependence.rs, finish.rs, kept.rs, confirm.rs, the lookup, record-check, finish, withdraw, view-opening, inheriting or confirmation paths of executor.rs, or tests/eval_core/store_validity/; when that test fails; or when asked whether the core can serve a stale answer after an edit. NOT for: a view inside a view (tests/eval_core/nested_views.rs), the old engine (crates/reify-eval), the instance layer, schedules, or results that are not deterministic."
---

# Store validity of the evaluation core

**The property.** A stored result is found only where a fresh computation would give it. What a new snapshot inherits from the one it was edited from (contract 4.4) is a stored result too.

**The harm when it breaks.** After an edit, the engine serves a stale answer and reports nothing.

The check is a bounded exhaustive test of the real crate, with its toy kinds, through its public interface. It is not a model and not a proof: a pass covers the families and bounds below and nothing else. No verifier that runs on Rust is installed on this host, and the question is about the built crate's behaviour, so a hand model of the store would only show that the model is right.

## Run it

```
cargo test -p reify-eval-core --test eval_core store_validity -- --nocapture
```

About 45 s and 142 CPU-seconds after the build at a load average of 130, in the dev profile; the inheriting walk is half of that. Within the whole `eval_core` binary it runs beside G0 and the reduce shards, which set the binary's wall time. `cargo` is the trampoline on PATH (see `CLAUDE.md`, "Canonical build path"). `--nocapture` prints one line per family and setting with what the walk reached.

The wider walk is `store_validity_wider`: sessions of up to three asks, the store walk at every setting. Its tests are `#[ignore]`d, so the gate skips them. The offline deep-test lane runs them in release, after merges and at idle priority: they are the ninth atom of its heavy filterset (`scripts/heavy-test-filter-lib.sh`, with the matching ceiling block in `.config/nextest.toml`). Run them by hand for a change to the covered code that you want checked harder:

```
cargo test --release -p reify-eval-core --test eval_core store_validity_wider -- --ignored --nocapture
```

In release at a load average of 145, under nextest, the nine tests took 11 to 114 s each, 541 s in all, against the heavy tier's per-test ceiling of 2160 s.

## What it does

Code: `crates/reify-eval-core/tests/eval_core/store_validity/`, and the wider walk's tests in `crates/reify-eval-core/tests/eval_core/store_validity_wider.rs`.

Each family (`families.rs`) is walked twice. A family is one small design with a few inputs that each take two or three values; a snapshot is one choice of value for each. An ask is one path, alone in a request, on one snapshot of the family, run to rest. A session makes each new snapshot by `Snapshot::edit` from the one it asked on before (`session.rs`).

The store walk (`walk.rs`), at each setting of `Builder::rested_on_alternatives`:

1. It enumerates every session of one to N asks, shortest first, each request ended once its ask is at rest (`Ending::AtRest`).
2. After each session, for every snapshot of the family (asked on or not) it builds a second core on `Core::selected_store` of the session's core and asks it for every path of the family in turn, each alone in a request (`probe.rs`). The paths include ones no session asks for.
3. Each answer must equal the answer of a core on an empty store asked for that one path alone (`fresh.rs`).
4. It counts what was found in the store (`reached.rs`) and fails if a count that should be above zero is zero, so a walk that found nothing does not pass.

The inheriting walk (`inheriting.rs`), with every record kept:

1. It enumerates the same sessions, each request left live until the next ask is at rest, the host holding only the snapshot it last asked on (`Ending::AtTheNextAsk`). A snapshot edited from that one then inherits what it kept (`kept::inherits`), and confirms it outward from what the edit changed.
2. After each session, for every snapshot of the family, one core makes the session again and then asks for every path of that snapshot in turn, the first on a snapshot edited from the one asked on last.
3. Every answer told, in the session and after it, must equal the answer of a core on an empty store.
4. It counts the answers told from what was inherited: on an edited snapshot, with no body run and no store probed, where a core on an empty store asked for the same paths in turn runs a body. It fails if that count is zero.

How far each walks is an `Extent` in `gate.rs`. The gate (`Extent::GATE`) walks N = 2: the store walk at the settings unset and 1, the inheriting walk unset. The wider walk (`Extent::WIDER`) walks N = 3: the store walk at the settings unset, 0, 1 and 2, the inheriting walk unset. What a family holds that a stored result can be of (`Holds`, in `family.rs`) sets which counts each walk must reach.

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

Last confirmed against the code at main `c6dfa7c4f9` (2026-12-03). The check describes these, in `crates/reify-eval-core/src/`:

| File | What |
|---|---|
| `store.rs` | `Store`, `StoredResult`, what `selected` keeps |
| `key.rs` | `Key::then`, `Key::through_view` |
| `lookup.rs` | `Lookup`, `Check`, `CheckStep`; the entry `Lookup::found` makes |
| `rested_on.rs` | `Frame::holds`, `Member::read_from`, `RestedOn`, `Recording::answered`, `Recording::dropped`, `Recording::rested_on`, `Recording::declared_by_independent_run`, `Recording::finish` |
| `recorder.rs`, `record.rs` | what a run's reads become |
| `dependence.rs` | `Dependence::is_own`, for a view opened in a snapshot only |
| `finish.rs` | `filed` |
| `kept.rs` | `inherits`, `take_over` |
| `confirm.rs` | `Walk` (which inherited entries are dirty, re-checked or deferred), `Confirmer::check` |
| `confirming.rs` | `Confirming`: `start`, `step`, `walk_on`, `settled`, `dropped` |
| `index.rs`, `requests.rs`, `snapshot.rs` | what is kept and inherited: `Indexes::inherit`, `Entry::is_inheritable`, a request's demand, `Snapshot::edit`'s record of what it changed |
| `executor.rs` | `step_lookup`, `follow`, `step_check`, `open_check`, `next_record`, `found`, `miss`, `finish`, `withdraw`, `open_view` (what a substitution's refs walked through), `work_out_declared_by_run`, `selected_store`; `evaluate` and `end` as they inherit and let go, `recheck`, `step_confirmer`, `answer_again`, `walk_on_snapshot`, which drive `Confirming` |
| `builder.rs`, `host.rs` | `Builder::rested_on_alternatives`, `Builder::on_store`, `Core::selected_store` |

To see whether the covered code moved since the sync commit:

```
git diff --stat c6dfa7c4f9 -- crates/reify-eval-core/src/{store,key,lookup,rested_on,recorder,record,dependence,finish,kept,confirm,confirming,index,requests,snapshot,executor,builder,host}.rs
```

If it prints anything, read the diff against this record before trusting a pass. Move the sync commit forward only after you have confirmed, at the new commit, that the families still reach the code that changed: the check passes, the counts are above zero, and for a change to a rule the mutant for that rule below still fails. Use `/maintain-formal-verification-skill` to do that as a pass of its own.

## Shown to fail

Each of these was applied to the source as a scratch change, the command above was run, and the change was dropped. A family is said to catch a variant by a wrong answer unless the row says it was by its counts. The rows down to the one for #10563's level were applied at main `5441597e93`, before the inheriting walk was added; the store walk's counts were the same after it, line for line, and every line those rows break is unchanged at the sync commit, where #10933 changed `executor.rs` only in the calls that drive the confirmation. The last four rows were applied at the sync commit, after #10933 moved the confirmation's state into `confirming.rs`.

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
| `confirm::Walk::dirty_readers` dirties nothing | inheriting walk, guard family, after one ask: root/b asked on y = 2, then on y = 5 edited from it, answers 3 where a fresh core answers 6; also the call's-child, roots and sibling-instances families |
| `Confirming::step` takes a read that differs as one that is the same | inheriting walk: the guard, call's-child, roots and sibling-instances families |
| `kept::take_over` does not count an entry left out of what is inherited as a place that changed | inheriting walk: the call's-child, roots and sibling-instances families |
| `kept::inherits` inherits across limit settings | inheriting walk, limits family, after one ask: root/inner/solve asked with the children setting set, then on a snapshot with it unset, answers `TooManyChildren` where a fresh core solves at 3; also the guard family |

**Not caught.** On 2026-12-02 cargo-mutants (27.1.0, `--in-place`) was run over `store.rs`, `key.rs`, `lookup.rs`, `rested_on.rs`, `recorder.rs`, `record.rs`, `finish.rs` and the lookup and record-check functions of `executor.rs` at main `932eb278e5`, against this check alone and then, for what it missed, against the crate's whole test binary. Of 226 mutants this check caught 109, 9 hung a lookup, 56 did not compile and 52 were missed; the whole binary caught 21 of those 52. The two families added afterwards catch 6 more. What is still not caught by this check, as its known blind spots:

- **Reach arithmetic that only loses reuse, or needs a shape no family has.** `Recording::finish` computing a node's reach with `+` or `/` in place of `-`; `Frame::holds` with `depth - least`, or with `>` in place of `<=`. In every family here these file less or change nothing. A reach understated at `finish` needs a node that depended two or more steps below its opener, and `depth + least` needs one above its opener; no family has either.
- **No-store rules no family reaches.** `Recording::note_unpinned` doing nothing, `is_declared_by_independent_run` answering false, the guard in `recorder::reads` removed (all three need a reader that reads a passed binding through a child an independent run declared), and `Recording::answered` not refusing a failure that is a fact about paths unless a read is unpinned too.
- **`Frame::holds` without `declaration == self.declaration`.** By reading, the opener's own declaration is also a member of every record whose trials read one of its bindings (`step_check`, the `path == key.path` arm), so the two checks cover each other in every family here.
- **`Frame::holds` without the children-setting comparison.** Which member covers it was not established.
- **The record's hash and member order.** `Member::encode` or `Frame::encode` doing nothing; `Recording::next` constant; `named` with `>=`. Whether any of these can change an answer was not established.
- **What the check does not observe.** Fields of an index entry (`reads`, `children_declared`, `opened_view`, `under_declared_child`, `touched`), `Lookup::children`, `Lookup::check_view`, `Chain::has_read_through_view`, `Store::clear`. The check compares answers; the whole binary catches some of these and not others.
- **Faults the oracle shares.** A fault that changes what a core on an empty store answers too, such as the children-limit failure not being applied.
- **Code no walk reaches** (shown at main `5441597e93`, unchanged since; see "Not covered"). `Executor::open_view` not calling `recorder::opened_inside`, so that a view opened inside a view leaves the enclosing openers' records fileable, passes this check and fails one test of `tests/eval_core/nested_views.rs`.

To repeat the measurement: `cargo mutants --in-place -p reify-eval-core -d . -F '<file or function regex>' --test-package reify-eval-core --cargo-test-arg=--test --cargo-test-arg=eval_core -- store_validity`, in a worktree with a warm `target/`. Check the `--list` count first: the name filters do not exclude the tool's "delete field" mutants. A run that is killed can leave one source file mutated; `git checkout -- crates` restores it.

## Reading a failure

A failure of the store walk prints, in the code's words: the family, the asks of the session in order with each snapshot's values, then the snapshot and path at which a core built on that session's store answers one thing and a core on an empty store another. It is one of the shortest such sessions, because sessions are walked shortest first. To replay it by hand, build the family's inputs for the named snapshots and make the same asks; `tests/eval_core/rested_on.rs` has tests of that shape to copy.

A failure of the inheriting walk starts "with each request left live until the next" and prints every ask one core was given, in order, the last being the one answered otherwise than on an empty store. To replay it, make the same asks on one core, editing each snapshot from the one before and ending each request only once the next ask is at rest; `tests/eval_core/inheritance.rs` has tests of that shape (`live_i64`).

Real fault or fault in the check:

- **Suspect the core** when the path's answer on an empty store is what you expect from the design, and the answer on the session's store is an answer that some earlier ask of the session got. That is a stale result.
- **Suspect the check** when both answers look wrong, when the empty-store answer changed after an edit to a toy kind in `tests/eval_core/toy.rs`, or when the failure is "the walk left these counts at zero". A zero count means a family no longer reaches a stored result (the core stores less, or a family's design no longer does what its comment says); it is not a wrong answer. Find out which before changing `is_as_expected` in `gate.rs`.
- The oracle is the same crate on an empty store. A fault that also changes what an empty-store core answers (a wrong toy kind, a wrong structure rule) can hide or show here for the wrong reason; `sequences/` (the random-sequence test against a reference interpreter) is the check for those.

**A finding stays a finding.** If the code on main breaks the property, do not weaken a family and do not fix the core in the same breath. Report the printed counterexample, search the task store for it (`search_tasks`, and `get_task` on ids you were given), and bring it to Leo. Only Leo changes `docs/evaluation-core-contract.md`.

## When a change is intended

- **The store may now find more or less** (a no-store case closed, a new one added): the answers must still agree. Expect counts to move. A count that drops to zero needs a family that reaches the new rule, not a relaxed assertion.
- **A new thing a record pins, or a new kind of read**: add a variation to a family, or a new small family, in which that one thing changes between two snapshots, and show that removing the new comparison from the source makes the check fail. Add the row to "Shown to fail".
- **What a snapshot inherits, or how it is confirmed**: the inheriting walk's count must stay above zero in every family. A new reason to re-check or leave out an entry needs a family in which that reason changes between two snapshots.
- **Cost**: each walk grows with the cube of a family's number of snapshots at N = 2, and the inheriting walk makes each session again for every snapshot, so it costs about as much as two settings of the store walk. Prefer a new family of four to eight snapshots over another varied input in an old one. Keep the gate run near its present time, and keep each wider test well under the heavy ceiling. One-ask sessions in the inheriting walk cost about a tenth as much, but leave seven of the nine families with nothing told purely from what was inherited.
- **A new family** gets a test in `gate.rs` and one in `store_validity_wider.rs`, each calling `walked` with its extent.
- **A family with a toy shape** needs the toy kernel on the core (`toy::ungated`), which `gate.rs::toy_core` leaves out. `Session::store` already keeps shapes out of the store handed over, because a shape holds a thing inside the first core's resource.

## Not covered

- Schedules: which ready body runs first, drops at chosen points, requests left live past the next ask, budgets. One host sequence is one schedule today.
- Results that are not deterministic. Every result is deterministic until task #10571 lands; the second sentence of the property (the one live result per key) cannot fail before then, and the check will need a seeded oracle after.
- Trimming (not built).
- Inheritance beyond what the inheriting walk makes: a host that keeps more than one request live, or holds earlier snapshots while it edits; a source whose request still wants a node, or whose own confirmation goes on (`kept::inherits` refuses both, and no session makes either); a confirmation abandoned because the last request on its snapshot ended before it finished; the debug mode. A view-opener's entry is never inherited (`Entry::is_inheritable`), so after an edit a stored solve is looked up again by the code the store walk covers. `tests/eval_core/inheritance.rs` and the sequences G0, which runs in the debug mode, check inheritance too.
- A view inside a view (#10563): a view-opener evaluated under a trial either answers as its node does in the state the outer view was opened in (`Executor::defer`) or opens its view inside, which leaves every enclosing opener's record unfileable (`recorder::opened_inside`). No family evaluates a view-opener under a trial. Its checks are `tests/eval_core/nested_views.rs` and the sequences G0.
- Guards and collections under a trial, more than one unknown.
- Sessions longer than the bound, snapshots outside the families, and two edits apart except where a family's product of values gives them.
- The instance layer (`crates/reify-eval-instances`) and everything above it.
- Kind versions: a store made under another version of a kind (task #10882 holds the known gap).
