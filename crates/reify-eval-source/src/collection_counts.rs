//! Each list collection's count has exactly one source, a count constraint,
//! and that source does not read the collection's own elements, which exist
//! only once the count is known (decision D13 item 2; design decision 10).
//!
//! Every count constraint written counts, whatever its guard and in whichever
//! branch: two written are refused here rather than left to run time, since
//! whether two are present at once cannot be decided before. A keyed
//! collection takes no count constraint. Two counts reading each other's
//! elements, or a count reading its own count, are cycles the core reports
//! at run time.

use reify_compiler::{ReferenceRoot, SourceStep};
use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan};

use crate::collection_member::{CollectionMember, TableCollections};
use crate::member_table::{DeclaredType, Member, MemberTable};
use crate::unit::UnitSink;

/// Report each list collection of `table` that breaks a count rule. The
/// count units are those of `units`; `collections` gives where each
/// collection is written.
pub(crate) fn check(
    table: &MemberTable,
    collections: &TableCollections,
    units: &UnitSink,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut lists = Vec::new();
    let mut counts = Vec::new();
    gather(table, &mut lists, &mut counts);
    for list in lists {
        let Some(name) = &list.name else {
            continue;
        };
        let name = name.as_str();
        let span = collections.span_of(name);
        let sources: Vec<&Member> = counts
            .iter()
            .copied()
            .filter(|count| counts_collection(count, name))
            .collect();
        match sources.as_slice() {
            [] => diagnostics.push(error(
                DiagnosticCode::CollectionCountHasNoSource,
                format!(
                    "nothing gives the count of `{name}`; write \
                     `constraint self.{name}.count == <n>`"
                ),
                span,
                "this collection",
            )),
            [source] => {
                if let Some(read) = own_element_read(source, name, units) {
                    let message = reads_own_elements(name, list, read);
                    let span = source.unit.map_or(span, |unit| units.span(unit));
                    diagnostics.push(error(
                        DiagnosticCode::CollectionCountReadsOwnElements,
                        message,
                        span,
                        "this count",
                    ));
                }
            }
            _ => diagnostics.push(error(
                DiagnosticCode::CollectionCountHasSeveralSources,
                format!(
                    "the count of `{name}` is given by more than one count constraint; keep one"
                ),
                span,
                "this collection",
            )),
        }
    }
}

/// The list collections and the count constraints of `table`, its branches'
/// included.
fn gather<'t>(table: &'t MemberTable, lists: &mut Vec<&'t Member>, counts: &mut Vec<&'t Member>) {
    for member in table {
        match &member.collection {
            Some(CollectionMember::List) => lists.push(member),
            Some(CollectionMember::Count { .. }) => counts.push(member),
            _ => {}
        }
        for branch in &member.branches {
            gather(branch, lists, counts);
        }
    }
}

fn counts_collection(count: &Member, name: &str) -> bool {
    matches!(
        &count.collection,
        Some(CollectionMember::Count { collection }) if collection.as_str() == name
    )
}

/// A read of `collection`'s own elements, or of the collection itself, by
/// the count constraint `source`'s unit: a reference rooted at its own
/// instance whose first step is the collection and whose next is not its
/// count. Gives the member the read steps to after the element, if any.
fn own_element_read<'u>(
    source: &Member,
    collection: &str,
    units: &'u UnitSink,
) -> Option<Option<&'u str>> {
    let compiled = units.compiled(source.unit?);
    compiled.references.iter().find_map(|reference| {
        let (ReferenceRoot::Own, [SourceStep::Member(first), rest @ ..]) =
            (&reference.root, reference.steps.as_slice())
        else {
            return None;
        };
        if first != collection || matches!(rest.first(), Some(SourceStep::Count)) {
            return None;
        }
        let member = match rest {
            [
                SourceStep::Index(_) | SourceStep::Key(_),
                SourceStep::Member(member),
                ..,
            ] => Some(member.as_str()),
            _ => None,
        };
        Some(member)
    })
}

/// The message for a count of `collection`, the list collection `list`,
/// that reads its own elements; `read` is the member it reads of one.
fn reads_own_elements(collection: &str, list: &Member, read: Option<&str>) -> String {
    let structure = match &list.declared_type {
        DeclaredType::Definition(definition) => definition.name().as_str(),
        _ => "<Structure>",
    };
    let fix = format!("write `let proto = {structure}()`");
    match read {
        Some(member) => format!(
            "the count of `{collection}` reads its own elements; {fix} and read `proto.{member}`"
        ),
        None => format!("the count of `{collection}` reads its own elements; {fix}"),
    }
}

fn error(code: DiagnosticCode, message: String, span: SourceSpan, label: &str) -> Diagnostic {
    Diagnostic::error(message)
        .with_code(code)
        .with_label(DiagnosticLabel::new(span, label))
}
