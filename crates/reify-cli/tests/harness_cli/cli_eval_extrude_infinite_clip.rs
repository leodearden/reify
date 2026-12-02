//! `reify eval` of booleans between a box and a semi-infinite prism pointing down
//! (#9654). Volumes are compared within a relative tolerance against their analytic
//! values: a 3mm disk crossing 20mm of box encloses 180*pi mm^3.

use crate::common;

const REL_TOL: f64 = 1.0e-9;

fn volume_m3_of(stdout: &str, structure: &str) -> Option<f64> {
    let prefix = format!("{structure}.v = ");
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(&prefix)?.strip_suffix(" m^3"))
        .and_then(|number| number.parse().ok())
}

fn error_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("error:"))
        .collect()
}

#[test]
fn eval_prints_the_downward_clip_volumes() {
    let path = common::fixture_path("extrude_infinite_downward_clip.ri");
    let (status, stdout, stderr) = common::run_subcommand("eval", &path);

    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "the downward clips must evaluate cleanly\nstdout: {stdout}\nstderr: {stderr}"
    );
    for (structure, expected) in [
        ("DownwardClip", 5.654866776461628e-7),
        ("DownwardClipBelow", 1.1309733552923256e-6),
        ("DownwardBore", 6.343451332235384e-5),
    ] {
        let actual = volume_m3_of(&stdout, structure).unwrap_or_else(|| {
            panic!(
                "stdout must carry a `{structure}.v = <number> m^3` line\n\
                 stdout: {stdout}\nstderr: {stderr}"
            )
        });
        let rel = ((actual - expected) / expected).abs();
        assert!(
            rel <= REL_TOL,
            "{structure}.v = {actual:e} m^3, expected {expected:e} (relative error {rel:e})\n\
             stdout: {stdout}\nstderr: {stderr}"
        );
    }
}
