//! The census of dependence flags.

mod tests {
    use std::collections::BTreeSet;
    use std::iter;

    use reify_eval_core::Step;

    use super::super::design::*;
    use super::super::generator::gate_cases;
    use super::super::reach::Shape;
    use super::super::reference::Reference;
    use super::shapes;

    /// The shapes this census counts.
    const FLAGS: [Shape; 9] = [
        Shape::ViewReadDidNotDepend,
        Shape::ViewReadChildDeclaredBeforeRunDepended,
        Shape::ViewReadChildDeclaredAfterRunDepended,
        Shape::ViewReadFailure,
        Shape::ViewReadAbsent,
        Shape::ViewReadArgumentOnTrial,
        Shape::ViewReadDeferredOpener,
        Shape::NestedViewReadDependedOnlyOnOuter,
        Shape::NestedViewReadDependedOnOwn,
    ];

    /// The shapes counted only for a probe that meets another probe.
    const NESTED: [Shape; 3] = [
        Shape::ViewReadDeferredOpener,
        Shape::NestedViewReadDependedOnlyOnOuter,
        Shape::NestedViewReadDependedOnOwn,
    ];

    fn steps(names: &[&str]) -> Vec<Step> {
        names.iter().map(|name| step(name)).collect()
    }

    /// A read of the place the named `names` lead to from the declarer.
    fn read(names: &[&str]) -> Bind {
        declarer(steps(names))
    }

    /// A read of the place `below` leads to from flat, from the root.
    fn in_flat(below: Vec<Step>) -> Bind {
        declarer(iter::once(step("flat")).chain(below))
    }

    /// Every read of the probe root's probe, the nested ones if `nested`:
    /// free, a cell over an input; the first and last children of call,
    /// whose middle child reads n through the binding x; div, n over zero;
    /// list/[1], past the count when n is below 2; none, which nothing
    /// declares; sub/m, which reads n only through its scope's argument;
    /// the probe of elems' first element; and the probe of d.
    fn every_read(nested: bool) -> Vec<Bind> {
        let mut reads = vec![
            read(&["free"]),
            in_flat(vec![step("call"), call_step(&[1], None)]),
            in_flat(vec![step("call"), call_step(&[3], None)]),
            in_flat(steps(&["div"])),
            in_flat(vec![step("list"), index(1)]),
            in_flat(steps(&["none"])),
            in_flat(steps(&["sub", "m"])),
        ];
        if nested {
            reads.push(declarer([step("elems"), index(0), step("q")]));
            reads.push(read(&["d", "dq"]));
        }
        reads
    }

