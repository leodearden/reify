//! The `cfg` key of the LSP's `initializationOptions`, mirroring `reify --cfg`.

use reify_compiler::cfg::{CfgArgError, CfgSet};
use serde_json::Value;

const CFG_KEY: &str = "cfg";

/// Why an `initializationOptions.cfg` value was refused as a whole.
#[derive(Debug, PartialEq)]
pub(crate) enum CfgOptionError {
    NotAList,
    NotAString { index: usize },
    Arg(CfgArgError),
}

impl std::fmt::Display for CfgOptionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CfgOptionError::NotAList => write!(
                f,
                "expected a list of `key=value` or `flag` strings, as `reify --cfg` takes them"
            ),
            CfgOptionError::NotAString { index } => write!(f, "entry {index} is not a string"),
            CfgOptionError::Arg(error) => error.fmt(f),
        }
    }
}

/// The session cfg `options` select: the host default when there is no
/// `cfg` key (or it is `null`), else the list of `reify --cfg` values it
/// holds, applied by [`CfgSet::from_args`]. All or nothing: a refused value
/// never yields a partially applied cfg.
pub(crate) fn cfg_from_initialization_options(
    options: Option<&Value>,
) -> Result<CfgSet, CfgOptionError> {
    let entries = match options.and_then(|options| options.get(CFG_KEY)) {
        None | Some(Value::Null) => return Ok(CfgSet::host_default()),
        Some(Value::Array(entries)) => entries,
        Some(_) => return Err(CfgOptionError::NotAList),
    };
    let args = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| entry.as_str().ok_or(CfgOptionError::NotAString { index }))
        .collect::<Result<Vec<&str>, _>>()?;
    CfgSet::from_args(args).map_err(CfgOptionError::Arg)
}

#[cfg(test)]
mod tests {
    use reify_compiler::cfg::{CfgArgError, CfgSet};
    use serde_json::json;

    use super::{CfgOptionError, cfg_from_initialization_options};

    fn resolve(options: serde_json::Value) -> Result<CfgSet, CfgOptionError> {
        cfg_from_initialization_options(Some(&options))
    }

    #[test]
    fn absent_options_select_the_host_default() {
        assert_eq!(
            cfg_from_initialization_options(None),
            Ok(CfgSet::host_default())
        );
    }

    #[test]
    fn options_without_a_cfg_key_select_the_host_default() {
        assert_eq!(
            resolve(json!({"stdlibPath": "/x"})),
            Ok(CfgSet::host_default())
        );
    }

    #[test]
    fn a_null_cfg_selects_the_host_default() {
        assert_eq!(resolve(json!({"cfg": null})), Ok(CfgSet::host_default()));
    }

    #[test]
    fn an_empty_cfg_list_selects_the_host_default() {
        assert_eq!(resolve(json!({"cfg": []})), Ok(CfgSet::host_default()));
    }

    #[test]
    fn a_cfg_list_builds_what_the_cli_builds_for_the_same_values() {
        let values = ["target=wasm", "debug", "feature=x"];
        assert_eq!(
            resolve(json!({ "cfg": values })),
            Ok(CfgSet::from_args(values).expect("valid cfg"))
        );
    }

    #[test]
    fn a_cfg_that_is_not_a_list_is_refused() {
        for options in [
            json!({"cfg": "feature=x"}),
            json!({"cfg": {"feature": "x"}}),
        ] {
            assert_eq!(resolve(options), Err(CfgOptionError::NotAList));
        }
    }

    #[test]
    fn a_non_string_entry_is_refused_by_its_index() {
        assert_eq!(
            resolve(json!({"cfg": ["ok", 3]})),
            Err(CfgOptionError::NotAString { index: 1 })
        );
    }

    #[test]
    fn a_malformed_entry_is_refused_with_the_grammar_error() {
        assert_eq!(
            resolve(json!({"cfg": ["=x"]})),
            Err(CfgOptionError::Arg(CfgArgError::EmptyKey {
                arg: "=x".into()
            }))
        );
    }
}
