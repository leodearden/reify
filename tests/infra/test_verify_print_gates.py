#!/usr/bin/env python3
"""
test_verify_print_gates.py — B3, the planner's half: `scripts/verify.py
--print-gates` lists every step gate path an emitter declares and the
planner's direct inputs (S18 κ, task 9100; PRD
docs/prds/v0_6/verify-structured-plan-and-role-table.md D12, D15). A file
one of those inputs reads in turn is not listed. The guard's half, which
reads the list, is test_verify_pipeline_guard.sh.

Three properties, each checked in B1's shared clone of the tree under test:
- the query's contract: sorted, unique, tracked repo paths, the package's own
  files and its entry point among them;
- the list is derived from declarations, never a hand list: a probe module's
  seams, a record of a new PlannerInput kind, the tree module the probe
  imports, a load-time lib and an emitter that never emits all appear once
  written into the clone;
- the list covers the planner: across B1's roles and scopes in both clone
  states (CORPUS_PROFILE), the S22 B14 changed paths and a --narrow run,
  every step's gate_path, every typed Script path and every tracked file the
  planner process opens or hands a subprocess as an absolute path is listed.
  The planner is observed through an audit hook (AUDIT_RUNNER) around the
  clone's own scripts/verify.py; this module never imports reify_verify.

run_all.sh discovers `test_*.sh` only; the gate runs this file through its
thin wrapper tests/infra/test_verify_print_gates.sh.
"""

import itertools
import json
import os
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, replace
from pathlib import Path

INFRA_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(INFRA_DIR))
from plan_parity_harness import (  # noqa: E402
    CHANGED_PATH_FIXTURES,
    GRID_CRATE_CHANGE,
    GRID_ROLES,
    GRID_SCOPES,
    Scenario,
    shared_env,
    stage_written,
)
from scope_record_harness import (  # noqa: E402
    CONCURRENT_READS,
    InClone,
    Outcome,
    discard_clone,
    run_command,
    the_clone,
)

GATES = "--print-gates"
JSON_PLAN = "--print-plan=json"
GRID_ACTIONS = ("test", "lint", "typecheck", "all")
# The corpus fixes B1's profile axis: over B1's full grid in both clone states
# (384 audited runs, task 9100) no profile changed a run's inputs, while the
# role did (only merge and background reach run_all.sh, only offline the
# confirm recorder), so every role and scope stays.
CORPUS_PROFILE = ("--profile", "both")
STAGED_ALL = ("all", "--scope", "staged", "--include-infra", JSON_PLAN)
STAGED_NARROW = ("test", "--scope", "staged", "--narrow", "--include-infra", JSON_PLAN)
TAKES_NO_ACTION = "verify.sh: ERROR — query '--print-gates' takes no action (got 'lint')\n"
DECLARE_REMEDY = (
    "declare a step's gate path on its Emitter in scripts/reify_verify/build.py EMITTERS; "
    "declare a read file or bash lib as a BashCall, BashExport, DataFile or ScriptCall "
    "constant in the module that reads it (PRD D12, D15)"
)

# argv: <log> <verify.py> <verify argv...>. Logs, NUL-separated, the absolute
# path of every file the planner opens and every executable and argv element
# it hands a subprocess, then runs verify.py as __main__.
AUDIT_RUNNER = r'''
import os
import runpy
import sys

_LOG = os.open(sys.argv[1], os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
_PATHLIKE = (str, bytes, os.PathLike)


def _write(path):
    os.write(_LOG, os.fsencode(path) + b"\0")


def _hook(event, args):
    if event == "open":
        if isinstance(args[0], _PATHLIKE):
            _write(os.path.abspath(args[0]))
    elif event == "subprocess.Popen":
        executable, argv = args[0], args[1]
        elements = [argv] if isinstance(argv, _PATHLIKE) else list(argv or ())
        for element in (executable, *elements):
            if isinstance(element, _PATHLIKE):
                _write(element)


sys.addaudithook(_hook)
_VERIFY_PY = sys.argv[2]
sys.argv = [_VERIFY_PY, *sys.argv[3:]]
runpy.run_path(_VERIFY_PY, run_name="__main__")
'''

