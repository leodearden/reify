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
does.

run installs TERM, INT and HUP handlers before planning (SignalGate). The
first signal raises Signalled wherever the run is, and the run returns
128+N; a signal arriving while the plan is made, or while a step, the lane
or the holder is spawned, waits until the nextest config the plan generated
or that child is registered, so the cleanup knows each of them. Planning
takes seconds, so a signal is never deferred for long. The cleanup runs once on every way out, signals then doing
nothing: the node lane, if still unjoined, and a step still running are torn
down (teardown), lane first; then a held slot is released or a holder still
acquiring abandoned; then the run records are written, the background
verdict (sweep) and the instrumentation journal's record (journal), each
carrying the run's status; and a nextest config the plan generated is
removed, though a caller's never is. Any other exception is raised again
after it. Each step runs under the journal's env for it, and the journal
notes each step's start and end. Importing this module installs no handler
and creates nothing.
"""

import signal
import subprocess
import sys
from collections.abc import Mapping
from pathlib import Path

from reify_verify import build, render, stepproc, teardown
from reify_verify.diagnostics import emit
from reify_verify.holder import Holder
from reify_verify.invocation import Invocation
from reify_verify.journal import Journal, NoJournal, RunFacts, open_journal
from reify_verify.nextest import NextestConfig
from reify_verify.plan import (
    Execution,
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
from reify_verify.sweep import BackgroundVerdict, background_verdict

HANDLED_SIGNALS = (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)
ACQUIRE_FAILED = "verify.sh: FAILED (exit {status}): test-run semaphore acquire"
INTERNAL_ERROR = 1


def run(invocation: Invocation, env: dict[str, str], repo_root: Path, started_at: float) -> int:
    """The exit status of running the invocation's plan; started_at is when verify started.

    The cleanup's first statement closes the gate with a plain store, which
    runs no signal handler before it, so no signal can cut the cleanup short.
    """
    gate = SignalGate.install()
    state = RunState()
    status = INTERNAL_ERROR
    signal_name = ""
    try:
        status = _plan_and_run(invocation, env, repo_root, started_at, gate, state)
    except Signalled as signalled:
        status = signalled.status
        signal_name = signalled.signal_name
    finally:
        gate.closed = True
        state.clean_up(status, signal_name)
    return status


class Signalled(BaseException):
    """The TERM, INT or HUP that ends the run; a BaseException, so no `except Exception` swallows it."""

    def __init__(self, signum: int):
        super().__init__(signal.Signals(signum).name)
        self.status = stepproc.SIGNALLED + signum
        self.signal_name = signal.Signals(signum).name.removeprefix("SIG")


class SignalGate:
    """The run's TERM, INT and HUP handler: the first signal raises Signalled, and the gate closes.

    Inside `with gate:` a signal is only recorded, and leaving the block
    raises it, so a child spawned and registered there is never lost. Once
    closed, by a Signalled or by the run's cleanup, a signal does nothing; the
    handler stays a Python handler rather than SIG_IGN, which a child would
    inherit.
    """

    def __init__(self):
        self.closed = False
        self._deferring = False
        self._pending: int | None = None

    @classmethod
    def install(cls) -> "SignalGate":
        gate = cls()
        for signum in HANDLED_SIGNALS:
            signal.signal(signum, gate._handle)
        return gate

    def __enter__(self) -> "SignalGate":
        self._deferring = True
        return self

    def __exit__(self, *_exc) -> bool:
        self._deferring = False
        self._raise_pending()
        return False

    def _handle(self, signum: int, _frame) -> None:
        if self.closed:
            return
        if self._pending is None:
            self._pending = signum
        if not self._deferring:
            self._raise_pending()

    def _raise_pending(self) -> None:
        if self._pending is not None and not self.closed:
            self.closed = True
            raise Signalled(self._pending)


class RunState:
    """What a run's cleanup must finish: its live processes, its records and the nextest config its plan generated."""

    def __init__(self):
        self.config: NextestConfig | None = None
        self.live: Live | None = None
        self.verdict: BackgroundVerdict | None = None
        self.journal: Journal | NoJournal | None = None

    def clean_up(self, status: int, signal_name: str):
        """Tear down and release the live processes, write the run records with `status`, then remove a
        generated nextest config. `signal_name` is the INT, TERM or HUP that ended the run, else ""."""
        if self.live is not None:
            self.live.close()
        if self.verdict is not None:
            self.verdict.record(status)
        if self.journal is not None:
            self.journal.finalize(status, signal_name)
        if self.config is not None:
            self.config.discard()


def _plan_and_run(
    invocation: Invocation,
    env: dict[str, str],
    repo_root: Path,
    started_at: float,
    gate: SignalGate,
    state: RunState,
) -> int:
    with gate:
        planned = build.plan_or_refused(invocation, env, repo_root)
        if not isinstance(planned, Refused):
            state.config = planned.nextest_config
    if isinstance(planned, Refused):
        emit(planned.lines)
        return planned.exit_code
    steps_env = planned.step_env.steps
    state.verdict = background_verdict(planned.plan.header, steps_env, repo_root)
    with gate:
        state.journal = open_journal(
            tuple(render.render_step(step) for step in planned.plan.steps),
            _run_facts(planned, env, started_at),
            steps_env,
            repo_root,
        )
    state.live = Live(gate, steps_env, repo_root, ROLE_TABLE[invocation.role].admission_exempt)
    return _run_plan(planned, state.live, state.journal)


