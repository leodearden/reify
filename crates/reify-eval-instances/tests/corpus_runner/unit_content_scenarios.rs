//! Scenarios C1 to C3 (docs/prds/instances-on-the-core.md section 10): a
//! unit's content is what it means. Each runs over every corpus source that
//! parses, except a runnable rejection, and checks that the units the
//! second output builds are there with the syntax tree as the oracle.

use reify_ast::{Declaration, MemberDecl};
use reify_core::{DefinitionName, ModulePath, PathName, Severity, SourceSpan};
use reify_eval_source::{
    Argument, ArgumentScope, Definition, Member, MemberOrigin, SourceOutput, compile_entry,
};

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

/// A structure or occurrence definition as the entry file writes it.
struct WrittenDefinition {
    name: String,
    members: Vec<MemberDecl>,
    span: SourceSpan,
}

/// The structure and occurrence definitions `text` declares, in order.
fn written_definitions(text: &str) -> Vec<WrittenDefinition> {
    reify_syntax::parse(text, ModulePath::single("corpus_entry"))
        .declarations
        .into_iter()
        .filter_map(|declaration| match declaration {
            Declaration::Structure(def) => Some(WrittenDefinition {
                name: def.name,
                members: def.members,
                span: def.span,
            }),
            Declaration::Occurrence(def) => Some(WrittenDefinition {
                name: def.name,
                members: def.members,
                span: def.span,
            }),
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

/// An argument the oracle expects a member to list.
struct ExpectedArgument<'d> {
    parameter: &'d str,
    written: ArgumentScope,
    guarded: bool,
    has_unit: bool,
}

/// The arguments the written member `decl` must list, in source order: an
/// unguarded single sub's call-form arguments, then its braces assignments,
/// and an unguarded applied constraint definition's arguments. A braces
/// assignment with a guard has no unit, and nor does any assignment of
/// braces that also declare a `let`. `None` for every other member.
fn expected_arguments(decl: &MemberDecl) -> Option<Vec<ExpectedArgument<'_>>> {
    match decl {
        MemberDecl::Sub(sub)
            if sub.where_clause.is_none() && !sub.is_collection && sub.keyed_members.is_empty() =>
        {
            let braces_let = sub
                .body
                .as_ref()
                .is_some_and(|body| body.iter().any(|m| matches!(m, MemberDecl::Let(_))));
            let braces = sub
                .guarded_spec_param_overrides()
                .map(|(parameter, _, guard)| ExpectedArgument {
                    parameter,
                    written: ArgumentScope::Braces,
                    guarded: guard.is_some(),
                    has_unit: guard.is_none() && !braces_let,
                });
            Some(sub.args.iter().map(call_argument).chain(braces).collect())
        }
        MemberDecl::ConstraintInst(applied) if applied.where_clause.is_none() => {
            Some(applied.args.iter().map(call_argument).collect())
        }
        _ => None,
    }
}

/// An argument written in a call's parentheses: it always has a unit.
fn call_argument((parameter, _): &(String, reify_ast::Expr)) -> ExpectedArgument<'_> {
    ExpectedArgument {
        parameter,
        written: ArgumentScope::Call,
        guarded: false,
        has_unit: true,
    }
}

/// How the arguments `listed` depart from those `expected`, for a
/// definition of `units` units.
fn argument_problems(
    expected: &[ExpectedArgument<'_>],
    listed: &[Argument],
    units: usize,
) -> Vec<String> {
    if expected.len() != listed.len() {
        return vec![format!(
            "writes {} arguments, its entry lists {}",
            expected.len(),
            listed.len()
        )];
    }
    let mut problems = Vec::new();
    for (at, (expected, argument)) in expected.iter().zip(listed).enumerate() {
        let shape = (expected.parameter, expected.written, expected.guarded);
        let listed_shape = (
            argument.parameter.as_str(),
            argument.written,
            argument.guarded,
        );
        if shape != listed_shape {
            problems.push(format!(
                "argument {at} is {listed_shape:?}, written {shape:?} (parameter, scope, guarded)"
            ));
        }
        match argument.unit {
            Some(id) if !expected.has_unit => problems.push(format!(
                "argument {at} (`{}`) has unit {}, and must have none",
                expected.parameter,
                id.index()
            )),
            Some(id) if id.index() >= units => problems.push(format!(
                "argument {at} (`{}`) names unit {}, of {units} units",
                expected.parameter,
                id.index()
            )),
            None if expected.has_unit => problems.push(format!(
                "argument {at} (`{}`) has no unit",
                expected.parameter
            )),
            _ => {}
        }
    }
    problems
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
        if let Some(expected) = expected_arguments(decl) {
            problems.extend(
                argument_problems(&expected, &member.arguments, definition.units.len())
                    .into_iter()
                    .map(|what| format!("member {at} ({name:?}): {what}")),
            );
        }
    }
    problems
}

