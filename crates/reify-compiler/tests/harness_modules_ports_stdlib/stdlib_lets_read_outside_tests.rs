//! The stdlib `let`s that code outside the stdlib reads are declared `pub`.
//!
//! D13 item 14 of `docs/prds/instances-on-the-core.md` makes a read of a
//! non-`pub` `let` from another definition's text a compile error, so each row
//! below names one file outside the stdlib whose read of the `let` relies on
//! its `pub`. The rows were found by a compiler rename census (introduced by
//! #10789, the class behind esc-10643-4): every other stdlib `let` is read only
//! inside its own definition.

use reify_compiler::{CompiledModule, DefaultKind, ValueCellKind, Visibility, stdlib_loader};

struct LetReadOutside {
    module: &'static str,
    definition: &'static str,
    let_name: &'static str,
    reader: &'static str,
}

const STD_TOLERANCING_SURFACE: &str = "examples/tolerancing/std_tolerancing_surface.ri";

const LETS_READ_OUTSIDE_THE_STDLIB: [LetReadOutside; 7] = [
    LetReadOutside {
        module: "std.io",
        definition: "Costed",
        let_name: "line_cost",
        reader: "examples/cost_aggregation.ri",
    },
    LetReadOutside {
        module: "std.structural.physical",
        definition: "Physical",
        let_name: "mass",
        reader: "examples/large_assembly.ri",
    },
    LetReadOutside {
        module: "std.ports.mechanical",
        definition: "ThreadSpec",
        let_name: "tap_drill",
        reader: "docs/prds/v0_6/fixtures/thread_spec_ctor_derived_lets.ri",
    },
    LetReadOutside {
        module: "std.tolerancing",
        definition: "GeometricTolerance",
        let_name: "nominal_zone",
        reader: STD_TOLERANCING_SURFACE,
    },
    LetReadOutside {
        module: "std.tolerancing",
        definition: "Fit",
        let_name: "max_clearance",
        reader: STD_TOLERANCING_SURFACE,
    },
    LetReadOutside {
        module: "std.tolerancing",
        definition: "Fit",
        let_name: "min_clearance",
        reader: STD_TOLERANCING_SURFACE,
    },
    LetReadOutside {
        module: "std.tolerancing",
        definition: "ISOToleranceGrade",
        let_name: "tolerance_value",
        reader: STD_TOLERANCING_SURFACE,
    },
];

fn stdlib_module(dotted: &str) -> Option<&'static CompiledModule> {
    stdlib_loader::load_stdlib()
        .iter()
        .find(|module| module.path.to_dotted() == dotted)
}

/// Whether the row's `let` is declared `pub`, or why the row names no `let`.
fn declared_pub(row: &LetReadOutside) -> Result<bool, String> {
    let module = stdlib_module(row.module)
        .ok_or_else(|| format!("the stdlib registers no module {}", row.module))?;

    if let Some(structure) = module.templates.iter().find(|t| t.name == row.definition) {
        return structure
            .value_cells
            .iter()
            .find(|cell| matches!(cell.kind, ValueCellKind::Let) && cell.id.member == row.let_name)
            .map(|cell| cell.visibility == Visibility::Public)
            .ok_or_else(|| {
                format!(
                    "structure {} declares no let {}",
                    row.definition, row.let_name
                )
            });
    }

    if let Some(trait_def) = module.trait_defs.iter().find(|t| t.name == row.definition) {
        return trait_def
            .defaults
            .iter()
            .find_map(|default| match &default.kind {
                DefaultKind::Let { let_decl, .. } if let_decl.name == row.let_name => {
                    Some(let_decl.is_pub)
                }
                _ => None,
            })
            .ok_or_else(|| format!("trait {} declares no let {}", row.definition, row.let_name));
    }

    Err(format!(
        "{} declares no structure or trait {}",
        row.module, row.definition
    ))
}

fn failure(row: &LetReadOutside) -> Option<String> {
    let subject = format!(
        "{}.{}.{} (read by {})",
        row.module, row.definition, row.let_name, row.reader
    );
    match declared_pub(row) {
        Ok(true) => None,
        Ok(false) => Some(format!(
            "{subject} is not `pub`: D13 item 14 of docs/prds/instances-on-the-core.md \
             makes that read a compile error unless the let is `pub`"
        )),
        Err(why) => Some(format!("{subject} no longer resolves: {why}")),
    }
}

#[test]
fn every_stdlib_let_read_outside_the_stdlib_is_pub() {
    let failures: Vec<String> = LETS_READ_OUTSIDE_THE_STDLIB
        .iter()
        .filter_map(failure)
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
