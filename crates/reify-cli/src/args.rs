//! Parsing of `reify` subcommand arguments into typed values.

use std::process::ExitCode;

use reify_compiler::cfg::CfgSet;

use crate::help::{CFG_SYNOPSIS, DOC_USAGE};

/// One per-param binding parsed from a `--purpose` flag value.
///
/// `param` is the per-param name in the multi-pair form (`p:A`), or `None`
/// in the single-pair form (`name=entity`). `entity` is the structure ref.
#[derive(Debug, PartialEq)]
pub(crate) struct PurposeBinding {
    pub(crate) param: Option<String>,
    pub(crate) entity: String,
}

/// A single `--purpose <value>` activation: a purpose name and its bindings.
#[derive(Debug, PartialEq)]
pub(crate) struct PurposeActivation {
    pub(crate) name: String,
    pub(crate) bindings: Vec<PurposeBinding>,
}

/// Parse a `--purpose <value>` flag value.
///
/// Grammar:
/// - single-pair: `name=entity` → one binding `{ param: None, entity }`.
/// - multi-pair:  `name=p:A,q:B` → ordered bindings, each `{ param: Some(p), entity: A }`.
///
/// Errors on: missing `=`, empty name, empty binding list, empty segment
/// (e.g. trailing `,`), malformed `p:` / `:e` (empty side of `:`), or
/// multi-segment values where any segment lacks its `param:` name.
pub(crate) fn parse_purpose_flag(value: &str) -> Result<PurposeActivation, String> {
    let (name, rest) = value
        .split_once('=')
        .ok_or_else(|| format!("--purpose value '{}' is missing '='", value))?;
    if name.is_empty() {
        return Err(format!(
            "--purpose value '{}' has an empty purpose name",
            value
        ));
    }
    if rest.is_empty() {
        return Err(format!("--purpose value '{}' has no binding", value));
    }

    let mut bindings: Vec<PurposeBinding> = Vec::new();
    for segment in rest.split(',') {
        if segment.is_empty() {
            return Err(format!(
                "--purpose value '{}' has an empty binding segment",
                value
            ));
        }
        let binding = match segment.split_once(':') {
            Some((param, entity)) => {
                if param.is_empty() || entity.is_empty() {
                    return Err(format!(
                        "--purpose value '{}' has a malformed binding segment '{}'",
                        value, segment
                    ));
                }
                PurposeBinding {
                    param: Some(param.to_string()),
                    entity: entity.to_string(),
                }
            }
            None => PurposeBinding {
                param: None,
                entity: segment.to_string(),
            },
        };
        bindings.push(binding);
    }

    // Multi-binding values must use named bindings (per-param `p:E` form) so
    // each binding knows which purpose param it targets. Allowing
    // `name=A,B` would silently rely on positional order against a
    // user-declared param list, which is too brittle.
    if bindings.len() >= 2 && bindings.iter().any(|b| b.param.is_none()) {
        return Err(format!(
            "--purpose value '{}' has multiple bindings but at least one is missing its 'param:' name",
            value
        ));
    }

    Ok(PurposeActivation {
        name: name.to_string(),
        bindings,
    })
}

/// The `--cfg` argv grammar: `--cfg` is repeatable, position-free, and always
/// consumes the next token as its value. The inline `--cfg=<v>` spelling is
/// refused rather than passed through, so no command can mistake it for an
/// ignorable flag. Returns the active [`CfgSet`] and the remaining args in order.
fn split_cfg_args(args: &[String]) -> Result<(CfgSet, Vec<String>), String> {
    let mut values: Vec<String> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        if token == "--cfg" {
            let value = tokens.next().ok_or("--cfg requires a value")?;
            values.push(value.clone());
        } else if token.starts_with("--cfg=") {
            return Err(format!(
                "--cfg takes its value as the next argument (`{CFG_SYNOPSIS}`), got '{token}'"
            ));
        } else {
            rest.push(token.clone());
        }
    }
    let cfg = CfgSet::from_args(&values).map_err(|e| format!("--cfg {e}"))?;
    Ok((cfg, rest))
}

