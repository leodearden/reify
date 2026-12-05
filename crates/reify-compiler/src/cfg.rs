//! Cfg predicate evaluator for conditional-compilation (`#cfg(...)`) pragmas.
//!
//! This module provides these public items:
//! - [`CfgSet`] — the active compile-time configuration (flags, target, kv pairs).
//! - [`CfgSet::from_args`] and [`CfgArgError`] — the `key=value|flag` value
//!   grammar that builds a `CfgSet`, shared by `reify --cfg` and the LSP's
//!   `initializationOptions.cfg`.
//! - [`cfg_satisfied`] — a pure predicate: given a `#cfg(...)` pragma and an
//!   active `CfgSet`, returns `true` iff all args of the pragma are satisfied.

use std::collections::{BTreeMap, BTreeSet};

/// The active compile-time configuration used to evaluate `#cfg(...)` pragmas.
///
/// All three fields are optional/empty by default (see [`Default`]).
/// - `target`: the platform target string (e.g. `"linux"`, `"wasm"`). Set by a
///   `target=<value>` arg to [`CfgSet::from_args`], the one grammar home shared
///   by `reify --cfg` and the LSP's `initializationOptions.cfg`.
/// - `flags`: boolean feature flags (e.g. `--cfg linux`). A flag is either
///   present or absent.
/// - `kv`: arbitrary key→value pairs for non-`target` keys (e.g. `feature="x"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CfgSet {
    pub target: Option<String>,
    pub flags: BTreeSet<String>,
    pub kv: BTreeMap<String, String>,
}

impl CfgSet {
    /// The host-default active configuration: `target` is the compiling host's
    /// platform string (`std::env::consts::OS` — e.g. `"linux"`, `"macos"`,
    /// `"windows"`), with empty `flags` and `kv`.
    ///
    /// Per PRD §4 D-2, when no `--cfg target=` override is supplied the active
    /// target defaults to the host platform so `#cfg(target = "...")` import
    /// gating still fires. Shared by the `reify check` CLI driver (Task δ) and
    /// the GUI dirty-buffer compile path (which has no cfg selector in v1).
    pub fn host_default() -> Self {
        CfgSet {
            target: Some(std::env::consts::OS.to_string()),
            ..Default::default()
        }
    }

    /// Builds the active configuration from `key=value|flag` args, as
    /// `reify --cfg` takes them.
    ///
    /// Starts from [`CfgSet::host_default`] and applies each arg in order:
    /// - `target=<v>` overrides the target (an empty `<v>` is allowed);
    /// - any other `key=value` is inserted into `kv`;
    /// - an arg with no `=` is a bare flag inserted into `flags`.
    ///
    /// Per PRD §4 D-2, only an explicit `target=` changes the target, so a
    /// feature flag can never silently disable platform gating. An empty arg
    /// or an empty key rejects the whole set.
    pub fn from_args<I, S>(args: I) -> Result<CfgSet, CfgArgError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut cfg = Self::host_default();
        for arg in args {
            cfg.apply_arg(arg.as_ref())?;
        }
        Ok(cfg)
    }

    fn apply_arg(&mut self, arg: &str) -> Result<(), CfgArgError> {
        match arg.split_once('=') {
            None if arg.is_empty() => return Err(CfgArgError::Empty),
            None => {
                self.flags.insert(arg.to_string());
            }
            Some(("", _)) => {
                return Err(CfgArgError::EmptyKey {
                    arg: arg.to_string(),
                });
            }
            Some(("target", value)) => self.target = Some(value.to_string()),
            Some((key, value)) => {
                self.kv.insert(key.to_string(), value.to_string());
            }
        }
        Ok(())
    }
}

/// A `key=value|flag` arg that [`CfgSet::from_args`] refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CfgArgError {
    /// The arg is the empty string: neither a flag nor a `key=value`.
    Empty,
    /// The arg has the `=value` shape with nothing before the `=`.
    EmptyKey { arg: String },
}

impl std::fmt::Display for CfgArgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CfgArgError::Empty => write!(f, "value is empty"),
            CfgArgError::EmptyKey { arg } => write!(f, "value '{arg}' has an empty key"),
        }
    }
}

