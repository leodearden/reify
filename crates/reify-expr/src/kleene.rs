//! Kleene three-valued logic helpers — single source of truth for §9.2.3 of
//! `docs/reify-language-spec.md`.
//!
//! The three truth values are [`KBool::True`], [`KBool::False`], and
//! [`KBool::Undef`] (unknown/indeterminate).  The three operators implement the
//! truth tables specified in §9.2.3 exactly:
//!
//! | a     | b     | AND   | OR    | IMPLIES |
//! |-------|-------|-------|-------|---------|
//! | T     | T     | T     | T     | T       |
//! | T     | F     | F     | T     | F       |
//! | T     | U     | U     | T     | U       |
//! | F     | T     | F     | T     | T       |
//! | F     | F     | F     | F     | T       |
//! | F     | U     | F     | U     | T       |
//! | U     | T     | U     | T     | T       |
//! | U     | F     | F     | U     | U       |
//! | U     | U     | U     | U     | U       |
//!
//! | a     | NOT a |
//! |-------|-------|
//! | T     | F     |
//! | F     | T     |
//! | U     | U     |
//!
//! Use [`KBool::try_from`] to convert from a [`reify_types::Value`] (returns
//! `Err(())` for non-bool, non-undef variants so callers can preserve the
//! existing "type-error → `Value::Undef`" catch-all), and [`Value::from`] to
//! convert back.
//!
//! [`KleeneOp::left_absorbs`] is the home of the short-circuit rule: when the
//! left operand alone decides a connective, the right one need not be evaluated.

use reify_ir::{BinOp, Value};

/// A three-valued Kleene truth value.
///
/// Corresponds directly to the three logical states defined in
/// `docs/reify-language-spec.md` §9.2.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KBool {
    /// Definitely true.
    True,
    /// Definitely false.
    False,
    /// Unknown / indeterminate (maps to [`Value::Undef`]).
    Undef,
}

/// Kleene three-valued AND.
///
/// `False` is the absorbing element: `False ∧ x = False` for all `x`.
/// When neither operand is `False`, `Undef` propagates.
///
/// See `docs/reify-language-spec.md` §9.2.3.
pub fn kleene_and(a: KBool, b: KBool) -> KBool {
    match (a, b) {
        (KBool::False, _) | (_, KBool::False) => KBool::False,
        (KBool::True, KBool::True) => KBool::True,
        _ => KBool::Undef,
    }
}

/// Kleene three-valued OR.
///
/// `True` is the absorbing element: `True ∨ x = True` for all `x`.
/// When neither operand is `True`, `Undef` propagates.
///
/// See `docs/reify-language-spec.md` §9.2.3.
pub fn kleene_or(a: KBool, b: KBool) -> KBool {
    match (a, b) {
        (KBool::True, _) | (_, KBool::True) => KBool::True,
        (KBool::False, KBool::False) => KBool::False,
        _ => KBool::Undef,
    }
}

/// Kleene three-valued IMPLIES.
///
/// Defined as the closed form `¬a ∨ b` (de-Morgan identity), exactly
/// reproducing the §9.2.3 `a implies b` column:
///
/// - `False ⇒ anything = True`  (vacuous truth: `¬False = True` is absorbing for OR)
/// - `True ⇒ b = b`              (modus ponens: `¬True = False`, `False ∨ b = b`)
/// - `Undef ⇒ True = True`       (`¬Undef = Undef`, `Undef ∨ True = True`)
/// - `Undef ⇒ False = Undef`     (`¬Undef = Undef`, `Undef ∨ False = Undef`)
///
/// See `docs/reify-language-spec.md` §9.2.3.
pub fn kleene_implies(a: KBool, b: KBool) -> KBool {
    kleene_or(kleene_not(a), b)
}

/// Kleene three-valued NOT.
///
/// `¬True = False`, `¬False = True`, `¬Undef = Undef`.
///
/// See `docs/reify-language-spec.md` §9.2.3.
pub fn kleene_not(a: KBool) -> KBool {
    match a {
        KBool::True => KBool::False,
        KBool::False => KBool::True,
        KBool::Undef => KBool::Undef,
    }
}

/// A binary Kleene connective.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KleeneOp {
    And,
    Or,
    Implies,
}

impl KleeneOp {
    /// The connective's §9.2.3 truth table.
    pub fn apply(self, a: KBool, b: KBool) -> KBool {
        match self {
            KleeneOp::And => kleene_and(a, b),
            KleeneOp::Or => kleene_or(a, b),
            KleeneOp::Implies => kleene_implies(a, b),
        }
    }

    /// The result the left operand `lk` decides alone, whatever the right
    /// operand is; `None` when the right operand can still change it.
    ///
    /// `Some` is exactly when an evaluator may skip the right operand. Both
    /// eval paths (`eval_kleene` in `lib.rs`, `eval_dual_kleene` in
    /// `dual_eval.rs`) take their short-circuit from here. The rule is read
    /// off [`Self::apply`], so it cannot disagree with the truth table.
    pub fn left_absorbs(self, lk: KBool) -> Option<KBool> {
        let [first, rest @ ..] =
            [KBool::True, KBool::False, KBool::Undef].map(|r| self.apply(lk, r));
        rest.iter().all(|r| *r == first).then_some(first)
    }
}

