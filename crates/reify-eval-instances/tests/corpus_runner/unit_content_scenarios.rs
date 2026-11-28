//! Scenarios C1 to C3 (docs/prds/instances-on-the-core.md section 10): a
//! unit's content is what it means. Each runs over every corpus source that
//! parses, except a runnable rejection, and checks that the units the
//! second output builds are there with the syntax tree as the oracle.

use reify_ast::{Declaration, MemberDecl};
use reify_core::{ModulePath, PathName, Severity};
use reify_eval_source::{Definition, Member, MemberOrigin, SourceOutput, compile_entry};

use crate::compile_step::entry_file;
use crate::corpus_tree::{self, LoadedEntry, Problem};
use crate::expectation::Form;
use crate::parse_check::first_parse_fault;
use crate::ready::ready_entries;

/// The sources the scenarios cover: every entry whose entry file parses,
/// except a runnable rejection, whose source is expected to fail. The
/// problems are those met loading the corpus and its bookkeeping.
fn scenario_sources() -> (Vec<LoadedEntry>, Vec<Problem>) {
    let (ready, problems) = ready_entries();
    let runnable_rejections: Vec<_> = ready
        .iter()
        .filter(|entry| rejects_as_written(entry))
        .map(|entry| entry.id.clone())
        .collect();
    // ready_entries loads the same corpus and has reported its problems.
    let (entries, _) = corpus_tree::load_corpus(&corpus_tree::corpus_root());
    let sources = entries
        .into_iter()
        .filter(|entry| {
            entry_file(entry).is_some_and(|file| first_parse_fault(&file.text).is_none())
                && !runnable_rejections.contains(&entry.id)
        })
        .collect();
    (sources, problems)
}

/// Whether `entry` expects its source as written to be rejected.
fn rejects_as_written(entry: &LoadedEntry) -> bool {
    entry
        .record
        .expect
        .iter()
        .any(|row| row.after_edit.is_none() && matches!(row.form, Form::CompileError { .. }))
}

/// The text of `entry`'s entry file; every scenario source has one.
fn entry_text(entry: &LoadedEntry) -> &str {
    match entry_file(entry) {
        Some(file) => &file.text,
        None => panic!("`{}`, a scenario source, has one entry file", entry.id),
    }
}

/// The second output of `entry` with `text` in place of its entry file's.
/// A refusal fails the source, and so does an error, unless the entry
/// expects one: a rejection whose rule a later leaf builds may report errors
/// on the way.
fn compiled(entry: &LoadedEntry, text: &str) -> Result<SourceOutput, Problem> {
    let Some(file) = entry_file(entry) else {
        return Err(Problem::new(&entry.id, "has no one entry file to compile"));
    };
    let output =
        compile_entry(&entry.sources.import_root.join(&file.name), text).map_err(|refusal| {
            Problem::new(
                &entry.id,
                format!("the second output refused it: {refusal:?}"),
            )
        })?;
    if !rejects_as_written(entry)
        && let Some(error) = output
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return Err(Problem::new(
            &entry.id,
            format!("reported the error {:?}: {}", error.code, error.message),
        ));
    }
    Ok(output)
}

/// The definitions the entry file declares.
fn definitions_of_entry(output: &SourceOutput) -> Vec<&Definition> {
    output
        .definitions
        .iter()
        .filter(|definition| definition.name.module().is_none())
        .collect()
}

/// The structure and occurrence definitions `text` declares, each as its
/// name and its own body.
fn written_definitions(text: &str) -> Vec<(String, Vec<MemberDecl>)> {
    reify_syntax::parse(text, ModulePath::single("corpus_entry"))
        .declarations
        .into_iter()
        .filter_map(|declaration| match declaration {
            Declaration::Structure(def) => Some((def.name, def.members)),
            Declaration::Occurrence(def) => Some((def.name, def.members)),
            _ => None,
        })
        .collect()
}

/// Whether the written member `decl` has an expression of its own the
/// output must build a unit for: an unguarded top-level param's default,
/// let's value or constraint's verdict.
fn has_own_unit(decl: &MemberDecl) -> bool {
    match decl {
        MemberDecl::Param(param) => param.default.is_some() && param.where_clause.is_none(),
        MemberDecl::Let(binding) => binding.where_clause.is_none(),
        MemberDecl::Constraint(constraint) => constraint.where_clause.is_none(),
        _ => false,
    }
}

