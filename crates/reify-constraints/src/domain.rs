//! An auto param's feasible domain, below the solver: the per-auto carrier
//! every consumer reads ([`ParamDomain`], one per auto in a [`DomainTable`]),
//! the policy a composed box applies to an open side ([`StrictBound`]), and
//! the dimension-default box.
//!
//! The table has one producer, `solver::derive_domains`; this module holds the
//! types, their invariants and the projections each consumer reads, and
//! imports nothing from the solver layer.

use std::collections::HashSet;

use reify_core::{ConstraintNodeId, Diagnostic, DiagnosticCode, DimensionVector, Type};
use reify_ir::{AutoParam, Completeness, RankedSolveResult, SolveResult, Value, dimension_of};

/// What a composed box does with a side that is OPEN (`>`/`<`). One variant
/// per consumer; a closed side is used at its own value under every variant.
///
/// A policy is a SEARCH HINT: it decides whether a solve reaches a value
/// acceptance takes. Correctness is acceptance's (the solver's
/// `leaf_verdicts`, the checker's own exact comparison), which rejects a
/// landing on a strict bound whatever box the solve clamped into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StrictBound {
    /// SEED boxes: the bound's own value — a start point may sit on it.
    Kept,
    /// The general CLAMP box: the side is dropped, so the clamp edge is never
    /// the strict bound itself, a value acceptance rejects.
    Dropped,
    /// The γ CLAMP box: one representable value inside (`f64::next_up` on a low
    /// side, `f64::next_down` on a high side) — the closest value at which a
    /// direct `p OP c` / `c OP p` comparison holds, since the checker compares
    /// exactly, so the clamp edge is a value acceptance takes.
    ///
    /// That guarantee is exact for the DIRECT shape only. A rearranged shape
    /// (`p − k OP c`, `2·p OP c`, …) is directed-rounded by HC4, so an exact
    /// rearrangement stays exact; an inexact one is settled onto the leaf's own
    /// non-strict verdict (`LeafProbe::settled_edge`), but one step inside it
    /// is not guaranteed to satisfy the STRICT leaf (task #7959). Acceptance
    /// rejects such a landing rather than reporting it Solved.
    SteppedInside,
}

impl StrictBound {
    /// The value one side contributes to a composed box, or `None` when the
    /// side is dropped. `inward` moves a value one representable step into
    /// the interval from this side.
    pub(crate) fn side_value(self, side: Option<&Endpoint>, inward: fn(f64) -> f64) -> Option<f64> {
        match (side?, self) {
            (Endpoint::Closed { value, .. }, _)
            | (Endpoint::Open { value, .. }, StrictBound::Kept) => Some(*value),
            (Endpoint::Open { .. }, StrictBound::Dropped) => None,
            (Endpoint::Open { value, .. }, StrictBound::SteppedInside) => Some(inward(*value)),
        }
    }
}

/// The base box of an auto of type `ty`: the bound a solve falls back to on a
/// side no constraint bounds.
pub(crate) fn default_bounds_for(ty: &Type) -> (f64, f64) {
    let dim = dimension_of(ty);
    if dim == DimensionVector::LENGTH {
        (1e-6, 10.0) // 1 micron to 10 meters
    } else if dim == DimensionVector::ANGLE {
        (-std::f64::consts::TAU, std::f64::consts::TAU) // -2π to 2π
    } else {
        (-1e6, 1e6) // dimensionless or other
    }
}

/// What set one side of a domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BoundSource {
    /// A constraint of the model, read by the derivation.
    Constraint(ConstraintNodeId),
}

/// One side of a domain: closed (`>=`/`<=`) or open (`>`/`<`), with the source
/// that set it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Endpoint {
    Closed { value: f64, source: BoundSource },
    Open { value: f64, source: BoundSource },
}

impl Endpoint {
    pub(crate) fn value(&self) -> f64 {
        match self {
            Endpoint::Closed { value, .. } | Endpoint::Open { value, .. } => *value,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        matches!(self, Endpoint::Open { .. })
    }

    #[expect(dead_code, reason = "read once a second bound source exists")] // debt: task 5470
    pub(crate) fn source(&self) -> &BoundSource {
        match self {
            Endpoint::Closed { source, .. } | Endpoint::Open { source, .. } => source,
        }
    }
}

/// Whether an auto ranges over the reals or the integers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Integrality {
    Real,
    Integer,
}

impl Integrality {
    pub(crate) fn of(ty: &Type) -> Self {
        match ty {
            Type::Int => Integrality::Integer,
            _ => Integrality::Real,
        }
    }
}

/// Whether the integral `value` converts to an `i64` exactly:
/// `-2^63 <= value < 2^63`. `i64::MAX as f64` rounds up to `2^63`, which no
/// `i64` holds, so the range is half-open.
pub(crate) fn fits_i64(value: f64) -> bool {
    (i64::MIN as f64..i64::MAX as f64).contains(&value)
}

/// An explicit set of the values an auto may take: non-empty, free of
/// `Value::Undef`, and free of duplicates, in first-occurrence order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FiniteDomain {
    members: Vec<Value>,
}

