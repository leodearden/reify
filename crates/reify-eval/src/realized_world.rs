//! The realized world: how an evaluation answers a question about realized
//! geometry.
//!
//! The evaluator is kernel-free. When it meets a value that depends on
//! realized geometry (a feature's datum, a selector's geometry) it asks the
//! [`RealizedQueries`] attached to its context. A realization walk attaches a
//! [`RealizedWorld`]: the kernel and the tables the walk has produced, scoped
//! to one op compile or one cell evaluation, over the [`RealizedWalk`] its
//! driver keeps for the whole walk. [`resolve_realized`] answers every
//! question. It is keyed by evaluated values, never by an expression.
//!
//! This module names no `Engine` and imports only modules below the engine's
//! module cycle, so `geometry_ops` and the engine call down into it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use reify_core::identity::RealizationNodeId;
use reify_core::{ContentHash, Diagnostic, DiagnosticCode, SourceSpan};
use reify_expr::{RealizedAnswer, RealizedQueries};
use reify_ir::realized_query::{DatumMember, RealizedQueryKind, SelectorCoercion};
use reify_ir::value::{GeometryHandleRef, SelectorNode};
use reify_ir::{
    GeometryHandleId, GeometryKernel, KernelHandle, ReprKind, TopologyAttributeTable, UndefCause,
    Value,
};

use crate::sweep_classifier::SweptKindTable;

/// How one realization of this walk ended.
#[derive(Debug, Clone)]
enum RealizationOutcome {
    Succeeded(KernelHandle),
    Failed(UndefCause),
}

/// Why a handle has no kernel handle in this walk.
enum Unrealized {
    /// Its realization has not run.
    Awaiting,
    /// Its realization failed with this cause.
    Failed(UndefCause),
}

impl From<Unrealized> for RealizedAnswer {
    fn from(unrealized: Unrealized) -> Self {
        match unrealized {
            Unrealized::Awaiting => RealizedAnswer::AwaitingRealization,
            Unrealized::Failed(cause) => RealizedAnswer::Failed(cause),
        }
    }
}

/// Each realization's outcome in this walk, keyed by the identity a symbolic
/// handle carries: its realization and upstream-values hash.
#[derive(Debug, Default, Clone)]
pub(crate) struct RealizationOutcomes {
    by_identity: HashMap<(RealizationNodeId, [u8; 32]), RealizationOutcome>,
}

impl RealizationOutcomes {
    pub(crate) fn record_success(
        &mut self,
        realization: &RealizationNodeId,
        upstream_values_hash: [u8; 32],
        handle: KernelHandle,
    ) {
        self.by_identity.insert(
            (realization.clone(), upstream_values_hash),
            RealizationOutcome::Succeeded(handle),
        );
    }

    pub(crate) fn record_failure(
        &mut self,
        realization: &RealizationNodeId,
        upstream_values_hash: [u8; 32],
        cause: UndefCause,
    ) {
        self.by_identity.insert(
            (realization.clone(), upstream_values_hash),
            RealizationOutcome::Failed(cause),
        );
    }

    /// The kernel handle `target` denotes: its own when it carries one, else
    /// its realization's recorded handle. A realization that failed answers
    /// its cause; one that has not run awaits realization.
    fn kernel_handle_of(&self, target: &GeometryHandleRef) -> Result<GeometryHandleId, Unrealized> {
        if let Some(id) = target.kernel_handle {
            return Ok(id);
        }
        let identity = (target.realization_ref.clone(), target.upstream_values_hash);
        match self.by_identity.get(&identity) {
            Some(RealizationOutcome::Succeeded(handle)) => Ok(handle.id),
            Some(RealizationOutcome::Failed(cause)) => Err(Unrealized::Failed(cause.clone())),
            None => Err(Unrealized::Awaiting),
        }
    }

    /// `value` with every handle it embeds given its kernel handle.
    fn with_kernel_handles(&self, value: &Value) -> Result<Value, Unrealized> {
        match value {
            Value::GeometryHandle {
                realization_ref,
                upstream_values_hash,
                kernel_handle,
            } => {
                let target = GeometryHandleRef {
                    realization_ref: realization_ref.clone(),
                    upstream_values_hash: *upstream_values_hash,
                    kernel_handle: *kernel_handle,
                };
                Ok(Value::GeometryHandle {
                    kernel_handle: Some(self.kernel_handle_of(&target)?),
                    realization_ref: target.realization_ref,
                    upstream_values_hash: target.upstream_values_hash,
                })
            }
            Value::Selector(sv) => {
                let mut sv = sv.clone();
                self.patch_leaf_targets(&mut sv.node)?;
                Ok(Value::Selector(sv))
            }
            other => Ok(other.clone()),
        }
    }

