//! A cell's unit evaluated in rounds (PRD 5.5), as a pure state machine:
//! `next` runs a round over the answers so far and gives the reads still
//! missing as one need, or the end; `answer` takes the need's answers in
//! need order. The cell kind answers each need with one batched read.
//!
//! A round asks for every cell its walk reaches, every operand and every
//! element of a quantifier included, but no arm of an `if` or a `match`
//! its condition does not take (rule A). A failed answer blocks the cell at
//! the first failed read in need order. Each round has a fresh sink of
//! runtime diagnostics, and only the last round's are kept. Nothing else is
//! attached to the evaluation: no functions, no determinacy map, no
//! undef-cause sink, no selector hook and no compute dispatch.

use std::cell::RefCell;
use std::collections::HashMap;

use reify_core::{PathStep, ValueCellId};
use reify_eval_core::Ref;
use reify_eval_source::{Reference, ReferenceRead, ReferenceRoot, Unit};
use reify_expr::{EvalContext, Evaluated, eval_expr_or_pending};
use reify_ir::{CompiledExpr, Value, ValueMap};

use super::reader::Reader;
use super::state_tests::{DeterminedReads, rewritten};
use crate::cell_result::CellResult;
use crate::core_seam::Answered;
use crate::declarations::{INSTANCE, WRITER};
use crate::step_map;

pub(crate) struct Rounds<'u> {
    unit: &'u Unit,
    tree: CompiledExpr,
    determined: DeterminedReads,
    answers: HashMap<ValueCellId, Value>,
    need: Vec<Needed>,
    blocked_by: Option<Ref>,
}

/// One read of a need: the core ref, and the references it answers.
struct Needed {
    at: Ref,
    references: Vec<ValueCellId>,
}

/// What a cell's rounds ask next, or how they end.
#[derive(Debug)]
pub(crate) enum Next {
    /// The reads still missing, in first-asked order, each once.
    Need(Vec<Ref>),
    Finished(CellResult),
    Blocked(Ref),
}

impl<'u> Rounds<'u> {
    pub(crate) fn new(unit: &'u Unit) -> Self {
        let (tree, determined) = rewritten(&unit.tree);
        Self {
            unit,
            tree,
            determined,
            answers: HashMap::new(),
            need: Vec::new(),
            blocked_by: None,
        }
    }

    pub(crate) fn next(&mut self) -> Next {
        assert!(
            self.need.is_empty(),
            "a need is answered before the next round"
        );
        if let Some(at) = &self.blocked_by {
            return Next::Blocked(at.clone());
        }
        let sink = RefCell::new(Vec::new());
        let values = ValueMap::new();
        let context = EvalContext::new(&values, &[]).with_runtime_diagnostics(&sink);
        let reader = Reader::new(&self.unit.references, &self.determined, &self.answers);
        match eval_expr_or_pending(&self.tree, &context, &reader) {
            Evaluated::Value(value) => Next::Finished(CellResult::new(value, &sink.into_inner())),
            Evaluated::Pending => {
                let missing = reader.missing();
                assert!(
                    !missing.is_empty(),
                    "a round of the unit {:?} is pending with no read missing",
                    self.unit.content
                );
                self.need = self.needed(missing);
                Next::Need(self.need.iter().map(|needed| needed.at.clone()).collect())
            }
        }
    }

    /// Takes the answers to the last need, in need order.
    pub(crate) fn answer(&mut self, answers: Vec<Answered>) {
        assert_eq!(
            answers.len(),
            self.need.len(),
            "a need is answered read for read"
        );
        for (needed, answered) in std::mem::take(&mut self.need).into_iter().zip(answers) {
            let value = match answered {
                Answered::Value(value) => value,
                Answered::Absent => Value::Undef,
                Answered::Failed => {
                    self.blocked_by.get_or_insert(needed.at);
                    continue;
                }
            };
            for reference in needed.references {
                self.answers.insert(reference, value.clone());
            }
        }
    }