/// Why a value list is not a [`FiniteDomain`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FiniteDomainError {
    Empty,
    UndefMember,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the explicit value-set slot; populated by the discrete domain channel"))] // debt: task 5470
impl FiniteDomain {
    pub(crate) fn new(members: Vec<Value>) -> Result<Self, FiniteDomainError> {
        if members.iter().any(|member| matches!(member, Value::Undef)) {
            return Err(FiniteDomainError::UndefMember);
        }
        let mut unique: Vec<Value> = Vec::with_capacity(members.len());
        for member in members {
            if !unique.contains(&member) {
                unique.push(member);
            }
        }
        if unique.is_empty() {
            return Err(FiniteDomainError::Empty);
        }
        Ok(Self { members: unique })
    }

    pub(crate) fn members(&self) -> &[Value] {
        &self.members
    }
}

/// The sides one auto has gathered so far: the accumulator every source of
/// sides is merged through, and the one home of the tie rule.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Sides {
    lo: Option<Endpoint>,
    hi: Option<Endpoint>,
}

impl Sides {
    /// Keep the tighter (larger) low side. On an exact value tie an open
    /// candidate replaces a closed side and never the reverse: `{p > c}` is a
    /// proper subset of `{p ≥ c}`.
    pub(crate) fn tighten_lo(&mut self, candidate: Endpoint) {
        if Self::tightens(self.lo.as_ref(), &candidate, |new, cur| new > cur) {
            self.lo = Some(candidate);
        }
    }

    /// Keep the tighter (smaller) high side, under the same tie rule as
    /// [`Sides::tighten_lo`].
    pub(crate) fn tighten_hi(&mut self, candidate: Endpoint) {
        if Self::tightens(self.hi.as_ref(), &candidate, |new, cur| new < cur) {
            self.hi = Some(candidate);
        }
    }

    fn tightens(
        current: Option<&Endpoint>,
        candidate: &Endpoint,
        inside: fn(f64, f64) -> bool,
    ) -> bool {
        current.is_none_or(|current| {
            inside(candidate.value(), current.value())
                || (candidate.value() == current.value()
                    && candidate.is_open()
                    && !current.is_open())
        })
    }

    pub(crate) fn lo(&self) -> Option<&Endpoint> {
        self.lo.as_ref()
    }

    pub(crate) fn hi(&self) -> Option<&Endpoint> {
        self.hi.as_ref()
    }
}

/// A proof that no point the solver would accept satisfies the constraints:
/// the constraint whose narrowing emptied the box. Produced by the domain
/// producer's contraction, whose relaxation is at least as loose as
/// acceptance, so an empty box is a proof; crossing sides alone are no such
/// proof (see [`ParamDomain`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refuted {
    narrowing: ConstraintNodeId,
}

impl Refuted {
    pub(crate) fn new(narrowing: ConstraintNodeId) -> Self {
        Self { narrowing }
    }

    #[cfg(test)]
    pub(crate) fn narrowing(&self) -> &ConstraintNodeId {
        &self.narrowing
    }

    /// The solve outcome a refutation is reported as: `Infeasible`, carrying
    /// one `ConstraintRefuted` error naming the narrowing constraint.
    pub(crate) fn into_solve_result(self) -> SolveResult {
        let narrowing = self.narrowing;
        SolveResult::Infeasible {
            diagnostics: vec![
                Diagnostic::error(Completeness::Refuted { narrowing }.describe())
                    .with_code(DiagnosticCode::ConstraintRefuted),
            ],
        }
    }

    /// [`Refuted::into_solve_result`] on the ranked carrier.
    pub(crate) fn into_ranked_result(self) -> RankedSolveResult {
        self.into_solve_result()
            .into_ranked_pass_through()
            .expect("a refutation is reported as Infeasible, never Solved")
    }
}

/// Why [`ParamDomain::int_range`] has no integer range to give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IntRangeRefusal {
    /// The auto is not integer-valued.
    NotInteger,
    /// A side is missing.
    Unbounded,
    /// A side is not a finite number.
    NonFinite,
    /// A side lies outside the `i64` range.
    OutOfI64,
    /// No integer lies between the sides.
    Empty,
}

/// One auto's feasible domain: its sides, each with the source that set it,
/// whether it is integer-valued, an optional explicit value set, and the base
/// box a missing side falls back to.
///
/// Sides that meet or cross are a DEGENERATE domain, not a refutation: the
/// producer refutes only what its contraction proves empty, relaxed by at
/// least acceptance, so any crossing left by then lies inside that
/// refutation's slack. `x >= 1mm ∧ x <= 1mm − 1e-13` is such a crossing: it
/// is not refuted, and since acceptance compares order rows exactly, no point
/// is accepted there either, so the solve reports it Infeasible
/// (`ConstraintUnsatisfiable`). A degenerate domain has no seed box, clamps to
/// the base box, holds no integer, and reports no default-bounded side.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParamDomain {
    lo: Option<Endpoint>,
    hi: Option<Endpoint>,
    integrality: Integrality,
    finite: Option<FiniteDomain>,
    base: (f64, f64),
}

