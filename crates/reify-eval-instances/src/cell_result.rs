//! What a cell answers (PRD 5.4): its value, the cause and class of that
//! value where it is undefined, and the runtime diagnostics the last round
//! of its unit gave. A diagnostic keeps its code, severity and message and
//! no span: a result holds no source position (contract 5.4), so a cell's
//! result is shared by every place that reads equally.

use reify_core::{Diagnostic, DiagnosticCode, Severity};
use reify_eval_core::Hash128;
use reify_ir::Value;

use crate::cause::Undefined;
use crate::content::content_of;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellResult {
    pub(crate) value: Value,
    /// Why the value is undefined; present exactly when it is.
    pub(crate) undefined: Option<Undefined>,
    pub(crate) diagnostics: Vec<RuntimeDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RuntimeDiagnostic {
    code: Option<DiagnosticCode>,
    severity: Severity,
    message: String,
}

impl CellResult {
    /// `value`, undefined as `undefined` says, with what `diagnostics`
    /// say, span-free.
    ///
    /// # Panics
    ///
    /// If `undefined` is given for a defined value, or missing for an
    /// undefined one.
    pub(crate) fn new(
        value: Value,
        undefined: Option<Undefined>,
        diagnostics: &[Diagnostic],
    ) -> Self {
        assert_eq!(
            undefined.is_some(),
            value.is_undef(),
            "a cell's result has a cause exactly when its value is undefined: {value:?}"
        );
        Self {
            value,
            undefined,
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

    /// The result of a cell with no value given.
    pub(crate) fn no_value_given(at_root: bool) -> Self {
        Self::new(Value::Undef, Some(Undefined::no_value_given(at_root)), &[])
    }

    pub(crate) fn content(&self) -> Hash128 {
        content_of(&(
            self.value.content_hash(),
            &self.undefined,
            &self.diagnostics,
        ))
    }
}