    /// Give every leaf target its kernel handle. The kernel handle is not part
    /// of a selector's identity, so the selector's content hash still holds.
    fn patch_leaf_targets(&self, node: &mut SelectorNode) -> Result<(), Unrealized> {
        match node {
            SelectorNode::Leaf { target, .. } => {
                target.kernel_handle = Some(self.kernel_handle_of(target)?);
                Ok(())
            }
            SelectorNode::Union(children) | SelectorNode::Intersect(children) => children
                .iter_mut()
                .try_for_each(|child| self.patch_leaf_targets(&mut child.node)),
            SelectorNode::Difference(a, b) => {
                self.patch_leaf_targets(&mut a.node)?;
                self.patch_leaf_targets(&mut b.node)
            }
        }
    }
}

/// What makes two questions the same within a walk: the kind, each
/// argument's content, and the kernel handle of every handle an argument
/// embeds (content hashes leave kernel handles out).
#[derive(Clone, PartialEq, Eq, Hash)]
struct MemoKey {
    kind: RealizedQueryKind,
    arg_hashes: Vec<ContentHash>,
    kernel_handles: Vec<Option<GeometryHandleId>>,
}

impl MemoKey {
    fn new(kind: &RealizedQueryKind, args: &[Value]) -> Self {
        let mut kernel_handles = Vec::new();
        for arg in args {
            collect_kernel_handles(arg, &mut kernel_handles);
        }
        Self {
            kind: kind.clone(),
            arg_hashes: args.iter().map(Value::content_hash).collect(),
            kernel_handles,
        }
    }
}

/// The walk's memo (D8): the answers that succeeded, and the questions whose
/// failure was already reported, so a failing member reports once per walk.
#[derive(Default)]
pub(crate) struct RealizedMemo {
    successes: HashMap<MemoKey, Value>,
    reported_failures: HashSet<MemoKey>,
}

/// The state one realization walk shares across every world built in it.
/// A driver creates one per invocation, never one per engine: a nested build
/// keeps its own.
#[derive(Default)]
pub(crate) struct RealizedWalk {
    memo: RefCell<RealizedMemo>,
    outcomes: RefCell<RealizationOutcomes>,
}

impl RealizedWalk {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A walk that knows this walk's realization outcomes and has an empty
    /// memo. A world over it answers as one over this walk does, but what it
    /// reports or remembers never reaches this walk.
    pub(crate) fn scratch(&self) -> Self {
        Self {
            memo: RefCell::default(),
            outcomes: RefCell::new(self.outcomes.borrow().clone()),
        }
    }

    pub(crate) fn record_success(
        &self,
        realization: &RealizationNodeId,
        upstream_values_hash: [u8; 32],
        handle: KernelHandle,
    ) {
        self.outcomes
            .borrow_mut()
            .record_success(realization, upstream_values_hash, handle);
    }

    pub(crate) fn record_failure(
        &self,
        realization: &RealizationNodeId,
        upstream_values_hash: [u8; 32],
        cause: UndefCause,
    ) {
        self.outcomes
            .borrow_mut()
            .record_failure(realization, upstream_values_hash, cause);
    }
}

/// The realized state one op compile or one cell evaluation reads.
pub(crate) struct RealizedWorld<'w> {
    kernel: RefCell<&'w mut dyn GeometryKernel>,
    swept_kinds: &'w SweptKindTable,
    topology_attributes: &'w TopologyAttributeTable,
    /// The realized representations as of the template's start.
    realized_reprs: &'w HashMap<RealizationNodeId, ReprKind>,
    walk: &'w RealizedWalk,
    diagnostics: RefCell<Vec<Diagnostic>>,
    selection_failures: RefCell<Vec<Diagnostic>>,
}

impl<'w> RealizedWorld<'w> {
    pub(crate) fn new(
        kernel: &'w mut dyn GeometryKernel,
        swept_kinds: &'w SweptKindTable,
        topology_attributes: &'w TopologyAttributeTable,
        realized_reprs: &'w HashMap<RealizationNodeId, ReprKind>,
        walk: &'w RealizedWalk,
    ) -> Self {
        Self {
            kernel: RefCell::new(kernel),
            swept_kinds,
            topology_attributes,
            realized_reprs,
            walk,
            diagnostics: RefCell::new(Vec::new()),
            selection_failures: RefCell::new(Vec::new()),
        }
    }

    /// The diagnostics the world reported while answering, drained.
    pub(crate) fn take_diagnostics(&self) -> Vec<Diagnostic> {
        self.diagnostics.take()
    }

    /// Why selector coercions this world answered failed, where the repr gate
    /// gave the reason (`QueryNotSupportedOnRepr`), drained. The world reports
    /// no selector failure itself (D16): an op whose compile fails forwards
    /// these beside its own error.
    pub(crate) fn take_selection_failures(&self) -> Vec<Diagnostic> {
        self.selection_failures.take()
    }