impl TryFrom<BinOp> for KleeneOp {
    /// The operator that is not a Kleene connective.
    type Error = BinOp;

    fn try_from(op: BinOp) -> Result<Self, BinOp> {
        match op {
            BinOp::And => Ok(KleeneOp::And),
            BinOp::Or => Ok(KleeneOp::Or),
            BinOp::Implies => Ok(KleeneOp::Implies),
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Mod
            | BinOp::Pow
            | BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge => Err(op),
        }
    }
}

impl TryFrom<&Value> for KBool {
    type Error = ();

    /// Convert a [`Value`] to a [`KBool`].
    ///
    /// - `Bool(true)` → `Ok(True)`
    /// - `Bool(false)` → `Ok(False)`
    /// - `Undef` → `Ok(Undef)`
    /// - any other variant → `Err(())`
    fn try_from(v: &Value) -> Result<Self, ()> {
        match v {
            Value::Bool(true) => Ok(KBool::True),
            Value::Bool(false) => Ok(KBool::False),
            Value::Undef => Ok(KBool::Undef),
            _ => Err(()),
        }
    }
}

impl From<KBool> for Value {
    /// Convert a [`KBool`] back to a [`Value`].
    ///
    /// - `True` → `Value::Bool(true)`
    /// - `False` → `Value::Bool(false)`
    /// - `Undef` → `Value::Undef`
    fn from(k: KBool) -> Value {
        match k {
            KBool::True => Value::Bool(true),
            KBool::False => Value::Bool(false),
            KBool::Undef => Value::Undef,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // kleene_and: all 9 rows of the §9.2.3 truth table
    // -----------------------------------------------------------------------

    #[test]
    fn kleene_and_truth_table() {
        use KBool::*;
        // T ∧ T = T
        assert_eq!(kleene_and(True, True), True);
        // T ∧ F = F
        assert_eq!(kleene_and(True, False), False);
        // T ∧ U = U
        assert_eq!(kleene_and(True, Undef), Undef);
        // F ∧ T = F
        assert_eq!(kleene_and(False, True), False);
        // F ∧ F = F
        assert_eq!(kleene_and(False, False), False);
        // F ∧ U = F  (absorbing element)
        assert_eq!(kleene_and(False, Undef), False);
        // U ∧ T = U
        assert_eq!(kleene_and(Undef, True), Undef);
        // U ∧ F = F  (absorbing element)
        assert_eq!(kleene_and(Undef, False), False);
        // U ∧ U = U
        assert_eq!(kleene_and(Undef, Undef), Undef);
    }

    // -----------------------------------------------------------------------
    // kleene_or: all 9 rows of the §9.2.3 truth table
    // -----------------------------------------------------------------------

    #[test]
    fn kleene_or_truth_table() {
        use KBool::*;
        // T ∨ T = T
        assert_eq!(kleene_or(True, True), True);
        // T ∨ F = T
        assert_eq!(kleene_or(True, False), True);
        // T ∨ U = T  (absorbing element)
        assert_eq!(kleene_or(True, Undef), True);
        // F ∨ T = T
        assert_eq!(kleene_or(False, True), True);
        // F ∨ F = F
        assert_eq!(kleene_or(False, False), False);
        // F ∨ U = U
        assert_eq!(kleene_or(False, Undef), Undef);
        // U ∨ T = T  (absorbing element)
        assert_eq!(kleene_or(Undef, True), True);
        // U ∨ F = U
        assert_eq!(kleene_or(Undef, False), Undef);
        // U ∨ U = U
        assert_eq!(kleene_or(Undef, Undef), Undef);
    }

    // -----------------------------------------------------------------------
    // kleene_implies: all 9 rows of the §9.2.3 truth table (a ⇒ b)
    // -----------------------------------------------------------------------

    #[test]
    fn kleene_implies_truth_table() {
        use KBool::*;
        // T ⇒ T = T
        assert_eq!(kleene_implies(True, True), True);
        // T ⇒ F = F
        assert_eq!(kleene_implies(True, False), False);
        // T ⇒ U = U
        assert_eq!(kleene_implies(True, Undef), Undef);
        // F ⇒ T = T  (vacuous)
        assert_eq!(kleene_implies(False, True), True);
        // F ⇒ F = T  (vacuous)
        assert_eq!(kleene_implies(False, False), True);
        // F ⇒ U = T  (vacuous: ¬False = True is absorbing for OR)
        assert_eq!(kleene_implies(False, Undef), True);
        // U ⇒ T = T  (¬Undef = Undef, Undef ∨ True = True)
        assert_eq!(kleene_implies(Undef, True), True);
        // U ⇒ F = U  (¬Undef = Undef, Undef ∨ False = Undef)
        assert_eq!(kleene_implies(Undef, False), Undef);
        // U ⇒ U = U  (¬Undef = Undef, Undef ∨ Undef = Undef)
        assert_eq!(kleene_implies(Undef, Undef), Undef);
    }

    // -----------------------------------------------------------------------
    // kleene_not: all 3 rows
    // -----------------------------------------------------------------------

    #[test]
    fn kleene_not_truth_table() {
        use KBool::*;
        assert_eq!(kleene_not(True), False);
        assert_eq!(kleene_not(False), True);
        assert_eq!(kleene_not(Undef), Undef);
    }

    // -----------------------------------------------------------------------
    // TryFrom<&Value> for KBool
    // -----------------------------------------------------------------------

    #[test]
    fn try_from_value_bool_true() {
        let v = Value::Bool(true);
        assert_eq!(KBool::try_from(&v), Ok(KBool::True));
    }

    #[test]
    fn try_from_value_bool_false() {
        let v = Value::Bool(false);
        assert_eq!(KBool::try_from(&v), Ok(KBool::False));
    }

    #[test]
    fn try_from_value_undef() {
        let v = Value::Undef;
        assert_eq!(KBool::try_from(&v), Ok(KBool::Undef));
    }

    #[test]
    fn try_from_value_non_bool_is_err() {
        assert_eq!(KBool::try_from(&Value::Int(3)), Err(()));
        assert_eq!(KBool::try_from(&Value::Real(0.0)), Err(()));
    }

    // -----------------------------------------------------------------------
    // From<KBool> for Value
    // -----------------------------------------------------------------------

    #[test]
    fn from_kbool_into_value() {
        assert_eq!(Value::from(KBool::True), Value::Bool(true));
        assert_eq!(Value::from(KBool::False), Value::Bool(false));
        assert_eq!(Value::from(KBool::Undef), Value::Undef);
    }

    // -----------------------------------------------------------------------
    // KleeneOp: the connective, its truth table and its short-circuit rule
    // -----------------------------------------------------------------------

    const ALL_KBOOLS: [KBool; 3] = [KBool::True, KBool::False, KBool::Undef];
    const ALL_KLEENE_OPS: [KleeneOp; 3] = [KleeneOp::And, KleeneOp::Or, KleeneOp::Implies];

    #[test]
    fn kleene_op_try_from_binop_maps_exactly_the_connectives() {
        use reify_ir::BinOp;
        assert_eq!(KleeneOp::try_from(BinOp::And), Ok(KleeneOp::And));
        assert_eq!(KleeneOp::try_from(BinOp::Or), Ok(KleeneOp::Or));
        assert_eq!(KleeneOp::try_from(BinOp::Implies), Ok(KleeneOp::Implies));
        for op in [
            BinOp::Add,
            BinOp::Sub,
            BinOp::Mul,
            BinOp::Div,
            BinOp::Mod,
            BinOp::Pow,
            BinOp::Eq,
            BinOp::Ne,
            BinOp::Lt,
            BinOp::Le,
            BinOp::Gt,
            BinOp::Ge,
        ] {
            assert_eq!(
                KleeneOp::try_from(op),
                Err(op),
                "{op:?} is not a Kleene connective"
            );
        }
    }

    #[test]
    fn kleene_op_apply_matches_the_truth_tables() {
        for a in ALL_KBOOLS {
            for b in ALL_KBOOLS {
                assert_eq!(
                    KleeneOp::And.apply(a, b),
                    kleene_and(a, b),
                    "And({a:?},{b:?})"
                );
                assert_eq!(KleeneOp::Or.apply(a, b), kleene_or(a, b), "Or({a:?},{b:?})");
                assert_eq!(
                    KleeneOp::Implies.apply(a, b),
                    kleene_implies(a, b),
                    "Implies({a:?},{b:?})"
                );
            }
        }
    }

    #[test]
    fn left_absorbs_pins_the_short_circuit_rows() {
        use KBool::*;
        let rows = [
            (KleeneOp::And, False, Some(False)),
            (KleeneOp::And, True, None),
            (KleeneOp::And, Undef, None),
            (KleeneOp::Or, True, Some(True)),
            (KleeneOp::Or, False, None),
            (KleeneOp::Or, Undef, None),
            (KleeneOp::Implies, False, Some(True)),
            (KleeneOp::Implies, True, None),
            (KleeneOp::Implies, Undef, None),
        ];
        for (op, lk, expected) in rows {
            assert_eq!(op.left_absorbs(lk), expected, "{op:?}.left_absorbs({lk:?})");
        }
    }

    #[test]
    fn left_absorbs_never_changes_the_answer() {
        for op in ALL_KLEENE_OPS {
            for lk in ALL_KBOOLS {
                match op.left_absorbs(lk) {
                    Some(decided) => {
                        for r in ALL_KBOOLS {
                            assert_eq!(
                                op.apply(lk, r),
                                decided,
                                "{op:?}: left {lk:?} absorbs to {decided:?}, but right {r:?} gives a different answer"
                            );
                        }
                    }
                    None => {
                        let answers = ALL_KBOOLS.map(|r| op.apply(lk, r));
                        assert!(
                            answers.iter().any(|a| *a != answers[0]),
                            "{op:?}: left {lk:?} decides {:?} for every right operand, yet left_absorbs is None",
                            answers[0]
                        );
                    }
                }
            }
        }
    }
}
