//! Which realizations a moved realization makes stale, and what that obliges
//! the edit seam and the selective-tessellate hash gate to evict, re-run or
//! un-stamp (selective-realization-eviction PRD,
//! `docs/prds/v0_6/selective-realization-eviction.md`).
//!
//! Pure functions over the evaluation graph: no engine state is read or
//! written here. Callers apply the results to the cache.

use std::collections::{HashMap, HashSet};

use reify_core::{RealizationNodeId, ValueCellId};
use reify_ir::PersistentMap;

use crate::cache::NodeId;
use crate::graph::{EvaluationGraph, RealizationNodeData};

/// Classify every realization in `new_graph` as CHANGED or UNCHANGED by
/// recomputing its INPUT-cone hash against the post-edit context and
/// comparing it to the prior node's stored `input_cone_hash`
/// (selective-realization-eviction PRD task β, #4729).
///
/// # One helper, two compare sites (PRD §11.3)
///
/// This is the single comparison helper shared by both edit entry points,
/// parameterised only by *where the prior hash lives*:
///
/// - `edit_param` does not rebuild the graph, so the persisting graph is
///   both `prior_realizations` and `new_graph`.
/// - `edit_source` does rebuild it, so `prior_realizations` is the OLD
///   graph's realization map and `new_graph` is the new one.
///
/// # Why NOT `RealizationNodeData::content_hash` (design §5.2)
///
/// [`diff_realizations`](crate::engine_edit::diff_realizations) keys on
/// `content_hash`, which
/// `EvaluationGraph::from_env` builds as
/// `of_str(id) ⊕ combine_all(of_str(format!("{:?}", op)))` — a `Debug`
/// render of the compiled op IR. A `Primitive{Box, args:[("width",
/// ValueRef(width))]}` renders identically no matter what `width`
/// *evaluates to*, so that hash provably never moves on a value-driven
/// change. Keying eviction on it would compile, run, and silently evict
/// nothing — the 4317-class trap design §5.2 warns about. This helper
/// therefore uses the GHR-β INPUT-cone fold instead: the same canonical
/// `compute_realization_upstream_values_hash_from_ops` (PRD D1 — never a
/// second fold) that α's stored hash, the value-cell early cutoff, and the
/// tag-28 in-memory geometry cache key all agree on.
///
/// The two are complementary, not alternatives: an ops-level source change
/// is a real change that the input-cone fold could in principle miss, so
/// `edit_source` UNIONs this result with `diff_realizations`' changed∪added
/// sets rather than replacing them.
///
/// # Read-only with respect to `input_cone_hash`
///
/// This helper never writes the stored hash. That field means "the input
/// cone **as of the last EXECUTION**" — owned by α's write inside
/// `execute_realization_ops` and re-stamped by the build-time gate
/// `refresh_and_gate_demanded_realizations`. Re-stamping it here, at EDIT
/// time, would make that gate observe `stored == current` for a realization
/// whose geometry is stale, mark it exempt from re-dispatch, and serve
/// stale geometry — a textbook 4317-class stale.
///
/// # Conservative direction
///
/// A missing prior hash — `None` (never executed, demand-pruned, or
/// un-hydrated) or no prior entry at all (newly added by a recompile) —
/// classifies as CHANGED (PRD §11.2). Over-eviction is merely wasted work;
/// under-eviction serves stale geometry, so every uncertain case rounds
/// towards CHANGED.
pub(crate) fn compute_changed_realizations(
    prior_realizations: &PersistentMap<RealizationNodeId, RealizationNodeData>,
    new_graph: &EvaluationGraph,
    ctx: &reify_expr::EvalContext<'_>,
) -> HashSet<RealizationNodeId> {
    new_graph
        .realizations
        .iter()
        .filter(|(rid, node)| {
            let current = crate::engine_build::compute_realization_upstream_values_hash_from_ops(
                &node.operations,
                ctx,
            );
            let prior = prior_realizations
                .get(*rid)
                .and_then(|prior_node| prior_node.input_cone_hash);
            // This single `!=` expresses all three §11.2 cases at once:
            // a `None` prior — never executed, demand-pruned, or newly
            // added — can never equal `Some(current)`, so it is CHANGED.
            prior != Some(current)
        })
        .map(|(rid, _)| rid.clone())
        .collect()
}

/// The realizations an edit's realization dirty cone starts from (γ #4730):
/// `changed`, plus — once anything is stale, i.e. `changed` is non-empty or
/// `anything_removed` — every [`Sub` consumer the reverse index
/// drops](sub_consumers_the_reverse_index_drops).
///
/// The input-cone fold sees only a realization's own op args, so a
/// `GeomRef::Sub` consumer of a moved body is never in `changed` itself; the
/// dirty cone reaches it through the reverse index's realization edges. Where
/// the index has no edge, seeding the consumer directly makes the cone walk
/// start at it, so its downstream ComputeNodes, geometry cell and constraints
/// are invalidated along with its `RealizationCache` family. That over-evicts a
/// dropped-operand consumer that does not read the stale body: wasted work,
/// never stale geometry.
pub(crate) fn realization_cone_seeds(
    changed: &HashSet<RealizationNodeId>,
    anything_removed: bool,
    graph: &EvaluationGraph,
) -> HashSet<RealizationNodeId> {
    let mut seeds = changed.clone();
    if !seeds.is_empty() || anything_removed {
        seeds.extend(sub_consumers_the_reverse_index_drops(graph));
    }
    seeds
}

