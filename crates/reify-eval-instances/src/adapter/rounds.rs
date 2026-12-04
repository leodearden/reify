//! A unit evaluated in rounds (PRD 5.5), as a pure state machine: `next`
//! runs a round over the answers so far and gives the reads still missing
//! as one need, or the end; `answer` takes the need's answers in need
//! order. `drive` answers each need with one batched read.
//!
//! A round asks for every cell its walk reaches, every operand and every
//! element of a quantifier included, but no arm of an `if` or a `match`
//! its condition does not take (rule A). A failed answer blocks the unit at
//! the first failed read in need order. Each round has a fresh sink of
//! runtime diagnostics and a fresh sink of the evaluator's undef causes,
//! and only the last round's are kept. Nothing else is attached to the
//! evaluation: no functions, no determinacy map, no selector hook and no
//! compute dispatch.
//!
//! The rounds end in a `UnitEnd`: the value, its diagnostics, the refs
//! read, in need order and each once, and, where the value is undefined,
//! why. The first match of this order decides why: the whole unit is the
//! literal `undef`; the last round's undef-cause sink holds an operation
//! that had no value with every input defined; some read was undefined,
//! each of its class (a read of nothing there, or of a bare undefined
//! value, is other); otherwise an operation had no value.
//!
//! Each reference of a need reads its own value of the one answer at its
//! core ref, by what it reads there. A value read of a node whose presence
//! is undetermined is undefined of the guard's class (D13 item 11: the one
//! failure a reader turns into a value), its cause the ref read, whose
//! failure names the guard; only a value read of a node that is no cell
//! ends the rounds. A `present` read is answered by
//! [`presence`](super::state_tests::presence).

use std::cell::RefCell;
use std::collections::HashMap;

use reify_core::{Diagnostic, ValueCellId};
use reify_eval_core::Ref;
use reify_eval_source::{ReferenceRead, Unit};
use reify_expr::{EvalContext, Evaluated, eval_expr_or_pending};
use reify_ir::{CompiledExpr, CompiledExprKind, Value, ValueMap};

use super::reader::Reader;
use super::state_tests::{DeterminedReads, presence, rewritten};
use super::unbuilt::census;
use crate::cause::{Class, Undefined};
use crate::core_seam::Answered;
use crate::failure::Unbuilt;

pub(crate) struct Rounds<'u> {
    unit: &'u Unit,
    tree: CompiledExpr,
    determined: DeterminedReads,
    answers: HashMap<ValueCellId, Value>,
    /// Each ref answered, in need order, once.
    read: Vec<Ref>,
    /// Each ref answered undefined, with its class.
    undefined_reads: Vec<(Ref, Class)>,
    need: Vec<Needed>,
    ended: Option<Next>,
}

/// One read of a need: the core ref, and the references it answers.
struct Needed {
    at: Ref,
    references: Vec<ValueCellId>,
}

/// What a unit's rounds ask next, or how they end.
#[derive(Debug, Clone)]
pub(crate) enum Next {
    /// The reads still missing, in first-asked order, each once.
    Need(Vec<Ref>),
    Finished(UnitEnd),
    Blocked(Ref),
    /// The unit asks something no kind evaluates yet.
    Unsupplied(Unbuilt),
}

/// What a unit's rounds finished with; each kind decides what its result
/// is.
#[derive(Debug, Clone)]
pub(crate) struct UnitEnd {
    pub(crate) value: Value,
    /// The last round's runtime diagnostics.
    pub(crate) diagnostics: Vec<Diagnostic>,
    /// Why the value is undefined; present exactly when it is.
    pub(crate) undefined: Option<Undefined>,
    /// Each ref the unit read, in need order, once.
    pub(crate) read: Vec<Ref>,
}

impl<'u> Rounds<'u> {
    pub(crate) fn new(unit: &'u Unit) -> Self {
        let (tree, determined) = rewritten(&unit.tree);
        Self {
            unit,
            tree,
            determined,
            answers: HashMap::new(),
            read: Vec::new(),
            undefined_reads: Vec::new(),
            need: Vec::new(),
            ended: census(&unit.tree).map(Next::Unsupplied),
        }
    }

