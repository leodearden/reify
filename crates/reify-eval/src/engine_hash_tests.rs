//! Guards on what `ENGINE_VERSION_HASH` covers: every source a persisted
//! target runs must move the hash, and every workspace path crate in
//! reify-eval's closure must be explicitly classified. The tests after those
//! pin the hashing algorithm itself (the length-prefixed composer, the
//! contributor walk, the Cargo.lock closure framing) and the baked const's
//! shape. PRD
//! `docs/prds/v0_3/persistent-fea-cache.md` §"Cache invalidation on engine version".

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::engine_hash_algo::{
    Coverage, EngineVersionHash, LockPackage, WORKSPACE_CRATE_COVERAGE,
    compose_engine_version_hash, contributor_paths, engine_version_hash_for,
    parse_cargo_lock_stanzas, parse_closure_manifest,
};

/// Which files implement each persisted target: its trampoline and the code
/// that trampoline calls. Paths are files relative to `crates/reify-eval`.
/// A byte change in any of them must move `ENGINE_VERSION_HASH`, or a stale
/// persisted result would be served. Kept by hand: in a partially hashed crate
/// (reify-eval, reify-stdlib) a callee missing from this table is a gap no
/// test detects, so list each file a trampoline newly reaches.
const PERSISTED_TARGET_SOURCES: &[(&str, &[&str])] = &[
    (
        "solver::elastic_static",
        &[
            "src/compute_targets/elastic_static.rs",
            "src/compute_targets/bc_resolve.rs",
            "src/compute_targets/shell_solve.rs",
            "src/compute_targets/fea_diagnostics.rs",
            "src/compute_targets/mod.rs",
            "src/topology_selectors.rs",
            "src/selector_vocabulary_v2.rs",
            "../reify-solver-elastic/src/lib.rs",
            "../reify-kernel-gmsh/src/lib.rs",
            "../reify-fdm/src/as_printed.rs",
            "../reify-ir/src/lib.rs",
            "../reify-core/src/lib.rs",
            "../reify-compute-contract/src/lib.rs",
        ],
    ),
    (
        "solver::buckling",
        &[
            "src/compute_targets/buckling.rs",
            "src/compute_targets/elastic_static.rs",
            "src/compute_targets/mod.rs",
            "../reify-solver-elastic/src/lib.rs",
        ],
    ),
    (
        "shell-extract::extract",
        &[
            "src/shell_extract_compute.rs",
            "../reify-shell-extract/src/lib.rs",
        ],
    ),
];

fn real_manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Recreate, under `mirror_root`, exactly the files and directories `real`
/// reports having read, at their repo-relative positions. Returns the mirror's
/// `crates/reify-eval` manifest dir.
fn mirror_hash_inputs(
    real_manifest: &Path,
    real: &EngineVersionHash,
    mirror_root: &Path,
) -> PathBuf {
    for path in &real.rerun_paths {
        let rel = path
            .strip_prefix(real_manifest)
            .expect("every reported path is manifest_dir.join(..)");
        let mirrored = mirror_root.join(repo_relative(rel));
        if path.is_dir() {
            std::fs::create_dir_all(&mirrored).expect("create mirror dir");
        } else {
            std::fs::create_dir_all(mirrored.parent().expect("mirrored file has a parent"))
                .expect("create mirror parent");
            std::fs::copy(path, &mirrored).expect("copy into mirror");
        }
    }
    mirror_root.join("crates/reify-eval")
}

/// `crates/reify-eval/<manifest_relative>`, with each `..` popping a component
/// lexically — the mirror paths do not exist yet, so the OS cannot resolve them.
fn repo_relative(manifest_relative: &Path) -> PathBuf {
    let mut normalised = PathBuf::new();
    for component in Path::new("crates/reify-eval")
        .join(manifest_relative)
        .components()
    {
        match component {
            Component::ParentDir => {
                normalised.pop();
            }
            Component::CurDir => {}
            other => normalised.push(other),
        }
    }
    normalised
}

fn regular_file_count(hash: &EngineVersionHash) -> usize {
    hash.rerun_paths.iter().filter(|p| p.is_file()).count()
}

#[test]
fn engine_version_hash_for_panics_naming_the_first_missing_contributor() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let first = contributor_paths()
        .next()
        .expect("WORKSPACE_CRATE_COVERAGE hashes at least one path");
    let message = reify_test_support::panic_message_of(|| engine_version_hash_for(tmp.path()));
    let expected = format!("ENGINE_VERSION_HASH contributor not found: {first} (");
    assert!(
        message.contains(&expected),
        "the panic must name {first:?}, got: {message}"
    );
}

#[test]
fn the_baked_engine_version_hash_is_engine_version_hash_for_this_checkout() {
    assert_eq!(
        crate::persistent_cache::ENGINE_VERSION_HASH,
        engine_version_hash_for(real_manifest_dir()).hex,
        "build.rs must bake exactly engine_version_hash_for(CARGO_MANIFEST_DIR), unmodified"
    );
}

#[test]
fn engine_version_hash_over_a_mirror_of_exactly_the_files_it_read_reproduces_the_real_hash() {
    let real = engine_version_hash_for(real_manifest_dir());
    assert!(
        real.hex.len() == 32
            && real
                .hex
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "hex must be 32 lowercase hex chars, got {:?}",
        real.hex
    );
    for closure_pin_input in ["Cargo.lock", "engine_hash_closure.txt"] {
        assert!(
            real.rerun_paths
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == closure_pin_input)),
            "the closure-pin input {closure_pin_input} must be among the reported paths"
        );
    }

    let mirror_root = tempfile::TempDir::new().expect("create temp dir");
    let mirror_manifest = mirror_hash_inputs(real_manifest_dir(), &real, mirror_root.path());
    let mirrored = engine_version_hash_for(&mirror_manifest);

    assert_eq!(
        mirrored.hex, real.hex,
        "a mirror of exactly the reported files must reproduce the real hash"
    );
    assert_eq!(regular_file_count(&mirrored), regular_file_count(&real));
}