PROBE_TREE_MODULE = "scripts/zzz_tree_probe.py"
PROBE_PACKAGE_MODULE = "scripts/reify_verify/zzz_probe.py"
PROBE_SOURCED_FILE = ".zzz-probe-rc"
PROBE_NEW_KIND_PATH = "scripts/zzz-probe-kind.sh"
PROBE_SEAM_PATHS = (
    "scripts/zzz-probe-lib.sh",
    "scripts/zzz-probe-export.sh",
    "docs/zzz-probe-a.json",
    "docs/zzz-probe-b.json",
    "scripts/zzz-probe-script.sh",
    PROBE_NEW_KIND_PATH,
)
PROBE_UNREACHED_GATE = "scripts/zzz-unreached-gate.sh"
PROBE_LOAD_TIME_LIB = "scripts/zzz-probe-loadtime.sh"
PROBE_MODULE_TEXT = f'''\
from reify_verify.bashcall import BashCall, BashExport, DataFile, PlannerInput, ScriptCall, SourcedFile
from zzz_tree_probe import probe


class ProbeKind(PlannerInput):
    @property
    def repo_path(self):
        return "{PROBE_NEW_KIND_PATH}"


PROBE_LIB = BashCall("scripts/zzz-probe-lib.sh", "f")
PROBE_EXPORT = BashExport("scripts/zzz-probe-export.sh", "V")
PROBE_FILES = (DataFile("docs/zzz-probe-a.json"), DataFile("docs/zzz-probe-b.json"))
PROBE_SCRIPT = ScriptCall("scripts/zzz-probe-script.sh")
PROBE_HOME = SourcedFile("{PROBE_SOURCED_FILE}")
PROBE_NEW_KIND = ProbeKind()
'''
# --print-gates never runs build's load-time checks, so the absent probe lib
# cannot refuse it.
PROBE_BUILD_TEXT = (
    f'\nEMITTERS = (*EMITTERS, Emitter("zzz probe", ("{PROBE_UNREACHED_GATE}",), '
    "lambda inputs: ()))\n"
    f'LOAD_TIME_LIBS = (*LOAD_TIME_LIBS, LoadTimeLib("{PROBE_LOAD_TIME_LIB}"))\n'
)


def tearDownModule():
    discard_clone()


def run_verify(clone, argv) -> Outcome:
    """The clone's own verify.py, run from the clone root under B1's shared env."""
    return clone.py(argv, shared_env(clone))


def printed_gates(clone) -> list[str]:
    outcome = run_verify(clone, [GATES])
    assert outcome.returncode == 0, f"verify.py {GATES} exited {outcome.returncode}\n{outcome.stderr}"
    return outcome.stdout.splitlines()


def tracked_files(clone) -> frozenset[str]:
    return frozenset(clone.git("ls-files").splitlines())


@dataclass(frozen=True)
class AuditedRun:
    """One scenario planned under AUDIT_RUNNER: its outcome and the raw paths it logged."""

    label: str
    outcome: Outcome
    logged: tuple[str, ...]


def json_grid(action: str) -> list[Scenario]:
    """`action` over B1's roles and scopes under CORPUS_PROFILE, each printing the JSON plan."""
    scenarios = []
    for role, scope in itertools.product(GRID_ROLES, GRID_SCOPES):
        argv = (action, "--scope", scope, *CORPUS_PROFILE, "--include-infra", JSON_PLAN)
        scenarios.append(Scenario(f"{' '.join(argv)} role={role}", argv, {"DF_VERIFY_ROLE": role}))
    return scenarios


def audited_run(clone, scenario: Scenario, log: Path) -> AuditedRun:
    verify_py = clone.root / "scripts" / "verify.py"
    outcome = run_command(
        [sys.executable, "-I", "-B", "-c", AUDIT_RUNNER, str(log), str(verify_py), *scenario.argv],
        shared_env(clone, scenario.env),
        clone.root,
    )
    logged = tuple(os.fsdecode(raw) for raw in log.read_bytes().split(b"\0") if raw)
    return AuditedRun(scenario.label, outcome, logged)