    pub(crate) fn next(&mut self) -> Next {
        assert!(
            self.need.is_empty(),
            "a need is answered before the next round"
        );
        if let Some(ended) = &self.ended {
            return ended.clone();
        }
        let sink = RefCell::new(Vec::new());
        let causes = RefCell::new(Vec::new());
        let values = ValueMap::new();
        let context = EvalContext::new(&values, &[])
            .with_runtime_diagnostics(&sink)
            .with_undef_cause_sink(&causes);
        let reader = Reader::new(&self.unit.references, &self.determined, &self.answers);
        let evaluated = eval_expr_or_pending(&self.tree, &context, &reader);
        let asked = reader.asked();
        if let Some(unbuilt) = asked.unbuilt {
            return Next::Unsupplied(unbuilt);
        }
        match evaluated {
            Evaluated::Value(value) => {
                let undefined = value
                    .is_undef()
                    .then(|| self.undefined(!causes.into_inner().is_empty()));
                Next::Finished(UnitEnd {
                    value,
                    diagnostics: sink.into_inner(),
                    undefined,
                    read: self.read.clone(),
                })
            }
            Evaluated::Pending => {
                assert!(
                    !asked.missing.is_empty(),
                    "a round of the unit {:?} is pending with no read missing",
                    self.unit.content
                );
                self.need = needed(asked.missing);
                Next::Need(self.need.iter().map(|needed| needed.at.clone()).collect())
            }
        }
    }

    /// Why the finished value is undefined, by the module's order;
    /// `operation_failed` where the last round's undef-cause sink holds an
    /// operation that had no value.
    fn undefined(&self, operation_failed: bool) -> Undefined {
        if matches!(self.unit.tree.kind, CompiledExprKind::Literal(Value::Undef)) {
            return Undefined::literal();
        }
        if operation_failed {
            return Undefined::operation();
        }
        Undefined::read(self.undefined_reads.clone()).unwrap_or_else(Undefined::operation)
    }

    /// Takes the answers to the last need, in need order. The first answer
    /// that is no value ends the rounds.
    pub(crate) fn answer(&mut self, answers: Vec<Answered>) {
        assert_eq!(
            answers.len(),
            self.need.len(),
            "a need is answered read for read"
        );
        for (needed, answered) in std::mem::take(&mut self.need).into_iter().zip(answers) {
            if !self.read.contains(&needed.at) {
                self.read.push(needed.at.clone());
            }
            for reference in needed.references {
                let presence_read = self
                    .unit
                    .references
                    .get(&reference)
                    .is_some_and(|read| read.read == ReferenceRead::Presence);
                let reading = if presence_read {
                    presence(&answered).ok_or(NoValue::Blocked)
                } else {
                    value_read(&answered)
                };
                let (value, undefined) = match reading {
                    Ok(reading) => reading,
                    Err(NoValue::Blocked) => {
                        self.ended.get_or_insert(Next::Blocked(needed.at.clone()));
                        continue;
                    }
                    Err(NoValue::Unsupplied(unbuilt)) => {
                        self.ended.get_or_insert(Next::Unsupplied(unbuilt));
                        continue;
                    }
                };
                if let Some(class) = undefined
                    && !self.undefined_reads.iter().any(|(at, _)| *at == needed.at)
                {
                    self.undefined_reads.push((needed.at.clone(), class));
                }
                self.answers.insert(reference, value);
            }
        }
    }
}

/// Why a read gives the rounds no value, which ends them.
enum NoValue {
    /// What it read failed.
    Blocked,
    /// It asks what no kind builds yet.
    Unsupplied(Unbuilt),
}

/// What a value read reads of `answered`: the value, with the class of why
/// it is undefined where it is.
fn value_read(answered: &Answered) -> Result<(Value, Option<Class>), NoValue> {
    match answered {
        Answered::Value(Value::Undef) | Answered::Absent => Ok((Value::Undef, Some(Class::Other))),
        Answered::Value(value) => Ok((value.clone(), None)),
        Answered::Undefined(undefined) => Ok((Value::Undef, Some(undefined.class()))),
        Answered::PresenceUndetermined(class) => Ok((Value::Undef, Some(*class))),
        Answered::Failed => Err(NoValue::Blocked),
        Answered::NotACell => Err(NoValue::Unsupplied(Unbuilt::InstanceAsValue)),
    }
}

