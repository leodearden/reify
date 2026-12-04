//! The source a design created by New… starts with (task 9730). It imports
//! std.prelude as a UI default, not a language mode
//! (docs/prds/v0_6/stdlib-namespace.md D-4).

use reify_core::ModulePath;

/// The starter design: a parametric flange with one geometry `let`, so a new
/// file renders something the moment it opens. Its own copy of the
/// `examples/m5_geometry.ri` design rather than an `include_str!` of that
/// fixture, which other tests consume and may change.
const STARTER_BODY: &str = "\
structure def Flange {
    param radius : Length = 50mm
    param height : Length = 10mm
    param hole_count : Int = 6
    param bolt_circle_radius : Length = 35mm
    param hole_radius : Length = 3mm

    constraint radius > bolt_circle_radius
    constraint hole_count > 0

    let body = cylinder(radius, height)
}
";

/// The import that makes std.prelude's curated core visible to what the user
/// writes next.
const PRELUDE_IMPORT: &str = "import std.prelude";

/// The starter source for a new `<stem>.ri`, opened by `module <stem>` when the
/// parser accepts that declaration for a file of that stem. A stem it does not
/// accept gets no module line, which costs only a `W_MODULE_DECL_MISSING`
/// warning where a bad module line would be an error. Either way the body
/// follows `import std.prelude` (stdlib-namespace D-4).
pub fn new_file_template(stem: &str) -> String {
    let declared = format!("module {stem}\n\n{PRELUDE_IMPORT}\n\n{STARTER_BODY}");
    if declares_cleanly(&declared, stem) {
        declared
    } else {
        format!("{PRELUDE_IMPORT}\n\n{STARTER_BODY}")
    }
}

/// The parser is the one judge of a declarable stem: `source` parses with no
/// errors and its module line matches the path a `<stem>.ri` file resolves to.
fn declares_cleanly(source: &str, stem: &str) -> bool {
    let parsed = reify_compiler::parse_with_stdlib(source, ModulePath::single(stem));
    parsed.errors.is_empty()
        && reify_compiler::check_module_path_decl(
            parsed.declared_module_path.as_ref(),
            &parsed.path,
        )
        .is_none()
}