/// The single entry point to the `--cfg` argv grammar for every
/// program-compiling subcommand: extracts the `--cfg` pairs via
/// [`split_cfg_args`]. On a malformed `--cfg` it prints the `Error:` line and
/// then `usage` to stderr and returns `Err(ExitCode::FAILURE)`, which callers
/// `return` directly (the [`parse_single_file_arg`] contract).
pub(crate) fn split_cfg_args_or_usage(
    args: &[String],
    usage: &str,
) -> Result<(CfgSet, Vec<String>), ExitCode> {
    split_cfg_args(args).map_err(|e| {
        eprintln!("Error: {e}");
        eprintln!("{usage}");
        ExitCode::FAILURE
    })
}

/// Parse a single required file-path positional, rejecting unknown `--`-prefixed flags
/// and extra positionals.  Every error prints `usage` to stderr before returning
/// `Err(ExitCode::FAILURE)` — callers can `return` the `Err` value directly.
///
/// The path is returned as an owned [`String`] so it safely outlives the argument slice.
///
/// For subcommands that take one file and no flags of their own.  Commands with
/// their own optional flags (e.g. `cmd_eval` with `--explain-undef`) extract those flags
/// first, then delegate the remainder to this helper or handle the tail themselves.
pub(crate) fn parse_single_file_arg(args: &[String], cmd: &str, usage: &str) -> Result<String, ExitCode> {
    let mut file_path: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with("--") => {
                eprintln!("Error: unknown flag for `{}`: {}", cmd, flag);
                eprintln!("{}", usage);
                return Err(ExitCode::FAILURE);
            }
            path => {
                if file_path.is_some() {
                    eprintln!("Error: unexpected extra positional argument: {}", path);
                    eprintln!("{}", usage);
                    return Err(ExitCode::FAILURE);
                }
                file_path = Some(path.to_string());
            }
        }
    }
    match file_path {
        Some(path) => Ok(path),
        None => {
            eprintln!("{}", usage);
            Err(ExitCode::FAILURE)
        }
    }
}

