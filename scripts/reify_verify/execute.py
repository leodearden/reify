"""execute — one gate invocation run: its plan's steps dispatched by kind, in order, stopping at the first failure (PRD D10).

run plans through build.plan_or_refused in execute mode. A refusal prints its
lines and returns its code. Otherwise the planning diagnostics go to fd 2 and
the retry marker to stdout, then each step runs under the plan's step
environment:

- CARGO, TOOL and BUILTIN: `verify.sh: + <render>` in one write to fd 2, the
  render run through stepproc, and on a non-zero status
  `verify.sh: FAILED (exit N): <render>`, which ends the run with N;
- MAIN_SHELL and SENTINEL are not executed yet, an internal error.

Only step.kind routes a step; no text of its render does. A nextest config
the plan generated is removed on every way out, and a caller's never is.
Importing this module installs no handler and creates nothing.
"""

import sys
from pathlib import Path

from reify_verify import build, render, stepproc
from reify_verify.diagnostics import emit
from reify_verify.invocation import Invocation
from reify_verify.plan import Plan, Refused, Step, StepKind

RENDERED_KINDS = (StepKind.CARGO, StepKind.TOOL, StepKind.BUILTIN)


def run(invocation: Invocation, env: dict[str, str], repo_root: Path, started_at: float) -> int:
    """The exit status of running the invocation's plan; started_at is when verify started."""
    planned = build.plan_or_refused(invocation, env, repo_root)
    if isinstance(planned, Refused):
        emit(planned.lines)
        return planned.exit_code
    try:
        return _run_plan(planned, repo_root)
    finally:
        if planned.nextest_config is not None:
            planned.nextest_config.discard()


def _run_plan(planned: build.Planned, repo_root: Path) -> int:
    plan = planned.plan
    emit(planned.diagnostics)
    _print(render.retry_marker_lines(plan.retry_marker))
    if not plan.steps:
        emit((_nothing_to_verify(plan),))
        return 0
    for step in plan.steps:
        status = _run_step(step, planned.step_env.steps, repo_root)
        if status != 0:
            return status
    emit((_all_checks_passed(plan),))
    return 0


def _run_step(step: Step, env, repo_root: Path) -> int:
    if step.kind not in RENDERED_KINDS:
        raise NotImplementedError(f"execute: a {step.kind.value} step is not executed yet")
    text = render.render_step(step)
    emit((f"verify.sh: + {text}",))
    returncode = stepproc.spawn(text, env, repo_root).wait()
    emit(tuple(filter(None, (stepproc.signal_report(returncode),))))
    status = stepproc.shell_status(returncode)
    if status != 0:
        emit((f"verify.sh: FAILED (exit {status}): {text}",))
    return status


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
