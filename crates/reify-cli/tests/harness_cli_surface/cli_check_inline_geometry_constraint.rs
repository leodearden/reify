//! `reify check` decides a constraint over an inline geometry query (task 10033).
//!
//! `constraint volume(box(w, w, w)) > 1mm^3` must report OK, as its let-bound
//! twin does, instead of `INDETERMINATE … operator undefined for these operand
//! kinds: Scalar<m>` with exit 0. Task 10037 extends this to guarded groups and
//! constraint-def instantiations, and refuses at compile time every position
//! the hoist cannot reach. Drives the binary directly: this harness's seam rule
//! forbids `tests/common` helpers.

use std::process::{Command, Output};

/// Write `module <stem>` + `body` to `<stem>.ri` (the stem must match the module,
/// or E_MODULE_PATH_MISMATCH fires) and run `reify check` on it.
fn check_module(stem: &str, body: &str) -> Output {
    let dir = tempfile::tempdir().expect("failed to create temp dir");
    let path = dir.path().join(format!("{stem}.ri"));
    std::fs::write(&path, format!("module {stem}\n\n{body}\n")).expect("failed to write module");
    Command::new(reify_test_support::test_package::bin_exe("reify"))
        .arg("check")
        .arg(&path)
        .output()
        .expect("failed to spawn reify")
}

#[test]
fn check_decides_a_constraint_over_an_inline_geometry_query() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping: OCCT unavailable, so no volume() can be realized");
        return;
    }

    let ok = check_module(
        "geo2",
        "structure def Part2 {\n    param w : Length = 10mm\n    \
         constraint volume(box(w, w, w)) > 1mm^3\n}",
    );
    let ok_stdout = String::from_utf8_lossy(&ok.stdout);
    let ok_stderr = String::from_utf8_lossy(&ok.stderr);
    assert!(
        ok_stdout.contains("OK Part2#constraint[0]") && !ok_stdout.contains("INDETERMINATE"),
        "expected `OK Part2#constraint[0]`;\nstdout:\n{ok_stdout}\nstderr:\n{ok_stderr}"
    );
    assert!(
        ok.status.success(),
        "a satisfied check must exit 0: {:?}",
        ok.status
    );

    let big = check_module(
        "geo3",
        "structure def Part3 {\n    param w : Length = 10mm\n    \
         constraint volume(box(w, w, w)) > 1m^3\n}",
    );
    let big_stdout = String::from_utf8_lossy(&big.stdout);
    let big_stderr = String::from_utf8_lossy(&big.stderr);
    assert!(
        big_stdout.contains("VIOLATED Part3#constraint[0]"),
        "expected `VIOLATED Part3#constraint[0]`;\nstdout:\n{big_stdout}\nstderr:\n{big_stderr}"
    );
    assert!(!big.status.success(), "a violated check must exit non-zero");
}

/// Task 10037: a constraint inside a guarded group, in its where arm or its else
/// arm, is decided like a top-level one.
#[test]
fn check_decides_a_guarded_group_constraint_over_an_inline_geometry_query() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping: OCCT unavailable, so no volume() can be realized");
        return;
    }

    let ok = check_module(
        "geog1",
        "structure def GuardOn {\n    param w : Length = 10mm\n    \
         param on : Bool = true\n    \
         where on {\n        constraint volume(box(w, w, w)) > 1mm^3\n    }\n}",
    );
    let ok_stdout = String::from_utf8_lossy(&ok.stdout);
    let ok_stderr = String::from_utf8_lossy(&ok.stderr);
    assert!(
        ok_stdout.contains("OK GuardOn#constraint[0]") && !ok_stdout.contains("INDETERMINATE"),
        "expected `OK GuardOn#constraint[0]`;\nstdout:\n{ok_stdout}\nstderr:\n{ok_stderr}"
    );
    assert!(
        ok.status.success(),
        "a satisfied check must exit 0: {:?}",
        ok.status
    );

    let big = check_module(
        "geog2",
        "structure def GuardElse {\n    param w : Length = 10mm\n    \
         param on : Bool = false\n    \
         where on {\n        constraint w > 1mm\n    } else {\n        \
         constraint volume(box(w, w, w)) > 1m^3\n    }\n}",
    );
    let big_stdout = String::from_utf8_lossy(&big.stdout);
    let big_stderr = String::from_utf8_lossy(&big.stderr);
    assert!(
        big_stdout.contains("VIOLATED GuardElse#constraint[1]"),
        "expected `VIOLATED GuardElse#constraint[1]`;\nstdout:\n{big_stdout}\nstderr:\n{big_stderr}"
    );
    assert!(!big.status.success(), "a violated check must exit non-zero");
}

