use reify_test_support::{test_package, workspace_root::workspace_root};
use serde_json::Value;
use std::process::Command;

/// `reify` with no display to reach: a regression that lets a test past
/// argument validation launches the real `reify-gui`, which then fails GTK
/// init and exits non-zero instead of opening a window and hanging the test.
/// XDG_RUNTIME_DIR goes too, since without WAYLAND_DISPLAY a Wayland client
/// still falls back to `$XDG_RUNTIME_DIR/wayland-0`.
fn reify_cmd() -> Command {
    let mut cmd = Command::new(test_package::bin_exe("reify"));
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("XDG_RUNTIME_DIR");
    cmd
}

#[test]
fn gui_no_file_shows_usage() {
    let output = reify_cmd()
        .arg("gui")
        .output()
        .expect("failed to execute reify binary");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success(),
        "reify gui with no file should exit non-zero"
    );
    assert!(
        stderr.contains("Usage") || stderr.contains("usage"),
        "should show usage message mentioning file path, got: {stderr}"
    );
    assert!(
        stderr.contains("<file>") || stderr.contains("file"),
        "usage message should mention a file argument, got: {stderr}"
    );
}

#[test]
fn gui_nonexistent_file_shows_error() {
    let output = reify_cmd()
        .args(["gui", "nonexistent.ri"])
        .output()
        .expect("failed to execute reify binary");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success(),
        "reify gui with nonexistent file should exit non-zero"
    );
    assert!(
        stderr.contains("not found")
            || stderr.contains("does not exist")
            || stderr.contains("No such file"),
        "should report file not found error, got: {stderr}"
    );
}

#[test]
fn gui_non_ri_file_shows_error() {
    // Create a temporary .txt file inside a unique temp directory
    let tmp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let txt_file = tmp_dir.path().join("test_reify_gui.txt");
    std::fs::write(&txt_file, "not a reify file").expect("failed to create temp file");

    let output = reify_cmd()
        .args(["gui", txt_file.to_str().unwrap()])
        .output()
        .expect("failed to execute reify binary");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success(),
        "reify gui with non-.ri file should exit non-zero"
    );
    assert!(
        stderr.contains(".ri"),
        "should mention .ri extension requirement, got: {stderr}"
    );
}

#[test]
fn gui_extension_validation_fires_before_existence_check() {
    // Regression test: extension validation must fire before existence check,
    // so a non-existent non-.ri path reports the extension error rather than not-found.
    let tmp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let nonexistent_path = tmp_dir.path().join("definitely_nonexistent.txt");
    // Do NOT create the file — it must not exist on disk.
    assert!(
        !nonexistent_path.exists(),
        "test file must not exist for this test to be meaningful"
    );

    let output = reify_cmd()
        .args(["gui", nonexistent_path.to_str().unwrap()])
        .output()
        .expect("failed to execute reify binary");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success(),
        "reify gui with non-.ri non-existent file should exit non-zero"
    );
    assert!(
        stderr.contains(".ri"),
        "should mention .ri extension requirement (not existence), got: {stderr}"
    );
    assert!(
        !stderr.contains("does not exist")
            && !stderr.contains("not found")
            && !stderr.contains("No such file"),
        "should NOT report file-not-found (extension check fires first), got: {stderr}"
    );
}

/// Runs `reify <leading...> <tmp>/missing.ri`. Passing argument validation
/// would launch the real `reify-gui` built beside `reify`, so every gui test
/// hands it a `.ri` path that does not exist and stops at the existence check.
fn run_gui_on_missing_ri(leading: &[&str]) -> std::process::Output {
    let tmp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let missing = tmp_dir.path().join("missing.ri");
    reify_cmd()
        .args(leading)
        .arg(&missing)
        .output()
        .expect("failed to execute reify binary")
}

