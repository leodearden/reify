"""admission — psi-gate and compile-gate: one cpu_admit call with the _ca_* set verify.sh's wrapper assigns (PRD D3 Q3, D10 Admission, D15).

Each gate resolves its knobs into exactly the parameters psi_gate() or
compile_gate() assigns, plus _ca_exempt from the role table, and makes one
cpu_admit call under the raw env with DF_VERIFY_ROLE normalised. cpu_admit's
lines and clock markers stream on verify's own stderr. Nothing of scope, cwd,
MERGE_HEAD or the step environment is read, and --print-plan is ignored: the
gate always runs, as bash's early dispatch does. A TERM, INT or HUP verify
receives during the call ends cpu_admit too, and the gate's status is 128+N,
so no poll loop outlives verify.
"""

from collections.abc import Callable, Mapping
from dataclasses import dataclass
from pathlib import Path

from reify_verify import bashcall, build, knobs, stepproc
from reify_verify.bashcall import BashCall, Interrupted, NotCalled
from reify_verify.diagnostics import ERROR
from reify_verify.invocation import Action, Invocation
from reify_verify.plan import Refused
from reify_verify.policy import ROLE_TABLE

CPU_ADMIT = BashCall("scripts/cpu-admit.sh", "cpu_admit")
CLOCK_REASON = "psi_pressure"


def _value(knob: knobs.Knob, env: Mapping[str, str]) -> str:
    return knobs.resolve(knob, env).value


def _psi_gate(env: Mapping[str, str]) -> dict[str, str]:
    return {
        "_ca_threshold": _value(knobs.PSI_GATE_THRESHOLD, env),
        "_ca_window": _value(knobs.PSI_GATE_WINDOW, env),
        "_ca_max_wait": _value(knobs.PSI_GATE_MAX_WAIT, env),
        "_ca_poll": _value(knobs.PSI_GATE_POLL, env),
        "_ca_proc_path": _value(knobs.PSI_GATE_PROC_PATH, env),
        "_ca_dispatch": _value(knobs.PSI_GATE_DISPATCH_FILE, env),
        "_ca_disable": _value(knobs.PSI_GATE_DISABLE, env),
        "_ca_log_prefix": "verify.sh",
        "_ca_gate_name": "PSI gate",
        "_ca_failopen_txt": "PSI gate disabled",
        "_ca_mem_proc_path": _value(knobs.PSI_GATE_MEM_PROC_PATH, env),
        "_ca_mem_full_threshold": _value(knobs.PSI_GATE_MEM_FULL_THRESHOLD, env),
        "_ca_mem_some_threshold": _value(knobs.PSI_GATE_MEM_SOME_THRESHOLD, env),
        "_ca_clock_reason": CLOCK_REASON,
    }


def _compile_gate(env: Mapping[str, str]) -> dict[str, str]:
    return {
        "_ca_threshold": _value(knobs.COMPILE_GATE_THRESHOLD, env),
        "_ca_max_wait": _value(knobs.COMPILE_GATE_MAX_WAIT, env),
        "_ca_poll": _value(knobs.COMPILE_GATE_POLL, env),
        "_ca_proc_path": _value(knobs.COMPILE_GATE_PROC_PATH, env),
        "_ca_disable": _value(knobs.COMPILE_GATE_DISABLE, env),
        "_ca_window": "",
        "_ca_dispatch": "",
        "_ca_log_prefix": "verify.sh",
        "_ca_gate_name": "compile-gate",
        "_ca_failopen_txt": "compile-gate fail-open",
        "_ca_mem_proc_path": _value(knobs.COMPILE_GATE_MEM_PROC_PATH, env),
        "_ca_mem_full_threshold": _value(knobs.COMPILE_GATE_MEM_FULL_THRESHOLD, env),
        "_ca_mem_some_threshold": _value(knobs.COMPILE_GATE_MEM_SOME_THRESHOLD, env),
        "_ca_clock_reason": CLOCK_REASON,
    }


@dataclass(frozen=True)
class Gate:
    """A cpu_admit mode and the wrapper's parameter set under an env."""

    mode: str
    params: Callable[[Mapping[str, str]], dict[str, str]]


GATES: Mapping[Action, Gate] = {
    Action.PSI_GATE: Gate("requeue", _psi_gate),
    Action.COMPILE_GATE: Gate("admit", _compile_gate),
}


def run(invocation: Invocation, env: Mapping[str, str], repo_root: Path) -> tuple[int, tuple[str, ...]]:
    """(exit status, diagnostic lines to print) of the invocation's gate.

    A missing load-time lib refuses as verify.sh's load would; a cpu_admit
    that never ran is an error with status 1, and one a signal killed exits
    128+N, as bash's `$?` reports it.
    """
    gate = GATES[invocation.action]
    missing = build.load_time_refusal(repo_root)
    if isinstance(missing, Refused):
        return missing.exit_code, missing.lines
    params = gate.params(env)
    params["_ca_exempt"] = "1" if ROLE_TABLE[invocation.role].admission_exempt else "0"
    call_env = {**env, "DF_VERIFY_ROLE": invocation.role.value}
    match bashcall.stream(CPU_ADMIT, params, (gate.mode,), repo_root, call_env):
        case Interrupted(signum=signum):
            return stepproc.SIGNALLED + signum, ()
        case NotCalled(result=result):
            return 1, (f"{ERROR}{CPU_ADMIT} never ran (bash exited {result.returncode})",)
        case returncode:
            return stepproc.shell_status(returncode), ()