/// How the units `output` builds for the entry file `text` of `entry` fall
/// short of what it writes.
fn vacuity_problems(entry: &LoadedEntry, text: &str, output: &SourceOutput) -> Vec<Problem> {
    let listed = definitions_of_entry(output);
    let mut problems = Vec::new();
    for written in written_definitions(text) {
        let subject = format!("{} `{}`", entry.id, written.name);
        match listed
            .iter()
            .find(|definition| definition.name.name().as_str() == written.name)
        {
            None => problems.push(Problem::new(&subject, "is not in the list")),
            Some(definition) => problems.extend(
                unit_problems(&written.members, definition)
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

/// `text` with a copy of its definition `written` appended, the copy's
/// header naming `copy` and its body as written; `None` when the header's
/// name is not found after `def`.
fn with_copy(text: &str, written: &WrittenDefinition, copy: &str) -> Option<String> {
    let declaration = text.get(written.span.start as usize..written.span.end as usize)?;
    let is_identifier = |c: char| c.is_alphanumeric() || c == '_';
    let header = declaration.match_indices("def").find_map(|(at, _)| {
        let before_ok = declaration[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !is_identifier(c));
        let after = &declaration[at + 3..];
        let name_at = at + 3 + (after.len() - after.trim_start().len());
        let rest = declaration[name_at..].strip_prefix(written.name.as_str())?;
        let after_ok = rest.chars().next().is_none_or(|c| !is_identifier(c));
        (before_ok && after_ok && name_at > at + 3).then_some(name_at)
    })?;
    let renamed = format!(
        "{}{copy}{}",
        &declaration[..header],
        &declaration[header + written.name.len()..]
    );
    Some(format!("{text}\n{renamed}\n"))
}

/// Scenario C1: a definition copied under another name, its body as
/// written, has the same member table, the same units, unit by unit, and the
/// same uses. The oracle checks the units of the source's own definitions in
/// the first compile with a copy.
#[test]
fn scenario_c1() {
    let (sources, mut problems) = scenario_sources();
    let mut covered = 0usize;
    for entry in &sources {
        let text = entry_text(entry);
        let mut source_problems = Vec::new();
        let mut oracle_checked = false;
        for written in written_definitions(text) {
            let subject = format!("{} `{}`", entry.id, written.name);
            let copy = format!("{}C1Copy", written.name);
            let Some(copied) = with_copy(text, &written, &copy) else {
                source_problems.push(Problem::new(&subject, "its header names it after `def`"));
                continue;
            };
            let output = match compiled(entry, &copied) {
                Ok(output) => output,
                Err(problem) => {
                    source_problems.push(Problem::new(&subject, format!("copied, {problem}")));
                    continue;
                }
            };
            if !oracle_checked {
                source_problems.extend(vacuity_problems(entry, text, &output));
                oracle_checked = true;
            }
            let original = output
                .definitions
                .get(&DefinitionName::new(None, identifier(&written.name)));
            let copied = output
                .definitions
                .get(&DefinitionName::new(None, identifier(&copy)));
            match (original, copied) {
                (Some(original), Some(copied)) => {
                    let differing: Vec<&str> = definition_differences(original, copied)
                        .into_iter()
                        .filter(|part| *part != "name")
                        .collect();
                    if !differing.is_empty() {
                        source_problems.push(Problem::new(
                            &subject,
                            format!("its copy differs in its {}", differing.join(", ")),
                        ));
                    }
                }
                _ => source_problems
                    .push(Problem::new(&subject, "it or its copy is not in the list")),
            }
        }
        if source_problems.is_empty() {
            covered += 1;
        }
        problems.extend(source_problems);
    }
    println!("C1: {covered} sources covered of {}", sources.len());
    assert_no_problems("C1", &problems);
    assert_eq!(covered, sources.len(), "C1 covers every source of its set");
    assert!(covered > 0, "C1 covers some source");
}

fn identifier(text: &str) -> PathName {
    PathName::new(text).unwrap_or_else(|e| panic!("`{text}` is an identifier: {e:?}"))
}