/// Report a `reify doc` usage error: the `Error:` line naming the guard, then
/// the [`DOC_USAGE`] banner that tells it apart from a genuine exit-1 failure.
pub(crate) fn doc_usage_error(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("Error: {msg}");
    eprintln!("{DOC_USAGE}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_purpose_flag_accepts_single_pair() {
        // `name=entity` is the single-binding form: one binding with no
        // per-param name and the entity as the structure ref.
        let activation =
            parse_purpose_flag("mfg_ready=Bracket").expect("single-pair form should parse");
        assert_eq!(activation.name, "mfg_ready");
        assert_eq!(activation.bindings.len(), 1);
        assert_eq!(activation.bindings[0].param, None);
        assert_eq!(activation.bindings[0].entity, "Bracket");
    }

    #[test]
    fn parse_purpose_flag_accepts_multi_pair_named_bindings() {
        // `name=p:A,q:B` is the multi-pair form: ordered, each segment carries
        // its per-param name.
        let activation = parse_purpose_flag("fits_within=part:A,envelope:B")
            .expect("multi-pair form should parse");
        assert_eq!(activation.name, "fits_within");
        assert_eq!(activation.bindings.len(), 2);
        assert_eq!(activation.bindings[0].param.as_deref(), Some("part"));
        assert_eq!(activation.bindings[0].entity, "A");
        assert_eq!(activation.bindings[1].param.as_deref(), Some("envelope"));
        assert_eq!(activation.bindings[1].entity, "B");
    }

    #[test]
    fn parse_purpose_flag_rejects_malformed_values() {
        // Missing `=` — no purpose name vs. binding-list separator.
        assert!(parse_purpose_flag("noequals").is_err());
        // Empty purpose name.
        assert!(parse_purpose_flag("=Bracket").is_err());
        // Empty binding list.
        assert!(parse_purpose_flag("mfg_ready=").is_err());
        // Trailing empty segment after a comma (`p=a,`).
        assert!(parse_purpose_flag("p=a,").is_err());
    }

    fn strings(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn split_cfg_args_extracts_repeated_cfg_pairs_and_keeps_the_rest_in_order() {
        let args = strings(&[
            "--verbose",
            "--cfg",
            "target=wasm",
            "f.ri",
            "--cfg",
            "feat",
            "-o",
            "out.step",
        ]);
        let (cfg, rest) = split_cfg_args(&args).expect("valid --cfg pairs");
        assert_eq!(cfg.target.as_deref(), Some("wasm"));
        assert!(cfg.flags.contains("feat"));
        assert_eq!(rest, strings(&["--verbose", "f.ri", "-o", "out.step"]));
    }

    #[test]
    fn split_cfg_args_without_cfg_is_host_default_and_identity() {
        let args = strings(&["f.ri", "--strict"]);
        let (cfg, rest) = split_cfg_args(&args).expect("no --cfg is valid");
        assert_eq!(cfg, CfgSet::host_default());
        assert_eq!(rest, args);
    }

    #[test]
    fn split_cfg_args_rejects_a_trailing_cfg_without_value() {
        let err = split_cfg_args(&strings(&["f.ri", "--cfg"])).expect_err("dangling --cfg");
        assert!(err.contains("--cfg requires a value"), "got: {err}");
    }

    #[test]
    fn split_cfg_args_propagates_a_malformed_value() {
        let err = split_cfg_args(&strings(&["--cfg", "=bad", "f.ri"])).expect_err("empty key");
        assert!(err.contains("empty key"), "got: {err}");
    }

    #[test]
    fn split_cfg_args_takes_the_next_token_as_the_value_even_when_flag_shaped() {
        let (cfg, rest) =
            split_cfg_args(&strings(&["--cfg", "--strict", "f.ri"])).expect("flag-shaped value");
        assert!(cfg.flags.contains("--strict"));
        assert_eq!(rest, strings(&["f.ri"]));
    }

    #[test]
    fn split_cfg_args_refuses_the_inline_equals_spelling() {
        for token in ["--cfg=target=wasm", "--cfg="] {
            let err = split_cfg_args(&strings(&[token, "f.ri"])).expect_err("inline --cfg=");
            assert!(err.contains("next argument"), "{token}: got: {err}");
            assert!(
                err.contains(CFG_SYNOPSIS),
                "{token}: the refusal must name the spelling `--help` documents, got: {err}"
            );
        }
    }

    #[test]
    fn split_cfg_args_or_usage_maps_a_grammar_error_to_failure() {
        assert_eq!(
            split_cfg_args_or_usage(&strings(&["f.ri", "--cfg"]), "usage").err(),
            Some(ExitCode::FAILURE),
        );
        let (cfg, rest) = split_cfg_args_or_usage(&strings(&["--cfg", "feat", "f.ri"]), "usage")
            .expect("valid --cfg");
        assert!(cfg.flags.contains("feat"));
        assert_eq!(rest, strings(&["f.ri"]));
    }

    #[test]
    fn parse_single_file_arg_returns_the_lone_positional() {
        assert_eq!(
            parse_single_file_arg(&strings(&["f.ri"]), "explain", "usage"),
            Ok("f.ri".to_string()),
        );
    }

    #[test]
    fn parse_single_file_arg_rejects_an_unknown_double_dash_flag() {
        // The flag is refused whether it comes before or after the file.
        for argv in [["--strict", "f.ri"], ["f.ri", "--strict"]] {
            assert_eq!(
                parse_single_file_arg(&strings(&argv), "explain", "usage"),
                Err(ExitCode::FAILURE),
                "argv: {argv:?}",
            );
        }
    }

    #[test]
    fn parse_single_file_arg_rejects_an_extra_positional() {
        assert_eq!(
            parse_single_file_arg(&strings(&["a.ri", "b.ri"]), "explain", "usage"),
            Err(ExitCode::FAILURE),
        );
    }

    #[test]
    fn parse_single_file_arg_rejects_a_missing_file() {
        assert_eq!(
            parse_single_file_arg(&strings(&[]), "explain", "usage"),
            Err(ExitCode::FAILURE),
        );
    }
}
