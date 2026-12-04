//! Picks a command's front-end engine and evaluation from whether the module carries geometry.

use std::sync::Arc;

use reify_compiler::CompiledModule;
use reify_constraints::SimpleConstraintChecker;
use reify_core::Diagnostic;
use reify_eval::{Engine, LoadedProgram, SolverPosture};
use reify_ir::ValueMap;

use crate::module_capabilities::module_has_geometry;

/// What [`geometry_routed_front_end`] produced: the values and diagnostics of
/// the evaluation, the engine that ran it (still live for later passes), the
/// module it loaded, and whether that module was realized rather than only
/// evaluated.
pub(crate) struct FrontEnd {
    pub(crate) values: ValueMap,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) engine: Engine,
    pub(crate) evaluated: Arc<CompiledModule>,
    pub(crate) realized: bool,
}

/// A CLI engine on the registered geometry kernel (a None-kernel engine when
/// none is registered).
pub(crate) fn kernel_backed_engine(posture: SolverPosture) -> Engine {
    Engine::with_registered_kernel(posture, Box::new(SimpleConstraintChecker))
}

/// A CLI engine with no geometry kernel.
pub(crate) fn kernel_less_engine(posture: SolverPosture) -> Engine {
    Engine::new(posture, Box::new(SimpleConstraintChecker), None)
}

