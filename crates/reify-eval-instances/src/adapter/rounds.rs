#[cfg(test)]
mod tests {
    use reify_core::DimensionVector;
    use reify_eval_core::Ref;
    use reify_eval_source::Unit;
    use reify_ir::Value;

    use super::{Next, Rounds};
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