def plan_records(stdout: str) -> list[dict]:
    return [json.loads(line) for line in stdout.splitlines()]


def script_paths(node):
    """The path of every `"type": "Script"` object nested anywhere in `node`."""
    if isinstance(node, dict):
        if node.get("type") == "Script":
            yield node["path"]
        for value in node.values():
            yield from script_paths(value)
    elif isinstance(node, list):
        for item in node:
            yield from script_paths(item)


def observed_inputs(logged, root: Path, tracked: frozenset[str]) -> set[str]:
    """The logged paths that are absolute and, after realpath, a tracked file of the clone.

    A relative argv element is a changed path passed as data, never a file the
    planner rests on, so it is skipped.
    """
    real_root = os.path.realpath(root)
    found = set()
    for path in logged:
        if os.path.isabs(path):
            relative = os.path.relpath(os.path.realpath(path), real_root)
            if relative in tracked:
                found.add(relative)
    return found


class TestPrintGatesQuery(InClone):
    """The query's output contract, on the clean clone."""

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.clone.reset()
        cls.outcome = run_verify(cls.clone, [GATES])
        cls.lines = cls.outcome.stdout.splitlines()

    def test_exits_zero_with_empty_stderr(self):
        self.assertEqual(self.outcome.returncode, 0, self.outcome.stderr)
        self.assertEqual(self.outcome.stderr, "")

    def test_sorted_unique_and_without_blank_lines(self):
        self.assertTrue(self.lines, "the list is empty")
        self.assertNotIn("", self.lines)
        self.assertEqual(self.lines, sorted(set(self.lines)))

    def test_every_line_is_a_tracked_file(self):
        untracked = sorted(set(self.lines) - tracked_files(self.clone))
        self.assertEqual(untracked, [], "printed paths git does not track (a typo'd declaration?)")

    def test_lists_the_package_its_entry_point_and_the_tree_module(self):
        package = {
            path for path in tracked_files(self.clone)
            if path.startswith("scripts/reify_verify/") and path.endswith(".py")
        }
        self.assertTrue(package, "premise: the package's modules are tracked")
        expected = package | {"scripts/verify.py", "scripts/reify_path_attribution.py"}
        self.assertEqual(sorted(expected - set(self.lines)), [])

    def test_refuses_an_action(self):
        outcome = run_verify(self.clone, ["lint", GATES])
        self.assertEqual(outcome.returncode, 64)
        self.assertEqual(outcome.stdout, "")
        self.assertEqual(outcome.stderr, TAKES_NO_ACTION)

    def test_help_documents_it(self):
        outcome = run_verify(self.clone, ["--help"])
        self.assertEqual(outcome.returncode, 0, outcome.stderr)
        lines = outcome.stdout.splitlines()
        self.assertIn(f"  verify.sh {GATES}", lines)
        self.assertTrue(
            any(line.startswith(f"  {GATES}") for line in lines),
            f"no Options line starts '  {GATES}'",
        )


class TestDeclaredPathsArePrinted(InClone):
    """The list follows the declarations: each kind of declaration is listed with no edit to the query."""

    def test_probe_declarations_are_listed(self):
        root = self.clone.root
        (root / PROBE_TREE_MODULE).write_text("def probe():\n    pass\n", encoding="utf-8")
        (root / PROBE_PACKAGE_MODULE).write_text(PROBE_MODULE_TEXT, encoding="utf-8")
        self.clone.append("scripts/reify_verify/build.py", PROBE_BUILD_TEXT)

        lines = printed_gates(self.clone)

        expected = {
            PROBE_PACKAGE_MODULE, PROBE_TREE_MODULE, *PROBE_SEAM_PATHS, PROBE_UNREACHED_GATE, PROBE_LOAD_TIME_LIB,
        }
        self.assertEqual(sorted(expected - set(lines)), [])
        self.assertEqual(
            [line for line in lines if PROBE_SOURCED_FILE in line], [],
            "a SourcedFile lives outside the repo and is never a gate path",
        )