/// Loads `program` on the engine `engine_for` builds, then evaluates it: a
/// module with geometry ([`module_has_geometry`]) is loaded on a kernel-backed
/// engine and run through [`Engine::realize_for_check`]; any other module is
/// loaded on a kernel-less engine and run through [`Engine::eval`].
///
/// Geometry is realized because geometry-query value cells (`mass`,
/// `centroid`, …) are resolved only by
/// `run_post_processes`/`post_process_geometry_queries`, which run on the
/// realizing path; under `eval` they stay `undef`.
///
/// The realization is `realize_for_check`, not `build()` (esc-5748-6, task
/// 5318): `build()` also runs the Phase-B product-export walk, and the commands
/// routed here write no artifact, so that walk's export-only diagnostics would
/// be false errors, and a false exit code. The two differ in that walk and in
/// nothing else (both delegate to `build_with_geometry_output`), so every value
/// cell `build()` resolves still resolves.
///
/// `engine_for` is handed the constructor this routing picked and owns all of
/// the engine's configuration: solver posture, persistent cache, compute
/// trampolines and undef-cause capture. It runs before `load`, so that
/// configuration governs the evaluation. The routing adds none of its own,
/// which is what lets `reify eval` (persisted results served, cache attached)
/// and `reify check` (fresh, no cache) share it.
pub(crate) fn geometry_routed_front_end(
    program: LoadedProgram,
    engine_for: impl FnOnce(fn(SolverPosture) -> Engine) -> Engine,
) -> FrontEnd {
    let realized = module_has_geometry(program.evaluated());
    let construct: fn(SolverPosture) -> Engine = if realized {
        kernel_backed_engine
    } else {
        kernel_less_engine
    };
    let mut engine = engine_for(construct);
    let evaluated = engine.load(program);
    let (values, diagnostics) = if realized {
        let result = engine.realize_for_check(&evaluated);
        (result.values, result.diagnostics)
    } else {
        let result = engine.eval(&evaluated);
        (result.values, result.diagnostics)
    };
    FrontEnd {
        values,
        diagnostics,
        engine,
        evaluated,
        realized,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use reify_compiler::cfg::CfgSet;
    use reify_core::ValueCellId;
    use reify_eval::{Engine, LoadedProgram, SolverPosture};
    use reify_ir::Value;
    use tempfile::TempDir;

    use super::{FrontEnd, geometry_routed_front_end};

    const GEOMETRY_FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/geometry_query_violated.ri"
    );

    const PLAIN_SOURCE: &str = "module plain
structure def Plain {
    param x : Real = 1.0
    let y = x + 2.0
}
";

    const UNBOUND_SOURCE: &str = "module unbound
structure def Plain {
    param x : Length
    let y = x * 2
}
";

    fn program_at(path: &Path) -> LoadedProgram {
        let path = path.to_str().expect("test sources live at UTF-8 paths");
        crate::parse_and_prepare_program(path, &CfgSet::default())
            .unwrap_or_else(|code| panic!("{path} must compile, got exit {code:?}"))
    }

    fn written_program(dir: &TempDir, stem: &str, source: &str) -> LoadedProgram {
        let path = dir.path().join(format!("{stem}.ri"));
        std::fs::write(&path, source).expect("the temp source must be writable");
        program_at(&path)
    }

    fn solver_free(construct: fn(SolverPosture) -> Engine) -> Engine {
        construct(SolverPosture::SolverFree)
    }

    fn capturing_undef_causes(construct: fn(SolverPosture) -> Engine) -> Engine {
        let mut engine = construct(SolverPosture::SolverFree);
        engine.set_capture_undef_causes(true);
        engine
    }

    fn cell<'a>(front_end: &'a FrontEnd, name: &str) -> Option<(&'a ValueCellId, &'a Value)> {
        front_end
            .values
            .iter()
            .find(|(id, _)| format!("{id}") == name)
    }

    #[test]
    fn plain_module_is_evaluated_on_a_kernel_less_engine() {
        let dir = TempDir::new().expect("a temp dir must be creatable");
        let front_end =
            geometry_routed_front_end(written_program(&dir, "plain", PLAIN_SOURCE), solver_free);

        assert!(
            !front_end.realized,
            "the plain route must evaluate, not realize, the geometry-free `Plain` source"
        );
        assert_eq!(
            front_end.engine.kernel_count(),
            0,
            "the plain route must hand the factory the kernel-less constructor for `Plain`"
        );
        let (_, y) = cell(&front_end, "Plain.y")
            .expect("the plain route must evaluate `Plain.y` of the `Plain` source");
        assert_eq!(
            format!("{y}"),
            "3",
            "the plain route must evaluate `Plain.y = x + 2.0` to 3"
        );
    }

    #[test]
    fn geometry_module_is_realized_on_a_kernel_backed_engine() {
        let front_end =
            geometry_routed_front_end(program_at(Path::new(GEOMETRY_FIXTURE)), solver_free);

        assert!(
            front_end.realized,
            "the geometry route must realize geometry_query_violated.ri, which carries a box()"
        );
        if reify_kernel_occt::OCCT_AVAILABLE {
            assert!(
                front_end.engine.default_kernel_name().is_some(),
                "the geometry route must hand the factory the kernel-backed constructor for \
                 geometry_query_violated.ri"
            );
            let (_, mass) = cell(&front_end, "OverweightBlock.mass")
                .expect("the geometry route must produce `OverweightBlock.mass`");
            assert!(
                !mass.is_undef(),
                "the geometry route must realize geometry_query_violated.ri so its \
                 geometry-query cell `OverweightBlock.mass` resolves; got {mass}"
            );
        }
    }

    #[test]
    fn routed_engine_is_the_factory_engine_with_nothing_added() {
        let dir = TempDir::new().expect("a temp dir must be creatable");
        let sources = [
            (
                "plain route, `Plain` source",
                written_program(&dir, "plain", PLAIN_SOURCE),
            ),
            (
                "geometry route, geometry_query_violated.ri",
                program_at(Path::new(GEOMETRY_FIXTURE)),
            ),
        ];
        for (route, program) in sources {
            let engine = geometry_routed_front_end(program, solver_free).engine;
            assert_eq!(
                engine.solver_posture(),
                SolverPosture::SolverFree,
                "{route}: the engine must keep the posture the factory gave it"
            );
            assert!(
                engine.persistent_cache_dir().is_none(),
                "{route}: the routing must attach no persistent cache of its own"
            );
            assert!(
                engine.compute_dispatch("solver::elastic_static").is_none(),
                "{route}: the routing must register no compute trampoline of its own"
            );
        }
    }

    #[test]
    fn factory_configuration_is_applied_before_evaluation() {
        let dir = TempDir::new().expect("a temp dir must be creatable");

        let captured = geometry_routed_front_end(
            written_program(&dir, "unbound", UNBOUND_SOURCE),
            capturing_undef_causes,
        );
        let (y, value) = cell(&captured, "Plain.y")
            .expect("the plain route must produce `Plain.y` of the unbound-param source");
        assert!(
            value.is_undef(),
            "precondition: `Plain.y` of the unbound-param source must be undef; got {value}"
        );
        assert!(
            !captured.engine.trace_undef_causes(y).is_empty(),
            "plain route, unbound-param source: a factory that turns on undef-cause capture \
             must have done so before evaluation"
        );

        let uncaptured = geometry_routed_front_end(
            written_program(&dir, "unbound", UNBOUND_SOURCE),
            solver_free,
        );
        let (y, _) = cell(&uncaptured, "Plain.y")
            .expect("the plain route must produce `Plain.y` of the unbound-param source");
        assert!(
            uncaptured.engine.trace_undef_causes(y).is_empty(),
            "plain route, unbound-param source: without the factory turning capture on, no \
             undef cause may be recorded"
        );
    }
}
