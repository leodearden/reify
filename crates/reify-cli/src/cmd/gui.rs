//! `reify gui <file>` (and `gui-debug`): launches the `reify-gui` desktop app.

use std::process::ExitCode;

use crate::help::GUI_USAGE;

pub(crate) fn cmd_gui(args: &[String]) -> ExitCode {
    // Parse `--debug` / `--mcp` flags (both set the same `debug` boolean) and
    // strip them from the positional args before extracting the file path.
    // Any other `--`-prefixed token is rejected explicitly so a typo like
    // `--debugg` fails loud instead of being silently treated as a file path.
    let mut debug = false;
    let mut positional: Vec<&String> = Vec::with_capacity(args.len());
    for a in args {
        match a.as_str() {
            "--debug" | "--mcp" => debug = true,
            flag if flag.starts_with("--") => {
                eprintln!("Error: unknown flag for `gui`: {}", flag);
                eprintln!("{GUI_USAGE}");
                return ExitCode::FAILURE;
            }
            _ => positional.push(a),
        }
    }

    if positional.is_empty() {
        eprintln!("{GUI_USAGE}");
        return ExitCode::FAILURE;
    }

    let file = positional[0].as_str();
    let path = std::path::Path::new(file);

    // Validate .ri extension (checked before existence to give a clear error for wrong file types)
    match path.extension().and_then(|e| e.to_str()) {
        Some("ri") => {}
        _ => {
            eprintln!("Error: file must have .ri extension: {}", file);
            return ExitCode::FAILURE;
        }
    }

    // Validate file exists
    if !path.exists() {
        eprintln!("Error: file does not exist: {}", file);
        return ExitCode::FAILURE;
    }

    // Check if launch is suppressed (for testing / CI). The user-facing error
    // is kept clean (no internal flag state). Tests that need to assert on the
    // parsed debug-mode set `REIFY_GUI_DEBUG_PROBE=1` to enable a structured
    // probe line — keeping the test seam off the default error path.
    if std::env::var("REIFY_GUI_SKIP_LAUNCH").is_ok() {
        if std::env::var("REIFY_GUI_DEBUG_PROBE").is_ok() {
            eprintln!("REIFY_GUI_DEBUG_PROBE: debug={}", debug);
        }
        eprintln!("Error: could not launch reify-gui (launch skipped via REIFY_GUI_SKIP_LAUNCH)");
        return ExitCode::FAILURE;
    }

    // Locate the reify-gui binary: same directory as this binary, then PATH
    let gui_binary_name = if cfg!(target_os = "windows") {
        "reify-gui.exe"
    } else {
        "reify-gui"
    };

    let gui_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(gui_binary_name)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from(gui_binary_name));

    let mut cmd = build_gui_command(&gui_path, file, debug);
    match cmd.status() {
        Ok(status) => {
            if status.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!(
                "Error: could not launch reify-gui ({}): {}",
                gui_path.display(),
                e
            );
            ExitCode::FAILURE
        }
    }
}