class TestCorpusInputsArePrinted(InClone):
    """Every input the planner is seen to rest on, across the corpus, is in the clean clone's list."""

    def setUp(self):
        super().setUp()
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.logs = Path(scratch.name)
        self.log_count = 0

    def next_log(self) -> Path:
        self.log_count += 1
        return self.logs / f"run-{self.log_count}.log"

    def run_concurrently(self, scenarios) -> list[AuditedRun]:
        jobs = [(scenario, self.next_log()) for scenario in scenarios]
        with ThreadPoolExecutor(max_workers=CONCURRENT_READS) as pool:
            return list(pool.map(lambda job: audited_run(self.clone, *job), jobs))

    def grid_runs(self, state: str) -> list[AuditedRun]:
        scenarios = [
            replace(scenario, label=f"[{state}] {scenario.label}")
            for action in GRID_ACTIONS
            for scenario in json_grid(action)
        ]
        return self.run_concurrently(scenarios)

    def changed_path_runs(self) -> list[AuditedRun]:
        runs = []
        for path in CHANGED_PATH_FIXTURES:
            self.clone.reset()
            stage_written(self.clone, path)
            scenario = Scenario(f"[{path} staged alone] {' '.join(STAGED_ALL)}", STAGED_ALL)
            runs.append(audited_run(self.clone, scenario, self.next_log()))
        return runs

    def narrow_run(self) -> AuditedRun:
        self.clone.reset()
        self.clone.stage(GRID_CRATE_CHANGE)
        scenario = Scenario(f"[{GRID_CRATE_CHANGE} staged] {' '.join(STAGED_NARROW)}", STAGED_NARROW)
        return audited_run(self.clone, scenario, self.next_log())

    def corpus(self) -> list[AuditedRun]:
        runs = self.grid_runs("clean")
        self.clone.start_branch()
        self.clone.stage(GRID_CRATE_CHANGE)
        self.assertEqual(self.clone.name_list("--cached"), [GRID_CRATE_CHANGE], "premise: the change is staged")
        runs += self.grid_runs("staged crate change on a started branch")
        runs += self.changed_path_runs()
        runs.append(self.narrow_run())
        return runs

    def test_every_planner_input_is_printed(self):
        printed = frozenset(printed_gates(self.clone))
        tracked = tracked_files(self.clone)
        all_gate_paths, all_observed = set(), set()
        for run in self.corpus():
            with self.subTest(run.label):
                self.assertEqual(run.outcome.returncode, 0, f"[{run.label}]\n{run.outcome.stderr}")
                records = plan_records(run.outcome.stdout)
                first = records[0]["record"] if records else None
                self.assertEqual(first, "header", f"[{run.label}] printed no plan")
                steps = [record for record in records if record["record"] == "step"]
                gate_paths = {step["gate_path"] for step in steps if step["gate_path"] is not None}
                scripts = {path for step in steps for path in script_paths(step["command"])}
                observed = observed_inputs(run.logged, self.clone.root, tracked)
                for source, paths in (("step gate_path", gate_paths), ("typed Script path", scripts),
                                      ("observed planner input", observed)):
                    missing = sorted(paths - printed)
                    self.assertEqual(
                        missing, [],
                        f"[{run.label}] {source}s missing from verify.py {GATES}: {missing}; "
                        f"{DECLARE_REMEDY}",
                    )
                all_gate_paths |= gate_paths
                all_observed |= observed
        self.assertLessEqual(
            {"scripts/verify.py", "scripts/lib_native_ld_path.sh"}, all_observed,
            "non-vacuity: the audit hook observed the entry point and a bash lib",
        )
        self.assertLessEqual(
            {"scripts/check-manifold-deps.sh", "tests/infra/run_all.sh"}, all_gate_paths,
            "non-vacuity: the corpus reached a static gate and the infra pool",
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
