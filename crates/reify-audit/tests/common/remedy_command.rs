//! Runs a finding's quoted regeneration remedy exactly as an agent would type
//! it, so a test proves the remedy does its job rather than that it matches a
//! constant.
//!
//! Declared by each consuming test binary as
//! `#[path = "common/remedy_command.rs"] mod remedy_command;`, matching
//! `common/cli_fixture.rs`.

use std::path::Path;
use std::process::{Command, Output};

/// The backticked span in `text` whose content starts with `cargo run `.
pub fn quoted_cargo_run(text: &str) -> &str {
    text.split('`')
        .skip(1)
        .step_by(2)
        .find(|span| span.starts_with("cargo run "))
        .unwrap_or_else(|| panic!("no backticked `cargo run …` command in:\n{text}"))
}

/// Run `command`, of the form `cargo run -p reify-audit --bin <bin>
/// [-- <arg>…]`, from `cwd` as cargo would: the package's own built `<bin>`
/// with the args after `--`, without a nested cargo build.
pub fn run_cargo_run(command: &str, cwd: &Path) -> Output {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let (bin, rest) = match tokens.as_slice() {
        ["cargo", "run", "-p", "reify-audit", "--bin", bin, rest @ ..] => (*bin, rest),
        _ => panic!("not a `cargo run -p reify-audit --bin <bin>` command: {command:?}"),
    };
    let args = match rest {
        [] => &[][..],
        ["--", args @ ..] => args,
        _ => panic!("arguments must follow `--` in {command:?}"),
    };
    let mut cmd = Command::new(reify_test_support::test_package::bin_exe(bin));
    cmd.args(args).current_dir(cwd);
    reify_git_env::sanitize(&mut cmd);
    cmd.output()
        .unwrap_or_else(|e| panic!("{bin} failed to spawn for {command:?}: {e}"))
}
