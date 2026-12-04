//! The boundary #13 / D-9 reuse proof (stdlib-namespace): every committed std
//! import header in `examples/`, `prj/` and `designs/` is exactly what `reify
//! fix --imports` writes. Each file's plain `import std.*` run is stripped, one
//! real `reify` process re-derives the headers, and every result must
//! byte-equal the committed file.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use reify_test_support::bin_run::{describe, run_bin};
use reify_test_support::examples_corpus::{discover_ri_files, relative_to};
use reify_test_support::missing_paths_under;
use reify_test_support::workspace_root::workspace_root;
use tempfile::tempdir;

/// The corpus roots, relative to the workspace root.
const CORPUS_ROOTS: &[&str] = &["examples", "prj", "designs"];

/// Corpus files whose std header is hand-written, each with why the tool
/// refuses to write it.
const HAND_HEADERS: &[(&str, &str)] = &[(
    "examples/material_appearance_library.ri",
    "the tool cannot attribute std.materials.appearance, whose types are reached only \
     through `.appearance.color.r` member access, so it refuses the stripped file; header \
     hand-written",
)];

/// Discovery TRIPWIRE, NOT a corpus-size target: at least this many corpus
/// files must carry a std run for the round trip to prove anything.
const MIN_STRIPPED_FILES: usize = 100;

/// Appended to every round-trip failure.
const REMEDY: &str = "Remedy: run `reify fix --imports` on the file with its `import std.*` lines \
removed and commit the result. A header the tool cannot write must be added to HAND_HEADERS \
with a reason.";

#[test]
fn fix_imports_on_every_stripped_corpus_file_reproduces_its_committed_header() {
    let root = workspace_root();
    let corpus: Vec<(String, String)> = corpus_files(root)
        .into_iter()
        .filter(|(rel, _)| !HAND_HEADERS.iter().any(|(hand, _)| hand == rel))
        .collect();

    let scratch = tempdir().expect("tempdir");
    let mut stripped_files = 0;
    let mut copies: Vec<PathBuf> = Vec::new();
    for (rel, committed) in &corpus {
        let stripped = strip_std_runs(committed);
        if stripped != *committed {
            stripped_files += 1;
        }
        copies.push(write_copy(scratch.path(), rel, &stripped));
    }
    assert!(
        stripped_files >= MIN_STRIPPED_FILES,
        "only {stripped_files} of {} corpus files under {CORPUS_ROOTS:?} carry a std import \
         run, below the MIN_STRIPPED_FILES tripwire of {MIN_STRIPPED_FILES} — did a root move, \
         or does strip_std_runs no longer recognise the tool's import lines?",
        corpus.len()
    );

    let output = fix_imports(copies.iter().map(|copy| copy.as_os_str()));
    assert!(
        output.status.success(),
        "`reify fix --imports` over the stripped corpus must succeed:\n{}",
        describe(&output)
    );

    let mismatches: Vec<String> = corpus
        .iter()
        .zip(&copies)
        .filter_map(|((rel, committed), copy)| {
            let fixed = fs::read_to_string(copy).expect("read the fixed copy");
            (fixed != *committed)
                .then(|| format!("=== {rel} ===\n{}", line_diff(committed, &fixed)))
        })
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} corpus file(s) do not carry the header `reify fix --imports` writes \
         (- committed, + tool):\n\n{}\n\n{REMEDY}",
        mismatches.len(),
        mismatches.join("\n\n")
    );
}

