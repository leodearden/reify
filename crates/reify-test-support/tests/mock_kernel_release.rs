//! `MockGeometryKernel` honours the `GeometryKernel::release` contract through
//! the trait object: a released handle is refused by every call that names it,
//! even where a success was seeded for it, and a second release is an error.

use reify_ir::{
    ExportError, ExportFormat, GeometryError, GeometryHandleId, GeometryKernel, GeometryOp,
    GeometryQuery, QueryError, TessError, Value,
};
use reify_test_support::mocks::MockGeometryKernel;

fn box_op() -> GeometryOp {
    GeometryOp::Box {
        size_x: Value::Real(1.0),
        size_y: Value::Real(2.0),
        size_z: Value::Real(3.0),
    }
}

#[test]
fn released_handle_is_refused_and_a_second_release_is_an_error() {
    let released = GeometryHandleId(1);
    let live = GeometryHandleId(2);
    let mut kernel: Box<dyn GeometryKernel> = Box::new(
        MockGeometryKernel::new()
            .with_volume_result(released, Value::Real(6.0))
            .with_volume_result(live, Value::Real(7.0))
            .with_extracted_faces(released, vec![GeometryHandleId(10)]),
    );
    let minted = [
        kernel.execute(&box_op()).expect("mock execute").id,
        kernel.execute(&box_op()).expect("mock execute").id,
    ];
    assert_eq!(minted, [released, live], "the mock mints ids 1 and 2");

    let first = kernel.release(released);
    assert!(first.is_ok(), "releasing {released:?}: {first:?}");

    let volume = kernel.query(&GeometryQuery::Volume(released));
    assert!(
        matches!(volume, Err(QueryError::InvalidHandle(id)) if id == released),
        "a seeded query of a released handle is refused; got {volume:?}"
    );
    let mesh = kernel.tessellate(released, 0.1);
    assert!(
        matches!(mesh, Err(TessError::InvalidHandle(id)) if id == released),
        "tessellating a released handle is refused; got {mesh:?}"
    );
    let mut written = Vec::new();
    let exported = kernel.export(released, ExportFormat::Step, &mut written);
    assert!(
        matches!(exported, Err(ExportError::InvalidHandle(id)) if id == released),
        "exporting a released handle is refused; got {exported:?}"
    );
    let faces = kernel.extract_faces(released);
    assert!(
        matches!(faces, Err(QueryError::InvalidHandle(id)) if id == released),
        "a seeded extraction from a released handle is refused; got {faces:?}"
    );

    let second = kernel.release(released);
    assert!(
        matches!(second, Err(GeometryError::InvalidReference(id)) if id == released),
        "a second release is an error, not a no-op; got {second:?}"
    );

    let control = kernel.query(&GeometryQuery::Volume(live));
    assert!(
        matches!(control, Ok(Value::Real(v)) if v == 7.0),
        "the live handle still answers its seeded value; got {control:?}"
    );
}