impl ParamDomain {
    /// The domain of `param` bounded by `sides`.
    pub(crate) fn new(param: &AutoParam, sides: Sides) -> Self {
        let Sides { lo, hi } = sides;
        Self {
            lo,
            hi,
            integrality: Integrality::of(&param.param_type),
            finite: None,
            base: default_bounds_for(&param.param_type),
        }
    }

    pub(crate) fn lo(&self) -> Option<&Endpoint> {
        self.lo.as_ref()
    }

    pub(crate) fn hi(&self) -> Option<&Endpoint> {
        self.hi.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn integrality(&self) -> Integrality {
        self.integrality
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "the explicit value-set slot; populated by the discrete domain channel"))] // debt: task 5470
    pub(crate) fn finite(&self) -> Option<&FiniteDomain> {
        self.finite.as_ref()
    }

    /// The SEED box ([`StrictBound::Kept`]): the sides, each missing one taken
    /// from the base box. `None` when no side is known or the composition is
    /// not a finite `lo < hi` box.
    pub(crate) fn seed_box(&self) -> Option<(f64, f64)> {
        if self.lo.is_none() && self.hi.is_none() {
            return None;
        }
        self.composed(StrictBound::Kept)
    }

    /// The CLAMP box under `policy`, falling back to the base box WHOLESALE
    /// when the composition is not a finite `lo < hi` box.
    pub(crate) fn clamp_box(&self, policy: StrictBound) -> (f64, f64) {
        self.composed(policy).unwrap_or(self.base)
    }

    /// Each side mapped through `policy`, intersected with the base box.
    fn composed(&self, policy: StrictBound) -> Option<(f64, f64)> {
        let (base_lo, base_hi) = self.base;
        let lo = policy
            .side_value(self.lo.as_ref(), f64::next_up)
            .map_or(base_lo, |v| v.max(base_lo));
        let hi = policy
            .side_value(self.hi.as_ref(), f64::next_down)
            .map_or(base_hi, |v| v.min(base_hi));
        (lo.is_finite() && hi.is_finite() && lo < hi).then_some((lo, hi))
    }

    /// The inclusive integer range between the sides: a closed side rounds
    /// inward (`ceil` below, `floor` above), an open side `c` excludes `c`
    /// (`floor(c) + 1` below, `ceil(c) − 1` above). Uncapped: how large a
    /// range a consumer accepts is the consumer's budget.
    pub(crate) fn int_range(&self) -> Result<(i64, i64), IntRangeRefusal> {
        if self.integrality != Integrality::Integer {
            return Err(IntRangeRefusal::NotInteger);
        }
        let (Some(lo), Some(hi)) = (&self.lo, &self.hi) else {
            return Err(IntRangeRefusal::Unbounded);
        };
        let lo = match lo {
            Endpoint::Closed { value, .. } => value.ceil(),
            Endpoint::Open { value, .. } => value.floor() + 1.0,
        };
        let hi = match hi {
            Endpoint::Closed { value, .. } => value.floor(),
            Endpoint::Open { value, .. } => value.ceil() - 1.0,
        };
        if !lo.is_finite() || !hi.is_finite() {
            return Err(IntRangeRefusal::NonFinite);
        }
        if !fits_i64(lo) || !fits_i64(hi) {
            return Err(IntRangeRefusal::OutOfI64);
        }
        if lo > hi {
            return Err(IntRangeRefusal::Empty);
        }
        Ok((lo as i64, hi as i64))
    }

    /// The base-box value standing in for each MISSING side — the bound a
    /// solve over this domain falls back to where no source bounded it.
    pub(crate) fn default_bounded_sides(&self) -> DefaultBoundedSides {
        (
            self.lo.is_none().then_some(self.base.0),
            self.hi.is_none().then_some(self.base.1),
        )
    }
}

/// The base-box value standing in for each side no source bounded, `(lo, hi)`;
/// see [`ParamDomain::default_bounded_sides`].
pub(crate) type DefaultBoundedSides = (Option<f64>, Option<f64>);

/// One [`ParamDomain`] per auto param, in auto order, plus the derivation's
/// blind spots: the autos some constraint mentions but the derivation could
/// not read as a bound on them (esc-5711-3). A missing side of a blind-spot
/// auto is no evidence that the model left it unbounded.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DomainTable {
    domains: Vec<ParamDomain>,
    blind_spots: HashSet<usize>,
}

impl DomainTable {
    /// One domain per entry of `autos`, from the sides gathered for it.
    ///
    /// # Panics
    ///
    /// When `sides` does not hold exactly one entry per auto.
    pub(crate) fn new(autos: &[AutoParam], sides: Vec<Sides>, blind_spots: HashSet<usize>) -> Self {
        assert_eq!(
            autos.len(),
            sides.len(),
            "a domain table holds one entry per auto param"
        );
        let domains = autos
            .iter()
            .zip(sides)
            .map(|(param, sides)| ParamDomain::new(param, sides))
            .collect();
        Self {
            domains,
            blind_spots,
        }
    }

    /// The domain of the auto at index `i`.
    pub(crate) fn get(&self, i: usize) -> Option<&ParamDomain> {
        self.domains.get(i)
    }