/// How the units of `definition`, whose body is `written`, fall short of
/// what the body writes. Its own members lower the body one to one and in
/// order (scenario C6).
fn unit_problems(written: &[MemberDecl], definition: &Definition) -> Vec<String> {
    let own: Vec<&Member> = definition
        .members
        .iter()
        .filter(|member| member.origin == MemberOrigin::Own)
        .collect();
    if own.len() != written.len() {
        return vec![format!(
            "writes {} members, its table lists {} of its own",
            written.len(),
            own.len()
        )];
    }
    let mut problems = Vec::new();
    for (at, (decl, member)) in written.iter().zip(own).enumerate() {
        let name = member.name.as_ref().map(PathName::as_str);
        match member.unit {
            None if has_own_unit(decl) => {
                problems.push(format!("member {at} ({name:?}) has no unit"));
            }
            Some(id) if id.index() >= definition.units.len() => problems.push(format!(
                "member {at} ({name:?}) names unit {}, of {} units",
                id.index(),
                definition.units.len()
            )),
            _ => {}
        }
    }
    problems
}

/// How the units `output` builds for the entry file `text` of `entry` fall
/// short of what it writes.
fn vacuity_problems(entry: &LoadedEntry, text: &str, output: &SourceOutput) -> Vec<Problem> {
    let listed = definitions_of_entry(output);
    let mut problems = Vec::new();
    for (name, members) in written_definitions(text) {
        let subject = format!("{} `{name}`", entry.id);
        match listed
            .iter()
            .find(|definition| definition.name.name().as_str() == name)
        {
            None => problems.push(Problem::new(&subject, "is not in the list")),
            Some(definition) => problems.extend(
                unit_problems(&members, definition)
                    .into_iter()
                    .map(|what| Problem::new(&subject, what)),
            ),
        }
    }
    problems
}

/// How two lowerings of one program differ, one line per definition.
fn list_differences(before: &SourceOutput, after: &SourceOutput) -> Vec<String> {
    let before: Vec<&Definition> = before.definitions.iter().collect();
    let after: Vec<&Definition> = after.definitions.iter().collect();
    if before.len() != after.len() {
        return vec![format!(
            "the list holds {} definitions, then {}",
            before.len(),
            after.len()
        )];
    }
    before
        .into_iter()
        .zip(after)
        .filter_map(|(before, after)| {
            let differing = definition_differences(before, after);
            (!differing.is_empty()).then(|| {
                format!(
                    "`{}` differs in its {}",
                    before.name.name().as_str(),
                    differing.join(", ")
                )
            })
        })
        .collect()
}

/// The parts in which two definitions differ.
fn definition_differences(before: &Definition, after: &Definition) -> Vec<&'static str> {
    let Definition {
        name,
        members,
        units,
        uses,
    } = before;
    [
        ("name", *name == after.name),
        ("member table", *members == after.members),
        ("units", *units == after.units),
        ("uses", *uses == after.uses),
    ]
    .into_iter()
    .filter(|(_, equal)| !equal)
    .map(|(part, _)| part)
    .collect()
}

/// Fail once, listing every problem.
fn assert_no_problems(scenario: &str, problems: &[Problem]) {
    let listed: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert!(
        problems.is_empty(),
        "{scenario}: {} problems in the corpus at {}:\n{}",
        problems.len(),
        corpus_tree::corpus_root().display(),
        listed.join("\n")
    );
}

/// `text` respelled: a comment line before every line, and every line but a
/// pragma indented.
fn respelled(text: &str) -> String {
    text.lines()
        .map(|line| {
            let indent = if line.starts_with('#') { "" } else { "  " };
            format!("// C2: a comment\n{indent}{line}\n")
        })
        .collect()
}

/// Scenario C2: a source respelled, with comments and indentation added,
/// lowers to the same definition list, every unit unchanged.
#[test]
fn scenario_c2() {
    let (sources, mut problems) = scenario_sources();
    let mut covered = 0usize;
    for entry in &sources {
        let text = entry_text(entry);
        let outputs = compiled(entry, text)
            .and_then(|original| Ok((compiled(entry, &respelled(text))?, original)));
        let (respelled_output, original) = match outputs {
            Ok(outputs) => outputs,
            Err(problem) => {
                problems.push(problem);
                continue;
            }
        };
        covered += 1;
        problems.extend(
            list_differences(&original, &respelled_output)
                .into_iter()
                .map(|what| Problem::new(&entry.id, format!("respelled, {what}"))),
        );
        problems.extend(vacuity_problems(entry, text, &original));
    }
    println!("C2: {covered} sources covered of {}", sources.len());
    assert_no_problems("C2", &problems);
    assert_eq!(covered, sources.len(), "C2 covers every source of its set");
    assert!(covered > 0, "C2 covers some source");
}
