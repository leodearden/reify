"""execute — one gate invocation run: its plan's steps dispatched by kind, in order, stopping at the first failure (PRD D10).

run plans through build.plan_or_refused in execute mode. A refusal prints its
lines and returns its code. Otherwise the planning diagnostics go to fd 2 and
the retry marker to stdout, then each step runs under the plan's step
environment:

- CARGO, TOOL and BUILTIN: `verify.sh: + <render>` in one write to fd 2, the
  render run through stepproc, and on a non-zero status
  `verify.sh: FAILED (exit N): <render>`, which ends the run with N;
- SENTINEL, with no echo: an acquire starts a holder (holder.Holder) and
  waits until it holds the test-run slot, or ends the run with
  `verify.sh: FAILED (exit N): test-run semaphore acquire`; a release lets
  the slot go and never fails;
- MAIN_SHELL, echoed: the node lane's start runs render.node_lane_command in
  the background, its stdin /dev/null, and goes on; its join waits for the
  lane and fails as a rendered step does, naming the join.

Only step.kind and the step's record route a step; no text of its render
does. On every way out the node lane, if still unjoined, and a step still
running are torn down (teardown), lane first; then a held slot is released
or a holder still acquiring abandoned, and a nextest config the plan
generated is removed, though a caller's never is. Importing this module
installs no handler and creates nothing.
"""

import subprocess
import sys
from collections.abc import Mapping
from pathlib import Path

from reify_verify import build, render, stepproc, teardown
from reify_verify.diagnostics import emit
from reify_verify.holder import Holder
from reify_verify.invocation import Invocation
from reify_verify.plan import (
    NodeLaneJoin,
    NodeLaneStart,
    Plan,
    Refused,
    SemaphoreAcquire,
    SemaphoreRelease,
    Step,
    StepKind,
)
from reify_verify.policy import ROLE_TABLE

RENDERED_KINDS = (StepKind.CARGO, StepKind.TOOL, StepKind.BUILTIN)
ACQUIRE_FAILED = "verify.sh: FAILED (exit {status}): test-run semaphore acquire"


def run(invocation: Invocation, env: dict[str, str], repo_root: Path, started_at: float) -> int:
    """The exit status of running the invocation's plan; started_at is when verify started."""
    planned = build.plan_or_refused(invocation, env, repo_root)
    if isinstance(planned, Refused):
        emit(planned.lines)
        return planned.exit_code
    processes = Processes(planned.step_env.steps, repo_root)
    slot = RunSlot(ROLE_TABLE[invocation.role].admission_exempt, planned.step_env.steps, repo_root)
    try:
        return _run_plan(planned, processes, slot)
    finally:
        processes.tear_down()
        slot.close()
        if planned.nextest_config is not None:
            planned.nextest_config.discard()


class Processes:
    """The processes a run started and has not yet waited for: the node lane and the step running now."""

    def __init__(self, env: Mapping[str, str], repo_root: Path):
        self._env = env
        self._repo_root = repo_root
        self._lane: subprocess.Popen | None = None
        self._step: subprocess.Popen | None = None

    def run_step(self, text: str) -> int:
        """The returncode of `text`, run as a step to its end."""
        self._step = stepproc.spawn(text, self._env, self._repo_root)
        returncode = self._step.wait()
        self._step = None
        return returncode

    def start_lane(self, text: str):
        self._lane = stepproc.spawn(text, self._env, self._repo_root, stdin=subprocess.DEVNULL)

    def join_lane(self) -> int:
        """The lane's returncode, once it ends."""
        if self._lane is None:
            raise RuntimeError("execute: a node lane join with no lane started")
        returncode = self._lane.wait()
        self._lane = None
        return returncode

    def tear_down(self):
        """Tear down the unjoined lane's session and the running step's, lane first."""
        live = [proc for proc in (self._lane, self._step) if proc is not None]
        teardown.tear_down([proc.pid for proc in live], self._env)
        for proc in live:
            proc.poll()
        self._lane = self._step = None


class RunSlot:
    """The run's test-run slot: no holder, or the one a SENTINEL acquire started."""

    def __init__(self, exempt: bool, env: Mapping[str, str], repo_root: Path):
        self._exempt = exempt
        self._env = env
        self._repo_root = repo_root
        self._holder: Holder | None = None

    def acquire(self) -> int:
        self._holder = Holder.spawn(self._exempt, self._env, self._repo_root)
        status = self._holder.acquired()
        if status != 0:
            emit((ACQUIRE_FAILED.format(status=status),))
        return status

    def release(self) -> int:
        self.close()
        return 0

    def close(self):
        if self._holder is not None:
            self._holder.finish()
            self._holder = None


def _run_plan(planned: build.Planned, processes: Processes, slot: RunSlot) -> int:
    plan = planned.plan
    emit(planned.diagnostics)
    _print(render.retry_marker_lines(plan.retry_marker))
    if not plan.steps:
        emit((_nothing_to_verify(plan),))
        return 0
    for step in plan.steps:
        status = _run_step(step, processes, slot)
        if status != 0:
            return status
    emit((_all_checks_passed(plan),))
    return 0


def _run_step(step: Step, processes: Processes, slot: RunSlot) -> int:
    if step.kind is StepKind.SENTINEL:
        return _run_sentinel(step, slot)
    text = render.render_step(step)
    emit((f"verify.sh: + {text}",))
    if step.kind is StepKind.MAIN_SHELL:
        return _run_main_shell(step, text, processes)
    if step.kind not in RENDERED_KINDS:
        raise TypeError(f"execute: no dispatch for a {step.kind.value} step")
    returncode = processes.run_step(text)
    emit(tuple(filter(None, (stepproc.signal_report(returncode),))))
    return _status(returncode, text)


def _run_main_shell(step: Step, text: str, processes: Processes) -> int:
    match step.command:
        case NodeLaneStart():
            processes.start_lane(render.node_lane_command(step.command))
            return 0
        case NodeLaneJoin():
            return _status(processes.join_lane(), text)
    raise TypeError(f"execute: a main_shell step carries {type(step.command).__name__}")


def _status(returncode: int, text: str) -> int:
    """bash's status for a step's returncode, reported as FAILED when it is not 0."""
    status = stepproc.shell_status(returncode)
    if status != 0:
        emit((f"verify.sh: FAILED (exit {status}): {text}",))
    return status


def _run_sentinel(step: Step, slot: RunSlot) -> int:
    match step.command:
        case SemaphoreAcquire():
            return slot.acquire()
        case SemaphoreRelease():
            return slot.release()
    raise TypeError(f"execute: a sentinel step carries {type(step.command).__name__}")


def _nothing_to_verify(plan: Plan) -> str:
    header = plan.header
    return (
        f"verify.sh: nothing to verify (action={header.action.value} scope={header.scope.value}) "
        "— no commands in plan."
    )


def _all_checks_passed(plan: Plan) -> str:
    header = plan.header
    return (
        f"verify.sh: all checks passed (action={header.action.value} "
        f"profile={header.profile_selection.value} scope={header.scope.value})."
    )


def _print(lines: tuple[str, ...]) -> None:
    sys.stdout.write("".join(f"{line}\n" for line in lines))
