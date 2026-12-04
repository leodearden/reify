//! Running one of the running package's `[[bin]]` targets to completion, and
//! rendering what it did for an assertion message.
//!
//! The binary is found through [`crate::test_package::bin_exe`], so it exists
//! only for the integration tests and benches of the package that owns it.

use std::ffi::OsStr;
use std::process::{Command, Output, Stdio};

/// Run the running package's `[[bin]] name` with `args`, stdin closed, and
/// capture its exit status, stdout and stderr.
///
/// # Panics
///
/// Panics when the binary is not a `[[bin]]` of the running package (see
/// [`crate::test_package::bin_exe`]) or cannot be spawned.
pub fn run_bin<I, S>(name: &str, args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let exe = crate::test_package::bin_exe(name);
    Command::new(&exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|e| panic!("failed to execute '{}': {e}", exe.display()))
}

/// `output`'s exit code, stdout and stderr, for an assertion message.
pub fn describe(output: &Output) -> String {
    format!(
        "status {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn describe_shows_the_exit_code_and_both_streams() {
        let output = Output {
            status: std::process::ExitStatus::from_raw(3 << 8),
            stdout: b"out text".to_vec(),
            stderr: b"err text".to_vec(),
        };
        assert_eq!(
            describe(&output),
            "status Some(3)\nstdout: out text\nstderr: err text"
        );
    }
}
