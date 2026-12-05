//! `GeometryKernel::release`'s trait default is the not-supported contract: a
//! kernel that does not override it refuses to free one shape with
//! `OperationFailed` naming itself, and the method keeps the trait object-safe.

use reify_ir::{
    ExportError, ExportFormat, GeometryError, GeometryHandle, GeometryHandleId, GeometryKernel,
    GeometryOp, GeometryQuery, Mesh, QueryError, TessError, Value,
};

/// Implements only the trait's required methods, so every provided method
/// runs its default.
struct RequiredMethodsOnlyKernel;

impl GeometryKernel for RequiredMethodsOnlyKernel {
    fn execute(&mut self, _op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
        Err(GeometryError::OperationFailed("stub".into()))
    }

    fn query(&self, _q: &GeometryQuery) -> Result<Value, QueryError> {
        Err(QueryError::QueryFailed("stub".into()))
    }

    fn export(
        &self,
        _h: GeometryHandleId,
        _f: ExportFormat,
        _w: &mut dyn std::io::Write,
    ) -> Result<(), ExportError> {
        Err(ExportError::FormatError("stub".into()))
    }

    fn tessellate(&self, _h: GeometryHandleId, _t: f64) -> Result<Mesh, TessError> {
        Err(TessError::TessellationFailed("stub".into()))
    }
}

fn assert_names_kernel_and_capability(err: GeometryError) {
    let kernel_name = std::any::type_name::<RequiredMethodsOnlyKernel>();
    match err {
        GeometryError::OperationFailed(msg) => {
            assert!(
                msg.contains(kernel_name),
                "message must name the kernel {kernel_name:?}; got {msg:?}",
            );
            assert!(
                msg.contains("does not release individual shapes"),
                "message must name the unsupported capability; got {msg:?}",
            );
        }
        other => panic!("expected OperationFailed(_); got {other:?}"),
    }
}

#[test]
fn release_default_refuses_via_trait_object() {
    let mut kernel: Box<dyn GeometryKernel> = Box::new(RequiredMethodsOnlyKernel);

    match kernel.release(GeometryHandleId(1)) {
        Err(err) => assert_names_kernel_and_capability(err),
        Ok(()) => panic!("the trait default must refuse a release, not claim it"),
    }
}

#[test]
fn unsupported_release_names_the_given_kernel() {
    assert_names_kernel_and_capability(reify_ir::unsupported_release::<RequiredMethodsOnlyKernel>());
}
