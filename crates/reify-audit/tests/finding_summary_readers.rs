//! The adoption ratchet for typed findings: production code reads a
//! finding's fields (`kind()`, `subject()`, `detail()`, `line()`), never its
//! rendered summary. The summary is read only where it is made and where it
//! is printed: `src/model.rs`, and the bin's `print_summary`.
//!
//! A file's production region is the text before its `#[cfg(test)]` test
//! module, the crate's convention; a read is attributed to the nearest `fn`
//! declared above it.

use reify_test_support::test_package;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Where the summary is rendered and serialised; every read there is allowed.
const RENDERER: &str = "src/model.rs";

/// The one function outside the renderer allowed to read the summary.
const PRINTER: (&str, &str) = ("src/bin/reify-audit.rs", "print_summary");

/// Every `.rs` file under `dir`, recursively.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in
            std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// The lines before `source`'s `#[cfg(test)]` test module.
fn production_lines(source: &str) -> Vec<&str> {
    let lines: Vec<&str> = source.lines().collect();
    let opens_test_module = |index: usize| {
        lines[index] == "#[cfg(test)]"
            && lines[index + 1..]
                .iter()
                .find(|line| !line.is_empty() && !line.starts_with("#["))
                .is_some_and(|line| line.starts_with("mod "))
    };
    let end = (0..lines.len())
        .find(|&index| opens_test_module(index))
        .unwrap_or(lines.len());
    lines[..end].to_vec()
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with("//")
}

fn reads_summary(line: &str) -> bool {
    line.contains(".summary()") || line.contains("Finding::summary")
}

/// The name `line` declares with `fn`, if it declares one.
fn declared_fn(line: &str) -> Option<&str> {
    line.match_indices("fn ").find_map(|(at, _)| {
        let starts_a_word = line[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let name = line[at + 3..]
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or("");
        (starts_a_word && !name.is_empty()).then_some(name)
    })
}

/// The functions in `source`'s production region that read a summary, one
/// entry per reading line.
fn summary_readers(source: &str) -> Vec<&str> {
    let lines: Vec<&str> = production_lines(source)
        .into_iter()
        .filter(|line| !is_comment(line))
        .collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| reads_summary(line))
        .map(|(index, _)| {
            lines[..=index]
                .iter()
                .rev()
                .find_map(|line| declared_fn(line))
                .unwrap_or("<no fn>")
        })
        .collect()
}

#[test]
fn only_the_renderer_and_the_printer_read_a_findings_summary() {
    let root = test_package::manifest_dir();
    let mut offenders = BTreeSet::new();
    let mut printer_reads = 0;
    for file in rust_files(&root.join("src")) {
        let path = file
            .strip_prefix(root)
            .expect("under the crate")
            .to_string_lossy()
            .replace('\\', "/");
        if path == RENDERER {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("read {path}: {e}"));
        for reader in summary_readers(&source) {
            if (path.as_str(), reader) == PRINTER {
                printer_reads += 1;
            } else {
                offenders.insert(format!("{path}:{reader}"));
            }
        }
    }

    assert!(
        offenders.is_empty(),
        "production code reads a finding's rendered summary; read kind(), subject(), detail() \
         or line() instead:\n{}",
        offenders.into_iter().collect::<Vec<_>>().join("\n")
    );
    assert!(
        printer_reads > 0,
        "the walk must see {}'s own read, or it saw nothing",
        PRINTER.1
    );
}

#[test]
fn a_read_is_attributed_to_its_fn_and_the_test_module_is_not_read() {
    let source = "\
pub fn parse(f: &Finding) -> bool {
    // a comment naming f.summary() is not a read
    f
        .summary()
        .starts_with(\"x\")
}

fn keys(findings: &[Finding]) -> Vec<String> {
    findings.iter().map(Finding::summary).collect()
}

#[cfg(test)]
mod tests {
    fn reads_in_a_test(f: &Finding) -> String {
        f.summary()
    }
}
";
    assert_eq!(summary_readers(source), ["parse", "keys"]);
}