/// The entities whose `RealizationCache` family an edit made stale (γ #4730,
/// PRD D4) — what the edit must hand to `RealizationCache::evict_family`.
///
/// Three terms, each closing a distinct stale-geometry hole:
///
/// - `seeds`, from [`realization_cone_seeds`]. They are named explicitly
///   because `dirty::compute_dirty_cone_with_realizations` never puts its
///   seeds in its own result.
/// - every `NodeId::Realization` in `realization_cone`, the transitive dirty
///   cone of those seeds: the `GeomRef::Sub` consumers the index does link.
/// - `removed`, realizations the edit dropped. The cache is keyed by entity
///   alone, so a dropped realization's cached terminal would otherwise stand
///   in for whatever realization of that entity remains.
///
/// Value, compute and constraint members of the cone name no family and are
/// ignored.
pub(crate) fn stale_realization_entities<'a>(
    seeds: &HashSet<RealizationNodeId>,
    removed: impl IntoIterator<Item = &'a RealizationNodeId>,
    realization_cone: &HashSet<NodeId>,
) -> HashSet<String> {
    let entity = |rid: &RealizationNodeId| rid.entity.clone();
    stale_realizations(seeds, realization_cone)
        .map(entity)
        .chain(removed.into_iter().map(entity))
        .collect()
}

/// The selective-tessellate hash gate's decision for one pass.
#[derive(Debug)]
pub(crate) struct HashGateVerdict {
    /// Demanded realizations the pass may skip.
    pub(crate) exempt: HashSet<RealizationNodeId>,
    /// `RealizationCache` families to evict.
    pub(crate) evict_entities: HashSet<String>,
    /// Stale realizations this pass will not run, whose stored
    /// `input_cone_hash` must be cleared.
    pub(crate) unstamp: HashSet<RealizationNodeId>,
}

/// The hash gate's verdict for one selective tessellate, given the demanded
/// realizations and those whose own input-cone fold `moved`.
///
/// Staleness is the edit seam's: `moved` seeds the realization dirty cone. A
/// stale demanded realization must run along with its
/// [producers](with_producers), transitively, since it can only resolve a
/// `GeomRef::Sub` operand, or a datum or selection of a body its arguments
/// read, from this pass's steps; every other demanded realization is exempt.
pub(crate) fn hash_gate_verdict(
    demanded: &HashSet<RealizationNodeId>,
    moved: &HashSet<RealizationNodeId>,
    index: &crate::deps::ReverseDependencyIndex,
    graph: &EvaluationGraph,
) -> HashGateVerdict {
    let seeds = realization_cone_seeds(moved, false, graph);
    let cone =
        crate::dirty::compute_dirty_cone_with_realizations(&HashSet::new(), &seeds, index, graph);
    let stale: HashSet<RealizationNodeId> = stale_realizations(&seeds, &cone).cloned().collect();
    let reruns: HashSet<RealizationNodeId> = stale.intersection(demanded).cloned().collect();
    let must_run = with_producers(&reruns, graph);
    HashGateVerdict {
        exempt: demanded.difference(&must_run).cloned().collect(),
        evict_entities: stale_realization_entities(&seeds, [], &cone),
        unstamp: stale.difference(demanded).cloned().collect(),
    }
}

/// `roots` together with their producers, transitively (realized-world PRD
/// §5.6, D12). A realization's producers are the realizations each of its
/// `GeomRef::Sub` operands may name, and those producing a geometry cell in
/// its value-read cone: the cells its op arguments read, followed through
/// each read cell's `default_expr`. A datum such as `cyl.axis` makes `cyl` a
/// producer of the op that reads it.
fn with_producers(
    roots: &HashSet<RealizationNodeId>,
    graph: &EvaluationGraph,
) -> HashSet<RealizationNodeId> {
    if roots.is_empty() {
        return HashSet::new();
    }
    let candidates = SubOperandCandidates::of(graph);
    let geometry_cells = crate::deps::geometry_cell_realization_reads(graph);
    let mut visited = roots.clone();
    let mut worklist: Vec<RealizationNodeId> = roots.iter().cloned().collect();
    while let Some(rid) = worklist.pop() {
        let Some(node) = graph.realizations.get(&rid) else {
            continue;
        };
        let sub_producers =
            sub_operands(node).flat_map(|operand| candidates.named_by(operand, &rid.entity));
        let read_producers = geometry_cells_read_by(node, graph, &geometry_cells)
            .into_iter()
            .flat_map(|cell| &geometry_cells[&cell]);
        for producer in sub_producers.chain(read_producers) {
            if visited.insert(producer.clone()) {
                worklist.push(producer.clone());
            }
        }
    }
    visited
}

/// The geometry cells in `node`'s value-read cone: those its op arguments
/// read, directly or through the `default_expr` of the value cells they read.
/// The walk stops at a geometry cell, whose producer's own reads are its
/// producer's business.
fn geometry_cells_read_by(
    node: &RealizationNodeData,
    graph: &EvaluationGraph,
    geometry_cells: &HashMap<ValueCellId, Vec<RealizationNodeId>>,
) -> Vec<ValueCellId> {
    let mut seen: HashSet<ValueCellId> = HashSet::new();
    let mut pending = crate::deps::extract_realization_dependencies(&node.operations).reads;
    let mut found = Vec::new();
    while let Some(cell) = pending.pop() {
        if !seen.insert(cell.clone()) {
            continue;
        }
        if geometry_cells.contains_key(&cell) {
            found.push(cell);
            continue;
        }
        if let Some(expr) = graph
            .value_cells
            .get(&cell)
            .and_then(|cell_node| cell_node.default_expr.as_ref())
        {
            pending.extend(expr.collect_value_refs());
        }
    }
    found
}

/// The realizations an edit made stale, per id: the cone's seeds, then its
/// realization members, since the walk never puts its seeds in its result.
pub(crate) fn stale_realizations<'a>(
    seeds: &'a HashSet<RealizationNodeId>,
    cone: &'a HashSet<NodeId>,
) -> impl Iterator<Item = &'a RealizationNodeId> {
    let reached = cone.iter().filter_map(|node| match node {
        NodeId::Realization(rid) => Some(rid),
        _ => None,
    });
    seeds.iter().chain(reached)
}

