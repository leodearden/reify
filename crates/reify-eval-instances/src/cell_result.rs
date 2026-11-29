//! What a cell answers (PRD 5.4): its value, and the runtime diagnostics
//! the last round of its unit gave. A diagnostic keeps its code, severity
//! and message and no span: a result holds no source position (contract
//! 5.4), so a cell's result is shared by every place that reads equally.

use reify_core::{Diagnostic, DiagnosticCode, Severity};
use reify_eval_core::Hash128;
use reify_ir::Value;

use crate::content::content_of;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellResult {
    pub(crate) value: Value,
    pub(crate) diagnostics: Vec<RuntimeDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RuntimeDiagnostic {
    code: Option<DiagnosticCode>,
    severity: Severity,
    message: String,
}

impl CellResult {
    /// `value`, with what `diagnostics` say, span-free.
    pub(crate) fn new(value: Value, diagnostics: &[Diagnostic]) -> Self {
        Self {
            value,
            diagnostics: diagnostics
                .iter()
                .map(|diagnostic| RuntimeDiagnostic {
                    code: diagnostic.code,
                    severity: diagnostic.severity,
                    message: diagnostic.message.clone(),
                })
                .collect(),
        }
    }

    pub(crate) fn content(&self) -> Hash128 {
        content_of(&(self.value.content_hash(), &self.diagnostics))
    }
}