#[test]
fn hand_header_exclusions_exist_and_are_still_needed() {
    let root = workspace_root();
    let missing = missing_paths_under(root, HAND_HEADERS.iter().map(|(rel, _)| *rel));
    assert!(
        missing.is_empty(),
        "HAND_HEADERS names file(s) that do not exist: {missing:?}"
    );

    for (rel, reason) in HAND_HEADERS {
        let committed = fs::read_to_string(root.join(rel)).expect("read the hand-header file");
        let stripped = strip_std_runs(&committed);
        assert_ne!(
            stripped, committed,
            "HAND_HEADERS entry '{rel}' carries no `import std.*` run to strip"
        );
        let scratch = tempdir().expect("tempdir");
        let copy = write_copy(scratch.path(), rel, &stripped);
        let output = fix_imports([copy.as_os_str()]);
        let fixed = fs::read_to_string(&copy).expect("read the fixed copy");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains("not writing") && fixed == stripped,
            "HAND_HEADERS entry '{rel}' no longer matches its reason ({reason}): \
             `reify fix --imports` on the stripped file was expected to refuse it, \
             leaving it unwritten. Re-examine the reason; if the tool now writes the \
             committed header, delete the entry.\n{}",
            describe(&output)
        );
    }
}

/// Every `.ri` under [`CORPUS_ROOTS`], keyed workspace-relative, with its
/// committed text.
fn corpus_files(root: &Path) -> Vec<(String, String)> {
    CORPUS_ROOTS
        .iter()
        .flat_map(|tree| discover_ri_files(&root.join(tree)))
        .map(|path| {
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read '{}': {e}", path.display()));
            (relative_to(root, &path), text)
        })
        .collect()
}

/// `text` without its runs of plain `import std.<path>` lines, undoing each
/// of the tool's three insertion anchors (`import_headers::header_edit`): a
/// run after a `module` line and a blank line takes that blank with it
/// (AfterHeaderLine); a run opening the file or following a blank line,
/// with a blank line after it, takes the following blank (BeforeBody); a
/// run directly after other imports takes nothing more (AfterImports).
fn strip_std_runs(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut drop = vec![false; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if !is_std_import_line(lines[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < lines.len() && is_std_import_line(lines[i]) {
            drop[i] = true;
            i += 1;
        }
        let blank = |at: usize| lines[at].trim().is_empty();
        if start >= 2 && blank(start - 1) && lines[start - 2].starts_with("module ") {
            drop[start - 1] = true;
        } else if (start == 0 || blank(start - 1)) && i < lines.len() && blank(i) {
            drop[i] = true;
        }
    }
    lines
        .iter()
        .zip(&drop)
        .filter(|(_, dropped)| !**dropped)
        .map(|(line, _)| *line)
        .collect()
}

/// Whether `line` is exactly `import std.<dotted identifier path>`.
fn is_std_import_line(line: &str) -> bool {
    let Some(path) = line.trim_end_matches('\n').strip_prefix("import std.") else {
        return false;
    };
    path.split('.').all(|segment| {
        let mut chars = segment.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Write `text` to `<dir>/<rel>`, creating its directories.
fn write_copy(dir: &Path, rel: &str, text: &str) -> PathBuf {
    let copy = dir.join(rel);
    fs::create_dir_all(copy.parent().expect("a corpus file has a parent"))
        .expect("create the copy's directory");
    fs::write(&copy, text).expect("write the copy");
    copy
}

/// The lines between the common prefix and suffix of `committed` and `fixed`.
fn line_diff(committed: &str, fixed: &str) -> String {
    let old: Vec<&str> = committed.lines().collect();
    let new: Vec<&str> = fixed.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = old[prefix..old.len() - suffix]
        .iter()
        .map(|l| format!("- {l}"));
    let added = new[prefix..new.len() - suffix]
        .iter()
        .map(|l| format!("+ {l}"));
    let mut diff: Vec<String> = vec![format!("@@ line {} @@", prefix + 1)];
    diff.extend(removed.chain(added));
    if old.len() == new.len() && prefix == old.len() {
        diff.push("(lines equal; the files differ in line endings or a final newline)".into());
    }
    diff.join("\n")
}

/// One `reify fix --imports` process over `files`.
fn fix_imports<'a>(files: impl IntoIterator<Item = &'a OsStr>) -> Output {
    let flags = ["fix", "--imports"].map(OsStr::new);
    run_bin("reify", flags.into_iter().chain(files))
}