    /// Each of `autos` paired with its domain, in auto order.
    ///
    /// # Panics
    ///
    /// When `autos` does not hold one entry per domain: `autos` must be the
    /// auto list this table was derived for, and pairing any other list would
    /// silently truncate to the shorter of the two.
    pub(crate) fn for_autos<'t>(
        &'t self,
        autos: &'t [AutoParam],
    ) -> impl Iterator<Item = (&'t AutoParam, &'t ParamDomain)> {
        assert_eq!(
            autos.len(),
            self.domains.len(),
            "a domain table holds one entry per auto param: {} autos paired with {} domains",
            autos.len(),
            self.domains.len(),
        );
        autos.iter().zip(&self.domains)
    }

    /// The autos the derivation could not read a bound from (abstention).
    #[cfg(test)]
    pub(crate) fn blind_spots(&self) -> &HashSet<usize> {
        &self.blind_spots
    }

    /// Every auto's [`ParamDomain::seed_box`], its base box where it has none.
    pub(crate) fn seed_boxes(&self) -> Vec<(f64, f64)> {
        self.domains
            .iter()
            .map(|domain| domain.seed_box().unwrap_or(domain.base))
            .collect()
    }

    /// Every auto's [`ParamDomain::clamp_box`] under `policy`.
    pub(crate) fn clamp_boxes(&self, policy: StrictBound) -> Vec<(f64, f64)> {
        self.domains
            .iter()
            .map(|domain| domain.clamp_box(policy))
            .collect()
    }

    /// This table with each auto's sides tightened by its entry in `extra`,
    /// under the [`Sides`] tie rule. An auto whose merged sides cross keeps NO
    /// sides: `extra` is a constraint set the solver built itself (the
    /// robustness floor), so a crossing is no refutation of the model, and
    /// dropping both sides makes its seed and clamp boxes fall back as an
    /// empty composition does. Blind spots carry over unchanged.
    ///
    /// # Panics
    ///
    /// When `extra` does not hold exactly one entry per auto.
    pub(crate) fn narrowed_by(&self, extra: &[Sides]) -> DomainTable {
        assert_eq!(
            self.domains.len(),
            extra.len(),
            "narrowing takes one set of sides per auto param"
        );
        let domains = self
            .domains
            .iter()
            .zip(extra)
            .map(|(domain, extra)| {
                let mut sides = Sides {
                    lo: domain.lo.clone(),
                    hi: domain.hi.clone(),
                };
                if let Some(lo) = extra.lo() {
                    sides.tighten_lo(lo.clone());
                }
                if let Some(hi) = extra.hi() {
                    sides.tighten_hi(hi.clone());
                }
                if let (Some(lo), Some(hi)) = (&sides.lo, &sides.hi)
                    && lo.value() > hi.value()
                {
                    sides = Sides::default();
                }
                ParamDomain {
                    lo: sides.lo,
                    hi: sides.hi,
                    ..domain.clone()
                }
            })
            .collect();
        DomainTable {
            domains,
            blind_spots: self.blind_spots.clone(),
        }
    }

    /// Every auto's base box, ignoring its sides.
    pub(crate) fn default_boxes(&self) -> Vec<(f64, f64)> {
        self.domains.iter().map(|domain| domain.base).collect()
    }

    /// The autos with a side no source bounded, each with
    /// [`ParamDomain::default_bounded_sides`]. A two-sided auto is omitted,
    /// and so is a blind spot: its missing side is no evidence (abstention).
    pub(crate) fn default_bounded_sides(&self) -> Vec<(usize, DefaultBoundedSides)> {
        self.domains
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.blind_spots.contains(i))
            .map(|(i, domain)| (i, domain.default_bounded_sides()))
            .filter(|(_, (lo, hi))| lo.is_some() || hi.is_some())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::f64::consts::TAU;

    use reify_core::{ConstraintNodeId, DiagnosticCode, DimensionVector, Type, ValueCellId};
    use reify_ir::{AutoParam, Completeness, SolveResult, Value};

    use super::{
        BoundSource, DomainTable, Endpoint, FiniteDomain, FiniteDomainError, IntRangeRefusal,
        Integrality, ParamDomain, Refuted, Sides, StrictBound, default_bounds_for,
    };

    const EVERY_POLICY: [StrictBound; 3] = [
        StrictBound::Kept,
        StrictBound::Dropped,
        StrictBound::SteppedInside,
    ];

    fn auto(param_type: Type) -> AutoParam {
        AutoParam {
            id: ValueCellId::new("Part", "p"),
            param_type,
            free: false,
        }
    }

    fn named_auto(name: &str) -> AutoParam {
        AutoParam {
            id: ValueCellId::new("Part", name),
            ..auto(Type::length())
        }
    }

    fn constraint(index: u32) -> ConstraintNodeId {
        ConstraintNodeId::new("Part", index)
    }

    fn closed(value: f64, index: u32) -> Endpoint {
        Endpoint::Closed {
            value,
            source: BoundSource::Constraint(constraint(index)),
        }
    }

    fn open(value: f64, index: u32) -> Endpoint {
        Endpoint::Open {
            value,
            source: BoundSource::Constraint(constraint(index)),
        }
    }

    fn sides(lo: Option<Endpoint>, hi: Option<Endpoint>) -> Sides {
        let mut sides = Sides::default();
        if let Some(lo) = lo {
            sides.tighten_lo(lo);
        }
        if let Some(hi) = hi {
            sides.tighten_hi(hi);
        }
        sides
    }

    fn domain(param_type: Type, lo: Option<Endpoint>, hi: Option<Endpoint>) -> ParamDomain {
        ParamDomain::new(&auto(param_type), sides(lo, hi))
    }

    fn real_domain(lo: Option<Endpoint>, hi: Option<Endpoint>) -> ParamDomain {
        domain(Type::dimensionless_scalar(), lo, hi)
    }

    fn int_domain(lo: Option<Endpoint>, hi: Option<Endpoint>) -> ParamDomain {
        domain(Type::Int, lo, hi)
    }

    // ---- StrictBound ----

    #[test]
    fn an_absent_side_contributes_nothing_under_every_policy() {
        for policy in EVERY_POLICY {
            assert_eq!(policy.side_value(None, f64::next_up), None, "{policy:?}");
        }
    }

    #[test]
    fn a_closed_side_contributes_its_own_value_under_every_policy() {
        for policy in EVERY_POLICY {
            assert_eq!(
                policy.side_value(Some(&closed(2.5, 0)), f64::next_up),
                Some(2.5),
                "{policy:?}"
            );
        }
    }

    #[test]
    fn an_open_side_is_kept_dropped_or_stepped_inside_by_policy() {
        let strict = open(2.5, 0);
        assert_eq!(
            StrictBound::Kept.side_value(Some(&strict), f64::next_up),
            Some(2.5)
        );
        assert_eq!(
            StrictBound::Dropped.side_value(Some(&strict), f64::next_up),
            None
        );
        assert_eq!(
            StrictBound::SteppedInside.side_value(Some(&strict), f64::next_up),
            Some(2.5_f64.next_up())
        );
        assert_eq!(
            StrictBound::SteppedInside.side_value(Some(&strict), f64::next_down),
            Some(2.5_f64.next_down())
        );
    }

    // ---- the dimension-default box ----

    #[test]
    fn an_unbounded_param_takes_its_dimension_default_box() {
        assert_eq!(default_bounds_for(&Type::length()), (1e-6, 10.0));
        assert_eq!(default_bounds_for(&Type::angle()), (-TAU, TAU));
        assert_eq!(
            default_bounds_for(&Type::dimensionless_scalar()),
            (-1e6, 1e6)
        );
        let mass = Type::Scalar {
            dimension: DimensionVector::MASS,
        };
        assert_eq!(default_bounds_for(&mass), (-1e6, 1e6));
    }

    // ---- Sides: the merge and its tie rule ----

    #[test]
    fn sides_keep_the_tightest_value_per_side() {
        let mut merged = Sides::default();
        for (value, index) in [(1.0, 0), (7.5, 1), (3.0, 2)] {
            merged.tighten_lo(closed(value, index));
        }
        for (value, index) in [(100.0, 3), (42.0, 4), (50.0, 5)] {
            merged.tighten_hi(closed(value, index));
        }
        assert_eq!(
            merged.lo(),
            Some(&closed(7.5, 1)),
            "the largest low side wins"
        );
        assert_eq!(
            merged.hi(),
            Some(&closed(42.0, 4)),
            "the smallest high side wins"
        );
    }

    /// `{p > c}` is a proper subset of `{p ≥ c}`, so on an exact value tie the
    /// open side is the tighter one, in either insertion order; a closed
    /// candidate never displaces an open side of the same value.
    #[test]
    fn sides_let_an_open_endpoint_win_an_exact_tie_in_either_order() {
        let mut open_first = Sides::default();
        open_first.tighten_lo(open(1.0, 0));
        open_first.tighten_lo(closed(1.0, 1));
        open_first.tighten_hi(open(4.0, 2));
        open_first.tighten_hi(closed(4.0, 3));
        assert_eq!(open_first.lo(), Some(&open(1.0, 0)));
        assert_eq!(open_first.hi(), Some(&open(4.0, 2)));

        let mut closed_first = Sides::default();
        closed_first.tighten_lo(closed(1.0, 1));
        closed_first.tighten_lo(open(1.0, 0));
        closed_first.tighten_hi(closed(4.0, 3));
        closed_first.tighten_hi(open(4.0, 2));
        assert_eq!(closed_first.lo(), Some(&open(1.0, 0)));
        assert_eq!(closed_first.hi(), Some(&open(4.0, 2)));
    }

    #[test]
    fn sides_keep_the_first_source_on_a_tie_of_the_same_kind() {
        let mut merged = Sides::default();
        merged.tighten_lo(closed(1.0, 0));
        merged.tighten_lo(closed(1.0, 1));
        assert_eq!(merged.lo(), Some(&closed(1.0, 0)));
    }

    // ---- ParamDomain::new: the refutation rule and integrality ----

    /// Crossing sides are left by the producer only inside the refutation's
    /// slack, so they are no proof: the domain is degenerate, and every
    /// projection falls back exactly as an empty composed box does.
    #[test]
    fn crossing_or_equal_sides_are_a_degenerate_domain_not_a_refutation() {
        let base = (1e-6, 10.0);
        for (lo, hi) in [
            (closed(0.005, 1), closed(0.003, 2)),
            (closed(0.005, 1), closed(0.005, 2)),
            (open(0.005, 1), open(0.005, 2)),
        ] {
            let degenerate = domain(Type::length(), Some(lo.clone()), Some(hi.clone()));
            assert_eq!(degenerate.lo(), Some(&lo), "the sides are kept as derived");
            assert_eq!(degenerate.hi(), Some(&hi));
            assert_eq!(degenerate.seed_box(), None, "{lo:?} / {hi:?}");
            for policy in EVERY_POLICY {
                assert_eq!(degenerate.clamp_box(policy), base, "{policy:?}");
            }
            assert_eq!(
                degenerate.default_bounded_sides(),
                (None, None),
                "both sides were bounded by the model"
            );
        }
        assert_eq!(
            int_domain(Some(closed(5.0, 1)), Some(closed(3.0, 2))).int_range(),
            Err(IntRangeRefusal::Empty)
        );
    }

    #[test]
    fn a_refutation_is_reported_as_constraint_refuted_naming_its_narrowing() {
        let refuted = Refuted::new(constraint(2));
        assert_eq!(refuted.narrowing(), &constraint(2));
        let SolveResult::Infeasible { diagnostics } = refuted.into_solve_result() else {
            panic!("a refutation must surface as SolveResult::Infeasible");
        };
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].code, Some(DiagnosticCode::ConstraintRefuted));
        assert_eq!(
            diagnostics[0].message,
            Completeness::Refuted {
                narrowing: constraint(2)
            }
            .describe()
        );
    }

    #[test]
    fn integrality_follows_the_declared_type() {
        assert_eq!(int_domain(None, None).integrality(), Integrality::Integer);
        assert_eq!(real_domain(None, None).integrality(), Integrality::Real);
        assert_eq!(
            domain(Type::length(), None, None).integrality(),
            Integrality::Real
        );
    }

    #[test]
    fn a_new_domain_carries_its_sides_and_no_finite_set() {
        let built = real_domain(Some(closed(1.0, 0)), Some(open(4.0, 1)));
        assert_eq!(built.lo(), Some(&closed(1.0, 0)));
        assert_eq!(built.hi(), Some(&open(4.0, 1)));
        assert_eq!(built.finite(), None);
    }

    // ---- seed_box: StrictBound::Kept ----

    #[test]
    fn seed_box_of_two_sides_is_their_values_open_ones_kept() {
        assert_eq!(
            real_domain(Some(closed(1.0, 0)), Some(closed(100.0, 1))).seed_box(),
            Some((1.0, 100.0))
        );
        assert_eq!(
            real_domain(Some(open(1.0, 0)), Some(open(4.0, 1))).seed_box(),
            Some((1.0, 4.0))
        );
    }

    #[test]
    fn seed_box_of_one_side_takes_the_base_box_on_the_other() {
        assert_eq!(
            real_domain(Some(closed(1.0, 0)), None).seed_box(),
            Some((1.0, 1e6))
        );
        assert_eq!(
            real_domain(None, Some(open(5.0, 0))).seed_box(),
            Some((-1e6, 5.0))
        );
    }

    #[test]
    fn seed_box_without_sides_or_with_an_empty_composition_is_none() {
        assert_eq!(real_domain(None, None).seed_box(), None, "no side");
        assert_eq!(
            real_domain(Some(closed(5.0, 0)), Some(closed(5.0, 1))).seed_box(),
            None,
            "the point box x >= 5 ∧ x <= 5 is not lo < hi"
        );
        assert_eq!(
            real_domain(Some(closed(2e6, 0)), None).seed_box(),
            None,
            "a low side above the base box's high end composes empty"
        );
    }

    // ---- clamp_box(StrictBound) ----

    #[test]
    fn clamp_box_applies_the_policy_to_an_open_side() {
        let base = (-1e6, 1e6);
        let low = real_domain(Some(open(1.0, 0)), None);
        assert_eq!(low.clamp_box(StrictBound::Kept), (1.0, base.1));
        assert_eq!(low.clamp_box(StrictBound::Dropped), base);
        assert_eq!(
            low.clamp_box(StrictBound::SteppedInside),
            (1.0_f64.next_up(), base.1)
        );

        let high = real_domain(None, Some(open(5.0, 0)));
        assert_eq!(high.clamp_box(StrictBound::Kept), (base.0, 5.0));
        assert_eq!(high.clamp_box(StrictBound::Dropped), base);
        assert_eq!(
            high.clamp_box(StrictBound::SteppedInside),
            (base.0, 5.0_f64.next_down())
        );
    }

    #[test]
    fn clamp_box_uses_a_closed_side_under_every_policy() {
        let bracket = real_domain(Some(closed(1.0, 0)), Some(closed(4.0, 1)));
        for policy in EVERY_POLICY {
            assert_eq!(bracket.clamp_box(policy), (1.0, 4.0), "{policy:?}");
        }
        for policy in EVERY_POLICY {
            assert_eq!(
                real_domain(None, None).clamp_box(policy),
                (-1e6, 1e6),
                "no side → the base box under {policy:?}"
            );
        }
    }

    #[test]
    fn clamp_box_falls_back_to_the_base_box_wholesale_when_empty_after_the_policy() {
        let one_ulp = real_domain(Some(open(1.0, 0)), Some(open(1.0_f64.next_up(), 1)));
        assert_eq!(
            one_ulp.clamp_box(StrictBound::Kept),
            (1.0, 1.0_f64.next_up()),
            "the raw one-ulp box is non-empty, so Kept uses it"
        );
        assert_eq!(
            one_ulp.clamp_box(StrictBound::SteppedInside),
            (-1e6, 1e6),
            "a box that inverts only after stepping inside falls back wholesale"
        );
    }

    // ---- every projection is a box `f64::clamp(lo, hi)` accepts ----

    fn assert_finite_and_ordered(label: &str, (lo, hi): (f64, f64)) {
        assert!(
            lo.is_finite() && hi.is_finite() && lo < hi,
            "{label}: ({lo}, {hi}) is not a finite lo < hi box"
        );
    }

    /// `build_simplex`, the cost's bound penalty and the final clamp each call
    /// `f64::clamp(lo, hi)` on a projected box, which panics on a NaN or
    /// inverted box: whatever sides the producer derives (NaN, ±inf, open or
    /// closed, crossing), every projection must be finite with lo < hi.
    #[test]
    fn every_box_projection_is_finite_and_ordered_whatever_the_sides() {
        let (nan, inf) = (f64::NAN, f64::INFINITY);
        let side_pairs = [
            (Some(closed(nan, 0)), None),
            (None, Some(open(nan, 1))),
            (Some(open(nan, 0)), Some(closed(nan, 1))),
            (Some(closed(nan, 0)), Some(closed(0.003, 1))),
            (Some(closed(inf, 0)), None),
            (None, Some(closed(-inf, 1))),
            (Some(open(-inf, 0)), Some(open(inf, 1))),
            (Some(closed(-inf, 0)), Some(closed(inf, 1))),
            (Some(open(inf, 0)), Some(open(-inf, 1))),
            (Some(open(0.001, 0)), Some(open(inf, 1))),
            (Some(closed(0.005, 0)), Some(closed(0.003, 1))),
            (Some(open(0.005, 0)), Some(open(0.003, 1))),
        ];
        let types = [Type::length(), Type::dimensionless_scalar(), Type::angle()];
        let mut autos = Vec::new();
        let mut table_sides = Vec::new();
        for param_type in &types {
            for (index, (lo, hi)) in side_pairs.iter().enumerate() {
                let label = format!("{param_type:?} {lo:?} / {hi:?}");
                let built = domain(param_type.clone(), lo.clone(), hi.clone());
                for policy in EVERY_POLICY {
                    assert_finite_and_ordered(
                        &format!("{label}: clamp_box({policy:?})"),
                        built.clamp_box(policy),
                    );
                }
                if let Some(seed) = built.seed_box() {
                    assert_finite_and_ordered(&format!("{label}: seed_box"), seed);
                }
                autos.push(AutoParam {
                    id: ValueCellId::new("Part", &format!("{param_type:?}_{index}")),
                    ..auto(param_type.clone())
                });
                table_sides.push(sides(lo.clone(), hi.clone()));
            }
        }

        let table = DomainTable::new(&autos, table_sides, HashSet::new());
        let nan_sides = vec![sides(Some(closed(nan, 2)), Some(open(nan, 3))); autos.len()];
        let narrowed = table.narrowed_by(&nan_sides);
        let mut projections = vec![
            ("seed_boxes".to_string(), table.seed_boxes()),
            ("default_boxes".to_string(), table.default_boxes()),
        ];
        for policy in EVERY_POLICY {
            projections.push((format!("clamp_boxes({policy:?})"), table.clamp_boxes(policy)));
            projections.push((
                format!("narrowed_by(NaN).clamp_boxes({policy:?})"),
                narrowed.clamp_boxes(policy),
            ));
        }
        for (projection, boxes) in projections {
            assert_eq!(boxes.len(), autos.len(), "{projection}: one box per auto");
            for (param, projected) in autos.iter().zip(boxes) {
                assert_finite_and_ordered(&format!("{projection} of {:?}", param.id), projected);
            }
        }
    }

    // ---- int_range: the one strict-to-integer rule ----

    #[test]
    fn int_range_rounds_each_side_inward() {
        assert_eq!(
            int_domain(Some(closed(2.0, 0)), Some(closed(6.0, 1))).int_range(),
            Ok((2, 6))
        );
        assert_eq!(
            int_domain(Some(open(1.0, 0)), Some(open(7.0, 1))).int_range(),
            Ok((2, 6)),
            "Open(c) is floor(c) + 1 below and ceil(c) − 1 above"
        );
        assert_eq!(
            int_domain(Some(closed(2.5, 0)), Some(closed(6.5, 1))).int_range(),
            Ok((3, 6))
        );
    }

    #[test]
    fn int_range_refuses_what_it_cannot_enumerate() {
        assert_eq!(
            int_domain(Some(open(2.0, 0)), Some(open(3.0, 1))).int_range(),
            Err(IntRangeRefusal::Empty),
            "2 < n < 3 holds no integer"
        );
        for (lo, hi) in [
            (Some(closed(2.0, 0)), None),
            (None, Some(closed(6.0, 1))),
            (None, None),
        ] {
            assert_eq!(
                int_domain(lo, hi).int_range(),
                Err(IntRangeRefusal::Unbounded)
            );
        }
        assert_eq!(
            real_domain(Some(closed(2.0, 0)), Some(closed(6.0, 1))).int_range(),
            Err(IntRangeRefusal::NotInteger)
        );
        assert_eq!(
            int_domain(Some(closed(0.0, 0)), Some(closed(1e19, 1))).int_range(),
            Err(IntRangeRefusal::OutOfI64)
        );
        assert_eq!(
            int_domain(Some(closed(f64::NEG_INFINITY, 0)), Some(closed(6.0, 1))).int_range(),
            Err(IntRangeRefusal::NonFinite)
        );
        let two_to_the_63 = i64::MAX as f64;
        assert_eq!(
            int_domain(
                Some(closed(two_to_the_63, 0)),
                Some(closed(two_to_the_63, 1))
            )
            .int_range(),
            Err(IntRangeRefusal::OutOfI64),
            "2^63 is no i64 (`i64::MAX as f64` rounds up to it), so it must not \
             saturate to i64::MAX"
        );
        let minus_two_to_the_63 = i64::MIN as f64;
        assert_eq!(
            int_domain(
                Some(closed(minus_two_to_the_63, 0)),
                Some(closed(minus_two_to_the_63, 1))
            )
            .int_range(),
            Ok((i64::MIN, i64::MIN)),
            "-2^63 is i64::MIN exactly"
        );
    }

    // ---- FiniteDomain ----

    #[test]
    fn a_finite_domain_is_non_empty_defined_and_deduplicated_in_order() {
        assert_eq!(FiniteDomain::new(vec![]), Err(FiniteDomainError::Empty));
        assert_eq!(
            FiniteDomain::new(vec![Value::Int(1), Value::Undef]),
            Err(FiniteDomainError::UndefMember)
        );
        let members = [3, 1, 3, 2, 1].map(Value::Int).to_vec();
        assert_eq!(
            FiniteDomain::new(members).expect("valid").members(),
            [3, 1, 2].map(Value::Int).as_slice()
        );
    }

    // ---- DomainTable ----

    #[test]
    fn the_table_projects_one_box_per_auto_in_auto_order() {
        let autos = [named_auto("a"), named_auto("b")];
        let table = DomainTable::new(
            &autos,
            vec![
                sides(Some(open(0.001, 0)), Some(closed(0.004, 1))),
                Sides::default(),
            ],
            HashSet::new(),
        );
        let base = (1e-6, 10.0);
        assert_eq!(table.seed_boxes(), vec![(0.001, 0.004), base]);
        assert_eq!(
            table.clamp_boxes(StrictBound::Dropped),
            vec![(base.0, 0.004), base]
        );
        assert_eq!(table.default_boxes(), vec![base, base]);
        assert_eq!(
            table.get(0).and_then(ParamDomain::lo),
            Some(&open(0.001, 0))
        );
        assert!(table.get(2).is_none(), "one entry per auto");
        let paired: Vec<_> = table
            .for_autos(&autos)
            .map(|(param, domain)| (&param.id, domain.lo()))
            .collect();
        assert_eq!(
            paired,
            vec![(&autos[0].id, Some(&open(0.001, 0))), (&autos[1].id, None)]
        );
    }

    /// A table pairs only with the auto list it was derived for: any other
    /// length would silently truncate the pairing, so it panics instead.
    #[test]
    #[should_panic(
        expected = "a domain table holds one entry per auto param: 1 autos paired with 2 domains"
    )]
    fn pairing_a_table_with_another_auto_list_panics() {
        let autos = [named_auto("a"), named_auto("b")];
        let table = DomainTable::new(&autos, vec![Sides::default(); 2], HashSet::new());
        let _ = table.for_autos(&autos[..1]).count();
    }

    /// The γ / #6692 determinedness evidence: a side no constraint bounded
    /// reports the base-box value the solve falls back to there; a two-sided
    /// auto and a blind-spot auto (abstention) report nothing. Strictness and
    /// the `free` filter are the caller's.
    #[test]
    fn default_bounded_sides_report_missing_sides_and_abstain_for_blind_spots() {
        let autos = [
            "two_sided",
            "missing_hi",
            "missing_lo",
            "unbounded",
            "blind",
        ]
        .map(named_auto);
        let table = DomainTable::new(
            &autos,
            vec![
                sides(Some(open(0.001, 0)), Some(open(0.004, 1))),
                sides(Some(open(0.001, 2)), None),
                sides(None, Some(closed(0.004, 3))),
                Sides::default(),
                Sides::default(),
            ],
            HashSet::from([4]),
        );

        assert_eq!(
            table.default_bounded_sides(),
            vec![
                (1, (None, Some(10.0))),
                (2, (Some(1e-6), None)),
                (3, (Some(1e-6), Some(10.0))),
            ]
        );
        assert_eq!(table.blind_spots(), &HashSet::from([4]));
    }
}
