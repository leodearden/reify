//! The limit on children per node (PRD 12.1 rule 10; contract 7.6), over a
//! collection of more elements than the setting allows.

use std::path::Path;

use reify_core::{DefinitionName, InstancePath, PathName};
use reify_eval_instances::{AnswerFailure, Host, HostAnswer, MemberKinds, Settings};
use reify_eval_source::compile_entry;

fn path(text: &str) -> InstancePath {
    text.parse()
        .unwrap_or_else(|error| panic!("`{text}` is a path: {error}"))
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
    let source = "structure def Vent { param w : Length = 2mm }\n\
                  structure def Asm { sub vents : List<Vent>  constraint vents.count == 1000000000000 }\n";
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

    assert_eq!(host.answer(&loaded, &path("Asm")), Ok(HostAnswer::Present));
    let limit = Ok(HostAnswer::Failed(AnswerFailure::Limit));
    assert_eq!(host.answer(&loaded, &path("Asm.vents")), limit);
    assert_eq!(host.answer(&loaded, &path("Asm.vents[0]")), limit);
}