    /// Remember `answer` in the walk's memo and report `diagnostics`, unless
    /// this walk already reported the same failure.
    fn remember(&self, key: MemoKey, answer: &RealizedAnswer, diagnostics: Vec<Diagnostic>) {
        let mut memo = self.walk.memo.borrow_mut();
        let first_report = match answer {
            RealizedAnswer::Value(value) => {
                memo.successes.insert(key, value.clone());
                true
            }
            RealizedAnswer::AwaitingRealization | RealizedAnswer::Failed(_) => {
                memo.reported_failures.insert(key)
            }
        };
        if first_report {
            self.diagnostics.borrow_mut().extend(diagnostics);
        }
    }
}

impl RealizedQueries for RealizedWorld<'_> {
    fn resolve(&self, kind: &RealizedQueryKind, args: &[Value]) -> RealizedAnswer {
        resolve_realized(kind, args, self)
    }
}

/// The one resolver: the answer to `kind` over the already-evaluated `args`.
///
/// Every handle an argument embeds is first given its kernel handle from the
/// walk; a receiver whose realization failed answers that failure, and one
/// whose realization has not run awaits realization.
pub(crate) fn resolve_realized(
    kind: &RealizedQueryKind,
    args: &[Value],
    world: &RealizedWorld<'_>,
) -> RealizedAnswer {
    let args = {
        let outcomes = world.walk.outcomes.borrow();
        match args
            .iter()
            .map(|arg| outcomes.with_kernel_handles(arg))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(args) => args,
            Err(unrealized) => return unrealized.into(),
        }
    };
    let key = MemoKey::new(kind, &args);
    if let Some(value) = world.walk.memo.borrow().successes.get(&key) {
        return RealizedAnswer::Value(value.clone());
    }
    let mut diagnostics = Vec::new();
    let answer = match kind {
        RealizedQueryKind::FeatureDatum(member) => {
            resolve_datum_member(*member, &args, world, &mut diagnostics)
        }
        RealizedQueryKind::SelectorGeometry(coercion) => {
            resolve_selector_geometry(*coercion, &args, world)
        }
    };
    world.remember(key, &answer, diagnostics);
    answer
}