/// The reads of `missing`, each core ref once.
fn needed(missing: Vec<(ValueCellId, Ref)>) -> Vec<Needed> {
    let mut need: Vec<Needed> = Vec::new();
    for (reference, at) in missing {
        match need.iter_mut().find(|needed| needed.at == at) {
            Some(needed) => needed.references.push(reference),
            None => need.push(Needed {
                at,
                references: vec![reference],
            }),
        }
    }
    need
}

#[cfg(test)]
mod tests {
    use reify_core::{DimensionVector, PathElement, PathName};
    use reify_eval_core::Ref;
    use reify_eval_source::{InstanceQuery, Unit};
    use reify_ir::Value;

    use super::{Next, Rounds};
    use crate::core_seam::Answered;
    use crate::declarations::{ELEMENT, INSTANCE, WRITER};
    use crate::failure::Unbuilt;
    use crate::step_map;
    use crate::test_support::{argument_unit, compiled, forall_unit, member_step, member_unit};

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
    fn presence_of_an_instance_is_read_as_its_own_value() {
        let definitions = compiled(READS);
        let (end, needs) = driven(member_unit(&definitions, "R", "p"), |_| Answered::NotACell);
        assert_eq!(needs, [vec![own(&["s"])]]);
        assert_eq!(finished(end), Value::Bool(true));
    }

    #[test]
    fn a_structural_query_reads_its_list_as_a_cell() {
        let definitions = compiled(READS);
        let children = Value::List(vec![Value::Bool(true); 3]);
        let (end, needs) = driven(member_unit(&definitions, "R", "n"), |_| {
            Answered::Value(children.clone())
        });
        assert_eq!(
            needs,
            [vec![Ref::binding(INSTANCE).step(
                step_map::structural_query(InstanceQuery::Children)
            )]]
        );
        assert_eq!(finished(end), Value::Int(3));
    }

    const ELEMENTS: &str = "structure def Vent { param w : Length = 2mm }\n\
                            structure def E { sub vents : List<Vent>  \
                            constraint vents.count == 3  \
                            let a2 = vents[2].w  \
                            let c = vents.count  \
                            forall v in vents : constraint v.w > 5mm }\n";

    /// The refs the first round of `unit` needs.
    fn first_needs(unit: &Unit) -> Vec<Ref> {
        let (_, needs) = driven(unit, |_| Answered::Absent);
        needs.into_iter().next().unwrap_or_default()
    }

    #[test]
    fn an_element_a_count_and_a_forall_blocks_element_are_refs() {
        let definitions = compiled(ELEMENTS);
        let vents = PathName::new("vents").expect("an identifier");
        assert_eq!(
            first_needs(member_unit(&definitions, "E", "a2")),
            [Ref::binding(INSTANCE)
                .step(member_step("vents"))
                .step(step_map::element(&PathElement::Index(2)))
                .step(member_step("w"))]
        );
        assert_eq!(
            first_needs(member_unit(&definitions, "E", "c")),
            [Ref::binding(INSTANCE).step(step_map::count(&vents))]
        );
        assert_eq!(
            first_needs(forall_unit(&definitions, "E")),
            [Ref::binding(ELEMENT).step(member_step("w"))]
        );
    }

    #[test]
    fn a_read_into_a_structure_valued_parameter_opens_a_value() {
        let definitions = compiled(
            "structure def Plate { param t : Length = 1mm }\n\
             structure def A { param p : Plate  let q = p.t }\n",
        );
        let (end, needs) = driven(member_unit(&definitions, "A", "q"), |_| Answered::Absent);
        assert!(needs.is_empty(), "nothing is asked of the core: {needs:?}");
        assert_eq!(unsupplied(end), Unbuilt::OpeningAValue);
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