#[test]
fn gui_debug_flag_is_accepted() {
    let output = run_gui_on_missing_ri(&["gui", "--debug"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "missing file must exit non-zero");
    assert!(
        stderr.contains("does not exist"),
        "--debug should be accepted and reach the existence check, got: {stderr}"
    );
    assert!(
        !stderr.contains("unknown flag"),
        "--debug must not be rejected as an unknown flag, got: {stderr}"
    );
}

#[test]
fn gui_mcp_flag_is_accepted() {
    let output = run_gui_on_missing_ri(&["gui", "--mcp"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "missing file must exit non-zero");
    assert!(
        stderr.contains("does not exist"),
        "--mcp should be accepted and reach the existence check, got: {stderr}"
    );
    assert!(
        !stderr.contains("unknown flag"),
        "--mcp must not be rejected as an unknown flag, got: {stderr}"
    );
}

#[test]
fn gui_debug_subcommand_reaches_gui_validation() {
    let output = run_gui_on_missing_ri(&["gui-debug"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "missing file must exit non-zero");
    assert!(
        stderr.contains("does not exist"),
        "gui-debug should reach the gui existence check, got: {stderr}"
    );
}

#[test]
fn gui_unknown_flag_is_rejected() {
    // A `--`-prefixed token that isn't `--debug` or `--mcp` should be rejected
    // explicitly with a clear error, not silently passed through as a file
    // path (which would produce a confusing 'must have .ri extension' error
    // pointing at the flag).
    let output = reify_cmd()
        .args(["gui", "--debugg", "some.ri"])
        .output()
        .expect("failed to execute reify binary");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "reify gui with unknown --typo flag should exit non-zero"
    );
    assert!(
        stderr.contains("--debugg"),
        "error should name the offending flag, got: {stderr}"
    );
    assert!(
        stderr.to_lowercase().contains("unknown"),
        "error should describe the flag as unknown, got: {stderr}"
    );
}

#[test]
fn gui_debug_without_file_shows_gui_usage() {
    let output = reify_cmd()
        .arg("gui-debug")
        .output()
        .expect("failed to execute reify binary");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "reify gui-debug with no file should exit non-zero"
    );
    assert!(
        stderr.contains("Usage: reify gui"),
        "gui-debug should reach the gui argv grammar and show its usage, got: {stderr}"
    );
}

fn read_tauri_config() -> Value {
    let config_path = workspace_root().join("gui/src-tauri/tauri.conf.json");
    let content = std::fs::read_to_string(&config_path).unwrap_or_else(|e| {
        panic!(
            "failed to read tauri.conf.json at {}: {}",
            config_path.display(),
            e
        )
    });
    serde_json::from_str(&content).expect("tauri.conf.json is not valid JSON")
}

#[test]
fn bundler_config_is_valid() {
    let config = read_tauri_config();

    // bundle.active should be true for distribution
    assert_eq!(
        config["bundle"]["active"],
        Value::Bool(true),
        "bundle.active should be true"
    );

    // identifier should be set
    assert_eq!(
        config["identifier"].as_str().unwrap(),
        "dev.reify.app",
        "identifier should be 'dev.reify.app'"
    );

    // bundle.icon should have entries
    let icons = config["bundle"]["icon"]
        .as_array()
        .expect("bundle.icon should be an array");
    assert!(
        !icons.is_empty(),
        "bundle.icon should have at least one entry"
    );

    // productName should be set
    assert_eq!(
        config["productName"].as_str().unwrap(),
        "Reify",
        "productName should be 'Reify'"
    );
}

#[test]
fn bundler_config_has_platform_targets() {
    let config = read_tauri_config();

    // bundle.targets should include linux targets
    let targets = config["bundle"]["targets"]
        .as_array()
        .expect("bundle.targets should be an array");
    let target_strs: Vec<&str> = targets.iter().map(|t| t.as_str().unwrap()).collect();
    assert!(
        target_strs.contains(&"deb"),
        "bundle.targets should include 'deb', got: {:?}",
        target_strs
    );
    assert!(
        target_strs.contains(&"appimage"),
        "bundle.targets should include 'appimage', got: {:?}",
        target_strs
    );

    // fileAssociations should contain .ri extension
    let file_assocs = config["bundle"]["fileAssociations"]
        .as_array()
        .expect("bundle.fileAssociations should be an array");
    let has_ri = file_assocs.iter().any(|assoc| {
        assoc["ext"]
            .as_array()
            .map(|exts| exts.iter().any(|e| e.as_str() == Some("ri")))
            .unwrap_or(false)
    });
    assert!(has_ri, "fileAssociations should include .ri extension");
}
