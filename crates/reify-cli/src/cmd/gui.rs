//! `reify gui <file>` (and `gui-debug`): launches the `reify-gui` desktop app.

use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitCode;

use crate::help::GUI_USAGE;

/// The validated `reify gui` argv: the `.ri` file to open and whether the
/// MCP debug listener is requested (`--debug`, or its alias `--mcp`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct GuiArgs {
    file: String,
    debug: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GuiArgsError {
    UnknownFlag(String),
    MissingFile,
    NotRiFile(String),
}

impl GuiArgsError {
    fn report(&self) {
        match self {
            GuiArgsError::UnknownFlag(flag) => {
                eprintln!("Error: unknown flag for `gui`: {}", flag);
                eprintln!("{GUI_USAGE}");
            }
            GuiArgsError::MissingFile => eprintln!("{GUI_USAGE}"),
            GuiArgsError::NotRiFile(file) => {
                eprintln!("Error: file must have .ri extension: {}", file);
            }
        }
    }
}

/// Parse the `reify gui` argv without touching the filesystem. Every flag is
/// checked before the positional, so an unknown `--` token (a typo such as
/// `--debugg`) is reported as such rather than as a bad file path. The first
/// positional is the file.
fn parse_gui_args(args: &[String]) -> Result<GuiArgs, GuiArgsError> {
    let mut debug = false;
    let mut positional: Vec<&String> = Vec::with_capacity(args.len());
    for a in args {
        match a.as_str() {
            "--debug" | "--mcp" => debug = true,
            flag if flag.starts_with("--") => {
                return Err(GuiArgsError::UnknownFlag(flag.to_string()));
            }
            _ => positional.push(a),
        }
    }

    let Some(file) = positional.first().map(|f| f.to_string()) else {
        return Err(GuiArgsError::MissingFile);
    };
    if Path::new(&file).extension() != Some(OsStr::new("ri")) {
        return Err(GuiArgsError::NotRiFile(file));
    }
    Ok(GuiArgs { file, debug })
}

pub(crate) fn cmd_gui(args: &[String]) -> ExitCode {
    let gui_args = match parse_gui_args(args) {
        Ok(gui_args) => gui_args,
        Err(e) => {
            e.report();
            return ExitCode::FAILURE;
        }
    };

    if !Path::new(&gui_args.file).exists() {
        eprintln!("Error: file does not exist: {}", gui_args.file);
        return ExitCode::FAILURE;
    }

    // Check if launch is suppressed (for testing / CI). The user-facing error
    // is kept clean (no internal flag state). Tests that need to assert on the
    // parsed debug-mode set `REIFY_GUI_DEBUG_PROBE=1` to enable a structured
    // probe line — keeping the test seam off the default error path.
    if std::env::var("REIFY_GUI_SKIP_LAUNCH").is_ok() {
        if std::env::var("REIFY_GUI_DEBUG_PROBE").is_ok() {
            eprintln!("REIFY_GUI_DEBUG_PROBE: debug={}", gui_args.debug);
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

    let mut cmd = build_gui_command(&gui_path, &gui_args);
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

/// `reify gui-debug <args>` is `reify gui --debug <args>`.
pub(crate) fn cmd_gui_debug(args: &[String]) -> ExitCode {
    cmd_gui(&gui_debug_argv(args))
}

fn gui_debug_argv(args: &[String]) -> Vec<String> {
    std::iter::once("--debug".to_string())
        .chain(args.iter().cloned())
        .collect()
}

/// Build a [`std::process::Command`] for launching `reify-gui` with the given
/// file argument and (optionally) `REIFY_DEBUG=1` set in the child's
/// environment when `debug` is true.
///
/// Extracted as a pure helper so it can be unit-tested via `Command::get_envs()`
/// without spawning a subprocess.
fn build_gui_command(gui_path: &Path, args: &GuiArgs) -> std::process::Command {
    let mut cmd = std::process::Command::new(gui_path);
    cmd.arg(&args.file);
    if args.debug {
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
    fn gui_debug_argv_turns_debug_on() {
        assert_eq!(
            parse_gui_args(&gui_debug_argv(&argv(&["x.ri"]))),
            Ok(gui_args("x.ri", true))
        );
    }

    #[test]
    fn gui_debug_argv_keeps_user_args() {
        assert_eq!(
            parse_gui_args(&gui_debug_argv(&argv(&["--debugg", "x.ri"]))),
            Err(GuiArgsError::UnknownFlag("--debugg".to_string()))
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