    /// The core reads of `missing`, each core ref once.
    fn needed(&self, missing: Vec<ValueCellId>) -> Vec<Needed> {
        let mut need: Vec<Needed> = Vec::new();
        for id in missing {
            let reference = self
                .unit
                .references
                .get(&id)
                .expect("a missing read is a reference of the unit");
            let Some(at) = core_ref(reference) else {
                continue;
            };
            match need.iter_mut().find(|needed| needed.at == at) {
                Some(needed) => needed.references.push(id),
                None => need.push(Needed {
                    at,
                    references: vec![id],
                }),
            }
        }
        need
    }
}

/// The core ref a reference reads: its root's binding, then one member
/// step per path step.
fn core_ref(reference: &Reference) -> Option<Ref> {
    let binding = match reference.root {
        ReferenceRoot::Instance => INSTANCE,
        ReferenceRoot::Writer => WRITER,
        ReferenceRoot::Binder(_) => return None,
    };
    if !matches!(reference.read, ReferenceRead::Value) {
        return None;
    }
    reference
        .steps
        .iter()
        .try_fold(Ref::binding(binding), |at, step| match step {
            PathStep::Member(name) => Some(at.step(step_map::member(name))),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;
    use reify_eval_core::Ref;
    use reify_eval_source::Unit;
    use reify_ir::Value;

    use super::{Next, Rounds};
    use crate::adapter::unbuilt::Unbuilt;
    use crate::core_seam::Answered;
    use crate::declarations::{INSTANCE, WRITER};
    use crate::test_support::{argument_unit, compiled, member_step, member_unit};

    /// The core ref of a read rooted at `binding`, through members `steps`.
    fn through(binding: &str, steps: &[&str]) -> Ref {
        steps
            .iter()
            .fold(Ref::binding(binding), |at, step| at.step(member_step(step)))
    }

    fn own(steps: &[&str]) -> Ref {
        through(INSTANCE, steps)
    }

    fn writer(steps: &[&str]) -> Ref {
        through(WRITER, steps)
    }

    /// Steps `unit` to its end, answering each need with `answer`, and
    /// gives the end and every need in order.
    fn driven(unit: &Unit, mut answer: impl FnMut(&Ref) -> Answered) -> (Next, Vec<Vec<Ref>>) {
        let mut rounds = Rounds::new(unit);
        let mut needs = Vec::new();
        loop {
            match rounds.next() {
                Next::Need(need) => {
                    assert!(!need.is_empty(), "a need asks for something");
                    let answers = need.iter().map(&mut answer).collect();
                    needs.push(need);
                    rounds.answer(answers);
                }
                end => return (end, needs),
            }
            assert!(needs.len() < 10, "the rounds end: {needs:?}");
        }
    }

    fn finished(end: Next) -> Value {
        match end {
            Next::Finished(result) => result.value,
            other => panic!("the rounds finish with a value, not {other:?}"),
        }
    }

    fn length(millimetres: f64) -> Value {
        Value::Scalar {
            si_value: millimetres / 1000.0,
            dimension: DimensionVector::LENGTH,
        }
    }

    const P: &str = "structure def P { param use : Bool = true  param other : Bool = false  \
                     pub let v = use or other }\n";

    #[test]
    fn both_operands_of_or_are_needed_in_one_batch() {
        let definitions = compiled(P);
        let (end, needs) = driven(member_unit(&definitions, "P", "v"), |_| {
            Answered::Value(Value::Bool(true))
        });
        assert_eq!(needs, [vec![own(&["use"]), own(&["other"])]]);
        assert_eq!(finished(end), Value::Bool(true));
    }

    const RING: &str = "structure def Node { param inp : Bool = false   pub let out : Bool = inp }\n\
                        structure def S {\n\
                        sub a : Node { inp = false and self.b.out }\n\
                        sub b : Node { inp = not self.a.out }\n\
                        let z = if determined(self.a.out) then 1 else 2\n\
                        }\n";

    #[test]
    fn a_decided_and_still_needs_its_right_operand_through_the_writer() {
        let definitions = compiled(RING);
        let (end, needs) = driven(argument_unit(&definitions, "S", "a", "inp"), |_| {
            Answered::Value(Value::Bool(true))
        });
        assert_eq!(needs, [vec![writer(&["b", "out"])]]);
        assert_eq!(finished(end), Value::Bool(false));
    }

    #[test]
    fn every_element_of_a_quantifier_is_read() {
        let definitions = compiled(
            "structure def Q { param other : Bool = false  \
             pub let v = forall i in [0, 1]: if i == 0 then false else other }\n",
        );
        let (end, needs) = driven(member_unit(&definitions, "Q", "v"), |_| {
            Answered::Value(Value::Bool(true))
        });
        assert_eq!(needs, [vec![own(&["other"])]]);
        assert_eq!(finished(end), Value::Bool(false));
    }

    #[test]
    fn an_untaken_arm_is_never_needed() {
        let definitions = compiled(
            "structure def X { param x : Length = 1mm }\n\
             structure def T { param flag : Bool = true  sub s : X  \
             let r = if flag then self.s.x else 0mm }\n",
        );
        let (end, needs) = driven(member_unit(&definitions, "T", "r"), |_| {
            Answered::Value(Value::Bool(false))
        });
        assert_eq!(needs, [vec![own(&["flag"])]]);
        assert_eq!(finished(end), length(0.0));
    }

    /// `S.z`, answered `a.out` as `answer` gives.
    fn determined_of(answer: Answered) -> (Next, Vec<Vec<Ref>>) {
        let definitions = compiled(RING);
        let unit = member_unit(&definitions, "S", "z").clone();
        driven(&unit, |_| answer.clone())
    }

    #[test]
    fn determined_needs_its_cell_and_reads_whether_it_is_defined() {
        let (end, needs) = determined_of(Answered::Value(Value::Undef));
        assert_eq!(needs, [vec![own(&["a", "out"])]]);
        assert_eq!(finished(end), Value::Int(2));

        let (end, _) = determined_of(Answered::Value(Value::Bool(false)));
        assert_eq!(finished(end), Value::Int(1));

        let (end, _) = determined_of(Answered::Absent);
        assert_eq!(finished(end), Value::Int(2));
    }

    #[test]
    fn determined_of_a_failure_is_blocked() {
        let (end, _) = determined_of(Answered::Failed);
        match end {
            Next::Blocked(at) => assert_eq!(at, own(&["a", "out"])),
            other => panic!("determined of a failure is blocked, not {other:?}"),
        }
    }

    #[test]
    fn two_failures_block_at_the_first_in_need_order() {
        let definitions = compiled(
            "structure def A { param a : Length = 1mm  param b : Length = 2mm  let z = b + a }\n",
        );
        let (end, needs) = driven(member_unit(&definitions, "A", "z"), |_| Answered::Failed);
        assert_eq!(needs, [vec![own(&["b"]), own(&["a"])]]);
        match end {
            Next::Blocked(at) => assert_eq!(at, own(&["b"])),
            other => panic!("two failures block, not {other:?}"),
        }
    }

    #[test]
    fn a_read_is_its_root_binding_then_one_member_step_per_path_step() {
        let definitions = compiled(RING);
        let (_, own_needs) = driven(member_unit(&definitions, "S", "z"), |_| Answered::Absent);
        assert_eq!(
            own_needs[0],
            [Ref::binding(INSTANCE)
                .step(member_step("a"))
                .step(member_step("out"))]
        );
        let (_, writer_needs) = driven(argument_unit(&definitions, "S", "b", "inp"), |_| {
            Answered::Absent
        });
        assert_eq!(
            writer_needs[0],
            [Ref::binding(WRITER)
                .step(member_step("a"))
                .step(member_step("out"))]
        );
    }

    #[test]
    fn a_unit_with_no_reads_finishes_at_once() {
        let definitions = compiled("structure def A { let k = 2mm * 3 }\n");
        let mut rounds = Rounds::new(member_unit(&definitions, "A", "k"));
        match rounds.next() {
            Next::Finished(result) => {
                assert_eq!(result.value, length(6.0));
                assert!(result.diagnostics.is_empty());
            }
            other => panic!("a unit with no reads finishes at once, not {other:?}"),
        }
    }

    const READS: &str = "structure def Fan { param d : Length = 40mm }\n\
                         structure def Vent { param area : Length = 10mm }\n\
                         structure def R { param flag : Bool = false  sub s : Fan  \
                         sub vents : List<Vent>  \
                         let p = present(self.s)  \
                         let n = self.children.count  \
                         let a0 = vents[0].area  \
                         let untaken = if flag then present(self.s) else false }\n";

    /// How `R.<member>` ends, every read answered `true`.
    fn read_end(member: &str) -> Next {
        let definitions = compiled(READS);
        let unit = member_unit(&definitions, "R", member).clone();
        driven(&unit, |_| Answered::Value(Value::Bool(true))).0
    }

    fn unsupplied(end: Next) -> Unbuilt {
        match end {
            Next::Unsupplied(unbuilt) => unbuilt,
            other => panic!("the rounds end unsupplied, not {other:?}"),
        }
    }

    #[test]
    fn presence_is_not_built() {
        assert_eq!(unsupplied(read_end("p")), Unbuilt::Presence);
    }

    #[test]
    fn a_structural_query_is_not_built() {
        assert_eq!(unsupplied(read_end("n")), Unbuilt::StructuralQuery);
    }

    #[test]
    fn an_element_step_is_not_built() {
        assert_eq!(unsupplied(read_end("a0")), Unbuilt::ElementStep);
    }

    #[test]
    fn an_unbuilt_read_in_an_untaken_arm_is_never_asked() {
        let definitions = compiled(READS);
        let (end, needs) = driven(member_unit(&definitions, "R", "untaken"), |_| {
            Answered::Value(Value::Bool(false))
        });
        assert_eq!(needs, [vec![own(&["flag"])]]);
        assert_eq!(finished(end), Value::Bool(false));
    }

    #[test]
    fn an_instance_read_as_a_value_is_not_built() {
        let definitions = compiled(P);
        let (end, _) = driven(member_unit(&definitions, "P", "v"), |_| Answered::NotACell);
        assert_eq!(unsupplied(end), Unbuilt::InstanceAsValue);
    }

    #[test]
    fn a_form_not_built_ends_the_rounds_before_any_read() {
        let definitions = compiled(
            "structure def Plate { param t : Length = 1mm }\n\
             structure def A { param t : Length = 1mm  let c = if t > 0mm then Plate() else Plate() }\n",
        );
        let (end, needs) = driven(member_unit(&definitions, "A", "c"), |_| Answered::Absent);
        assert!(needs.is_empty(), "nothing is read: {needs:?}");
        assert_eq!(unsupplied(end), Unbuilt::MakingAnInstance);
    }

    #[test]
    fn only_the_last_rounds_diagnostics_are_kept() {
        let definitions = compiled(
            "structure def A { param x = 1.0  let pair = [dir(0, 0, 0), dir(x, 0, 0)] }\n",
        );
        let (end, needs) = driven(member_unit(&definitions, "A", "pair"), |_| {
            Answered::Value(Value::Real(1.0))
        });
        assert_eq!(needs, [vec![own(&["x"])]]);
        let Next::Finished(result) = end else {
            panic!("the pair finishes, not {end:?}");
        };
        assert_eq!(
            result.diagnostics.len(),
            1,
            "the zero direction's diagnostic, once: {:?}",
            result.diagnostics
        );
    }
}