impl std::error::Error for CfgArgError {}

/// Returns `true` iff every arg in `pragma` is satisfied under `active`.
///
/// **Contract:**
/// - Pure function — no diagnostics emitted, no side effects.
/// - Name-agnostic — caller (Task γ) guarantees `pragma.name == "cfg"`.
/// - Multiple args are ANDed: all args must be satisfied.
/// - An empty arg list is vacuously `true` (`[].iter().all(...)` is true by
///   definition). Note: `#cfg()` is diagnosed by Task α; β is indifferent.
///
/// **Satisfiable arg shapes** (PRD §4 D-1):
/// - `Bare(Ident(flag))` — true iff `flag ∈ active.flags`.
/// - `KeyValue { key: "target", value: String(v) }` — true iff
///   `active.target == Some(v)`. Reads **only** `CfgSet.target`.
/// - `KeyValue { key, value: String(v) }` (key ≠ "target") — true iff
///   `active.kv.get(key) == Some(v)`. Reads **only** `CfgSet.kv`.
///
/// All other shapes are unsatisfiable (term evaluates to `false`) in v1.
pub fn cfg_satisfied(pragma: &reify_ast::Pragma, active: &CfgSet) -> bool {
    pragma.args.iter().all(|arg| arg_satisfied(arg, active))
}

/// Returns `true` iff all `#cfg(...)` predicates on `import` are satisfied by `cfg`.
///
/// An import with no `cfg_predicates` is vacuously satisfied (always followed).
/// Stacked `#cfg` pragmas are ANDed: all must be satisfied (PRD D-1).
///
/// This is the canonical import-gating predicate.
pub(crate) fn import_cfg_satisfied(import: &reify_ast::ImportDecl, cfg: &CfgSet) -> bool {
    import.cfg_predicates.iter().all(|p| cfg_satisfied(p, cfg))
}