    /// The probe root as the generator draws it, by hand: the root r, a
    /// scope holding the probe over flat/n trying 0 and 2, reading
    /// `reads`; free; flat; and, if `nested`, elems, a collection counting
    /// flat/n of scopes passing the count as arg, each holding q, a probe
    /// over its own k reading own (k and an input), outer (arg and an
    /// input) and both; and d, holding dq, a probe over its own dk reading
    /// dc, a cell over dk.
    fn probe_root(reads: Vec<Bind>, nested: bool) -> Inputs {
        let constraints = u64::try_from(reads.len()).expect("a few reads");
        let mut held = vec![
            (
                step("probe"),
                probe(input("problem"), [in_flat(steps(&["n"]))], reads),
            ),
            (step("free"), cell([input("free0")])),
            (step("flat"), scope("flat.m")),
        ];
        let mut call = call([input("term")], input("sites"));
        call.bindings.insert(String::from("x"), read(&["n"]));
        let mut sub = scope("sub.m");
        sub.bindings.insert(String::from("arg"), read(&["n"]));
        let flat = members([
            (step("n"), cell([input("n0")])),
            (step("call"), call),
            (step("div"), divided(cell([read(&["n"])]), input("zero"))),
            (step("list"), collection(read(&["n"]), input("less_one"))),
            (step("sub"), sub),
        ]);
        let callee = |more: Option<Bind>| cell(iter::once(constant(int(0))).chain(more));
        let sites = calls_value([
            site(&[1], false, 0, callee(None)),
            site(&[2], false, 0, callee(Some(passed("x", [])))),
            site(&[3], false, 0, callee(None)),
        ]);
        let ints = |values: &[i64], constraints: u64| {
            problem(values.iter().map(|n| vec![Part::Int(*n)]), constraints)
        };
        let mut design = inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("flat.m"), flat),
            (named("sites"), sites),
            (
                named("less_one"),
                declaration(cell([passed("count", []), constant(int(-1))])),
            ),
            (
                named("sub.m"),
                members([(step("m"), cell([passed("arg", []), input("m0")]))]),
            ),
            (named("problem"), ints(&[0, 2], constraints)),
        ]);
        for (name, value) in [("free0", 7), ("n0", 1), ("term", 1), ("zero", 0), ("m0", 3)] {
            design.insert(named(name), int(value));
        }
        if nested {
            held.push((
                step("elems"),
                collection(in_flat(steps(&["n"])), input("element")),
            ));
            held.push((step("d"), scope("d.m")));
            let mut element = scope("element.m");
            element
                .bindings
                .insert(String::from("arg"), passed("count", []));
            let k = || read(&["k"]);
            let element_members = members([
                (
                    step("q"),
                    probe(
                        input("q.problem"),
                        [k()],
                        ["own", "outer", "both"].map(|name| read(&[name])),
                    ),
                ),
                (step("k"), cell([input("k0")])),
                (step("own"), cell([k(), input("own0")])),
                (step("outer"), cell([passed("arg", []), input("outer0")])),
                (step("both"), cell([k(), passed("arg", [])])),
            ]);
            let d = members([
                (
                    step("dq"),
                    probe(input("dq.problem"), [read(&["dk"])], [read(&["dc"])]),
                ),
                (step("dk"), cell([input("dk0")])),
                (step("dc"), cell([read(&["dk"])])),
            ]);
            design.extend([
                (named("element"), declaration(element)),
                (named("element.m"), element_members),
                (named("d.m"), d),
                (named("q.problem"), ints(&[1], 3)),
                (named("dq.problem"), ints(&[2], 1)),
            ]);
            for (name, value) in [("k0", 0), ("own0", 1), ("outer0", 2), ("dk0", 0)] {
                design.insert(named(name), int(value));
            }
        }
        design.insert(named("r.m"), members(held));
        design
    }

    /// What the census finds for the probe at r/probe of `design`.
    fn census(design: Inputs) -> BTreeSet<Shape> {
        let probe = path("r", [step("probe")]);
        let mut reference = Reference::new(design);
        reference.answer(&probe).expect("the design is valid");
        shapes(&reference, &probe)
    }

    #[test]
    fn the_probe_root_reaches_every_shape_of_flag() {
        assert_eq!(
            census(probe_root(every_read(true), true)),
            BTreeSet::from(FLAGS)
        );
    }

    #[test]
    fn without_its_nested_part_the_probe_reaches_no_nested_shape_and_with_only_dependent_reads_none_that_did_not_depend()
     {
        let found = census(probe_root(every_read(false), false));
        let one_view: BTreeSet<Shape> = FLAGS
            .into_iter()
            .filter(|shape| !NESTED.contains(shape))
            .collect();
        assert_eq!(found, one_view);

        let dependent = vec![
            in_flat(steps(&["sub", "m"])),
            in_flat(vec![step("call"), call_step(&[3], None)]),
            in_flat(steps(&["div"])),
        ];
        let found = census(probe_root(dependent, false));
        assert!(!found.contains(&Shape::ViewReadDidNotDepend), "{found:?}");
        assert!(
            found.contains(&Shape::ViewReadArgumentOnTrial),
            "the reads are counted: {found:?}"
        );
    }

    /// Every shape of flag is reached by some probe the gate's cases
    /// demand, answered in a snapshot as G0's census would count it.
    #[test]
    fn the_gate_cases_reach_every_shape_of_flag() {
        let mut reached = BTreeSet::new();
        for (seed, case) in gate_cases() {
            let demanded: BTreeSet<_> = case.demanded().collect();
            for inputs in case.snapshots() {
                let mut reference = Reference::new(inputs);
                for path in &demanded {
                    let answered = reference.answer(path);
                    let answer =
                        answered.unwrap_or_else(|invalid| panic!("seed {seed}: {invalid:?}"));
                    if answer.node == Some(ToyKind::Probe) {
                        reached.extend(shapes(&reference, path));
                    }
                }
            }
        }
        let missing: Vec<_> = FLAGS
            .iter()
            .filter(|shape| !reached.contains(shape))
            .collect();
        assert!(
            missing.is_empty(),
            "the gate's cases never reach {missing:?}"
        );
    }
}