/// The realizations owning a `GeomRef::Sub` operand that the reverse
/// dependency index cannot resolve, and so never links to its producer: an
/// operand that does not have exactly one [candidate](SubOperandCandidates).
/// `the_dropped_operand_rule_agrees_with_the_reverse_index` pins this to the
/// index itself.
fn sub_consumers_the_reverse_index_drops(graph: &EvaluationGraph) -> HashSet<RealizationNodeId> {
    let candidates = SubOperandCandidates::of(graph);
    graph
        .realizations
        .iter()
        .filter(|(rid, node)| {
            sub_operands(node).any(|operand| candidates.named_by(operand, &rid.entity).count() != 1)
        })
        .map(|(rid, _)| rid.clone())
        .collect()
}

fn sub_operands(node: &RealizationNodeData) -> impl Iterator<Item = &str> {
    node.operations
        .iter()
        .flat_map(crate::engine_build::sub_refs_in_op)
}

/// Every realization a `GeomRef::Sub` operand may name: the reverse index's
/// resolution rule (`deps::resolve_geom_sub_edge`) without its uniqueness
/// requirement. Operands resolve by geometry member name alone. A dotted
/// `"<sub>.<member>"` operand may name any realization of ANOTHER entity
/// exporting `<member>`; a bare sibling operand, any realization of the
/// consumer's OWN entity exporting it. The index links an operand exactly when
/// it has one candidate.
struct SubOperandCandidates<'g> {
    exporters: HashMap<&'g str, Vec<&'g RealizationNodeId>>,
}

impl<'g> SubOperandCandidates<'g> {
    fn of(graph: &'g EvaluationGraph) -> Self {
        let mut exporters: HashMap<&str, Vec<&RealizationNodeId>> = HashMap::new();
        for (rid, node) in graph.realizations.iter() {
            if let Some(cell) = &node.geometry_cell {
                exporters.entry(cell.member.as_str()).or_default().push(rid);
            }
        }
        Self { exporters }
    }

