//! Scenarios C1 to C3 (docs/prds/instances-on-the-core.md section 10): a
//! unit's content is what it means. Each runs over every corpus source that
//! parses, except a runnable rejection, and checks that the units the
//! second output builds are there with the syntax tree as the oracle.

use std::collections::HashSet;

use reify_ast::{Expr, ExprKind, FnDef, MemberDecl};
use reify_core::{DefinitionName, PathName, Severity, SourceSpan};
use reify_eval_source::{
    Argument, ArgumentScope, Definition, Marks, Member, MemberOrigin, SourceOutput, UnitId,
    compile_entry,
};

use crate::compile_step::entry_file;
use crate::corpus_tree::{self, LoadedEntry, Problem};
use crate::expectation::Form;
use crate::parse_check::first_parse_fault;
use crate::ready::ready_entries;
use crate::written_units::{
    WrittenDefinition, WrittenModule, calls, function_expressions, holds, identifier, is_number,
    own_expression, subexpressions,
};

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

/// Whether the written member `decl` has an expression of its own the
/// output must build a unit for: an unguarded top-level param's default,
/// let's value or constraint's verdict. A verdict holding one of the
/// reported `errors` did not compile to a `Bool`, so it has none.
fn has_own_unit(decl: &MemberDecl, errors: &[SourceSpan]) -> bool {
    let owns = match decl {
        MemberDecl::Param(param) => param.where_clause.is_none(),
        MemberDecl::Let(binding) => binding.where_clause.is_none(),
        MemberDecl::Constraint(constraint) => {
            constraint.where_clause.is_none() && !holds_error(constraint.expr.span, errors)
        }
        _ => false,
    };
    owns && own_expression(decl).is_some()
}

/// Whether one of `errors` lies within `span`.
fn holds_error(span: SourceSpan, errors: &[SourceSpan]) -> bool {
    errors
        .iter()
        .any(|error| span.start <= error.start && error.end <= span.end)
}

/// The spans an error `output` reported is labelled at.
fn error_spans(output: &SourceOutput) -> Vec<SourceSpan> {
    output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .flat_map(|diagnostic| diagnostic.labels.iter().map(|label| label.span))
        .collect()
}

/// An argument the oracle expects a member to list.
struct ExpectedArgument<'d> {
    parameter: &'d str,
    written: ArgumentScope,
    guarded: bool,
    has_unit: bool,
}

/// The places, in its braces, of the members written in the braces of
/// `decl`, an unguarded single sub, that must have a unit of their own: each
/// `let` and constraint written with no guard and no `auto`, as
/// `has_own_unit` judges it over the reported `errors`. Empty for every
/// other member.
fn braces_members_owning_a_unit(decl: &MemberDecl, errors: &[SourceSpan]) -> Vec<usize> {
    let MemberDecl::Sub(sub) = decl else {
        return Vec::new();
    };
    if sub.where_clause.is_some() || sub.is_collection || !sub.keyed_members.is_empty() {
        return Vec::new();
    }
    sub.body
        .iter()
        .flatten()
        .enumerate()
        .filter(|(_, member)| {
            matches!(member, MemberDecl::Let(_) | MemberDecl::Constraint(_))
                && has_own_unit(member, errors)
                && own_expression(member).is_none_or(|expr| !writes_auto(expr))
        })
        .map(|(place, _)| place)
        .collect()
}

/// Whether `auto` is written anywhere in `expr`.
fn writes_auto(expr: &Expr) -> bool {
    subexpressions(expr)
        .into_iter()
        .any(|inner| matches!(inner.kind, ExprKind::Auto { .. }))
}