#[test]
fn parse_cargo_lock_stanzas_reports_each_stanzas_source_and_none_for_path_crates() {
    let lock = r#"# This file is automatically @generated by Cargo.
version = 4

[[package]]
name = "aho-corasick"
version = "1.1.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "8e60d3430d3a69478a0e0d6c8b20f5b1a0e0c8a3b71d7d5e0e0c8a3b7"
dependencies = [
 "memchr",
]

[[package]]
name = "reify-path-crate"
version = "0.1.0"
dependencies = [
 "aho-corasick",
]

[[package]]
name = "git-dep"
version = "0.3.0"
source = "git+https://example.invalid/x?rev=abc#abc"

[[patch.unused]]
name = "ghost-should-be-ignored"
version = "9.9.9"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
    let package = |name: &str, version: &str, source: Option<&str>| LockPackage {
        name: name.to_string(),
        version: version.to_string(),
        source: source.map(str::to_string),
    };
    assert_eq!(
        parse_cargo_lock_stanzas(lock),
        vec![
            package(
                "aho-corasick",
                "1.1.3",
                Some("registry+https://github.com/rust-lang/crates.io-index"),
            ),
            package("reify-path-crate", "0.1.0", None),
            package(
                "git-dep",
                "0.3.0",
                Some("git+https://example.invalid/x?rev=abc#abc"),
            ),
        ],
    );
}

#[test]
fn persisted_target_sources_cover_exactly_the_persistable_targets() {
    let declared: BTreeSet<&str> = PERSISTED_TARGET_SOURCES
        .iter()
        .map(|(target, _)| *target)
        .collect();
    let persistable: BTreeSet<&str> = crate::compute_persist::PERSISTABLE_TARGETS
        .iter()
        .copied()
        .collect();
    let undeclared: Vec<&str> = persistable.difference(&declared).copied().collect();
    let stale: Vec<&str> = declared.difference(&persistable).copied().collect();
    assert!(
        undeclared.is_empty() && stale.is_empty(),
        "PERSISTED_TARGET_SOURCES must name exactly PERSISTABLE_TARGETS.\n\
         Persisted but undeclared: {undeclared:?} — list each target's trampoline and \
         implementing-crate files in PERSISTED_TARGET_SOURCES, and make them hashed via \
         src/engine_hash_algo.rs.\n\
         Declared but not persisted: {stale:?} — remove those rows."
    );
}

#[test]
fn every_persisted_target_source_changes_engine_version_hash_when_one_byte_flips() {
    let real = engine_version_hash_for(real_manifest_dir());
    let mirror_root = tempfile::TempDir::new().expect("create temp dir");
    let mirror_manifest = mirror_hash_inputs(real_manifest_dir(), &real, mirror_root.path());
    let baseline = engine_version_hash_for(&mirror_manifest).hex;

    let mut targets_by_file: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (target, files) in PERSISTED_TARGET_SOURCES {
        for file in *files {
            targets_by_file.entry(*file).or_default().push(*target);
        }
    }

    let mut uncovered: Vec<String> = Vec::new();
    for (file, targets) in &targets_by_file {
        let mirrored = mirror_root.path().join(repo_relative(Path::new(file)));
        if !mirrored.exists() {
            std::fs::create_dir_all(mirrored.parent().expect("mirrored file has a parent"))
                .expect("create mirror parent");
            std::fs::copy(real_manifest_dir().join(file), &mirrored)
                .unwrap_or_else(|e| panic!("copy {file} into the mirror: {e}"));
        }
        let original = std::fs::read(&mirrored).expect("read mirrored source");
        let mut flipped = original.clone();
        match flipped.first_mut() {
            Some(first) => *first ^= 0xFF,
            None => flipped.push(0),
        }
        std::fs::write(&mirrored, &flipped).expect("write flipped source");
        let moved = engine_version_hash_for(&mirror_manifest).hex != baseline;
        std::fs::write(&mirrored, &original).expect("restore mirrored source");
        if !moved {
            uncovered.extend(targets.iter().map(|target| format!("{target}: {file}")));
        }
    }
    assert!(
        uncovered.is_empty(),
        "flipping one byte of these persisted-target sources left ENGINE_VERSION_HASH \
         unchanged, so a change to them would serve stale persisted results:\n{}",
        uncovered.join("\n")
    );
}

/// The Cargo.lock stanzas of every crate named in `engine_hash_closure.txt`.
fn closure_stanzas() -> Vec<LockPackage> {
    let read = |rel: &str| {
        let path = real_manifest_dir().join(rel);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
    };
    let closure: BTreeSet<String> = parse_closure_manifest(&read("engine_hash_closure.txt"))
        .into_iter()
        .collect();
    parse_cargo_lock_stanzas(&read("../../Cargo.lock"))
        .into_iter()
        .filter(|package| closure.contains(&package.name))
        .collect()
}