    fn named_by<'a>(
        &'a self,
        operand: &'a str,
        consumer_entity: &'a str,
    ) -> impl Iterator<Item = &'g RealizationNodeId> + 'a {
        let (member, own_entity) = match operand.split_once('.') {
            Some((_, member)) => (member, false),
            None => (operand, true),
        };
        self.exporters
            .get(member)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |rid| (rid.entity == consumer_entity) == own_entity)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use reify_core::{
        ComputeNodeId, ConstraintNodeId, ContentHash, RealizationNodeId, Type, ValueCellId,
    };
    use reify_ir::{CompiledExpr, PersistentMap, Value, ValueMap};

    use super::{realization_cone_seeds, stale_realization_entities, stale_realizations};
    use crate::cache::NodeId;
    use crate::graph::EvaluationGraph;

    fn rid(entity: &str) -> RealizationNodeId {
        RealizationNodeId::new(entity, 0)
    }

    fn entities(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// A graph of realizations `(entity, index, geometry member, ops)`.
    fn graph_of(
        realizations: &[(&str, u32, &str, Vec<reify_compiler::CompiledGeometryOp>)],
    ) -> EvaluationGraph {
        use crate::graph::RealizationNodeData;
        use reify_ir::ReprKind;

        let mut graph = EvaluationGraph::default();
        for (entity, index, member, operations) in realizations {
            let id = RealizationNodeId::new(*entity, *index);
            graph.realizations.insert(
                id.clone(),
                RealizationNodeData {
                    id: id.clone(),
                    operations: operations.clone(),
                    content_hash: ContentHash::of_str(&id.to_string()),
                    produced_repr: ReprKind::BRep,
                    produced_kernel: None,
                    geometry_cell: Some(ValueCellId::new(*entity, *member)),
                    input_cone_hash: None,
                },
            );
        }
        graph
    }

    fn a_box() -> Vec<reify_compiler::CompiledGeometryOp> {
        vec![reify_compiler::CompiledGeometryOp::Primitive {
            kind: reify_compiler::PrimitiveKind::Box,
            args: vec![],
        }]
    }

    fn union_of(left: &str, right: &str) -> Vec<reify_compiler::CompiledGeometryOp> {
        use reify_compiler::{BooleanOp, CompiledGeometryOp, GeomRef};
        vec![CompiledGeometryOp::Boolean {
            op: BooleanOp::Union,
            left: GeomRef::Sub(left.to_string()),
            right: GeomRef::Sub(right.to_string()),
        }]
    }

    fn translate_of(operand: &str) -> Vec<reify_compiler::CompiledGeometryOp> {
        use reify_compiler::{CompiledGeometryOp, GeomRef, TransformKind};
        vec![CompiledGeometryOp::Transform {
            kind: TransformKind::Translate,
            target: GeomRef::Sub(operand.to_string()),
            args: vec![],
        }]
    }

    fn rids(ids: &[(&str, u32)]) -> HashSet<RealizationNodeId> {
        ids.iter()
            .map(|(entity, index)| RealizationNodeId::new(*entity, *index))
            .collect()
    }

    /// The 4317-class trap behind δ S7: `A.body` and `B.body` export the same
    /// member name, so the reverse index cannot resolve `C`'s `a.body`
    /// operand and β's cone never reaches `C`. `C` is seeded instead.
    #[test]
    fn a_consumer_of_an_ambiguous_member_is_seeded_once_anything_is_stale() {
        let graph = graph_of(&[
            ("A", 0, "body", a_box()),
            ("B", 0, "body", a_box()),
            ("C", 0, "combined", union_of("a.body", "b.body")),
        ]);
        let changed = HashSet::from([rid("A")]);

        let seeds = realization_cone_seeds(&changed, false, &graph);

        assert_eq!(seeds, HashSet::from([rid("A"), rid("C")]));
    }

    /// An operand the index resolves is reached through the cone, so its
    /// consumer is not seeded: editing one part leaves an independent
    /// cross-entity consumer of another part alone.
    #[test]
    fn a_consumer_of_a_resolvable_member_is_left_to_the_cone() {
        let graph = graph_of(&[
            ("A", 0, "body", a_box()),
            ("S", 0, "shell", a_box()),
            ("C", 0, "moved", translate_of("a.body")),
            ("D", 0, "placed", translate_of("s.shell")),
        ]);
        let changed = HashSet::from([rid("A")]);

        let seeds = realization_cone_seeds(&changed, false, &graph);

        assert_eq!(seeds, changed);
    }

    /// A same-entity sibling reference resolves through the index too.
    #[test]
    fn a_resolvable_sibling_reference_is_left_to_the_cone() {
        let graph = graph_of(&[
            ("E", 0, "base", a_box()),
            ("E", 1, "hole", a_box()),
            ("E", 2, "body", union_of("base", "hole")),
            ("X", 0, "body", a_box()),
        ]);
        let changed = HashSet::from([rid("X")]);

        let seeds = realization_cone_seeds(&changed, false, &graph);

        assert_eq!(seeds, changed);
    }

    /// PRD §6 zero-eviction row, with a dropped-operand consumer present.
    #[test]
    fn nothing_is_seeded_by_an_edit_that_stales_nothing() {
        let graph = graph_of(&[
            ("A", 0, "body", a_box()),
            ("B", 0, "body", a_box()),
            ("C", 0, "combined", union_of("a.body", "b.body")),
        ]);

        let seeds = realization_cone_seeds(&HashSet::new(), false, &graph);

        assert!(
            seeds.is_empty(),
            "nothing moved, nothing is seeded: {seeds:?}"
        );
    }

    /// A recompile that only drops a realization still stales the consumers
    /// the index cannot link to whatever was dropped.
    #[test]
    fn a_removal_alone_seeds_the_dropped_operand_consumers() {
        let graph = graph_of(&[
            ("A", 0, "body", a_box()),
            ("B", 0, "body", a_box()),
            ("C", 0, "combined", union_of("a.body", "b.body")),
        ]);

        let seeds = realization_cone_seeds(&HashSet::new(), true, &graph);

        assert_eq!(seeds, HashSet::from([rid("C")]));
    }

    /// The seeding rule mirrors the reverse index's resolver; this pins the
    /// mirror to the index itself. Each consumer has ONE operand, so the
    /// index dropped it exactly when no realization links to the consumer.
    #[test]
    fn the_dropped_operand_rule_agrees_with_the_reverse_index() {
        let graph = graph_of(&[
            ("A", 0, "body", a_box()),
            ("B", 0, "body", a_box()),
            ("S", 0, "shell", a_box()),
            ("C", 0, "c_out", translate_of("x.body")),
            ("D", 0, "d_out", translate_of("s.shell")),
            ("F", 0, "f_out", translate_of("q.ghost")),
            ("E", 0, "base", a_box()),
            ("E", 1, "top", translate_of("base")),
            ("G", 0, "twin", a_box()),
            ("G", 1, "twin", a_box()),
            ("G", 2, "g_out", translate_of("twin")),
            ("H", 0, "own", a_box()),
            ("H", 1, "h_out", translate_of("h.own")),
        ]);
        let index = crate::deps::ReverseDependencyIndex::build_from_graph(&graph);
        let linked = |consumer: &RealizationNodeId| {
            graph.realizations.iter().any(|(producer, _)| {
                index
                    .realization_dependents_of(producer)
                    .contains(&NodeId::Realization(consumer.clone()))
            })
        };
        let consumers = rids(&[("C", 0), ("D", 0), ("F", 0), ("E", 1), ("G", 2), ("H", 1)]);

        let dropped = super::sub_consumers_the_reverse_index_drops(&graph);

        for consumer in &consumers {
            assert_eq!(
                dropped.contains(consumer),
                !linked(consumer),
                "{consumer}: the mirror and the reverse index disagree on whether \
                 its operand resolves"
            );
        }
        assert_eq!(
            dropped,
            rids(&[("C", 0), ("F", 0), ("G", 2), ("H", 1)]),
            "ambiguous, missing, ambiguous-sibling and own-entity dotted operands"
        );
    }

    /// Runs the gate verdict over `graph` with its own reverse index.
    fn verdict_over(
        graph: &EvaluationGraph,
        demanded: &HashSet<RealizationNodeId>,
        moved: &HashSet<RealizationNodeId>,
    ) -> super::HashGateVerdict {
        let index = crate::deps::ReverseDependencyIndex::build_from_graph(graph);
        super::hash_gate_verdict(demanded, moved, &index, graph)
    }

    /// A sibling `GeomRef::Sub` consumer's own fold never moves with its producer's.
    #[test]
    fn a_sibling_sub_consumer_of_a_moved_producer_is_not_exempt() {
        let graph = graph_of(&[
            ("E", 0, "base", a_box()),
            ("E", 1, "top", translate_of("base")),
            ("X", 0, "body", a_box()),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1), ("X", 0)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("E", 0)]));

        assert_eq!(verdict.exempt, rids(&[("X", 0)]));
        assert_eq!(verdict.evict_entities, entities(&["E"]));
        assert!(verdict.unstamp.is_empty(), "{:?}", verdict.unstamp);
    }

    /// A re-running consumer resolves its `Sub` operand only from this pass's steps.
    #[test]
    fn an_unchanged_sub_producer_of_a_moved_consumer_is_not_exempt() {
        let graph = graph_of(&[
            ("E", 0, "b", a_box()),
            ("E", 1, "f", translate_of("b")),
            ("X", 0, "body", a_box()),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1), ("X", 0)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("E", 1)]));

        assert_eq!(verdict.exempt, rids(&[("X", 0)]));
        assert_eq!(verdict.evict_entities, entities(&["E"]));
    }

    /// The #6449 shape: `union(a, b)` re-runs through `a` and so needs `b` too.
    #[test]
    fn both_producers_of_a_stale_boolean_consumer_run() {
        let graph = graph_of(&[
            ("E", 0, "a", a_box()),
            ("E", 1, "b", a_box()),
            ("E", 2, "u", union_of("a", "b")),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1), ("E", 2)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("E", 0)]));

        assert!(verdict.exempt.is_empty(), "{:?}", verdict.exempt);
    }

    #[test]
    fn the_producer_closure_is_transitive() {
        let graph = graph_of(&[
            ("E", 0, "a", a_box()),
            ("E", 1, "m", translate_of("a")),
            ("E", 2, "t", translate_of("m")),
            ("X", 0, "body", a_box()),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1), ("E", 2), ("X", 0)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("E", 2)]));

        assert_eq!(verdict.exempt, rids(&[("X", 0)]));
    }

    #[test]
    fn a_sibling_sub_two_cycle_terminates() {
        let graph = graph_of(&[
            ("E", 0, "p", translate_of("q")),
            ("E", 1, "q", translate_of("p")),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("E", 0)]));

        assert!(verdict.exempt.is_empty(), "{:?}", verdict.exempt);
    }

    /// A hidden stale consumer is not run, so its stamp must not outlive this pass.
    #[test]
    fn a_stale_hidden_consumer_is_unstamped_and_forces_no_producer() {
        let graph = graph_of(&[
            ("E", 0, "a", a_box()),
            ("E", 1, "x", a_box()),
            ("E", 2, "u", union_of("a", "x")),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("E", 1)]));

        assert_eq!(verdict.unstamp, rids(&[("E", 2)]));
        assert_eq!(verdict.exempt, rids(&[("E", 0)]));
        assert!(verdict.exempt.is_subset(&demanded));
    }

    #[test]
    fn a_cross_entity_sub_consumer_names_its_own_family() {
        let graph = graph_of(&[
            ("A", 0, "body", a_box()),
            ("C", 0, "moved", translate_of("a.body")),
        ]);
        let demanded = rids(&[("A", 0), ("C", 0)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("A", 0)]));

        assert_eq!(verdict.evict_entities, entities(&["A", "C"]));
        assert!(verdict.exempt.is_empty(), "{:?}", verdict.exempt);
    }

    /// The no-edit reuse branch: nothing moved, every demanded body is exempt.
    #[test]
    fn nothing_moved_exempts_every_demanded_realization() {
        let graph = graph_of(&[
            ("E", 0, "a", a_box()),
            ("E", 1, "b", a_box()),
            ("E", 2, "u", union_of("a", "b")),
        ]);
        let demanded = rids(&[("E", 0), ("E", 1), ("E", 2)]);

        let verdict = verdict_over(&graph, &demanded, &HashSet::new());

        assert_eq!(verdict.exempt, demanded);
        assert!(
            verdict.evict_entities.is_empty(),
            "{:?}",
            verdict.evict_entities
        );
        assert!(verdict.unstamp.is_empty(), "{:?}", verdict.unstamp);
    }

    /// Two patterns of `g` about the axis of the cylinder `cyl`: `inline`
    /// projects the datum in its argument, `let_bound` reads it through the let
    /// `a`. `c` is independent.
    const DATUM_PATTERNS: &str = "structure P {
    param n : Int = 4
    let cyl = revolve(rectangle(20mm, 10mm), point3(-10mm, 0mm, 0mm), dir(0.0, 1.0, 0.0), 6.283185307179586rad)
    let g = box(2mm, 2mm, 2mm)
    let c = box(5mm, 5mm, 5mm)
    let a : Axis = cyl.axis
    let inline = circular_pattern(g, cyl.axis, n, 90deg)
    let let_bound = circular_pattern(g, a, n, 90deg)
}";

    /// The realization producing `P.<member>`.
    fn producer_of(graph: &EvaluationGraph, member: &str) -> RealizationNodeId {
        let cell = ValueCellId::new("P", member);
        graph
            .realizations
            .iter()
            .find(|(_, node)| node.geometry_cell.as_ref() == Some(&cell))
            .map(|(rid, _)| rid.clone())
            .unwrap_or_else(|| panic!("no realization produces P.{member}"))
    }

    /// D12: a stale consumer resolves `cyl.axis` only from this pass's steps,
    /// so the unchanged `cyl` it reads through a value runs with it, as does
    /// the `GeomRef::Sub` producer `g`.
    #[test]
    fn an_unchanged_producer_a_stale_consumer_reads_through_a_datum_is_not_exempt() {
        use crate::DefEnv;

        let module = reify_test_support::parse_and_compile_with_stdlib(DATUM_PATTERNS);
        let graph = EvaluationGraph::from_env(DefEnv::of_module(&module, &[]));
        let [cyl, g, c, inline, let_bound] =
            ["cyl", "g", "c", "inline", "let_bound"].map(|member| producer_of(&graph, member));
        let demanded: HashSet<RealizationNodeId> = [&cyl, &g, &c, &inline, &let_bound]
            .into_iter()
            .cloned()
            .collect();

        for (consumer, idle) in [(&inline, &let_bound), (&let_bound, &inline)] {
            let verdict = verdict_over(&graph, &demanded, &HashSet::from([consumer.clone()]));

            assert_eq!(
                verdict.exempt,
                HashSet::from([c.clone(), idle.clone()]),
                "a stale {consumer} runs with cyl and g"
            );
        }
    }

    /// `A` and `B` both export `body`, so the index drops `C`'s `a.body` edge.
    fn a_dropped_operand_consumer_graph() -> EvaluationGraph {
        graph_of(&[
            ("A", 0, "body", a_box()),
            ("B", 0, "body", a_box()),
            ("C", 0, "moved", translate_of("a.body")),
            ("X", 0, "shell", a_box()),
            ("Y", 0, "other", a_box()),
        ])
    }

    /// A dropped-operand consumer is seeded stale by any edit, so it re-runs and
    /// needs every realization its operand may name.
    #[test]
    fn an_unrelated_edit_runs_the_possible_producers_of_a_dropped_operand_consumer() {
        let graph = a_dropped_operand_consumer_graph();
        let demanded = rids(&[("A", 0), ("B", 0), ("C", 0), ("X", 0), ("Y", 0)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("X", 0)]));

        assert_eq!(verdict.exempt, rids(&[("Y", 0)]));
    }

    #[test]
    fn a_dropped_operand_consumer_edit_runs_its_possible_producers() {
        let graph = a_dropped_operand_consumer_graph();
        let demanded = rids(&[("A", 0), ("B", 0), ("C", 0), ("X", 0), ("Y", 0)]);

        let verdict = verdict_over(&graph, &demanded, &rids(&[("C", 0)]));

        assert_eq!(verdict.exempt, rids(&[("X", 0), ("Y", 0)]));
    }

    #[test]
    fn includes_the_entity_of_every_seed() {
        let seeds = HashSet::from([rid("PartA"), rid("PartB")]);

        let stale = stale_realization_entities(&seeds, [], &HashSet::new());

        assert_eq!(stale, entities(&["PartA", "PartB"]));
    }

    /// `Asm` is a `GeomRef::Sub` consumer of the seed `PartA`: its own
    /// input-cone fold never moves, so only the transitive dirty cone reaches
    /// it. `dirty::compute_dirty_cone_with_realizations` never puts the SEEDS
    /// in its result, so the seed's entity must come from `seeds`.
    #[test]
    fn includes_the_entity_of_every_realization_reached_through_the_dirty_cone() {
        let seeds = HashSet::from([rid("PartA")]);
        let cone = HashSet::from([NodeId::Realization(rid("Asm"))]);

        let stale = stale_realization_entities(&seeds, [], &cone);

        assert_eq!(stale, entities(&["PartA", "Asm"]));
    }

    /// The realization projection store is keyed per `RealizationNodeId`, so
    /// the stale set must keep two realizations of ONE entity apart, which no
    /// entity-name assertion can see.
    #[test]
    fn stale_realizations_are_the_seeds_and_the_cones_realization_members_by_id() {
        let seeds = HashSet::from([RealizationNodeId::new("E", 0)]);
        let cone = HashSet::from([
            NodeId::Realization(RealizationNodeId::new("E", 1)),
            NodeId::Value(ValueCellId::new("E", "w")),
            NodeId::Compute(ComputeNodeId::new("Fea", 0)),
            NodeId::Constraint(ConstraintNodeId::new("E", 0)),
        ]);

        let stale: HashSet<RealizationNodeId> =
            stale_realizations(&seeds, &cone).cloned().collect();

        assert_eq!(stale, rids(&[("E", 0), ("E", 1)]));
    }

    /// A removed realization (collection shrink, recompile removal) leaves
    /// its entity's cached terminal behind, where it could now stand in for a
    /// different realization.
    #[test]
    fn includes_the_entity_of_every_removed_realization() {
        let removed = [rid("Dropped")];

        let stale = stale_realization_entities(&HashSet::new(), &removed, &HashSet::new());

        assert_eq!(stale, entities(&["Dropped"]));
    }

    #[test]
    fn ignores_value_compute_and_constraint_members_of_the_cone() {
        let cone = HashSet::from([
            NodeId::Value(ValueCellId::new("PartA", "w")),
            NodeId::Compute(ComputeNodeId::new("Fea", 0)),
            NodeId::Constraint(ConstraintNodeId::new("PartA", 0)),
        ]);

        let stale = stale_realization_entities(&HashSet::new(), [], &cone);

        assert!(
            stale.is_empty(),
            "only realization members name a family: {stale:?}"
        );
    }

    /// PRD §6 zero-eviction row: an edit that moves no realization evicts
    /// nothing.
    #[test]
    fn is_empty_for_a_no_realization_edit() {
        let stale = stale_realization_entities(&HashSet::new(), [], &HashSet::new());

        assert!(stale.is_empty());
    }

    // ------------------------------------------------------------------
    // selective-realization-eviction task β (#4729): the shared
    // recompute-then-compare helper `compute_changed_realizations`.
    //
    // These are pure graph-level unit tests — no Engine, no kernel, no
    // `.ri` source. The fixture style is copied from `dirty.rs:658-735`
    // (literal `RealizationNodeData` / `ValueCellNode` construction over a
    // hand-built `EvaluationGraph`), which is what makes the core §11.2
    // contract testable without OCCT.
    //
    // Every expected hash is DERIVED by calling the canonical fold
    // (`engine_build::compute_realization_upstream_values_hash_from_ops`,
    // widened to `pub(crate)` by this task's prerequisite) rather than
    // hard-coded — PRD D1 forbids a second fold, so the test must key on
    // the same identity the production compare does. These are exact
    // 32-byte equalities over a deterministic XXH3 fold; there is no
    // tolerance anywhere.
    // ------------------------------------------------------------------

    /// Build a one-realization `EvaluationGraph` whose single
    /// `Primitive{Box}` op reads `E.<cell>` through a `ValueRef` arg, so the
    /// input-cone fold is non-trivial and moves with the `EvalContext`.
    ///
    /// `input_cone_hash` is whatever the caller supplies, standing in for
    /// α's production write inside `execute_realization_ops`.
    fn realization_graph_reading_cell(
        rid: &reify_core::RealizationNodeId,
        cell: &ValueCellId,
        input_cone_hash: Option<[u8; 32]>,
    ) -> EvaluationGraph {
        let mut graph = EvaluationGraph::default();
        insert_realization_reading(&mut graph, rid, std::slice::from_ref(cell), input_cone_hash);
        graph
    }

    /// Insert `rid` into `graph` with one `Primitive{Box}` op per cell in
    /// `cells`, each reading its cell through a `ValueRef` width arg.
    fn insert_realization_reading(
        graph: &mut EvaluationGraph,
        rid: &reify_core::RealizationNodeId,
        cells: &[ValueCellId],
        input_cone_hash: Option<[u8; 32]>,
    ) {
        use crate::graph::RealizationNodeData;
        use reify_compiler::{CompiledGeometryOp, PrimitiveKind};
        use reify_ir::ReprKind;

        let operations = cells
            .iter()
            .map(|cell| CompiledGeometryOp::Primitive {
                kind: PrimitiveKind::Box,
                args: vec![(
                    "size_x".to_string(),
                    CompiledExpr::value_ref(cell.clone(), Type::dimensionless_scalar()),
                )],
            })
            .collect();
        graph.realizations.insert(
            rid.clone(),
            RealizationNodeData {
                id: rid.clone(),
                operations,
                content_hash: ContentHash::of_str(&rid.to_string()),
                produced_repr: ReprKind::BRep,
                produced_kernel: None,
                geometry_cell: None,
                input_cone_hash,
            },
        );
    }

    /// Long-lived empty meta-map for the β helper tests.
    ///
    /// `eval_ctx_with_meta` borrows the map for the whole lifetime of the
    /// returned `EvalContext`, so it cannot be a `&HashMap::new()`
    /// temporary. Same shape as `deps.rs:73`'s `EMPTY_SET`.
    static NO_META: std::sync::LazyLock<HashMap<String, HashMap<String, String>>> =
        std::sync::LazyLock::new(HashMap::new);

    /// A `ValueMap` binding `cell` to the real number `v`.
    fn values_binding(cell: &ValueCellId, v: f64) -> ValueMap {
        let mut values = ValueMap::default();
        values.insert(cell.clone(), Value::Real(v));
        values
    }

    /// §11.2 case (a): the stored `input_cone_hash` equals the hash
    /// recomputed over the SAME context → the realization is UNCHANGED and
    /// must be absent from the returned set.
    ///
    /// This is the case that makes β selective at all: if it were ever to
    /// regress into "always changed", γ's keyed eviction degenerates back
    /// into the wholesale flush it is meant to replace.
    #[test]
    fn compute_changed_realizations_omits_realization_whose_input_cone_is_unmoved() {
        use crate::engine_build::compute_realization_upstream_values_hash_from_ops;

        let rid = reify_core::RealizationNodeId::new("E", 0);
        let cell = ValueCellId::new("E", "wa");
        let values = values_binding(&cell, 10.0);
        let ctx = crate::eval_ctx_with_meta(&values, &[], &NO_META);

        // Derive the "as of last execution" hash from the canonical fold
        // over the very same ctx, exactly as α's production write does.
        let probe = realization_graph_reading_cell(&rid, &cell, None);
        let stored = compute_realization_upstream_values_hash_from_ops(
            &probe.realizations.get(&rid).unwrap().operations,
            &ctx,
        );

        let graph = realization_graph_reading_cell(&rid, &cell, Some(stored));
        let changed = super::compute_changed_realizations(&graph.realizations, &graph, &ctx);

        assert!(
            changed.is_empty(),
            "an unmoved input cone must not be reported changed, got: {changed:?}"
        );
    }

    /// §11.2 case (b): the context moved, so the recomputed fold differs
    /// from the stored hash → the realization IS in the set.
    #[test]
    fn compute_changed_realizations_reports_realization_whose_input_cone_moved() {
        use crate::engine_build::compute_realization_upstream_values_hash_from_ops;

        let rid = reify_core::RealizationNodeId::new("E", 0);
        let cell = ValueCellId::new("E", "wa");

        // "Last execution" was at wa = 10.
        let old_values = values_binding(&cell, 10.0);
        let old_ctx = crate::eval_ctx_with_meta(&old_values, &[], &NO_META);
        let probe = realization_graph_reading_cell(&rid, &cell, None);
        let stored = compute_realization_upstream_values_hash_from_ops(
            &probe.realizations.get(&rid).unwrap().operations,
            &old_ctx,
        );

        // The edit moved wa to 20.
        let new_values = values_binding(&cell, 20.0);
        let new_ctx = crate::eval_ctx_with_meta(&new_values, &[], &NO_META);

        // Premise lock: the fold genuinely moves with the context. Without
        // this the test could pass for the wrong reason (e.g. a fold that
        // ignores its args would make EVERY realization look changed).
        let recomputed = compute_realization_upstream_values_hash_from_ops(
            &probe.realizations.get(&rid).unwrap().operations,
            &new_ctx,
        );
        assert_ne!(
            stored, recomputed,
            "premise: the input-cone fold must move when a ValueRef arg's value moves"
        );

        let graph = realization_graph_reading_cell(&rid, &cell, Some(stored));
        let changed = super::compute_changed_realizations(&graph.realizations, &graph, &new_ctx);

        assert_eq!(
            changed,
            HashSet::from([rid.clone()]),
            "a moved input cone must be reported changed"
        );
    }

    /// §11.2 case (c), sub-case 1: the prior entry EXISTS but its
    /// `input_cone_hash` is `None` — never executed, demand-pruned, or
    /// un-hydrated. Conservatively CHANGED.
    #[test]
    fn compute_changed_realizations_reports_realization_with_no_stored_hash() {
        let rid = reify_core::RealizationNodeId::new("E", 0);
        let cell = ValueCellId::new("E", "wa");
        let values = values_binding(&cell, 10.0);
        let ctx = crate::eval_ctx_with_meta(&values, &[], &NO_META);

        let graph = realization_graph_reading_cell(&rid, &cell, None);
        let changed = super::compute_changed_realizations(&graph.realizations, &graph, &ctx);

        assert_eq!(
            changed,
            HashSet::from([rid.clone()]),
            "a realization that has never executed (input_cone_hash == None) must be \
             conservatively reported changed (PRD §11.2)"
        );
    }

    /// §11.2 case (c), sub-case 2: the realization is present in
    /// `new_graph` but has NO prior entry at all — newly added by an
    /// `edit_source` recompile. Conservatively CHANGED.
    #[test]
    fn compute_changed_realizations_reports_realization_absent_from_prior_map() {
        use crate::engine_build::compute_realization_upstream_values_hash_from_ops;

        let rid = reify_core::RealizationNodeId::new("E", 0);
        let cell = ValueCellId::new("E", "wa");
        let values = values_binding(&cell, 10.0);
        let ctx = crate::eval_ctx_with_meta(&values, &[], &NO_META);

        // The new graph's node even carries a matching stored hash — the
        // point is that the PRIOR map is what is consulted, and it is empty.
        let probe = realization_graph_reading_cell(&rid, &cell, None);
        let stored = compute_realization_upstream_values_hash_from_ops(
            &probe.realizations.get(&rid).unwrap().operations,
            &ctx,
        );
        let new_graph = realization_graph_reading_cell(&rid, &cell, Some(stored));

        let empty_prior: PersistentMap<
            reify_core::RealizationNodeId,
            crate::graph::RealizationNodeData,
        > = PersistentMap::default();
        let changed = super::compute_changed_realizations(&empty_prior, &new_graph, &ctx);

        assert_eq!(
            changed,
            HashSet::from([rid.clone()]),
            "a realization with no entry in the PRIOR map (newly added by a recompile) \
             must be conservatively reported changed — the prior map, not the new \
             node's own field, is the comparison source"
        );
    }

    /// CHARACTERIZATION LOCK, not a behavioural assertion: the canonical
    /// input-cone fold is BLIND to a boolean-kind flip.
    ///
    /// `compute_realization_upstream_values_hash_from_ops` folds only
    /// `(arg_name, evaluated value)` pairs, and its match arm for a boolean is
    /// `CompiledGeometryOp::Boolean { .. } => &[]` in `engine_build.rs` — so
    /// the arg loop never runs and the op contributes NOTHING to the hash. No
    /// arm mixes in the op discriminant, the op kind, the op count, or the
    /// operand `GeomRef`s either. Two op vectors that differ only in a
    /// `BooleanOp::Union` vs `BooleanOp::Difference` therefore fold to the
    /// byte-identical 32-byte hash.
    ///
    /// This PASSES from the start. It is pinned as a first-class executable
    /// fact because it is the load-bearing premise for the `edit_source`
    /// carry-forward restriction: the input-cone fold cannot detect an
    /// ops-only change, so the carry-forward must NOT rely on "the recomputed
    /// fold will differ anyway" and must instead key on
    /// `RealizationNodeData::content_hash`, which sees the op IR.
    ///
    /// If this test ever FAILS, the fold has gained op-identity coverage and
    /// the `!changed_realizations.contains(rid)` skip in `edit_source` may be
    /// relaxed. Do NOT "fix" it by weakening the assertion — the failure is
    /// the signal.
    ///
    /// Exact byte equality over a deterministic XXH3 fold; no tolerance.
    #[test]
    fn input_cone_fold_is_blind_to_a_boolean_kind_flip() {
        use crate::engine_build::compute_realization_upstream_values_hash_from_ops;
        use reify_compiler::{BooleanOp, CompiledGeometryOp, GeomRef, PrimitiveKind};

        let cell = ValueCellId::new("E", "wa");
        let values = values_binding(&cell, 10.0);
        let ctx = crate::eval_ctx_with_meta(&values, &[], &NO_META);

        // Two boxes, then a boolean over them — the shape `compile_boolean`
        // emits (`left_ops ++ right_ops ++ [Boolean{op,left,right}]`,
        // geometry_boolean.rs:165-171).
        let ops_with = |op: BooleanOp| -> Vec<CompiledGeometryOp> {
            vec![
                CompiledGeometryOp::Primitive {
                    kind: PrimitiveKind::Box,
                    args: vec![(
                        "size_x".to_string(),
                        CompiledExpr::value_ref(cell.clone(), Type::dimensionless_scalar()),
                    )],
                },
                CompiledGeometryOp::Primitive {
                    kind: PrimitiveKind::Box,
                    args: vec![(
                        "size_x".to_string(),
                        CompiledExpr::value_ref(cell.clone(), Type::dimensionless_scalar()),
                    )],
                },
                CompiledGeometryOp::Boolean {
                    op,
                    // Identical operands on both sides: the ONLY difference
                    // between the two vectors is the `op` field itself.
                    left: GeomRef::Step(0),
                    right: GeomRef::Step(1),
                },
            ]
        };

        let union_hash =
            compute_realization_upstream_values_hash_from_ops(&ops_with(BooleanOp::Union), &ctx);
        let difference_hash = compute_realization_upstream_values_hash_from_ops(
            &ops_with(BooleanOp::Difference),
            &ctx,
        );

        assert_eq!(
            union_hash, difference_hash,
            "the input-cone fold must be blind to a union→difference flip — it folds \
             only (arg_name, value) pairs and matches `Boolean {{ .. }} => &[]`. If this \
             now DIFFERS the fold gained op-identity coverage; relax the edit_source \
             carry-forward skip rather than weakening this lock."
        );
    }
}