/// A feature datum of a realized receiver: one handle, or a selector whose
/// sub-handles' datums are unioned.
fn resolve_datum_member(
    member: DatumMember,
    args: &[Value],
    world: &RealizedWorld<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> RealizedAnswer {
    let mut kernel = world.kernel.borrow_mut();
    let value = match args {
        [
            Value::GeometryHandle {
                kernel_handle: Some(id),
                ..
            },
        ] => resolve_feature_datum(*id, member, &mut **kernel, world.swept_kinds, diagnostics),
        [Value::Selector(sv)] => {
            eval_selector_feature_datum(sv, member, &mut **kernel, world.swept_kinds, diagnostics)
        }
        _ => Value::Undef,
    };
    if value.is_undef() {
        RealizedAnswer::Failed(datum_failure())
    } else {
        RealizedAnswer::Value(value)
    }
}

/// The geometry a selector selects on its realized target, coerced as asked.
///
/// What resolving it reports is never reported by the world: the value's
/// reader is the one reporter of a selector that does not resolve (D16), the
/// curated op arm or a later hydration rung. When it fails, the repr gate's
/// error is kept as the reason ([`RealizedWorld::take_selection_failures`]);
/// everything else is dropped. There is no fallback to all edges.
fn resolve_selector_geometry(
    coercion: SelectorCoercion,
    args: &[Value],
    world: &RealizedWorld<'_>,
) -> RealizedAnswer {
    let [Value::Selector(sv)] = args else {
        return RealizedAnswer::Failed(selector_failure());
    };
    let mut dropped = Vec::new();
    let list = {
        let mut kernel = world.kernel.borrow_mut();
        resolve_selector_value_to_list(
            sv,
            &mut **kernel,
            world.topology_attributes,
            world.realized_reprs,
            &mut dropped,
        )
    };
    let value = match (list, coercion) {
        (Some(Value::List(elems)), SelectorCoercion::List) => Value::List(elems),
        (Some(Value::List(elems)), SelectorCoercion::Single) => {
            unwrap_single_list(elems, &mut dropped)
        }
        (Some(Value::List(elems)), SelectorCoercion::Index(i)) => {
            index_selected_element(elems, i, &mut dropped)
        }
        _ => Value::Undef,
    };
    if value.is_undef() {
        world.selection_failures.borrow_mut().extend(
            dropped
                .into_iter()
                .filter(|d| d.code == Some(DiagnosticCode::QueryNotSupportedOnRepr)),
        );
        RealizedAnswer::Failed(selector_failure())
    } else {
        RealizedAnswer::Value(value)
    }
}

/// The cause a selector whose geometry did not resolve carries. The span is a
/// placeholder, as for [`datum_failure`].
fn selector_failure() -> UndefCause {
    UndefCause::OpContractFailed {
        code: DiagnosticCode::EvalUnresolved,
        span: SourceSpan::empty(0),
    }
}

/// The cause a datum member with no unique datum carries. The span is a
/// placeholder, as for every evaluator-recorded contract failure: the drain
/// that records the cause re-stamps it with the owning cell's span.
fn datum_failure() -> UndefCause {
    UndefCause::OpContractFailed {
        code: DiagnosticCode::FeatureDatumAmbiguous,
        span: SourceSpan::empty(0),
    }
}

/// Kernel-backed feature datum of one realized feature handle: the feature's
/// deduplicated datum bundle, from the analytic ∪ construction-history union
/// (the recovered `SweptKind` is looked up in `swept_kinds` by the handle),
/// refined to `member`. A unique datum is returned as its `Value`; a zero/many
/// group reports a select-a-subfeature
/// [`DiagnosticCode::FeatureDatumAmbiguous`] error and yields `Value::Undef`.
pub(crate) fn resolve_feature_datum(
    handle_id: GeometryHandleId,
    member: DatumMember,
    kernel: &mut dyn GeometryKernel,
    swept_kinds: &SweptKindTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> Value {
    let history = swept_kinds.lookup(handle_id);
    let bundle = crate::feature_datum::feature_datum_bundle(handle_id, kernel, history);
    crate::feature_datum::feature_datum_projection(&bundle, member.as_str(), diagnostics)
}

/// `true` iff `value` holds no `Undef` at any depth and every handle or
/// selector target it holds has a kernel handle (D7): the only values the
/// generic hydration rung writes.
pub(crate) fn is_realized_determined(value: &Value) -> bool {
    match value {
        Value::Undef => false,
        Value::GeometryHandle { kernel_handle, .. } => kernel_handle.is_some(),
        Value::Selector(sv) => {
            let mut realized = true;
            for_each_leaf_target(&sv.node, &mut |target| {
                realized &= target.kernel_handle.is_some();
            });
            realized
        }
        _ => {
            let mut determined = true;
            for_each_child(value, &mut |child| {
                determined &= is_realized_determined(child)
            });
            determined
        }
    }
}

fn collect_kernel_handles(value: &Value, out: &mut Vec<Option<GeometryHandleId>>) {
    match value {
        Value::GeometryHandle { kernel_handle, .. } => out.push(*kernel_handle),
        Value::Selector(sv) => for_each_leaf_target(&sv.node, &mut |target| {
            out.push(target.kernel_handle);
        }),
        _ => for_each_child(value, &mut |child| collect_kernel_handles(child, out)),
    }
}

fn for_each_leaf_target(node: &SelectorNode, visit: &mut dyn FnMut(&GeometryHandleRef)) {
    match node {
        SelectorNode::Leaf { target, .. } => visit(target),
        SelectorNode::Union(children) | SelectorNode::Intersect(children) => {
            for child in children {
                for_each_leaf_target(&child.node, visit);
            }
        }
        SelectorNode::Difference(a, b) => {
            for_each_leaf_target(&a.node, visit);
            for_each_leaf_target(&b.node, visit);
        }
    }
}

/// Visit the data values `value` directly holds. A lambda's body and captures
/// are code, not data, and are not visited.
fn for_each_child(value: &Value, visit: &mut dyn FnMut(&Value)) {
    match value {
        Value::Enum { payload, .. } => payload.iter().for_each(|(_, v)| visit(v)),
        Value::List(items) | Value::Tensor(items) | Value::Point(items) | Value::Vector(items) => {
            items.iter().for_each(visit)
        }
        Value::Set(items) => items.iter().for_each(visit),
        Value::Map(entries) => entries.iter().for_each(|(k, v)| {
            visit(k);
            visit(v);
        }),
        Value::Option(inner) => inner.iter().for_each(|v| visit(v)),
        Value::Frame { origin, basis } => {
            visit(origin);
            visit(basis);
        }
        Value::Transform {
            rotation,
            translation,
        } => {
            visit(rotation);
            visit(translation);
        }
        Value::Plane { origin, normal } => {
            visit(origin);
            visit(normal);
        }
        Value::Axis { origin, direction } => {
            visit(origin);
            visit(direction);
        }
        Value::BoundingBox { min, max } => {
            visit(min);
            visit(max);
        }
        Value::Range { lower, upper, .. } => lower.iter().chain(upper).for_each(|v| visit(v)),
        Value::Matrix(rows) => rows.iter().flatten().for_each(visit),
        Value::StructureInstance(data) => data.fields.iter().for_each(|(_, v)| visit(v)),
        Value::Bool(_)
        | Value::Int(_)
        | Value::Real(_)
        | Value::String(_)
        | Value::Scalar { .. }
        | Value::Field { .. }
        | Value::Lambda { .. }
        | Value::Complex { .. }
        | Value::Orientation { .. }
        | Value::Direction(_)
        | Value::SampledField(_)
        | Value::GeometryHandle { .. }
        | Value::AffineMap { .. }
        | Value::Selector(_)
        | Value::Feature(_)
        | Value::Undef => {}
    }
}

/// `single(..)`'s unwrap of a resolved selector list: the one element, or a
/// Warning and `Undef` for any other cardinality.
pub(crate) fn unwrap_single_list(
    mut elems: Vec<Value>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Value {
    if elems.len() == 1 {
        elems.remove(0)
    } else {
        diagnostics.push(Diagnostic::warning(format!(
            "single(...) expected exactly 1 element, got {}; cell left at Undef",
            elems.len()
        )));
        Value::Undef
    }
}

/// `selector[idx]` over a resolved selector list: the element, or a Warning
/// and `Undef` when `idx` is out of bounds.
pub(crate) fn index_selected_element(
    elems: Vec<Value>,
    idx: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Value {
    let len = elems.len();
    match elems.into_iter().nth(idx) {
        Some(v) => v,
        None => {
            diagnostics.push(Diagnostic::warning(format!(
                "selector index {idx} out of bounds (len {len}); cell left at Undef"
            )));
            Value::Undef
        }
    }
}

/// Routing outcome returned by `gate_query_capability` and [`route_capability`].
///
/// Maps directly to the downstream dispatcher choice:
/// - `Occt` → invoke the OCCT BRep kernel
/// - `Manifold` → invoke the Manifold Mesh kernel
/// - `Unsupported` → fail closed; the caller maps this to `None` so the cell
///   retains `Value::Undef` (the existing fall-through-is-preservation
///   contract invariant).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapabilityRoute {
    /// Route to the OCCT BRep kernel.
    Occt,
    /// Route to the Manifold Mesh kernel.
    Manifold,
    /// Query is unsupported for this repr; fail closed.
    ///
    /// The gate has already pushed a `Diagnostic::error` carrying
    /// [`reify_types::DiagnosticCode::QueryNotSupportedOnRepr`] onto the
    /// diagnostics vec.
    Unsupported,
}

/// Capability-gating decision + diagnostic helper (PRD §5.4).
///
/// Maps `(produced_repr, query.capability_kind())` to a [`CapabilityRoute`]:
///
/// | repr          | capability    | route       | diagnostic |
/// |---------------|---------------|-------------|------------|
/// | BRep          | BRepOnly      | Occt        | —          |
/// | BRep          | BRepAndMesh   | Occt        | —          |
/// | BRep          | MeshOnly      | Unsupported | Error      |
/// | Mesh          | MeshOnly      | Manifold    | —          |
/// | Mesh          | BRepAndMesh   | Manifold    | —          |
/// | Mesh          | BRepOnly      | Unsupported | Error      |
/// | Sdf/Voxel/VolumeMesh | any    | Unsupported | Error      |
///
/// # Fail-closed contract
///
/// Every `Unsupported` branch pushes exactly one
/// `Diagnostic::error(...).with_code(DiagnosticCode::QueryNotSupportedOnRepr)`
/// onto `diagnostics`, then returns `Unsupported`. The caller must map
/// `Unsupported` → `None` → `Value::Undef` (the existing fall-through-
/// is-preservation contract). This function never panics.
///
/// # Message text
///
/// The 'requires' clause is derived from the query's capability kind:
/// - `BRepOnly` → `'<name>' requires BRep representation; this geometry is realized as <repr>`
/// - `MeshOnly` → `'<name>' requires Mesh representation; this geometry is realized as <repr>`
/// - `BRepAndMesh` → `'<name>' requires BRep or Mesh representation; this geometry is realized as <repr>`
///
/// `query_display_name` is the user-written `.ri` helper name (e.g.
/// `"curvature"`, `"edge_length"`) — thread it like existing `&function.name`
/// callers. `produced_repr` is rendered via `{:?}` (`"Mesh"`, `"BRep"`, …).
///
/// # Exhaustiveness
///
/// The inner `match produced_repr` covers all five [`reify_types::ReprKind`]
/// variants explicitly (no `_` wildcard) so a future repr addition is a
/// compile error at this site.
/// Core `(QueryCapability, ReprKind)` → `CapabilityRoute` decision + diagnostic
/// push (task #4812, P0β refactor).
///
/// Shared by the geometry-query path (`geometry_ops::gate_query_capability`)
/// and the region-selector path ([`resolve_selector_value_to_list`]).  Pushes exactly one
/// `Diagnostic::error(...).with_code(QueryNotSupportedOnRepr)` on
/// `Unsupported`; the caller maps `Unsupported` → `Value::Undef`.
pub(crate) fn route_capability(
    capability: reify_ir::QueryCapability,
    produced_repr: reify_ir::ReprKind,
    query_display_name: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> CapabilityRoute {
    use reify_core::DiagnosticCode;
    use reify_ir::{QueryCapability, ReprKind};

    let requires_clause = match capability {
        QueryCapability::BRepOnly => "requires BRep representation",
        QueryCapability::MeshOnly => "requires Mesh representation",
        QueryCapability::BRepAndMesh => "requires BRep or Mesh representation",
    };

    let unsupported = |diagnostics: &mut Vec<Diagnostic>| {
        diagnostics.push(
            Diagnostic::error(format!(
                "'{query_display_name}' {requires_clause}; \
                 this geometry is realized as {produced_repr:?}"
            ))
            .with_code(DiagnosticCode::QueryNotSupportedOnRepr),
        );
        CapabilityRoute::Unsupported
    };

    match produced_repr {
        ReprKind::BRep => match capability {
            QueryCapability::BRepOnly | QueryCapability::BRepAndMesh => CapabilityRoute::Occt,
            QueryCapability::MeshOnly => unsupported(diagnostics),
        },
        ReprKind::Mesh => match capability {
            QueryCapability::MeshOnly | QueryCapability::BRepAndMesh => CapabilityRoute::Manifold,
            QueryCapability::BRepOnly => unsupported(diagnostics),
        },
        ReprKind::Sdf => unsupported(diagnostics),
        ReprKind::Voxel => unsupported(diagnostics),
        ReprKind::VolumeMesh => unsupported(diagnostics),
    }
}

/// Resolve a hydrated `Value::Selector` to its sub-handle ids via
/// [`crate::topology_selectors::resolve`], build a per-handle
/// [`crate::feature_datum::FeatureDatumBundle`] for each, union the four groups
/// across all handles, re-dedup the union at the confusion-floor tolerance
/// (so coaxial/coplanar/coincident datums from different sub-handles collapse to
/// one), and finally project via [`crate::feature_datum::feature_datum_projection`]
/// — the same select-one-or-diagnose refinement the `GeometryHandle` arm uses.
///
/// On `topology_selectors::resolve` returning `Err`, pushes a `Severity::Warning`
/// and returns `Value::Undef`, as [`resolve_selector_value_to_list`] does.
pub(crate) fn eval_selector_feature_datum(
    sv: &reify_ir::value::SelectorValue,
    member: DatumMember,
    kernel: &mut dyn reify_ir::GeometryKernel,
    swept_kinds: &crate::sweep_classifier::SweptKindTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> reify_ir::Value {
    // (a) Resolve the selector to a list of sub-handle ids.
    let ids = match crate::topology_selectors::resolve(sv, kernel, diagnostics) {
        Ok(ids) => ids,
        Err(err) => {
            diagnostics.push(Diagnostic::warning(format!(
                "feature→datum projection over selector: kernel error resolving selector: \
                 {err}; cell left at Undef"
            )));
            return reify_ir::Value::Undef;
        }
    };

    // (b) Union per-handle FeatureDatumBundles into one combined bundle.
    let mut combined = crate::feature_datum::FeatureDatumBundle::default();
    for id in ids {
        let b = crate::feature_datum::feature_datum_bundle(id, kernel, swept_kinds.lookup(id));
        combined.axes.extend(b.axes);
        combined.planes.extend(b.planes);
        combined.points.extend(b.points);
        combined.directions.extend(b.directions);
    }

    // (c) Re-dedup each group at the confusion-floor tolerance so N coaxial /
    // coplanar / coincident sub-handle datums collapse to one.
    //
    // V1 DESIGN NOTE — floor-only tolerance (deliberate):
    // `dedup_tolerance(0.0, 0.0)` uses the geometric confusion floor with no
    // per-sub-shape local modelling tolerance added.  The `Datum` carrier that
    // flows through `feature_datum_bundle` does not retain each sub-shape's
    // local lin_tol, so we cannot fold per-handle tolerances here without a
    // Datum API change.  For clean analytic primitives (all local tols at the
    // floor) this is equivalent to `max(local_tols)`, making it correct for the
    // v1 target.  A coarse/imprecise sub-shape whose local tol exceeds the
    // floor could in theory yield a spurious FeatureDatumAmbiguous where the
    // single-GeometryHandle arm would merge; that narrowing is accepted as a v1
    // limitation and documented here so future readers do not mistake it for a
    // bug.  Threading per-handle lin_tol into the cross-handle re-dedup (e.g.
    // fold the max of per-handle bundle lin_tols) would fix it at the cost of
    // a `FeatureDatumBundle::lin_tol` field — left to a follow-up if coarse
    // models are encountered in practice.
    let tol = crate::feature_datum::dedup_tolerance(0.0, 0.0);
    combined.axes = crate::feature_datum::dedup_datums(combined.axes, tol);
    combined.planes = crate::feature_datum::dedup_datums(combined.planes, tol);
    combined.points = crate::feature_datum::dedup_datums(combined.points, tol);
    combined.directions = crate::feature_datum::dedup_datums(combined.directions, tol);

    // (d) Project: unique → datum Value; zero/many → FeatureDatumAmbiguous + Undef.
    crate::feature_datum::feature_datum_projection(&combined, member.as_str(), diagnostics)
}

/// Resolve the selector `sv` via `topology_selectors::resolve`, and wrap the canonical-order handle ids as a
/// `Value::List` of `Value::GeometryHandle` sub-handles.
///
/// Returns `None` when the selector has no leaf target (so the caller skips
/// the cell); `Some(Value::Undef)` + a Warning when `resolve()` fails at the
/// kernel.
///
/// NOTE (sub-handle indexing): the resolved ids are enumerated by FILTERED
/// position, so a predicate leaf's `[i]` does not preserve the parent's canonical
/// TopExp index. For the call-site-transparent shapes in scope here — `All`-leaf
/// indexing (`faces(b)[i]`, filtered == canonical) and single-element
/// `single(predicate(...))` — filtered position equals the intended element.
/// Canonical-index recovery for multi-element predicate `[i]` is a follow-up.
pub(crate) fn resolve_selector_value_to_list(
    sv: &reify_ir::value::SelectorValue,
    kernel: &mut dyn reify_ir::GeometryKernel,
    table: &reify_ir::TopologyAttributeTable,
    realized_reprs: &HashMap<reify_core::identity::RealizationNodeId, reify_ir::ReprKind>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<reify_ir::Value> {
    // (1) Parent identity for sub-handle hashing: the (first) leaf target.
    let target = first_leaf_target(sv)?;
    let sub_kind = match sv.kind {
        reify_core::ty::SelectorKind::Face => crate::topology_selectors::SubKind::Face,
        reify_core::ty::SelectorKind::Edge => crate::topology_selectors::SubKind::Edge,
        reify_core::ty::SelectorKind::Body => crate::topology_selectors::SubKind::Solid,
        // Vertex sub-handles use the 0x04 domain byte (task 4368).
        reify_core::ty::SelectorKind::Vertex => crate::topology_selectors::SubKind::Vertex,
    };
    let parent_rr = target.realization_ref.clone();
    let parent_hash = target.upstream_values_hash;

    // (1b) Fail-closed capability gate (task #4812, P0β): if the selector has a
    // gated capability (region_query_capability returns Some) AND the body's
    // realized repr is known (present in realized_reprs), route through
    // route_capability. On Unsupported the gate already pushed a structured
    // QueryNotSupportedOnRepr Error — return Undef immediately without calling
    // the kernel. Named selectors return None from region_query_capability and
    // are un-gated (PRD §7). Unknown repr (absent from map) skips the gate
    // (fail-open: preserves today's behavior for symbolic/unrealized handles).
    //
    // P0β scope note (composite selectors): the gate keys on the FIRST-LEAF
    // target only (via `first_leaf_target` above, mirrored by
    // `region_query_capability`'s left-most walk). A Union/Intersect over
    // operands realized as different reprs is therefore gated on the first
    // leaf's repr alone — later operands with a non-supporting repr (e.g.
    // Sdf) would pass the gate and reach the kernel, where they fall back to
    // today's generic-error path. Full per-leaf gating for composite
    // mixed-repr selectors is out of scope for P0β (task #4812); the
    // foundational single-leaf signal covers the common single-body case.
    if let Some(cap) = crate::topology_selectors::region_query_capability(sv)
        && let Some(&repr) = realized_reprs.get(&target.realization_ref)
    {
        let display = crate::topology_selectors::region_selector_display_name(sv);
        if route_capability(cap, repr, &display, diagnostics) == CapabilityRoute::Unsupported {
            return Some(reify_ir::Value::Undef);
        }
    }

    // (2) Resolve via the single executor — the kernel-bearing query happens HERE,
    // not at construction (K2/BT7). `resolve_with_attributes` is the
    // table-threaded twin of `resolve` (task 4536): a `ByRole` leaf (e.g.
    // `mid_surface(body)`) filters the realized body's `TopologyAttributeTable`,
    // while every other leaf/composite behaves exactly as `resolve`.
    match crate::topology_selectors::resolve_with_attributes(sv, kernel, table, diagnostics) {
        Ok(ids) => {
            // task 4536: an attribute-role leaf (e.g. `mid_surface(body)`) that
            // matched NO entities means NO body in this design recorded that role
            // — the threaded table is build-global, so this is a per-DESIGN, not
            // a per-body, statement (see the SCOPE note on the `ByRole` arm in
            // topology_selectors.rs). The contract is `Value::Undef` + a
            // diagnostic in that case, NOT a silent empty list. Generic empty
            // selections (a `faces_by_area` window with no match, a ByRole leaf
            // nested in a 4119 composite, …) keep returning an empty
            // `Value::List`.
            if ids.is_empty()
                && let Some(role) = selector_is_attribute_role_leaf(sv)
            {
                // Role-GENERIC wording: phrased in terms of the matched `role`
                // (not a hardcoded "mid-surface"), because
                // `selector_is_attribute_role_leaf` admits ANY ByRole leaf, and
                // as a per-DESIGN claim ("no body in this design"), because the
                // build-global table spans every body in the build.
                diagnostics.push(Diagnostic::warning(format!(
                    "topology-attribute selector matched no entities with role \
                     {role:?}; no body in this design carries a {role:?} \
                     attribute; result undefined"
                )));
                return Some(reify_ir::Value::Undef);
            }
            // Task 4831 (P3β / PRD §3 D3 sub-case b): a provenance leaf
            // (`created_by_feature`/`split_by_feature`) that matched NO faces
            // means no recorded construction history names the queried
            // feature (e.g. imported geometry, or a feature that created/
            // split nothing) — same "never a silent empty" contract as the
            // ByRole branch above, sibling predicate since provenance leaves
            // carry a FeatureId, not a Role. Non-BRep reprs are already
            // fail-closed upstream by `region_query_capability` => BRepOnly
            // (step-4) via the `route_capability` gate above, so the two
            // branches are mutually exclusive — exactly one diagnostic fires.
            if ids.is_empty()
                && let Some(fid) = selector_is_provenance_leaf(sv)
            {
                diagnostics.push(Diagnostic::warning(format!(
                    "feature-provenance selector matched no faces for feature \
                     {fid}; result undefined"
                )));
                return Some(reify_ir::Value::Undef);
            }
            let elements = ids
                .into_iter()
                .enumerate()
                .map(|(i, id)| {
                    crate::topology_selectors::make_sub_handle(
                        &parent_rr,
                        &parent_hash,
                        sub_kind,
                        i as u32,
                        id,
                    )
                })
                .collect();
            Some(reify_ir::Value::List(elements))
        }
        Err(err) => {
            diagnostics.push(Diagnostic::warning(format!(
                "resolve_selector: kernel error resolving selector: {err}; cell left at Undef"
            )));
            Some(reify_ir::Value::Undef)
        }
    }
}

/// First `Leaf` target reached by a left-most walk of the selector tree — the
/// parent solid handle used for sub-handle identity. The 7 re-typed constructors
/// only build `Leaf` nodes; composites walk to their first child for robustness.
pub(crate) fn first_leaf_target(
    sv: &reify_ir::value::SelectorValue,
) -> Option<&reify_ir::value::GeometryHandleRef> {
    fn walk(node: &reify_ir::value::SelectorNode) -> Option<&reify_ir::value::GeometryHandleRef> {
        match node {
            reify_ir::value::SelectorNode::Leaf { target, .. } => Some(target),
            reify_ir::value::SelectorNode::Union(children)
            | reify_ir::value::SelectorNode::Intersect(children) => {
                children.first().and_then(|c| walk(&c.node))
            }
            reify_ir::value::SelectorNode::Difference(a, _) => walk(&a.node),
        }
    }
    walk(&sv.node)
}

/// Returns `Some(role)` iff `sv` is a single `ByRole(role)` leaf — i.e. a
/// `mid_surface(body)`-style attribute-role selector (task 4536).
///
/// Used by [`resolve_selector_value_to_list`] to distinguish a genuinely-empty role
/// match (no body in this design carries the matched role → the contract is
/// `Value::Undef` + a diagnostic) from a generic empty selection (e.g. a
/// `faces_by_area` window matching nothing → an empty `Value::List`). Composite
/// selectors (`Union`/`Intersect`/`Difference`) and every other leaf query
/// return `None`, so a ByRole leaf nested inside a 4119 composition still
/// follows the generic empty-list path rather than collapsing the whole
/// composition to `Undef`.
///
/// Role-GENERIC: returns whatever [`reify_ir::Role`] the leaf carries, not just
/// `MidSurfaceFace`. The empty→`Undef` contract it gates is per-DESIGN (the
/// `ByRole` resolution table is build-global), NOT per-body — see the SCOPE
/// note on the `ByRole` arm in `topology_selectors.rs`.
fn selector_is_attribute_role_leaf(sv: &reify_ir::value::SelectorValue) -> Option<reify_ir::Role> {
    match &sv.node {
        reify_ir::value::SelectorNode::Leaf {
            query: reify_ir::value::LeafQuery::ByRole(role),
            ..
        } => Some(*role),
        _ => None,
    }
}

/// Returns `Some(&fid)` iff `sv` is a single `CreatedByFeature(fid)` or
/// `SplitByFeature(fid)` leaf (task 4831, P3β / PRD §3 D3 sub-case b).
///
/// Sibling to [`selector_is_attribute_role_leaf`]: provenance leaves carry a
/// [`reify_ir::FeatureId`], not a [`reify_ir::Role`], so they need their own
/// predicate to gate the same "never a silent empty" empty→`Undef` contract
/// in [`resolve_selector_value_to_list`]. Composite selectors
/// (`Union`/`Intersect`/`Difference`) and every other leaf query return
/// `None`, so a provenance leaf nested inside a 4119 composition still
/// follows the generic empty-list path rather than collapsing the whole
/// composition to `Undef` — same non-collapsing discipline as the ByRole
/// sibling.
fn selector_is_provenance_leaf(
    sv: &reify_ir::value::SelectorValue,
) -> Option<&reify_ir::FeatureId> {
    match &sv.node {
        reify_ir::value::SelectorNode::Leaf {
            query:
                reify_ir::value::LeafQuery::CreatedByFeature(fid)
                | reify_ir::value::LeafQuery::SplitByFeature(fid),
            ..
        } => Some(fid),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
