//! The existing compile does not check an applied purpose
//! (`docs/prds/instances-on-the-core.md`, decision D5), so it refuses each
//! `purpose Name(args)` line with one coded error, wherever the line is written.

use reify_ast::{Declaration, MemberDecl, ParsedModule, walk_all_member_bodies};
use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel};

/// Push one [`DiagnosticCode::PurposeApplicationNeedsNewEngine`] error for
/// every purpose application in `parsed`.
pub(crate) fn validate_module(parsed: &ParsedModule, diagnostics: &mut Vec<Diagnostic>) {
    for decl in &parsed.declarations {
        match decl {
            Declaration::Structure(s) => refuse_applications(&s.members, diagnostics),
            Declaration::Occurrence(o) => refuse_applications(&o.members, diagnostics),
            Declaration::Trait(t) => refuse_applications(&t.members, diagnostics),
            Declaration::Purpose(p) => {
                refuse_applications(&p.members, diagnostics);
                for s in &p.structures {
                    refuse_applications(&s.members, diagnostics);
                }
            }
            _ => {}
        }
    }
}

/// Nesting belongs to reify-ast's walker, which decides which bodies are
/// descended; this function contributes only the refusal.
fn refuse_applications(members: &[MemberDecl], diagnostics: &mut Vec<Diagnostic>) {
    walk_all_member_bodies(members, &mut |member| {
        if let MemberDecl::PurposeApplication(applied) = member {
            diagnostics.push(
                Diagnostic::error(format!(
                    "applying purpose `{}` needs the new evaluation engine, and this compile \
                     does not check it",
                    applied.name
                ))
                .with_code(DiagnosticCode::PurposeApplicationNeedsNewEngine)
                .with_label(DiagnosticLabel::new(
                    applied.span,
                    "not checked by this compile",
                )),
            );
        }
    });
}