/// Task 10037: a constraint-def instantiation whose def predicate queries an
/// inline geometry ctor is decided like a top-level constraint.
#[test]
fn check_decides_a_constraint_def_instantiation_over_an_inline_geometry_query() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping: OCCT unavailable, so no volume() can be realized");
        return;
    }

    let ok = check_module(
        "geoc1",
        "constraint def MinVol {\n    param w : Length\n    \
         volume(box(w, w, w)) > 1mm^3\n}\n\n\
         structure def DefOk {\n    param w : Length = 10mm\n    \
         constraint MinVol(w: w)\n}",
    );
    let ok_stdout = String::from_utf8_lossy(&ok.stdout);
    let ok_stderr = String::from_utf8_lossy(&ok.stderr);
    assert!(
        ok_stdout.contains("OK MinVol#0[0]") && !ok_stdout.contains("INDETERMINATE"),
        "expected `OK MinVol#0[0]`;\nstdout:\n{ok_stdout}\nstderr:\n{ok_stderr}"
    );
    assert!(
        ok.status.success(),
        "a satisfied check must exit 0: {:?}",
        ok.status
    );

    let big = check_module(
        "geoc2",
        "constraint def MinVol {\n    param w : Length\n    \
         volume(box(w, w, w)) > 1m^3\n}\n\n\
         structure def DefBig {\n    param w : Length = 10mm\n    \
         constraint MinVol(w: w)\n}",
    );
    let big_stdout = String::from_utf8_lossy(&big.stdout);
    let big_stderr = String::from_utf8_lossy(&big.stderr);
    assert!(
        big_stdout.contains("VIOLATED MinVol#0[0]"),
        "expected `VIOLATED MinVol#0[0]`;\nstdout:\n{big_stdout}\nstderr:\n{big_stderr}"
    );
    assert!(!big.status.success(), "a violated check must exit non-zero");
}

/// Task 10037: an inline geometry query the hoist cannot reach is refused at
/// compile time instead of evaluating Indeterminate. Not OCCT-gated: nothing
/// is realized.
#[test]
fn check_refuses_an_inline_geometry_query_the_hoist_cannot_reach() {
    for (stem, body) in [
        (
            "geou1",
            "structure def ForallQ {\n    param w : Length = 10mm\n    \
             forall s in [1mm, 2mm]: constraint volume(box(w, w, w)) > s * s * s\n}",
        ),
        (
            "geou2",
            "structure def P {\n    param w : Length = 10mm\n}\n\n\
             purpose review(subject : P) {\n    \
             constraint volume(box(subject.w, subject.w, subject.w)) > 1mm^3\n}",
        ),
    ] {
        let out = check_module(stem, body);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "{stem}: a refused query must exit non-zero;\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            !stdout.contains("INDETERMINATE"),
            "{stem}: refused at compile time, never evaluated;\nstdout:\n{stdout}"
        );
        assert!(
            format!("{stdout}{stderr}").contains("is never realized in this position"),
            "{stem}: expected the refusal;\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}

/// Task 10037 review: an inline geometry query reading a name a guarded group
/// declares is refused at compile time, never lifted into an unconditional
/// let that fails to realize whenever the declaring arm is inactive. Not
/// OCCT-gated: the refusal is compile-time.
#[test]
fn check_refuses_an_inline_geometry_query_over_a_conditionally_declared_name() {
    for (stem, body) in [
        (
            "geocd1",
            "structure def ElseArm {\n    param on : Bool = true\n    \
             where on {\n        constraint on\n    } else {\n        \
             param g : Length = 5mm\n        \
             constraint volume(box(g, g, g)) > 1mm^3\n    }\n}",
        ),
        (
            "geocd2",
            "structure def OffArm {\n    param on : Bool = false\n    \
             where on {\n        param g : Length = 5mm\n        \
             constraint volume(box(g, g, g)) > 1mm^3\n    }\n}",
        ),
        (
            "geocd4",
            "structure def Inner {\n    param w : Length = 5mm\n}\n\n\
             structure def WhereSub {\n    param on : Bool = false\n    \
             sub s = Inner(w: 5mm) where on\n    \
             where on {\n        constraint volume(box(s.w, s.w, s.w)) > 1mm^3\n    }\n}",
        ),
    ] {
        let out = check_module(stem, body);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let both = format!("{stdout}{stderr}");
        assert!(
            !out.status.success(),
            "{stem}: a refused query must exit non-zero;\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            both.contains("is never realized in this position"),
            "{stem}: expected the refusal;\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        for lifted in [
            "failed to compile geometry operation",
            "unguarded reference to guarded cell",
        ] {
            assert!(
                !both.contains(lifted),
                "{stem}: `{lifted}` means the query was lifted;\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
        }
        assert!(
            !stdout.contains("INDETERMINATE"),
            "{stem}: refused at compile time, never evaluated;\nstdout:\n{stdout}"
        );
    }
}

/// Task 10037 review: the refusal's remedy. With the queried name declared at
/// structure level, a guarded query whose arm is inactive checks clean.
#[test]
fn check_passes_a_guarded_inline_geometry_query_whose_arm_is_inactive() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping: OCCT unavailable, so no volume() can be realized");
        return;
    }

    let out = check_module(
        "geocd3",
        "structure def Remedy {\n    param g : Length = 5mm\n    \
         param on : Bool = false\n    \
         where on {\n        constraint volume(box(g, g, g)) > 1mm^3\n    }\n}",
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "the remedy must check clean: {:?};\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );
    assert!(
        !stdout.contains("INDETERMINATE") && !format!("{stdout}{stderr}").contains("error:"),
        "expected no INDETERMINATE and no error;\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}