/// Build a [`std::process::Command`] for launching `reify-gui` with the given
/// file argument and (optionally) `REIFY_DEBUG=1` set in the child's
/// environment when `debug` is true.
///
/// Extracted as a pure helper so it can be unit-tested via `Command::get_envs()`
/// without spawning a subprocess.
fn build_gui_command(gui_path: &std::path::Path, file: &str, debug: bool) -> std::process::Command {
    let mut cmd = std::process::Command::new(gui_path);
    cmd.arg(file);
    if debug {
        cmd.env("REIFY_DEBUG", "1");
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(|t| t.to_string()).collect()
    }

    fn gui_args(file: &str, debug: bool) -> GuiArgs {
        GuiArgs {
            file: file.to_string(),
            debug,
        }
    }

    fn child_envs(
        cmd: &std::process::Command,
    ) -> Vec<(std::ffi::OsString, Option<std::ffi::OsString>)> {
        cmd.get_envs()
            .map(|(k, v)| (k.to_os_string(), v.map(|val| val.to_os_string())))
            .collect()
    }

    fn sets_reify_debug(cmd: &std::process::Command) -> bool {
        child_envs(cmd).iter().any(|(k, v)| {
            k == std::ffi::OsStr::new("REIFY_DEBUG")
                && v.as_deref() == Some(std::ffi::OsStr::new("1"))
        })
    }

    #[test]
    fn parse_gui_args_plain_file_is_debug_off() {
        assert_eq!(
            parse_gui_args(&argv(&["x.ri"])),
            Ok(gui_args("x.ri", false))
        );
    }

    #[test]
    fn parse_gui_args_debug_flag_sets_debug() {
        assert_eq!(
            parse_gui_args(&argv(&["--debug", "x.ri"])),
            Ok(gui_args("x.ri", true))
        );
    }

    #[test]
    fn parse_gui_args_mcp_flag_is_debug_alias() {
        assert_eq!(
            parse_gui_args(&argv(&["--mcp", "x.ri"])),
            Ok(gui_args("x.ri", true))
        );
    }

    #[test]
    fn parse_gui_args_flag_after_file_still_sets_debug() {
        assert_eq!(
            parse_gui_args(&argv(&["x.ri", "--debug"])),
            Ok(gui_args("x.ri", true))
        );
    }

    #[test]
    fn parse_gui_args_rejects_unknown_flag() {
        assert_eq!(
            parse_gui_args(&argv(&["--debugg", "x.ri"])),
            Err(GuiArgsError::UnknownFlag("--debugg".to_string()))
        );
    }

    #[test]
    fn parse_gui_args_unknown_flag_wins_over_bad_extension() {
        assert_eq!(
            parse_gui_args(&argv(&["x.txt", "--bogus"])),
            Err(GuiArgsError::UnknownFlag("--bogus".to_string()))
        );
    }

    #[test]
    fn parse_gui_args_requires_a_file() {
        assert_eq!(parse_gui_args(&argv(&[])), Err(GuiArgsError::MissingFile));
        assert_eq!(
            parse_gui_args(&argv(&["--debug"])),
            Err(GuiArgsError::MissingFile)
        );
    }

    #[test]
    fn parse_gui_args_rejects_non_ri_extension() {
        assert_eq!(
            parse_gui_args(&argv(&["x.txt"])),
            Err(GuiArgsError::NotRiFile("x.txt".to_string()))
        );
        assert_eq!(
            parse_gui_args(&argv(&["noext"])),
            Err(GuiArgsError::NotRiFile("noext".to_string()))
        );
    }

    #[test]
    fn parse_gui_args_does_not_touch_the_filesystem() {
        assert_eq!(
            parse_gui_args(&argv(&["definitely/not/here.ri"])),
            Ok(gui_args("definitely/not/here.ri", false))
        );
    }

    #[test]
    fn build_gui_command_sets_reify_debug_when_debug_true() {
        let path = std::path::Path::new("/tmp/fake-reify-gui");
        let cmd = build_gui_command(path, &gui_args("x.ri", true));
        assert!(
            sets_reify_debug(&cmd),
            "REIFY_DEBUG=1 must be set in Command env when debug=true; got envs: {:?}",
            child_envs(&cmd)
        );
    }

    #[test]
    fn build_gui_command_does_not_set_reify_debug_when_debug_false() {
        // The child inherits the parent env through the OS spawn; this only
        // asserts that build_gui_command does not add an override of its own.
        let path = std::path::Path::new("/tmp/fake-reify-gui");
        let cmd = build_gui_command(path, &gui_args("x.ri", false));
        let has_reify_debug = cmd
            .get_envs()
            .any(|(k, _)| k == std::ffi::OsStr::new("REIFY_DEBUG"));
        assert!(
            !has_reify_debug,
            "REIFY_DEBUG must NOT be set in Command env when debug=false"
        );
    }

    #[test]
    fn build_gui_command_passes_file_as_sole_argument() {
        let path = std::path::Path::new("/tmp/fake-reify-gui");
        let cmd = build_gui_command(path, &gui_args("x.ri", true));
        let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
        assert_eq!(args, vec![std::ffi::OsStr::new("x.ri")]);
    }

    #[test]
    fn parsed_mcp_flag_sets_reify_debug_on_child() {
        let parsed = parse_gui_args(&argv(&["--mcp", "x.ri"])).expect("--mcp x.ri must parse");
        let cmd = build_gui_command(std::path::Path::new("/tmp/fake-reify-gui"), &parsed);
        assert!(
            sets_reify_debug(&cmd),
            "--mcp must reach the child as REIFY_DEBUG=1; got envs: {:?}",
            child_envs(&cmd)
        );
    }
}