#[test]
fn every_path_crate_in_the_engine_hash_closure_is_classified() {
    let path_crates: BTreeSet<String> = closure_stanzas()
        .into_iter()
        .filter(|package| package.source.is_none())
        .map(|package| package.name)
        .collect();
    for expected in ["reify-eval", "reify-shell-extract"] {
        assert!(
            path_crates.contains(expected),
            "{expected} must be among the closure's path crates, got {path_crates:?}"
        );
    }

    let mut rows_per_crate: BTreeMap<&str, usize> = BTreeMap::new();
    for row in WORKSPACE_CRATE_COVERAGE {
        *rows_per_crate.entry(row.crate_name).or_default() += 1;
    }
    let mut problems: Vec<String> = Vec::new();
    for (crate_name, rows) in &rows_per_crate {
        if *rows > 1 {
            problems.push(format!("{crate_name}: {rows} rows; keep exactly one"));
        }
        if !path_crates.contains(*crate_name) {
            problems.push(format!(
                "{crate_name}: not a path crate in reify-eval's closure; remove the row"
            ));
        }
    }
    for crate_name in &path_crates {
        if !rows_per_crate.contains_key(crate_name.as_str()) {
            problems.push(format!(
                "{crate_name}: unclassified. Its Cargo.lock version is a constant, so the \
                 closure pin never invalidates on a source change; add a row: \
                 Hashed(paths) or NotHashed(reason)"
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "WORKSPACE_CRATE_COVERAGE (src/engine_hash_algo.rs) must classify every path crate \
         in engine_hash_closure.txt exactly once:\n{}",
        problems.join("\n")
    );
}

#[test]
fn every_non_path_closure_member_is_registry_sourced() {
    let offenders: Vec<String> = closure_stanzas()
        .into_iter()
        .filter_map(|package| {
            let source = package.source?;
            (!source.starts_with("registry+"))
                .then(|| format!("{} {}: {source}", package.name, package.version))
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "these closure members are neither registry- nor path-sourced. (name, version) does \
         not determine a git/[patch] crate's content, so the closure pin would not \
         invalidate on a change; fold source/checksum into cargo_lock_closure_pins:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn each_hashed_row_names_paths_inside_its_own_crate() {
    let mut misplaced: Vec<String> = Vec::new();
    for row in WORKSPACE_CRATE_COVERAGE {
        let Coverage::Hashed(paths) = row.coverage else {
            continue;
        };
        let own_prefix = format!("../{}/", row.crate_name);
        for path in paths {
            let inside = if row.crate_name == "reify-eval" {
                !path.starts_with("../")
            } else {
                path.starts_with(&own_prefix)
            };
            if !inside {
                misplaced.push(format!("{}: {path}", row.crate_name));
            }
        }
    }
    assert!(
        misplaced.is_empty(),
        "a Hashed row's paths are relative to crates/reify-eval and must lie inside the \
         row's own crate (reify-eval's own paths carry no `../`; any other crate's start \
         with `../<crate_name>/`), so each row's crate_name stays truthful:\n{}",
        misplaced.join("\n")
    );
}

// ── ENGINE_VERSION_HASH const tests ──────────────────────────────────────

#[test]
fn engine_version_hash_const_is_thirty_two_lowercase_hex_chars() {
    assert_eq!(
        crate::persistent_cache::ENGINE_VERSION_HASH.len(),
        32,
        "ENGINE_VERSION_HASH must be exactly 32 chars, got {:?}",
        crate::persistent_cache::ENGINE_VERSION_HASH
    );
    assert!(
        crate::persistent_cache::ENGINE_VERSION_HASH
            .chars()
            .all(|c| matches!(c, '0'..='9' | 'a'..='f')),
        "ENGINE_VERSION_HASH must be all lowercase hex, got {:?}",
        crate::persistent_cache::ENGINE_VERSION_HASH
    );
}

#[test]
fn engine_version_hash_const_is_not_all_zeros() {
    // A regression that wires up an empty contributor list (or fails to read
    // any file) would collapse to the all-zeros sentinel. A real build with at
    // least one non-empty contributor cannot collide on this value.
    assert_ne!(
        crate::persistent_cache::ENGINE_VERSION_HASH,
        "00000000000000000000000000000000",
        "ENGINE_VERSION_HASH must not be the all-zeros sentinel"
    );
}

// ── compose_engine_version_hash tests ────────────────────────────────────

#[test]
fn compose_engine_version_hash_returns_32char_lowercase_hex() {
    let h = compose_engine_version_hash(&[b"hello", b"world"]);
    assert_eq!(h.len(), 32, "expected 32 hex chars, got {:?}", h);
    assert!(
        h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
        "expected all lowercase hex chars, got {:?}",
        h
    );
}

#[test]
fn compose_engine_version_hash_is_deterministic_for_same_input() {
    let parts: &[&[u8]] = &[b"reify", b"engine", b"version"];
    let h1 = compose_engine_version_hash(parts);
    let h2 = compose_engine_version_hash(parts);
    assert_eq!(h1, h2);
}

/// PRD-required sentinel (docs/prds/v0_3/persistent-fea-cache.md §"Cache
/// invalidation on engine version"): any single-byte flip in any contributor
/// must change the hash. DO NOT REMOVE without revisiting the PRD section.
#[test]
fn compose_engine_version_hash_flipping_one_contributor_changes_hash_prd_sentinel() {
    let contributors: &[&[u8]] = &[b"alpha", b"beta", b"gamma"];
    let baseline = compose_engine_version_hash(contributors);

    for (ci, contributor) in contributors.iter().enumerate() {
        for bi in 0..contributor.len() {
            let mut perturbed: Vec<Vec<u8>> = contributors.iter().map(|c| c.to_vec()).collect();
            perturbed[ci][bi] ^= 0xFF;
            let perturbed_refs: Vec<&[u8]> = perturbed.iter().map(|v| v.as_slice()).collect();
            let h = compose_engine_version_hash(&perturbed_refs);
            assert_ne!(
                h, baseline,
                "hash unchanged after flipping byte {} of contributor {}",
                bi, ci
            );
        }
    }
}

#[test]
fn compose_engine_version_hash_is_order_sensitive() {
    let a: &[&[u8]] = &[b"first", b"second"];
    let b: &[&[u8]] = &[b"second", b"first"];
    assert_ne!(
        compose_engine_version_hash(a),
        compose_engine_version_hash(b),
        "hash must differ when contributor order changes"
    );
}

#[test]
fn compose_engine_version_hash_length_prefix_prevents_concat_collision() {
    // Without length-prefix framing, [b"ab", b"c"] and [b"a", b"bc"]
    // would concatenate to the same bytes "abc" and hash identically.
    let a: &[&[u8]] = &[b"ab", b"c"];
    let b: &[&[u8]] = &[b"a", b"bc"];
    assert_ne!(
        compose_engine_version_hash(a),
        compose_engine_version_hash(b),
        "length-prefix framing must prevent concat collision"
    );
}

#[test]
fn compose_engine_version_hash_drop_one_contributor_changes_hash() {
    let full: &[&[u8]] = &[b"foo", b"bar", b"baz"];
    let dropped: &[&[u8]] = &[b"foo", b"bar"];
    assert_ne!(
        compose_engine_version_hash(full),
        compose_engine_version_hash(dropped),
        "dropping a contributor must change the hash"
    );
}

#[test]
fn compose_engine_version_hash_pins_fixed_input_to_exact_hex_literal() {
    // Pins the single canonical algorithm in `src/engine_hash_algo.rs`
    // against drift. Because `build.rs` uses that SAME source via
    // `include!()`, any change to the length-prefix scheme, hash
    // primitive, or hex formatting simultaneously breaks this test AND
    // changes the emitted ENGINE_VERSION_HASH — making the drift
    // immediately visible in CI.
    // Update this literal deliberately whenever the algorithm changes.
    let h = compose_engine_version_hash(&[b"reify", b"engine"]);
    assert_eq!(
        h, "30b30882195f8e834bdbd936fa5324e0",
        "algorithm drift detected — update this literal in the same commit"
    );
}

// ── walk_contributor tests ────────────────────────────────────────────────
//
// These tests verify `crate::engine_hash_algo::walk_contributor`, which is
// the SINGLE source of truth for both the library (via engine_hash_algo.rs)
// and build.rs (via `include!()` of the same file).

#[test]
fn walk_contributor_for_a_single_file_root_emits_rerun_path_for_the_file_and_two_framed_parts() {
    use std::io::Write as _;

    let mut tmpfile = tempfile::NamedTempFile::new().expect("must create tempfile");
    tmpfile.write_all(b"hello").expect("must write to tempfile");
    tmpfile.flush().expect("must flush tempfile");
    let path = tmpfile.path().to_path_buf();

    let walk = crate::engine_hash_algo::walk_contributor("label", &path);

    assert_eq!(
        walk.rerun_paths,
        vec![path.clone()],
        "single-file root: rerun_paths must be [the file itself]"
    );
    assert_eq!(
        walk.parts,
        vec![b"label".to_vec(), b"hello".to_vec()],
        "single-file root: parts must be [label_bytes, file_bytes]"
    );
}

/// PRIMARY regression guard for review issue #1: the build script must emit
/// a `cargo:rerun-if-changed` directive for the directory itself — not just
/// the files inside it — so that adding a brand-new file to a contributor
/// directory triggers a rebuild and includes the new file's bytes in
/// ENGINE_VERSION_HASH. Without the directory-level directive, cargo only
/// re-runs when an already-listed file changes; a new file is silently
/// excluded from the hash. DO NOT REMOVE this test without understanding
/// that consequence.
#[test]
fn walk_contributor_for_a_directory_root_emits_rerun_path_for_the_directory_itself_so_added_files_trigger_rebuild()
 {
    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let dir_path = tmpdir.path().to_path_buf();
    let file_path = dir_path.join("foo.rs");
    std::fs::write(&file_path, b"// content").expect("must write file");

    let walk = crate::engine_hash_algo::walk_contributor("root", &dir_path);

    assert!(
        walk.rerun_paths.contains(&dir_path),
        "directory walk must emit rerun_path for the directory itself (issue #1 fix): \
         adding a new file to a contributor dir must trigger a rebuild; \
         got: {:?}",
        walk.rerun_paths
    );
    assert!(
        walk.rerun_paths.contains(&file_path),
        "directory walk must emit rerun_path for each file inside; got: {:?}",
        walk.rerun_paths
    );
}

#[test]
fn walk_contributor_for_nested_subdirectories_emits_rerun_paths_for_every_intermediate_directory() {
    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let root = tmpdir.path().to_path_buf();
    let a = root.join("a");
    let b = a.join("b");
    std::fs::create_dir_all(&b).expect("must create nested dirs");
    let file = b.join("c.rs");
    std::fs::write(&file, b"// content").expect("must write file");

    let walk = crate::engine_hash_algo::walk_contributor("root", &root);

    assert!(
        walk.rerun_paths.contains(&root),
        "must emit rerun_path for the root dir; got: {:?}",
        walk.rerun_paths
    );
    assert!(
        walk.rerun_paths.contains(&a),
        "must emit rerun_path for intermediate dir 'a'; got: {:?}",
        walk.rerun_paths
    );
    assert!(
        walk.rerun_paths.contains(&b),
        "must emit rerun_path for intermediate dir 'a/b'; got: {:?}",
        walk.rerun_paths
    );
    assert!(
        walk.rerun_paths.contains(&file),
        "must emit rerun_path for 'a/b/c.rs'; got: {:?}",
        walk.rerun_paths
    );
}

#[test]
fn walk_contributor_sorts_directory_entries_by_name_for_byte_determinism_across_platforms() {
    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let root = tmpdir.path().to_path_buf();
    // Write files out of alphabetical order to expose sort regressions.
    std::fs::write(root.join("b.rs"), b"// b").expect("must write b.rs");
    std::fs::write(root.join("a.rs"), b"// a").expect("must write a.rs");
    std::fs::write(root.join("c.rs"), b"// c").expect("must write c.rs");

    let walk = crate::engine_hash_algo::walk_contributor("root", &root);
    let walk_refs: Vec<&[u8]> = walk.parts.iter().map(|v| v.as_slice()).collect();
    let hash_from_walk = compose_engine_version_hash(&walk_refs);

    // Manually build the expected parts in alphabetical order.
    // If `walk_contributor` does NOT sort, its parts will arrive in a
    // different order and the hashes will diverge — catching a sort
    // regression on any platform regardless of filesystem iteration order.
    // Driving through the public hash surface avoids coupling to the private
    // `parts` Vec layout (e.g. if a directory-marker entry were ever
    // interleaved, step_by(2) would silently extract the wrong elements).
    let expected_parts: &[&[u8]] = &[
        b"root/a.rs",
        b"// a",
        b"root/b.rs",
        b"// b",
        b"root/c.rs",
        b"// c",
    ];
    let expected_hash = compose_engine_version_hash(expected_parts);

    assert_eq!(
        hash_from_walk, expected_hash,
        "walk_contributor must visit directory entries in sorted (alphabetical) \
         order for byte-determinism across platforms; hash mismatch indicates a \
         sort regression"
    );
}

/// Equivalence proof that directly addresses review issue #2: since build.rs
/// uses the EXACT same source for both `walk_contributor` and
/// `compose_engine_version_hash` via `include!()`, any algorithm drift in
/// either function breaks this test. The pinned hex literal (filled in during
/// step-6 GREEN) provides a standalone algorithm-drift sentinel.
#[test]
fn walk_contributor_drives_compose_engine_version_hash_end_to_end_for_a_synthetic_two_file_contributor_set()
 {
    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let root = tmpdir.path().to_path_buf();
    // Files created in reverse alphabetical order to confirm sorting:
    std::fs::write(root.join("beta.rs"), b"// beta content").expect("must write beta.rs");
    std::fs::write(root.join("alpha.rs"), b"// alpha content").expect("must write alpha.rs");

    let walk = crate::engine_hash_algo::walk_contributor("mydir", &root);
    let walk_refs: Vec<&[u8]> = walk.parts.iter().map(|v| v.as_slice()).collect();
    let hash_from_walk = compose_engine_version_hash(&walk_refs);

    // Manually construct the expected parts in sorted order to prove
    // `walk_contributor` matches the hand-crafted list.
    // For directory walk, path_bytes = "{label}/{relative_path}".
    let expected_parts: &[&[u8]] = &[
        b"mydir/alpha.rs",
        b"// alpha content",
        b"mydir/beta.rs",
        b"// beta content",
    ];
    let hash_from_manual = compose_engine_version_hash(expected_parts);

    assert_eq!(
        hash_from_walk, hash_from_manual,
        "walk_contributor output must match manually constructed parts \
         when fed through compose_engine_version_hash"
    );

    // Pinned hex literal — captured during step-6 GREEN. Any change to the
    // length-prefix scheme, hash primitive, path format, or sort order must
    // update this literal deliberately in the same commit.
    assert_eq!(
        hash_from_manual, "a2cfd904bb7edc68837b0069bafa3469",
        "algorithm drift sentinel — update this literal when the \
         length-prefix scheme, hash primitive, or path format changes"
    );
}

/// Regression guard for editor-debris leaking into the cache key.
///
/// If developer A's editor leaves `.swp`, `.orig`, `.DS_Store`, etc. in a
/// contributor directory, those bytes must NOT perturb `ENGINE_VERSION_HASH`.
/// Otherwise developer B (or CI) building the same git SHA would observe a
/// different hash → spurious cache miss + spurious `cargo:rerun-if-changed`
/// triggers.
///
/// Debris files tested (one entry per `is_editor_debris` branch):
///   `.foo.swp`       — vim swap (hidden, extension .swp)
///   `bar.swo`        — vim swap alt (extension .swo)
///   `baz.swn`        — vim swap variant (extension .swn)
///   `qux.orig`       — merge-conflict residue (extension .orig)
///   `quux.bk`        — backup (extension .bk)
///   `.DS_Store`      — macOS metadata (exact name, case-insensitive)
///   `thumbs.db`      — Windows thumbnail cache (exact name, case-insensitive)
///   `desktop.ini`    — Windows folder settings (exact name, case-insensitive)
///   `emacs_backup~`  — Emacs backup (trailing tilde)
///   `FOO.SWP`        — uppercase extension (exercises to_lowercase path)
#[test]
fn walk_contributor_filters_editor_debris_so_two_developers_produce_the_same_hash() {
    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let root = tmpdir.path().to_path_buf();

    // Real source file that must be included.
    std::fs::write(root.join("clean.rs"), b"// real source").expect("must write clean.rs");

    // Editor debris files that must be excluded from the hash and from
    // cargo:rerun-if-changed directives.
    //
    // Each entry exercises a distinct branch of `is_editor_debris`:
    //   .swp / .swo / .swn / .orig / .bk  — extension-based matches
    //   .DS_Store / thumbs.db / desktop.ini — exact-name matches (case-insensitive)
    //   emacs_backup~                        — trailing-tilde match
    //   FOO.SWP                              — case-insensitive extension match
    let debris_names = [
        ".foo.swp",
        "bar.swo",
        "baz.swn", // vim swap variant (.swn)
        "qux.orig",
        "quux.bk",
        ".DS_Store",
        "thumbs.db",   // Windows thumbnail cache (exact-name)
        "desktop.ini", // Windows folder settings (exact-name)
        "emacs_backup~",
        "FOO.SWP", // uppercase extension — exercises to_lowercase path
    ];
    for name in &debris_names {
        std::fs::write(root.join(name), b"DEBRIS - must not appear in hash")
            .unwrap_or_else(|e| panic!("must write debris file {name}: {e}"));
    }

    let walk = crate::engine_hash_algo::walk_contributor("root", &root);

    // --- rerun_paths must NOT include any debris path ---
    for name in &debris_names {
        let debris_path = root.join(name);
        assert!(
            !walk.rerun_paths.contains(&debris_path),
            "debris file '{name}' must not appear in rerun_paths but it did; \
             this means cargo would spuriously re-run the build script when \
             the editor writes/removes that debris file"
        );
    }

    // --- hash must equal the hash of [clean.rs path, clean.rs content] ---
    let walk_refs: Vec<&[u8]> = walk.parts.iter().map(|v| v.as_slice()).collect();
    let hash_from_walk = compose_engine_version_hash(&walk_refs);

    let expected_parts: &[&[u8]] = &[b"root/clean.rs", b"// real source"];
    let expected_hash = compose_engine_version_hash(expected_parts);

    assert_eq!(
        hash_from_walk, expected_hash,
        "walk_contributor must produce the same hash as a hand-constructed \
         parts list containing only the real source file; debris files must \
         not enter the hash input. If this fails, check which debris pattern \
         leaked: \
         .swp (vim swap), \
         .swo (vim swap alt), \
         .swn (vim swap variant), \
         .orig (merge residue), \
         .bk (backup), \
         .DS_Store (macOS metadata), \
         thumbs.db (Windows thumbnail cache), \
         desktop.ini (Windows folder settings), \
         trailing ~ (Emacs backup), \
         FOO.SWP (uppercase extension — case-insensitive path)"
    );
}

/// Regression guard: a debris file whose name is a bare dot-prefixed
/// extension with no stem (e.g. `.swp`, `.bak`) must be excluded from the
/// hash and from `rerun_paths`.
///
/// `std::path::Path::extension()` returns `None` for filenames like `.swp`
/// because the leading dot is treated as the start of the stem, not as a
/// separator — there is no suffix to extract.  The extension-branch in
/// `is_editor_debris` therefore silently misses such names.  A separate
/// dot-prefix branch (`name_lower.strip_prefix('.')`) is required to catch
/// them.  This test pins that the branch exists and fires correctly.
#[test]
fn walk_contributor_filters_bare_dot_prefixed_debris_names_with_no_stem() {
    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let root = tmpdir.path().to_path_buf();

    // Real source file that must be included in the hash.
    std::fs::write(root.join("clean.rs"), b"// real source").expect("must write clean.rs");

    // Bare dot-prefixed name: `Path::new(".swp").extension()` returns
    // `None`, so only a dedicated strip_prefix('.') branch catches this.
    std::fs::write(root.join(".swp"), b"DEBRIS - must not appear in hash")
        .expect("must write .swp debris file");

    let walk = crate::engine_hash_algo::walk_contributor("root", &root);

    // --- rerun_paths must NOT include the bare-name debris path ---
    let debris_path = root.join(".swp");
    assert!(
        !walk.rerun_paths.contains(&debris_path),
        "bare '.swp' debris file must not appear in rerun_paths but it did; \
         Path::extension() returns None for names with no stem before the dot, \
         so is_editor_debris needs a dedicated dot-prefix branch to catch these"
    );

    // --- hash must equal the hash of [clean.rs path, clean.rs content] ---
    let walk_refs: Vec<&[u8]> = walk.parts.iter().map(|v| v.as_slice()).collect();
    let hash_from_walk = compose_engine_version_hash(&walk_refs);

    let expected_parts: &[&[u8]] = &[b"root/clean.rs", b"// real source"];
    let expected_hash = compose_engine_version_hash(expected_parts);

    assert_eq!(
        hash_from_walk, expected_hash,
        "walk_contributor must produce the same hash as a clean-only parts list; \
         the bare '.swp' debris file must not enter the hash input. \
         If this fails, is_editor_debris is missing the dot-prefix branch \
         that handles names like '.swp' where Path::extension() returns None."
    );
}

/// Regression guard for symlinks leaking into the cache key.
///
/// `Path::is_file()` follows symlinks via `fs::metadata()` (std docs).
/// A symlink to a regular file therefore passes `is_file()` and its target
/// bytes would be framed into `parts`, making `ENGINE_VERSION_HASH`
/// machine-specific (the target path / content differs per developer or CI
/// host).  `walk_recursive` must instead use `symlink_metadata()` so that
/// symlinks — whether dangling, valid, or pointing outside the contributor
/// tree — are always silently skipped.
#[cfg(unix)]
#[test]
fn walk_contributor_skips_symlinks_via_symlink_metadata_so_machine_local_links_do_not_perturb_the_hash()
 {
    use std::os::unix::fs::symlink;

    let tmpdir = tempfile::TempDir::new().expect("must create tempdir");
    let root = tmpdir.path().to_path_buf();

    // Real contributor file that MUST be included.
    std::fs::write(root.join("real.rs"), b"// real content").expect("must write real.rs");

    // Create an external file with distinguishable content in a SEPARATE
    // tempdir so it is genuinely outside the walked directory tree.
    // (Placing it under `root` would make the walker visit it directly.)
    let extern_tmpdir = tempfile::TempDir::new().expect("must create extern tempdir");
    let outside_target = extern_tmpdir.path().join("outside.txt");
    std::fs::write(&outside_target, b"DO NOT INCLUDE").expect("must write outside target");

    // Symlink named `link.rs` points outside the contributor tree.
    let symlink_path = root.join("link.rs");
    symlink(&outside_target, &symlink_path).expect("must create symlink");

    let walk = crate::engine_hash_algo::walk_contributor("root", &root);

    // The symlink path must NOT appear in rerun_paths.
    assert!(
        !walk.rerun_paths.contains(&symlink_path),
        "symlink path must not appear in rerun_paths; got: {:?}",
        walk.rerun_paths
    );

    // The sentinel bytes from the symlink target must NOT appear anywhere
    // in parts (tested with a sliding window to defeat any framing/length
    // prefix that might split the literal across two Vec<u8> chunks).
    let sentinel = b"DO NOT INCLUDE";
    let leaked = walk
        .parts
        .iter()
        .any(|chunk| chunk.windows(sentinel.len()).any(|w| w == sentinel));
    assert!(
        !leaked,
        "symlink target bytes 'DO NOT INCLUDE' must not appear in walk.parts; \
         walk_recursive is following the symlink via is_file() instead of \
         using symlink_metadata()"
    );

    // The symlink's own path key must also not appear in parts.
    // A future regression might frame the symlink's path-key bytes (e.g.
    // `b"root/link.rs"`) without reading the target — the target-bytes check
    // above would still pass, but the hash would silently diverge.
    let path_key_leaked = walk
        .parts
        .iter()
        .any(|chunk| chunk.windows(b"link.rs".len()).any(|w| w == b"link.rs"));
    assert!(
        !path_key_leaked,
        "symlink path key bytes 'link.rs' must not appear in walk.parts; \
         a regression may be framing the symlink's path key without reading \
         its target — the hash would still diverge across machines"
    );

    // The walk hash must equal the hash of [real.rs path, real.rs content].
    let walk_refs: Vec<&[u8]> = walk.parts.iter().map(|v| v.as_slice()).collect();
    let hash_from_walk = compose_engine_version_hash(&walk_refs);

    let expected_parts: &[&[u8]] = &[b"root/real.rs", b"// real content"];
    let expected_hash = compose_engine_version_hash(expected_parts);

    assert_eq!(
        hash_from_walk, expected_hash,
        "walk_contributor hash must equal the hash of the real file only; \
         symlink target bytes must not enter the hash input"
    );
}

// ── engine-hash closure-pin tests (task 5272) ────────────────────────────
//
// These exercise the narrowed Cargo.lock contribution to ENGINE_VERSION_HASH.
// Instead of hashing the WHOLE workspace lockfile, build.rs now hashes only
// the (name, version) pins of reify-eval's build+normal (exclude-dev) closure
// (the crate NAMES listed in crates/reify-eval/engine_hash_closure.txt). The
// pure parse + filter helpers live in engine_hash_algo.rs (shared with
// build.rs via include!). PRD: docs/prds/merge-gate-compile-cost.md §3 W4/§5 C4.

/// `parse_cargo_lock_packages` extracts exactly the (name, version) pair of
/// every `[[package]]` stanza, in file order, and NOTHING else:
///   (a) the top-level lockfile `version = N` line (outside any stanza) is
///       NOT captured as a package;
///   (b) non-`[[package]]` tables (`[metadata]`, `[[patch.unused]]`) end
///       field capture — a `name`/`version` inside them is ignored;
///   (c) stanzas carrying extra `source`/`checksum`/multi-line
///       `dependencies = [...]` lines still yield exactly name+version.
#[test]
fn parse_cargo_lock_packages_extracts_name_version_in_file_order_ignoring_non_package_fields() {
    let lock = r#"# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 3

[[package]]
name = "aho-corasick"
version = "1.1.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "8e60d3430d3a69478a0e0d6c8b20f5b1a0e0c8a3b71d7d5e0e0c8a3b7"
dependencies = [
 "memchr",
]

[[package]]
name = "anyhow"
version = "1.0.86"

[[package]]
name = "zzz-workspace-crate"
version = "0.1.0"
dependencies = [
 "aho-corasick",
 "anyhow",
]

[metadata]
"some legacy metadata key" = "value"

[[patch.unused]]
name = "ghost-should-be-ignored"
version = "9.9.9"
"#;
    let pkgs = crate::engine_hash_algo::parse_cargo_lock_packages(lock);
    assert_eq!(
        pkgs,
        vec![
            ("aho-corasick".to_string(), "1.1.3".to_string()),
            ("anyhow".to_string(), "1.0.86".to_string()),
            ("zzz-workspace-crate".to_string(), "0.1.0".to_string()),
        ],
        "must capture exactly the [[package]] (name, version) pairs in file \
         order; the top-level `version = 3`, the [metadata] table, and the \
         [[patch.unused]] name/version must all be excluded"
    );
}

/// Lock text with no `[[package]]` stanzas yields an empty Vec (comment /
/// blank / top-level-version / non-package-table lines contribute nothing).
#[test]
fn parse_cargo_lock_packages_returns_empty_for_lock_without_packages() {
    let lock = "# only comments\nversion = 4\n\n[metadata]\nfoo = \"bar\"\n";
    let pkgs = crate::engine_hash_algo::parse_cargo_lock_packages(lock);
    assert!(
        pkgs.is_empty(),
        "a lock with no [[package]] stanzas must yield an empty Vec, got {pkgs:?}"
    );
}

/// `parse_closure_manifest` returns the closure crate names in file order,
/// dropping `#`-comment lines (even indented) and blank/whitespace-only
/// lines, and trimming surrounding whitespace on each remaining name.
#[test]
fn parse_closure_manifest_returns_names_in_order_dropping_comments_and_blanks() {
    let manifest = concat!(
        "# engine_hash_closure.txt header\n",
        "  # indented comment line\n",
        "\n",
        "aho-corasick\n",
        "   anyhow   \n", // surrounding whitespace must be trimmed
        "zstd\n",
        "\n",
        "# trailing comment\n",
    );
    let names = crate::engine_hash_algo::parse_closure_manifest(manifest);
    assert_eq!(
        names,
        vec![
            "aho-corasick".to_string(),
            "anyhow".to_string(),
            "zstd".to_string(),
        ],
        "must drop #-comments (incl. indented) and blank lines, trim each \
         remaining line, and preserve file order"
    );
}

/// A manifest containing only comments and blank/whitespace lines yields no
/// names.
#[test]
fn parse_closure_manifest_returns_empty_for_all_comments_and_blanks() {
    let manifest = "# only a comment\n\n   \n  # indented\n";
    let names = crate::engine_hash_algo::parse_closure_manifest(manifest);
    assert!(
        names.is_empty(),
        "an all-comment/blank manifest must yield an empty Vec, got {names:?}"
    );
}

/// Helper: hash a set of framed byte parts through the canonical composer.
fn compose_parts(parts: &[Vec<u8>]) -> String {
    let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
    compose_engine_version_hash(&refs)
}

/// (a) pins = only packages whose name ∈ closure, sorted canonically by
/// (name, version) — independent of the closure's own order; out-of-closure
/// packages are excluded.
#[test]
fn cargo_lock_closure_pins_filters_to_closure_and_sorts_by_name_version() {
    let lock = concat!(
        "version = 3\n\n",
        "[[package]]\nname = \"foo\"\nversion = \"2.0.0\"\n\n",
        "[[package]]\nname = \"bar\"\nversion = \"1.0.0\"\n\n",
        "[[package]]\nname = \"baz-out\"\nversion = \"0.5.0\"\n",
    );
    // closure passed in non-sorted order; baz-out omitted.
    let pins = crate::engine_hash_algo::cargo_lock_closure_pins(lock, &["foo", "bar"]);
    assert_eq!(
        pins,
        vec![
            ("bar".to_string(), "1.0.0".to_string()),
            ("foo".to_string(), "2.0.0".to_string()),
        ],
        "pins must include only closure members, sorted by (name, version); \
         out-of-closure baz-out excluded"
    );
}

/// `cargo_lock_closure_parts` frames each sorted pin as two byte parts
/// (name bytes, then version bytes).
#[test]
fn cargo_lock_closure_parts_frames_sorted_pins_as_name_then_version_bytes() {
    let lock = concat!(
        "[[package]]\nname = \"foo\"\nversion = \"2.0.0\"\n\n",
        "[[package]]\nname = \"bar\"\nversion = \"1.0.0\"\n",
    );
    let parts = crate::engine_hash_algo::cargo_lock_closure_parts(lock, &["foo", "bar"]);
    let expected: Vec<Vec<u8>> = vec![
        b"bar".to_vec(),
        b"1.0.0".to_vec(),
        b"foo".to_vec(),
        b"2.0.0".to_vec(),
    ];
    assert_eq!(
        parts, expected,
        "parts must be [name, version] byte pairs in (name, version)-sorted order"
    );
}

/// (b) ORDER-INDEPENDENCE: two locks with the same closure packages in
/// different stanza order produce identical pins, parts, AND compose hash.
#[test]
fn cargo_lock_closure_is_independent_of_stanza_order() {
    let lock_fwd = concat!(
        "[[package]]\nname = \"foo\"\nversion = \"2.0.0\"\n\n",
        "[[package]]\nname = \"bar\"\nversion = \"1.0.0\"\n",
    );
    let lock_rev = concat!(
        "[[package]]\nname = \"bar\"\nversion = \"1.0.0\"\n\n",
        "[[package]]\nname = \"foo\"\nversion = \"2.0.0\"\n",
    );
    let closure = &["foo", "bar"];
    assert_eq!(
        crate::engine_hash_algo::cargo_lock_closure_pins(lock_fwd, closure),
        crate::engine_hash_algo::cargo_lock_closure_pins(lock_rev, closure),
        "pins must not depend on stanza order in the lock"
    );
    let parts_fwd = crate::engine_hash_algo::cargo_lock_closure_parts(lock_fwd, closure);
    let parts_rev = crate::engine_hash_algo::cargo_lock_closure_parts(lock_rev, closure);
    assert_eq!(
        parts_fwd, parts_rev,
        "parts must be stanza-order-independent"
    );
    assert_eq!(
        compose_parts(&parts_fwd),
        compose_parts(&parts_rev),
        "compose hash must be stanza-order-independent"
    );
}

/// (c) BT-6: two locks differing ONLY in an OUT-OF-closure package's version
/// produce identical parts AND identical compose hash — the persistent FEA
/// cache survives an unrelated dep bump.
#[test]
fn cargo_lock_closure_out_of_closure_version_bump_leaves_parts_and_hash_unchanged() {
    let closure = &["foo"];
    let lock_a = concat!(
        "[[package]]\nname = \"foo\"\nversion = \"1.0.0\"\n\n",
        "[[package]]\nname = \"other-out\"\nversion = \"1.0.0\"\n",
    );
    let lock_b = concat!(
        "[[package]]\nname = \"foo\"\nversion = \"1.0.0\"\n\n",
        "[[package]]\nname = \"other-out\"\nversion = \"9.9.9\"\n",
    );
    let parts_a = crate::engine_hash_algo::cargo_lock_closure_parts(lock_a, closure);
    let parts_b = crate::engine_hash_algo::cargo_lock_closure_parts(lock_b, closure);
    assert_eq!(
        parts_a, parts_b,
        "BT-6: an out-of-closure version bump must not change the parts"
    );
    assert_eq!(
        compose_parts(&parts_a),
        compose_parts(&parts_b),
        "BT-6: an out-of-closure version bump must not change the compose hash"
    );
}

/// (d) BT-7: two locks differing in an IN-closure package's version produce
/// different parts AND different compose hash — sound invalidation.
#[test]
fn cargo_lock_closure_in_closure_version_bump_changes_parts_and_hash() {
    let closure = &["foo"];
    let lock_a = "[[package]]\nname = \"foo\"\nversion = \"1.0.0\"\n";
    let lock_b = "[[package]]\nname = \"foo\"\nversion = \"1.0.1\"\n";
    let parts_a = crate::engine_hash_algo::cargo_lock_closure_parts(lock_a, closure);
    let parts_b = crate::engine_hash_algo::cargo_lock_closure_parts(lock_b, closure);
    assert_ne!(
        parts_a, parts_b,
        "BT-7: an in-closure version bump must change the parts"
    );
    assert_ne!(
        compose_parts(&parts_a),
        compose_parts(&parts_b),
        "BT-7: an in-closure version bump must change the compose hash"
    );
}

/// (e) a closure name absent from the lock contributes nothing (silently
/// skipped), and two same-named stanzas at different versions BOTH appear
/// (the filter is name-based, over-approximating in the safe direction).
#[test]
fn cargo_lock_closure_pins_skips_absent_names_and_keeps_duplicate_named_versions() {
    let lock = concat!(
        "[[package]]\nname = \"foo\"\nversion = \"2.0.0\"\n\n",
        "[[package]]\nname = \"foo\"\nversion = \"1.0.0\"\n",
    );
    let pins = crate::engine_hash_algo::cargo_lock_closure_pins(lock, &["foo", "absent-crate"]);
    assert_eq!(
        pins,
        vec![
            ("foo".to_string(), "1.0.0".to_string()),
            ("foo".to_string(), "2.0.0".to_string()),
        ],
        "both same-named foo stanzas must appear (sorted by version); the \
         closure name 'absent-crate' absent from the lock contributes nothing"
    );
}

/// Narrowing guard (task 5272): the workspace `Cargo.lock` must NOT appear
/// among the contributor paths. Its contribution to `ENGINE_VERSION_HASH` is
/// now narrowed to only the resolved (name, version) pins of reify-eval's
/// build+normal (exclude-dev) closure — hashed by `engine_version_hash_for`
/// from the static `engine_hash_closure.txt` manifest via
/// `cargo_lock_closure_parts`, NOT by
/// a whole-file walk. This pins that the narrowing is not reverted: a
/// re-added `"../../Cargo.lock"` entry would restore whole-lockfile
/// invalidation (any unrelated dep bump anywhere in the 716-package
/// workspace lockfile busting the persistent FEA cache).
///
/// The BT-6/BT-7 closure-pin invalidation semantics are covered by the
/// `cargo_lock_closure_*` tests above; the manifest is kept ⊇ the live
/// closure by `tests/infra/test_engine_hash_closure.sh`. PRD:
/// `docs/prds/merge-gate-compile-cost.md` §3 W4 / §5 C4.
#[test]
fn contributor_paths_exclude_workspace_cargo_lock_now_narrowed_to_closure() {
    assert!(
        !crate::engine_hash_algo::contributor_paths().any(|p| p == "../../Cargo.lock"),
        "contributor_paths() must NOT yield \"../../Cargo.lock\" — the \
         Cargo.lock contribution is narrowed to reify-eval's closure pins \
         (task 5272; hashed from engine_hash_closure.txt). \
         Actual list: {:#?}",
        crate::engine_hash_algo::contributor_paths().collect::<Vec<_>>()
    );
}
