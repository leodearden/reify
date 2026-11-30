//! Step 2 of how an entry is checked (docs/prds/instances-on-the-core.md
//! section 5.8): which roots the host declares, and how a `roots` row is
//! checked.

use crate::evaluate_step::{listed, sole_problem};
use crate::seeded::seeded;

const BRACKET: &str = "structure def Bolt { param d : Length = 6mm }\n\
                       structure def Bracket { sub b : Bolt { d = 8mm } }\n\
                       structure def Nut { param m : Length = 5mm }\n";

/// `BRACKET`'s default roots, out of source order since the row is a set,
/// and two paths that hold only under them: a path under Bolt, which
/// Bracket uses, is absent.
const EXPECTS_DEFAULT_ROOTS: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["roots", "instance"]
answer_basis = "seeded"

[[expect]]
roots = ["Nut", "Bracket"]

[[expect]]
path = "Bolt.d"
presence = "absent"

[[expect]]
path = "Bracket.b.d"
value = "8 mm"
"#;

const EXPECTS_BOLT_A_ROOT: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["roots"]
answer_basis = "seeded"

[[expect]]
roots = ["Bolt"]
"#;

#[test]
fn an_entry_needing_roots_declares_the_default_roots() {
    let entry = seeded(
        "seeded-default-roots-declared",
        EXPECTS_DEFAULT_ROOTS,
        BRACKET,
    );
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "an entry needing `roots` is loaded with the file's default roots: {problems:#?}"
    );
}

#[test]
fn a_roots_row_naming_other_roots_is_a_problem() {
    let entry = seeded(
        "seeded-roots-row-names-a-used-definition",
        EXPECTS_BOLT_A_ROOT,
        BRACKET,
    );
    let problem = sole_problem(&entry);
    assert!(
        problem.contains(&entry.id.to_string())
            && problem.contains("Bolt")
            && problem.contains("Bracket"),
        "the problem names the entry, the row's roots and the default roots: {problem}"
    );
}