/// The arguments the written member `decl` must list, in source order: an
/// unguarded single sub's call-form arguments, then its braces assignments,
/// and an unguarded applied constraint definition's arguments. Each has a
/// unit, guarded or not. `None` for every other member.
fn expected_arguments(decl: &MemberDecl) -> Option<Vec<ExpectedArgument<'_>>> {
    match decl {
        MemberDecl::Sub(sub)
            if sub.where_clause.is_none() && !sub.is_collection && sub.keyed_members.is_empty() =>
        {
            let braces = sub
                .guarded_spec_param_overrides()
                .map(|(parameter, _, guard)| ExpectedArgument {
                    parameter,
                    written: ArgumentScope::Braces,
                    guarded: guard.is_some(),
                    has_unit: true,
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
            argument.guard.is_some(),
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
/// what the body writes, given the spans of the reported `errors`. Its own
/// members lower the body one to one and in order (scenario C6).
fn unit_problems(
    written: &[MemberDecl],
    definition: &Definition,
    errors: &[SourceSpan],
) -> Vec<String> {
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
            None if has_own_unit(decl, errors) => {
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
        for place in braces_members_owning_a_unit(decl, errors) {
            let listed = member
                .braces
                .as_ref()
                .and_then(|table| table.iter().nth(place));
            match listed.and_then(|braces_member| braces_member.unit) {
                None => problems.push(format!(
                    "member {at} ({name:?}): braces member {place} has no unit"
                )),
                Some(id) if id.index() >= definition.units.len() => problems.push(format!(
                    "member {at} ({name:?}): braces member {place} names unit {}, of {} units",
                    id.index(),
                    definition.units.len()
                )),
                Some(_) => {}
            }
        }
    }
    problems
}

/// How the units `output` builds for the entry file `text` of `entry` fall
/// short of what it writes.
fn vacuity_problems(entry: &LoadedEntry, text: &str, output: &SourceOutput) -> Vec<Problem> {
    let listed = definitions_of_entry(output);
    let errors = error_spans(output);
    let mut problems = Vec::new();
    for written in WrittenModule::parse(text).definitions {
        let subject = format!("{} `{}`", entry.id, written.name);
        match listed
            .iter()
            .find(|definition| definition.name.name().as_str() == written.name)
        {
            None => problems.push(Problem::new(&subject, "is not in the list")),
            Some(definition) => problems.extend(
                unit_problems(&written.members, definition, &errors)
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
        marks: Marks {
            test,
            needs_type_arguments,
        },
    } = before;
    [
        ("name", *name == after.name),
        ("member table", *members == after.members),
        ("units", *units == after.units),
        ("uses", *uses == after.uses),
        ("test", *test == after.marks.test),
        (
            "needs type arguments",
            *needs_type_arguments == after.marks.needs_type_arguments,
        ),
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
/// same uses. The copy starts at its header, so it carries no annotation and
/// is never a test. The oracle checks the units of the source's own
/// definitions in the first compile with a copy.
#[test]
fn scenario_c1() {
    let (sources, mut problems) = scenario_sources();
    let mut covered = 0usize;
    let mut compared = 0usize;
    for entry in &sources {
        let text = entry_text(entry);
        let mut source_problems = Vec::new();
        let mut oracle_checked = false;
        for written in WrittenModule::parse(text).definitions {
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
                    compared += 1;
                    let differing: Vec<&str> = definition_differences(original, copied)
                        .into_iter()
                        .filter(|part| !matches!(*part, "name" | "test"))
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
    println!(
        "C1: {covered} sources covered of {}; {compared} definitions compared with their copies",
        sources.len()
    );
    assert_no_problems("C1", &problems);
    assert_eq!(covered, sources.len(), "C1 covers every source of its set");
    assert!(covered > 0, "C1 covers some source");
    assert!(compared > 0, "C1 compares some definition with its copy");
}

/// Each unit of the entry file's definitions in `output`, with the
/// expression it stands for.
fn written_units<'w>(
    written: &'w WrittenModule,
    output: &SourceOutput,
) -> Result<Vec<(DefinitionName, UnitId, &'w Expr)>, String> {
    let mut units = Vec::new();
    for definition_written in &written.definitions {
        let name = DefinitionName::new(None, identifier(&definition_written.name));
        let Some(definition) = output.definitions.get(&name) else {
            return Err(format!("`{}` is not in the list", definition_written.name));
        };
        let expressions = written
            .unit_expressions(definition_written, definition)
            .map_err(|what| format!("`{}` {what}", definition_written.name))?;
        units.extend(
            expressions
                .into_iter()
                .map(|(id, expr)| (name.clone(), id, expr)),
        );
    }
    Ok(units)
}

/// An edit of a scenario source, and the units it must change.
struct Edit {
    text: String,
    changes: HashSet<(DefinitionName, UnitId)>,
    /// Whether every definition's member table and uses must stay as they
    /// are.
    keeps_tables: bool,
}

/// C3's literal arm: the number that the entry file's first unguarded
/// top-level param default, or let value, is, changed; only the unit that is
/// that number changes. `None` when no member writes such a number.
fn literal_edit(
    text: &str,
    written: &WrittenModule,
    units: &[(DefinitionName, UnitId, &Expr)],
) -> Option<Result<Edit, String>> {
    let number = written
        .definitions
        .iter()
        .flat_map(|definition| &definition.members)
        .find_map(number_written)?;
    let changes: HashSet<_> = units
        .iter()
        .filter(|(_, _, expr)| holds(expr.span, number.span))
        .map(|(definition, id, _)| (definition.clone(), *id))
        .collect();
    Some(
        match (with_number_changed(text, number.span), changes.len()) {
            (Some(text), 1) => Ok(Edit {
                text,
                changes,
                keeps_tables: true,
            }),
            (None, _) => Err(format!("the number at {:?} has no digit", number.span)),
            (Some(_), holding) => Err(format!(
                "{holding} units hold the number at {:?}",
                number.span
            )),
        },
    )
}

/// The number that the unguarded param's default or let's value `decl` is.
fn number_written(decl: &MemberDecl) -> Option<&Expr> {
    let value = match decl {
        MemberDecl::Param(param) if param.where_clause.is_none() => param.default.as_ref()?,
        MemberDecl::Let(binding) if binding.where_clause.is_none() => &binding.value,
        _ => return None,
    };
    is_number(value).then_some(value)
}

/// `text` with the number written at `span` changed: the last digit of its
/// mantissa moved by one, so it keeps its unit and whether it is an integer.
fn with_number_changed(text: &str, span: SourceSpan) -> Option<String> {
    let start = span.start as usize;
    let number = text.get(start..span.end as usize)?;
    let mantissa = number
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(number.len());
    let (at, digit) = number[..mantissa]
        .char_indices()
        .rfind(|(_, c)| c.is_ascii_digit())?;
    let changed = if digit == '9' {
        '8'
    } else {
        char::from(digit as u8 + 1)
    };
    let at = start + at;
    Some(format!("{}{changed}{}", &text[..at], &text[at + 1..]))
}

/// C3's function arm: the body of the entry file's first function that some
/// unit reaches, edited; exactly the units that reach it change, calling it
/// or a function whose text does. `None` when no unit reaches a function.
fn function_edit(
    text: &str,
    written: &WrittenModule,
    units: &[(DefinitionName, UnitId, &Expr)],
) -> Option<Result<Edit, String>> {
    let (function, reaching) = written.functions.iter().find_map(|function| {
        let reaching = reaching(function, &written.functions);
        units
            .iter()
            .any(|(_, _, expr)| calls(expr, &reaching))
            .then_some((function, reaching))
    })?;
    let changes = units
        .iter()
        .filter(|(_, _, expr)| calls(expr, &reaching))
        .map(|(definition, id, _)| (definition.clone(), *id))
        .collect();
    Some(
        with_function_edited(text, function)
            .map(|text| Edit {
                text,
                changes,
                keeps_tables: false,
            })
            .ok_or_else(|| format!("the body of `{}` cannot be edited", function.name)),
    )
}

/// The functions of `functions` that reach `target`: itself, and each whose
/// text calls one that does.
fn reaching<'f>(target: &'f FnDef, functions: &'f [FnDef]) -> Vec<&'f str> {
    let mut reaching = vec![target.name.as_str()];
    loop {
        let more: Vec<&str> = functions
            .iter()
            .filter(|function| {
                !reaching.contains(&function.name.as_str())
                    && function_expressions(function)
                        .into_iter()
                        .any(|expr| calls(expr, &reaching))
            })
            .map(|function| function.name.as_str())
            .collect();
        if more.is_empty() {
            return reaching;
        }
        reaching.extend(more);
    }
}

/// `text` with the body of `function` edited: a number in it changed when it
/// writes one, else a `let` added at the start of the body, written as a
/// block.
fn with_function_edited(text: &str, function: &FnDef) -> Option<String> {
    const ADDED: &str = "let c3_edit = 1; ";
    let body = function.body.as_ref()?;
    let written = body
        .let_bindings
        .iter()
        .map(|binding| &binding.value)
        .chain([&body.result_expr]);
    if let Some(number) = written
        .flat_map(subexpressions)
        .find(|expr| is_number(expr))
    {
        return with_number_changed(text, number.span);
    }
    let start = body
        .let_bindings
        .first()
        .map_or(body.result_expr.span, |binding| binding.span)
        .start as usize;
    let before = text.get(..start)?.trim_end();
    if before.ends_with('{') {
        return Some(format!("{}{ADDED}{}", &text[..start], &text[start..]));
    }
    let equals = before.strip_suffix('=')?.len();
    let end = body.result_expr.span.end as usize;
    Some(format!(
        "{}{{ {ADDED}{} }}{}",
        &text[..equals],
        text.get(start..end)?,
        &text[end..]
    ))
}

/// How the lowering `edited` of an edit departs from the lowering
/// `original`: in the units the edit changes, and in the tables it keeps.
fn edit_problems(original: &SourceOutput, edited: &SourceOutput, edit: &Edit) -> Vec<String> {
    let mut problems = Vec::new();
    match changed_units(original, edited) {
        Err(what) => problems.push(what),
        Ok(changed) if changed != edit.changes => problems.push(format!(
            "the edit changes the units {}, and must change {}",
            labels(&changed),
            labels(&edit.changes)
        )),
        Ok(_) => {}
    }
    if edit.keeps_tables {
        for (before, after) in original.definitions.iter().zip(&edited.definitions) {
            if before.members != after.members || before.uses != after.uses {
                problems.push(format!(
                    "the edit changes the member table or the uses of `{}`",
                    label(&before.name)
                ));
            }
        }
    }
    problems
}

/// The units whose content differs between two lowerings of one program,
/// or how the two lists differ in shape.
fn changed_units(
    before: &SourceOutput,
    after: &SourceOutput,
) -> Result<HashSet<(DefinitionName, UnitId)>, String> {
    if before.definitions.len() != after.definitions.len() {
        return Err(format!(
            "the list holds {} definitions, then {}",
            before.definitions.len(),
            after.definitions.len()
        ));
    }
    let mut changed = HashSet::new();
    for (before, after) in before.definitions.iter().zip(&after.definitions) {
        if before.name != after.name || before.units.len() != after.units.len() {
            return Err(format!(
                "`{}` holds {} units, then `{}` holds {}",
                label(&before.name),
                before.units.len(),
                label(&after.name),
                after.units.len()
            ));
        }
        changed.extend(
            before
                .units
                .iter()
                .zip(after.units.iter())
                .filter(|((_, unit), (_, edited))| unit.content != edited.content)
                .map(|((id, _), _)| (before.name.clone(), id)),
        );
    }
    Ok(changed)
}

fn labels(units: &HashSet<(DefinitionName, UnitId)>) -> String {
    let mut labels: Vec<String> = units
        .iter()
        .map(|(definition, id)| format!("`{}` {}", label(definition), id.index()))
        .collect();
    labels.sort();
    format!("[{}]", labels.join(", "))
}

fn label(definition: &DefinitionName) -> String {
    let module = definition.module().map(|module| module.segments());
    module
        .into_iter()
        .flatten()
        .chain([definition.name()])
        .map(PathName::as_str)
        .collect::<Vec<_>>()
        .join(".")
}

/// The sources one arm of scenario C3 selects, and those it covers with no
/// problem.
#[derive(Default)]
struct Coverage {
    selected: usize,
    covered: usize,
}

impl Coverage {
    /// Check the arm's `edit` of `entry`, whose text lowers to `original`;
    /// `None` when the arm does not select the source.
    fn check(
        &mut self,
        arm: &str,
        entry: &LoadedEntry,
        original: &SourceOutput,
        edit: Option<Result<Edit, String>>,
        problems: &mut Vec<Problem>,
    ) {
        let Some(edit) = edit else {
            return;
        };
        self.selected += 1;
        let found = edit.and_then(|edit| {
            let edited = compiled(entry, &edit.text).map_err(|problem| problem.to_string())?;
            Ok(edit_problems(original, &edited, &edit))
        });
        match found {
            Ok(found) if found.is_empty() => self.covered += 1,
            Ok(found) => problems.extend(
                found
                    .into_iter()
                    .map(|what| Problem::new(&entry.id, format!("C3's {arm}: {what}"))),
            ),
            Err(what) => problems.push(Problem::new(&entry.id, format!("C3's {arm}: {what}"))),
        }
    }

    fn print(&self, arm: &str) {
        println!(
            "C3's {arm}: {} sources covered of {} selected",
            self.covered, self.selected
        );
    }

    fn assert_covered(&self, arm: &str) {
        assert_eq!(
            self.covered, self.selected,
            "C3's {arm} covers every source it selects"
        );
        assert!(self.covered > 0, "C3's {arm} covers some source");
    }
}

/// Scenario C3: an edit changes the content of exactly the units whose
/// meaning it changes. A literal edited changes its one unit, and no member
/// table; a function's body edited changes every unit that reaches the
/// function, and no other.
#[test]
fn scenario_c3() {
    let (sources, mut problems) = scenario_sources();
    let (mut literal, mut function) = (Coverage::default(), Coverage::default());
    for entry in &sources {
        let text = entry_text(entry);
        let written = WrittenModule::parse(text);
        let original = match compiled(entry, text) {
            Ok(original) => original,
            Err(problem) => {
                problems.push(problem);
                continue;
            }
        };
        let units = match written_units(&written, &original) {
            Ok(units) => units,
            Err(what) => {
                problems.push(Problem::new(&entry.id, what));
                continue;
            }
        };
        let edit = literal_edit(text, &written, &units);
        literal.check("literal arm", entry, &original, edit, &mut problems);
        let edit = function_edit(text, &written, &units);
        function.check("function arm", entry, &original, edit, &mut problems);
    }
    literal.print("literal arm");
    function.print("function arm");
    assert_no_problems("C3", &problems);
    literal.assert_covered("literal arm");
    function.assert_covered("function arm");
}