/// Evaluates a single pragma arg against `active`.
///
/// **Satisfiable shapes** (v1):
/// - `Bare(Ident(flag))` → `active.flags.contains(flag)`
/// - `KeyValue { key: "target", value: String(v) }` → `active.target == Some(v)`
/// - `KeyValue { key, value: String(v) }` (key ≠ "target") → `active.kv[key] == v`
///
/// **Unsatisfiable** (term = `false`) for all other shapes:
/// KeyValue with Number/Bool/Quantity/Ident value; Bare with Number/String/Bool/Quantity value.
fn arg_satisfied(arg: &reify_ast::PragmaArg, active: &CfgSet) -> bool {
    use reify_ast::{PragmaArg, PragmaValue};
    match arg {
        PragmaArg::Bare(PragmaValue::Ident(flag)) => active.flags.contains(flag),
        PragmaArg::KeyValue {
            key,
            value: PragmaValue::String(v),
        } if key == "target" => active.target.as_deref() == Some(v.as_str()),
        PragmaArg::KeyValue {
            key,
            value: PragmaValue::String(v),
        } => active.kv.get(key).map(String::as_str) == Some(v.as_str()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reify_ast::{Pragma, PragmaArg, PragmaValue};
    use reify_core::SourceSpan;

    /// Build a `#cfg(args...)` pragma for tests.
    fn cfg_pragma(args: Vec<PragmaArg>) -> Pragma {
        Pragma {
            name: "cfg".into(),
            args,
            span: SourceSpan::empty(0),
        }
    }

    fn bare_ident(s: &str) -> PragmaArg {
        PragmaArg::Bare(PragmaValue::Ident(s.into()))
    }

    fn kv_string(key: &str, val: &str) -> PragmaArg {
        PragmaArg::KeyValue {
            key: key.into(),
            value: PragmaValue::String(val.into()),
        }
    }

    fn flags(fs: &[&str]) -> CfgSet {
        CfgSet {
            flags: fs.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn target(t: &str) -> CfgSet {
        CfgSet {
            target: Some(t.into()),
            ..Default::default()
        }
    }

    // -------------------------------------------------------------------------
    // Step 1: flag form (Bare Ident), AND-of-args, vacuous-true
    // -------------------------------------------------------------------------

    #[test]
    fn flag_present_is_true() {
        let p = cfg_pragma(vec![bare_ident("linux")]);
        assert!(cfg_satisfied(&p, &flags(&["linux"])));
    }

    #[test]
    fn flag_absent_is_false() {
        let p = cfg_pragma(vec![bare_ident("linux")]);
        assert!(!cfg_satisfied(&p, &flags(&[])));
    }

    #[test]
    fn two_bare_flags_anded_both_present() {
        let p = cfg_pragma(vec![bare_ident("linux"), bare_ident("x86_64")]);
        assert!(cfg_satisfied(&p, &flags(&["linux", "x86_64"])));
    }

    #[test]
    fn two_bare_flags_anded_one_absent() {
        // Only linux present, not x86_64 — AND must fail.
        let p = cfg_pragma(vec![bare_ident("linux"), bare_ident("x86_64")]);
        assert!(!cfg_satisfied(&p, &flags(&["linux"])));
    }

    #[test]
    fn empty_args_vacuously_true() {
        // #cfg() — no args — is vacuously satisfied regardless of active set.
        let p = cfg_pragma(vec![]);
        assert!(cfg_satisfied(&p, &CfgSet::default()));
    }

    // -------------------------------------------------------------------------
    // Step 3: target KeyValue resolves against CfgSet.target
    // -------------------------------------------------------------------------

    #[test]
    fn target_kv_matches_target_field() {
        let p = cfg_pragma(vec![kv_string("target", "linux")]);
        assert!(cfg_satisfied(&p, &target("linux")));
    }

    #[test]
    fn target_kv_wrong_target_value() {
        let p = cfg_pragma(vec![kv_string("target", "linux")]);
        assert!(!cfg_satisfied(&p, &target("wasm")));
    }

    #[test]
    fn target_kv_no_target_set() {
        let p = cfg_pragma(vec![kv_string("target", "linux")]);
        assert!(!cfg_satisfied(&p, &CfgSet::default()));
    }

    // -------------------------------------------------------------------------
    // Step 5: general (non-target) KeyValue → CfgSet.kv, strict separation
    // -------------------------------------------------------------------------

    fn kv_set(pairs: &[(&str, &str)]) -> CfgSet {
        CfgSet {
            kv: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn feature_kv_present_is_true() {
        let p = cfg_pragma(vec![kv_string("feature", "x")]);
        assert!(cfg_satisfied(&p, &kv_set(&[("feature", "x")])));
    }

    #[test]
    fn feature_kv_wrong_value() {
        let p = cfg_pragma(vec![kv_string("feature", "x")]);
        assert!(!cfg_satisfied(&p, &kv_set(&[("feature", "y")])));
    }

    #[test]
    fn feature_kv_absent_key() {
        let p = cfg_pragma(vec![kv_string("feature", "x")]);
        assert!(!cfg_satisfied(&p, &kv_set(&[])));
    }

    #[test]
    fn target_key_does_not_read_kv() {
        // target="linux" with CfgSet{target:None, kv:{target:"linux"}} → false
        // The target arg must NOT fall through to kv lookup.
        let p = cfg_pragma(vec![kv_string("target", "linux")]);
        let active = CfgSet {
            target: None,
            kv: [("target".into(), "linux".into())].into_iter().collect(),
            ..Default::default()
        };
        assert!(!cfg_satisfied(&p, &active));
    }

    #[test]
    fn non_target_key_does_not_read_target() {
        // feature="x" with CfgSet{target:Some("x"), kv:{}} → false
        // A non-target key must NOT read active.target.
        let p = cfg_pragma(vec![kv_string("feature", "x")]);
        let active = CfgSet {
            target: Some("x".into()),
            ..Default::default()
        };
        assert!(!cfg_satisfied(&p, &active));
    }

    #[test]
    fn empty_string_value_matches_empty_string_in_kv() {
        // feature="" against kv:{feature:""} → true (empty string is a valid match)
        let p = cfg_pragma(vec![kv_string("feature", "")]);
        assert!(cfg_satisfied(&p, &kv_set(&[("feature", "")])));
    }

    #[test]
    fn empty_string_value_absent_key_is_false() {
        // feature="" with kv:{} (absent key) → false (absent ≠ empty string)
        let p = cfg_pragma(vec![kv_string("feature", "")]);
        assert!(!cfg_satisfied(&p, &kv_set(&[])));
    }

    #[test]
    fn superset_active_does_not_cause_false_positive() {
        // Extra unrelated flags/kv entries in active set must not cause a false positive.
        // #cfg(linux) should be satisfied when flags⊃{linux, extra_flag} and kv has extras too.
        let p = cfg_pragma(vec![bare_ident("linux")]);
        let active = CfgSet {
            flags: ["linux".into(), "extra_flag".into()].into_iter().collect(),
            kv: [("unrelated".into(), "value".into())].into_iter().collect(),
            target: Some("wasm".into()),
        };
        assert!(cfg_satisfied(&p, &active));
    }

    // -------------------------------------------------------------------------
    // Step 7: degenerate/unsatisfiable shapes → false; mixed AND sanity
    // -------------------------------------------------------------------------

    #[test]
    fn kv_number_value_is_false() {
        // target = 42 (KeyValue with Number value) → unsatisfiable
        let p = cfg_pragma(vec![PragmaArg::KeyValue {
            key: "target".into(),
            value: PragmaValue::Number(42.0),
        }]);
        let active = CfgSet {
            target: Some("42".into()),
            ..Default::default()
        };
        assert!(!cfg_satisfied(&p, &active));
    }

    #[test]
    fn kv_bool_value_is_false() {
        // feature = true (KeyValue with Bool value) → unsatisfiable
        let p = cfg_pragma(vec![PragmaArg::KeyValue {
            key: "feature".into(),
            value: PragmaValue::Bool(true),
        }]);
        let active = kv_set(&[("feature", "true")]);
        assert!(!cfg_satisfied(&p, &active));
    }

    #[test]
    fn kv_quantity_value_is_false() {
        // k = 1m (KeyValue with Quantity value) → unsatisfiable
        let p = cfg_pragma(vec![PragmaArg::KeyValue {
            key: "k".into(),
            value: PragmaValue::Quantity {
                value: 1.0,
                unit: "m".into(),
            },
        }]);
        assert!(!cfg_satisfied(&p, &CfgSet::default()));
    }

    #[test]
    fn kv_ident_value_is_false() {
        // k = ident (KeyValue with Ident value) → unsatisfiable
        let p = cfg_pragma(vec![PragmaArg::KeyValue {
            key: "k".into(),
            value: PragmaValue::Ident("ident".into()),
        }]);
        assert!(!cfg_satisfied(&p, &CfgSet::default()));
    }

    #[test]
    fn bare_number_is_false() {
        let p = cfg_pragma(vec![PragmaArg::Bare(PragmaValue::Number(1.0))]);
        assert!(!cfg_satisfied(&p, &CfgSet::default()));
    }

    #[test]
    fn bare_string_is_false() {
        let p = cfg_pragma(vec![PragmaArg::Bare(PragmaValue::String("linux".into()))]);
        assert!(!cfg_satisfied(&p, &flags(&["linux"])));
    }

    #[test]
    fn bare_bool_is_false() {
        let p = cfg_pragma(vec![PragmaArg::Bare(PragmaValue::Bool(true))]);
        assert!(!cfg_satisfied(&p, &CfgSet::default()));
    }

    #[test]
    fn bare_quantity_is_false() {
        let p = cfg_pragma(vec![PragmaArg::Bare(PragmaValue::Quantity {
            value: 1.0,
            unit: "m".into(),
        })]);
        assert!(!cfg_satisfied(&p, &CfgSet::default()));
    }

    #[test]
    fn mixed_and_both_satisfied() {
        // #cfg(linux, target = "wasm") with flags:{linux}, target:Some("wasm") → true
        let p = cfg_pragma(vec![bare_ident("linux"), kv_string("target", "wasm")]);
        let active = CfgSet {
            flags: ["linux".into()].into_iter().collect(),
            target: Some("wasm".into()),
            ..Default::default()
        };
        assert!(cfg_satisfied(&p, &active));
    }

    #[test]
    fn mixed_and_flag_missing() {
        // #cfg(linux, target = "wasm") with flags:{}, target:Some("wasm") → false
        let p = cfg_pragma(vec![bare_ident("linux"), kv_string("target", "wasm")]);
        let active = CfgSet {
            target: Some("wasm".into()),
            ..Default::default()
        };
        assert!(!cfg_satisfied(&p, &active));
    }

    #[test]
    fn mixed_and_target_wrong() {
        // #cfg(linux, target = "wasm") with flags:{linux}, target:Some("linux") → false
        let p = cfg_pragma(vec![bare_ident("linux"), kv_string("target", "wasm")]);
        let active = CfgSet {
            flags: ["linux".into()].into_iter().collect(),
            target: Some("linux".into()),
            ..Default::default()
        };
        assert!(!cfg_satisfied(&p, &active));
    }

    // -------------------------------------------------------------------------
    // Task δ: CfgSet::host_default() — target defaults to the compiling host
    // platform (PRD §4 D-2); flags and kv start empty.
    // -------------------------------------------------------------------------

    #[test]
    fn host_default_target_is_host_os() {
        let cfg = CfgSet::host_default();
        assert_eq!(cfg.target, Some(std::env::consts::OS.to_string()));
        assert!(cfg.flags.is_empty(), "flags should start empty");
        assert!(cfg.kv.is_empty(), "kv should start empty");
    }

    // -------------------------------------------------------------------------
    // CfgSet::from_args — the `key=value|flag` grammar shared by `reify --cfg`
    // and the LSP's initializationOptions.cfg.
    // -------------------------------------------------------------------------

    const NO_ARGS: [&str; 0] = [];

    #[test]
    fn from_args_with_no_args_is_the_host_default() {
        assert_eq!(CfgSet::from_args(NO_ARGS), Ok(CfgSet::host_default()));
    }

    #[test]
    fn from_args_target_value_overrides_the_host_target() {
        let cfg = CfgSet::from_args(["target=wasm"]).expect("valid cfg");
        assert_eq!(cfg.target.as_deref(), Some("wasm"));
    }

    #[test]
    fn from_args_allows_an_explicit_empty_value() {
        let cfg = CfgSet::from_args(["target="]).expect("valid cfg");
        assert_eq!(cfg.target.as_deref(), Some(""));
    }

    #[test]
    fn from_args_bare_flag_keeps_the_host_target() {
        // PRD §4 D-2: a feature flag never silently disables platform gating.
        let cfg = CfgSet::from_args(["feat"]).expect("valid cfg");
        assert!(cfg.flags.contains("feat"));
        assert_eq!(cfg.target.as_deref(), Some(std::env::consts::OS));
    }

    #[test]
    fn from_args_non_target_key_value_lands_in_kv_and_keeps_the_host_target() {
        let cfg = CfgSet::from_args(["k=v"]).expect("valid cfg");
        assert_eq!(cfg.kv.get("k").map(String::as_str), Some("v"));
        assert_eq!(cfg.target.as_deref(), Some(std::env::consts::OS));
    }

    #[test]
    fn from_args_applies_args_in_order() {
        let cfg = CfgSet::from_args(["target=wasm", "target=linux"]).expect("valid cfg");
        assert_eq!(cfg.target.as_deref(), Some("linux"));
    }

    #[test]
    fn from_args_accepts_owned_strings() {
        let args = vec!["feat".to_string()];
        let cfg = CfgSet::from_args(&args).expect("valid cfg");
        assert!(cfg.flags.contains("feat"));
    }

    #[test]
    fn from_args_rejects_an_empty_arg() {
        assert_eq!(CfgSet::from_args([""]), Err(CfgArgError::Empty));
    }

    #[test]
    fn from_args_rejects_an_empty_key() {
        assert_eq!(
            CfgSet::from_args(["=v"]),
            Err(CfgArgError::EmptyKey {
                arg: "=v".to_string()
            }),
        );
    }

    #[test]
    fn cfg_arg_error_display_names_the_offending_value() {
        assert_eq!(CfgArgError::Empty.to_string(), "value is empty");
        assert_eq!(
            CfgArgError::EmptyKey {
                arg: "=v".to_string()
            }
            .to_string(),
            "value '=v' has an empty key",
        );
    }
}
