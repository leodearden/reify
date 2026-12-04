//! The shape of the `GitOps` trait: every question is required of every
//! implementation, and every answer can say git did not give one.
//!
//! A default body lets an implementation inherit an answer it never chose, and
//! a non-`Result` return gives a caller no way to tell "git answered nothing"
//! from "git did not answer". Either one reopens the fail-soft seam this crate
//! closed, so this ratchet reads the trait's declaration and refuses both.

/// One method declared in the trait.
#[derive(Debug)]
struct Method {
    name: String,
    has_default_body: bool,
    return_type: String,
}

/// `source` with every line whose first non-blank characters are `//` removed.
fn without_comment_lines(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The byte index just past the `}` closing the `{` at `open`.
fn past_matching_brace(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (i, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return open + i + 1;
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces after byte {open} of src/git_ops.rs");
}

/// The text between the braces of `pub trait GitOps { … }`.
fn trait_body(source: &str) -> &str {
    const HEADER: &str = "pub trait GitOps {";
    let start = source
        .find(HEADER)
        .unwrap_or_else(|| panic!("src/git_ops.rs no longer declares `{HEADER}`"));
    let open = start + HEADER.len() - 1;
    let end = past_matching_brace(source, open);
    &source[open + 1..end - 1]
}

/// Every `fn` item of a trait body, in declaration order.
fn methods(body: &str) -> Vec<Method> {
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(offset) = body[rest..].find("fn ") {
        let start = rest + offset;
        let at_item_start = body[..start]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace());
        if !at_item_start {
            rest = start + 3;
            continue;
        }
        let end = start
            + body[start..]
                .find([';', '{'])
                .unwrap_or_else(|| panic!("`fn` at byte {start} of the trait never ends"));
        let signature = &body[start + 3..end];
        let name = signature
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default()
            .to_string();
        let return_type = signature
            .split_once("->")
            .map(|(_, ret)| ret.trim().to_string())
            .unwrap_or_default();
        let has_default_body = body[end..].starts_with('{');
        rest = if has_default_body {
            past_matching_brace(body, end)
        } else {
            end + 1
        };
        found.push(Method {
            name,
            has_default_body,
            return_type,
        });
    }
    found
}

#[test]
fn every_git_ops_question_is_required_and_fallible() {
    let source = without_comment_lines(include_str!("../src/git_ops.rs"));
    let methods = methods(trait_body(&source));
    assert!(
        methods.len() >= 12,
        "parsed only {} GitOps methods ({:?}); the parser no longer reads the trait, \
         so this ratchet would pass without checking anything",
        methods.len(),
        methods.iter().map(|m| &m.name).collect::<Vec<_>>(),
    );

    let offenders: Vec<String> = methods
        .iter()
        .flat_map(|m| {
            let mut why = Vec::new();
            if m.has_default_body {
                why.push(format!(
                    "`{}` has a default body, so an implementation inherits an answer it never chose",
                    m.name
                ));
            }
            if !m.return_type.starts_with("Result<") {
                why.push(format!(
                    "`{}` returns `{}`, which cannot say git did not answer",
                    m.name,
                    if m.return_type.is_empty() { "()" } else { &m.return_type },
                ));
            }
            why
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "every GitOps method must be required (no default body) and return a `Result`:\n  {}",
        offenders.join("\n  "),
    );
}

/// The parser finds a default body and a non-`Result` return where they are,
/// so the ratchet above discriminates rather than passing on what it skips.
#[test]
fn the_shape_parser_sees_default_bodies_and_infallible_returns() {
    let body = "
        fn required(&self) -> Result<u8, E>;
        fn defaulted(&self, xs: &[String]) -> Result<Vec<u8>, E> {
            if xs.is_empty() { return Ok(vec![]); }
            Ok(vec![1])
        }
        fn infallible(&self) -> Vec<String>;
        fn unit(&self);
    ";
    let parsed: Vec<(String, bool, String)> = methods(body)
        .into_iter()
        .map(|m| (m.name, m.has_default_body, m.return_type))
        .collect();
    assert_eq!(
        parsed,
        vec![
            ("required".into(), false, "Result<u8, E>".into()),
            ("defaulted".into(), true, "Result<Vec<u8>, E>".into()),
            ("infallible".into(), false, "Vec<String>".into()),
            ("unit".into(), false, String::new()),
        ],
    );
}
