//! The limit on children per node (PRD 12.1 rule 10; contract 7.6), over a
//! collection of more elements, and a forall block over a range of more
//! values, than the setting allows.

use std::path::Path;

use reify_core::{DefinitionName, InstancePath, PathName};
use reify_eval_instances::{AnswerFailure, Host, HostAnswer, Loaded, MemberKinds, Settings};
use reify_eval_source::compile_entry;

fn path(text: &str) -> InstancePath {
    text.parse()
        .unwrap_or_else(|error| panic!("`{text}` is a path: {error}"))
}

/// `source` loaded with its root `Asm` under a limit of 10 children per node.
fn loaded_under_a_limit_of_ten(source: &str) -> (Host, Loaded) {
    let definitions = compile_entry(Path::new("/nonexistent/children-limit.ri"), source)
        .unwrap_or_else(|refusal| panic!("the second output lowers {source:?}: {refusal:?}"))
        .definitions;
    let asm = DefinitionName::new(None, PathName::new("Asm").expect("an identifier"));
    let settings = Settings {
        children_per_node: Some(10),
        ..Settings::default()
    };
    let mut host = Host::new();
    let loaded = host.load(&definitions, &MemberKinds::built(), &[asm], &settings);
    (host, loaded)
}

/// Under a limit of 10 children per node, `Asm` is present: it declares
/// `defs`, `vents`, `count[vents]`, `summary` and `arguments`, five. The
/// collection `Asm.vents` fails `limit`: its value declares 10^12 elements
/// and its summary, past 10. A path below it, `Asm.vents[0]`, answers the
/// failure of that node. So many elements cannot be held in memory, so the
/// answer also shows that the limit check counts a collection's steps only
/// up to one past the setting.
#[test]
fn a_node_declaring_more_children_than_the_setting_fails_limit() {
    let (mut host, loaded) = loaded_under_a_limit_of_ten(
        "structure def Vent { param w : Length = 2mm }\n\
         structure def Asm { sub vents : List<Vent>  constraint vents.count == 1000000000000 }\n",
    );

    assert_eq!(host.answer(&loaded, &path("Asm")), Ok(HostAnswer::Present));
    let limit = Ok(HostAnswer::Failed(AnswerFailure::Limit));
    assert_eq!(host.answer(&loaded, &path("Asm.vents")), limit);
    assert_eq!(host.answer(&loaded, &path("Asm.vents[0]")), limit);
}

/// Under a limit of 10 children per node, `Asm` is present, and the forall
/// block `Asm/constraint[0]` fails `limit`: its value declares one
/// constraint per value of `0..1000000000000` and its summary, past 10. A
/// path below it, `Asm/constraint[0][0]`, answers the failure of that node.
/// So many values cannot be held in memory, so the answer also shows that
/// the block holds its range by its first value and count and yields its
/// steps without building them.
#[test]
fn a_forall_block_over_a_range_of_more_values_than_the_setting_fails_limit() {
    let (mut host, loaded) = loaded_under_a_limit_of_ten(
        "structure def Asm { forall i in 0..1000000000000 : constraint i >= 0 }\n",
    );

    assert_eq!(host.answer(&loaded, &path("Asm")), Ok(HostAnswer::Present));
    let limit = Ok(HostAnswer::Failed(AnswerFailure::Limit));
    assert_eq!(host.answer(&loaded, &path("Asm/constraint[0]")), limit);
    assert_eq!(host.answer(&loaded, &path("Asm/constraint[0][0]")), limit);
}
