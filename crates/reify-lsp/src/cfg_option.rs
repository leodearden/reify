//! The `cfg` key of the LSP's `initializationOptions`, mirroring `reify --cfg`.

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
