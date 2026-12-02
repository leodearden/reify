//! The generator's probe feature.

mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::super::case::{Case, HostEvent};
    use super::super::design::{Bind, Decl, Key, ModelPath, Val, path, root, step};
    use super::super::generator::{
        Features, GATE_EVENTS, INHERITING_EVENTS, gate_cases, generate,
    };
    use super::{PROBE_ROOT, is_probe_root};

    /// The outer probe, at the probe root.
    fn outer_probe() -> ModelPath {
        path(PROBE_ROOT, [step("probe")])
    }

    #[test]
    fn every_gate_case_declares_the_probe_root_and_unbudgeted_evaluations_demand_its_probe() {
        let (mut demanding, mut kept) = (0, 0);
        for (seed, case) in gate_cases() {
            assert!(
                case.inputs.contains_key(&root(PROBE_ROOT)),
                "seed {seed}: no probe root"
            );
            let demands = |event: &HostEvent| {
                matches!(event, HostEvent::Evaluate { paths, budget: None, .. }
                    if paths.contains(&outer_probe()))
            };
            demanding += usize::from(case.events.iter().any(demands));
            let first_of_triple = &case.events[case.events.len() - INHERITING_EVENTS];
            kept += usize::from(matches!(first_of_triple, HostEvent::Evaluate { paths, .. }
                if paths.iter().any(|path| is_probe_root(&path.root))));
        }
        assert!(
            demanding > 0,
            "no gate case demands the probe in an unbudgeted Evaluate"
        );
        assert!(
            kept > 0,
            "no gate case's inheriting triple keeps a probe path"
        );
    }

    /// Each input value `case` sets, initially or by an edit.
    fn set_values(case: &Case) -> Vec<(&Key, &Val)> {
        let edited = case.events.iter().flat_map(|event| match event {
            HostEvent::Edit { changes, .. } => changes
                .iter()
                .filter_map(|(key, value)| value.as_ref().map(|value| (key, value)))
                .collect(),
            _ => Vec::new(),
        });
        case.inputs.iter().chain(edited).collect()
    }

    /// The declarations `value` holds directly.
    fn held(value: &Val) -> Vec<&Decl> {
        match value {
            Val::Decl(decl) => vec![decl],
            Val::Members(members) => members.values().collect(),
            Val::Calls(sites) => sites.iter().map(|site| &site.callee).collect(),
            Val::Int(_) | Val::Bool(_) | Val::Bound(_) | Val::Problem(_) => Vec::new(),
        }
    }

    /// The names of the inputs the probe root of `case` reaches, through
    /// bindings and the values of the inputs those name: the inputs the
    /// probe feature drew.
    fn probe_inputs(case: &Case) -> BTreeSet<String> {
        let mut by_name: BTreeMap<&str, Vec<&Val>> = BTreeMap::new();
        let mut unvisited = Vec::new();
        for (key, value) in set_values(case) {
            match key {
                Key::Named(name) => by_name.entry(name).or_default().push(value),
                Key::Root(name) if is_probe_root(name) => unvisited.extend(held(value)),
                Key::Root(_) | Key::Limit(_) => {}
            }
        }
        let mut reached = BTreeSet::new();
        while let Some(decl) = unvisited.pop() {
            for bind in decl.bindings.values() {
                match bind {
                    Bind::Input(name) if reached.insert(name.clone()) => {
                        let values = by_name.get(name.as_str()).into_iter().flatten();
                        unvisited.extend(values.flat_map(|value| held(value)));
                    }
                    Bind::Constant(value) => unvisited.extend(held(value)),
                    _ => {}
                }
            }
        }
        reached
    }

    /// `case` with what the probe feature drew taken out: the probe root,
    /// the inputs it reaches and every change to one, and each demanded
    /// path under the root.
    fn without_probe(case: &Case) -> Case {
        let drawn = probe_inputs(case);
        let kept = |key: &Key| match key {
            Key::Named(name) => !drawn.contains(name),
            Key::Root(name) => !is_probe_root(name),
            Key::Limit(_) => true,
        };
        let outside = |paths: &[ModelPath]| -> Vec<ModelPath> {
            let outside = |path: &&ModelPath| !is_probe_root(&path.root);
            paths.iter().filter(outside).cloned().collect()
        };
        let inputs = case
            .inputs
            .iter()
            .filter(|(key, _)| kept(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let events = case
            .events
            .iter()
            .map(|event| match event {
                HostEvent::Edit { from, changes } => HostEvent::Edit {
                    from: *from,
                    changes: changes.iter().filter(|(key, _)| kept(key)).cloned().collect(),
                },
                HostEvent::Evaluate {
                    on,
                    paths,
                    budget,
                    then,
                } => HostEvent::Evaluate {
                    on: *on,
                    paths: outside(paths),
                    budget: *budget,
                    then: *then,
                },
                HostEvent::Drive {
                    on,
                    paths,
                    turns,
                    then,
                } => HostEvent::Drive {
                    on: *on,
                    paths: outside(paths),
                    turns: *turns,
                    then: *then,
                },
            })
            .collect();
        Case { inputs, events }
    }

    /// The probe feature draws from a stream of its own, under a root of
    /// its own, so a case drawn with it on, its draws taken out, is the
    /// case drawn with it off, the inheriting triple included: turning it
    /// on shifts no other feature's draws.
    #[test]
    fn with_probe_on_the_other_features_draw_as_they_do_with_it_off() {
        let probe_off = Features {
            probe: false,
            ..Features::every()
        };
        for (seed, case) in gate_cases() {
            assert_eq!(
                without_probe(&case),
                generate(seed, probe_off, GATE_EVENTS),
                "seed {seed}"
            );
        }
    }
}
