//! `reify eval` of booleans between a box and a semi-infinite prism pointing down
//! (#9654). Volumes are compared within a relative tolerance against their analytic
//! values: a 3mm disk crossing 20mm of box encloses 180*pi mm^3. A boolean of two
//! prisms pointing opposite ways is refused with an error instead.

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

#[test]
fn eval_refuses_opposed_semi_infinite_operands_instead_of_printing_a_volume() {
    let path = common::fixture_path("extrude_infinite_opposed_rays.ri");
    let (status, stdout, stderr) = common::run_subcommand("eval", &path);
    let context = format!("stdout: {stdout}\nstderr: {stderr}");

    assert!(
        !status.success(),
        "a refused boolean must fail the eval\n{context}"
    );
    assert!(
        stdout.lines().any(|line| line == "OpposedRays.v = undef"),
        "stdout must carry the exact line `OpposedRays.v = undef`\n{context}"
    );
    assert!(
        !stdout
            .lines()
            .any(|line| line.starts_with("OpposedRays.v = 0")),
        "the refused boolean must not print a volume\n{context}"
    );
    assert!(
        error_lines(&stderr)
            .iter()
            .any(|line| line.contains("semi-infinite")),
        "stderr must carry an `error:` line naming the semi-infinite operands\n{context}"
    );
    assert!(
        stderr.lines().any(|line| line.starts_with("note:")
            && line.contains("OpposedRays.v")
            && line.contains("OpContractViolation")),
        "stderr must carry a `note:` line for OpposedRays.v naming OpContractViolation\n{context}"
    );
}