def _run_facts(planned: build.Planned, env: Mapping[str, str], started_at: float) -> RunFacts:
    """The run as the journal's run-begin records it; the raw role is DF_VERIFY_ROLE as verify received it."""
    header = planned.plan.header
    return RunFacts(
        role=header.role.value,
        role_raw=env.get("DF_VERIFY_ROLE", ""),
        action=header.action.value,
        profile=header.profile_selection.value,
        scope=header.scope.value,
        release_delta_skips=planned.release_delta_skips,
        started_at=started_at,
    )


class Live:
    """The run's live-process registry: the node lane and the step running now, which it has not yet waited
    for, and its test-run slot's holder. Each child is spawned inside the gate, so it is registered before
    any signal is raised, under the env of the step that spawns it; `env` is the run's, which teardown
    reads."""

    def __init__(self, gate: SignalGate, env: Mapping[str, str], repo_root: Path, exempt: bool):
        self._gate = gate
        self._env = env
        self._repo_root = repo_root
        self._exempt = exempt
        self._lane: subprocess.Popen | None = None
        self._step: subprocess.Popen | None = None
        self._holder: Holder | None = None

    def run_step(self, text: str, env: Mapping[str, str]) -> int:
        """The returncode of `text`, run as a step to its end."""
        with self._gate:
            self._step = stepproc.spawn(text, env, self._repo_root)
        returncode = self._step.wait()
        self._step = None
        return returncode

    def start_lane(self, text: str, env: Mapping[str, str]):
        with self._gate:
            self._lane = stepproc.spawn(text, env, self._repo_root, stdin=subprocess.DEVNULL)

    def join_lane(self) -> int:
        """The lane's returncode, once it ends."""
        if self._lane is None:
            raise RuntimeError("execute: a node lane join with no lane started")
        returncode = self._lane.wait()
        self._lane = None
        return returncode

    def acquire(self, env: Mapping[str, str]) -> int:
        """0 once a holder holds the slot; else the holder's status, reported as FAILED."""
        with self._gate:
            self._holder = Holder.spawn(self._exempt, env, self._repo_root)
        status = self._holder.acquired()
        if status != 0:
            emit((ACQUIRE_FAILED.format(status=status),))
        return status

    def release(self) -> int:
        self._finish_holder()
        return 0

    def close(self):
        """Tear down the unjoined lane's session and the running step's, lane first; then finish the holder."""
        running = [proc for proc in (self._lane, self._step) if proc is not None]
        teardown.tear_down([proc.pid for proc in running], self._env)
        for proc in running:
            proc.poll()
        self._lane = self._step = None
        self._finish_holder()

    def _finish_holder(self):
        if self._holder is not None:
            self._holder.finish()
            self._holder = None


def _run_plan(planned: build.Planned, live: Live, journal: Journal | NoJournal) -> int:
    plan = planned.plan
    emit(planned.diagnostics)
    _print(render.retry_marker_lines(plan.retry_marker))
    if not plan.steps:
        emit((_nothing_to_verify(plan),))
        return 0
    for index, step in enumerate(plan.steps):
        journal.step_began(index)
        status = _run_step(step, live, journal.step_env(index))
        journal.step_ended(index, status)
        if status != 0:
            return status
    emit((_all_checks_passed(plan),))
    return 0


def _run_step(step: Step, live: Live, env: Mapping[str, str]) -> int:
    if step.kind is StepKind.SENTINEL:
        return _run_sentinel(step, live, env)
    text = render.render_step(step)
    emit((f"verify.sh: + {text}",))
    if step.kind is StepKind.MAIN_SHELL:
        return _run_main_shell(step, text, live, env)
    if step.kind.execution is not Execution.RENDER:
        raise TypeError(f"execute: no dispatch for a {step.kind.value} step")
    returncode = live.run_step(text, env)
    emit(tuple(filter(None, (stepproc.signal_report(returncode),))))
    return _status(returncode, text)


def _run_main_shell(step: Step, text: str, live: Live, env: Mapping[str, str]) -> int:
    match step.command:
        case NodeLaneStart():
            live.start_lane(render.node_lane_command(step.command), env)
            return 0
        case NodeLaneJoin():
            return _status(live.join_lane(), text)
    raise TypeError(f"execute: a main_shell step carries {type(step.command).__name__}")


def _status(returncode: int, text: str) -> int:
    """bash's status for a step's returncode, reported as FAILED when it is not 0."""
    status = stepproc.shell_status(returncode)
    if status != 0:
        emit((f"verify.sh: FAILED (exit {status}): {text}",))
    return status


def _run_sentinel(step: Step, live: Live, env: Mapping[str, str]) -> int:
    match step.command:
        case SemaphoreAcquire():
            return live.acquire(env)
        case SemaphoreRelease():
            return live.release()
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
