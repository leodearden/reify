//! The scope a unit of source compiles in, minting references local to the
//! unit: the definition whose instance the unit's own names read, how its
//! names resolve, the element a forall block's variable names, and the module
//! whose text the unit is.

use reify_ast::Expr;
use reify_compiler::{
    CompilationScope, CompiledSourceUnit, ElementBinder, SourceUnitNames, SourceUnitSpec,
    compile_source_unit,
};
use reify_core::{Diagnostic, Type};

use crate::module_context::ModuleContext;

pub(crate) struct LocalScope<'l, 'm> {
    /// The scope of the definition whose instance the unit's own names read.
    pub(crate) scope: &'l CompilationScope<'l>,
    pub(crate) names: SourceUnitNames<'l>,
    /// A forall block's variable, in the unit of the block's constraint.
    pub(crate) element: Option<ElementBinder<'l>>,
    /// The module whose text the unit is, whose enums and functions its
    /// expression calls.
    pub(crate) text: &'l ModuleContext<'m>,
}

impl LocalScope<'_, '_> {
    /// `expr` compiled as a unit, expected to be of `expected_type` when
    /// given; its diagnostics go to `diagnostics`.
    pub(crate) fn compile(
        &self,
        expr: &Expr,
        expected_type: Option<&Type>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> CompiledSourceUnit {
        let spec = SourceUnitSpec {
            names: self.names,
            expected_type,
            element: self.element,
        };
        compile_source_unit(
            expr,
            self.scope,
            &spec,
            self.text.enums(),
            self.text.functions(),
            diagnostics,
        )
    }
}
