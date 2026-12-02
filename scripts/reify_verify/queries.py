"""queries — the read-only reports verify.py prints instead of running (PRD D11).

Each report is one JSON object per stdout line, every line carrying `"v": 1`,
except --print-gates, which prints one repo-relative path per line.
A report returns its warnings rather than printing them, and cli writes them
to stderr. The knob and role reports de-duplicate theirs; scope_report keeps
every stage's lines, in bash's stage order.
"""

import importlib
import inspect
import json
import pkgutil
import shutil
from collections.abc import Iterator, Mapping
from dataclasses import dataclass
from pathlib import Path
from types import ModuleType

import reify_verify
from reify_verify import build, knobs, narrowing, policy, scope, selection
from reify_verify.bashcall import BashCall, BashExport, DataFile, ScriptCall
from reify_verify.jsondata import to_data
from reify_verify.invocation import Invocation

# The file scripts/verify.sh's shim execs (PRD D1). It runs as __main__, so the
# package cannot find it among its own modules.
ENTRY_POINT = "scripts/verify.py"


@dataclass(frozen=True)
class QueryOutput:
    stdout_lines: tuple[str, ...]
    warnings: tuple[str, ...]


def knob_report(env: Mapping[str, str]) -> QueryOutput:
    lines = []
    warnings = []
    for knob in knobs.KNOBS:
        resolution = knobs.resolve(knob, env)
        lines.append(
            json.dumps(
                {
                    "v": 1,
                    "name": knob.name,
                    "parser": knob.parser.value,
                    "default": _default_json(knob.default),
                    "meaning": knob.meaning,
                    "value": resolution.value,
                }
            )
        )
        if resolution.warning:
            warnings.append(resolution.warning)
    return QueryOutput(tuple(lines), _first_occurrences(warnings))


def role_policy_report(env: Mapping[str, str]) -> QueryOutput:
    """Every role's policy and its values resolved under `env` and this host's tools."""
    has_nice = shutil.which("nice", path=env.get("PATH")) is not None
    has_ionice = shutil.which("ionice", path=env.get("PATH")) is not None
    role_lines = []
    warnings = []
    for role in policy.Role:
        resolved, wall_warnings = _resolved(role, env, has_nice, has_ionice)
        role_lines.append(
            {
                "v": 1,
                "kind": "role",
                "role": role.value,
                "policy": to_data(policy.ROLE_TABLE[role]),
                "resolved": resolved,
            }
        )
        warnings.extend(wall_warnings)
    profile_lines = (
        {
            "v": 1,
            "kind": "profile",
            "profile": profile.value,
            "policy": to_data(policy.PROFILE_TABLE[profile]),
        }
        for profile in policy.Profile
    )
    return QueryOutput(
        tuple(map(json.dumps, (*role_lines, *profile_lines))), _first_occurrences(warnings)
    )


def scope_report(invocation: Invocation, env: Mapping[str, str], repo_root: Path) -> QueryOutput:
    """The scope decision, the infra selection and the narrowing of one gate invocation."""
    decision, scope_warnings = scope.decide(invocation, repo_root, env)
    selected, selection_warnings = selection.select_infra(decision, repo_root, env)
    narrowed, narrowing_warnings = narrowing.narrow(decision, invocation.narrow, repo_root, env)
    record = {
        "v": 1,
        "scope": decision.to_json(),
        "narrowing": narrowed.to_json(),
        "infra_selection": selected.to_json(),
    }
    return QueryOutput(
        (json.dumps(record),), (*scope_warnings, *selection_warnings, *narrowing_warnings)
    )


def gates_report(repo_root: Path) -> QueryOutput:
    """Every repo path a gate verdict rests on (PRD D12, D15), sorted and unique.

    Two declarations, never a list: the gate paths each of build.EMITTERS
    declares, and a census of the package — each module's file, the seam
    records among its globals and the tree module each global comes from —
    plus ENTRY_POINT.
    """
    gate_paths = (path for emitter in build.EMITTERS for path in emitter.gate_paths)
    return QueryOutput(tuple(sorted({*gate_paths, *_planner_inputs(repo_root)})), ())


def _planner_inputs(repo_root: Path) -> Iterator[str]:
    yield ENTRY_POINT
    for module in _package_modules():
        for value in (module, *vars(module).values()):
            yield from _tree_paths(value)
            source = _tree_module_file(inspect.getmodule(value), repo_root)
            if source is not None:
                yield source


def _package_modules() -> tuple[ModuleType, ...]:
    names = (info.name for info in pkgutil.iter_modules(reify_verify.__path__))
    return (reify_verify, *(importlib.import_module(f"reify_verify.{name}") for name in names))


def _tree_paths(value) -> Iterator[str]:
    """The repo path a seam record names; a tuple or list yields its items' paths."""
    match value:
        case (
            BashCall(lib=path)
            | BashExport(lib=path)
            | DataFile(path=path)
            | ScriptCall(path=path)
            | build.LoadTimeLib(path=path)
        ):
            yield path
        case tuple() | list():
            for item in value:
                yield from _tree_paths(item)


def _tree_module_file(module: ModuleType | None, repo_root: Path) -> str | None:
    """`module`'s file relative to the repo root, or None for a module outside it."""
    file = getattr(module, "__file__", None)
    if file is None:
        return None
    path, root = Path(file).resolve(), repo_root.resolve()
    return path.relative_to(root).as_posix() if path.is_relative_to(root) else None


def _resolved(
    role: policy.Role, env: Mapping[str, str], has_nice: bool, has_ionice: bool
) -> tuple[dict, list[str]]:
    role_policy = policy.ROLE_TABLE[role]
    walls = {profile: policy.test_wall(role_policy, profile, env) for profile in policy.Profile}
    prio = policy.resolve_prio(role_policy, role.value, has_nice, has_ionice)
    resolved = {
        "walls": {profile.value: wall.value for profile, wall in walls.items()},
        "prio_prefix": prio.prefix,
        "prio_warning": prio.warning,
        "jobserver_fifo": policy.jobserver_fifo(role_policy, env),
        "heavy_partition": policy.heavy_partition(role_policy, env).value,
    }
    return resolved, [wall.warning for wall in walls.values() if wall.warning]


def _default_json(default: str | knobs.DerivedDefault) -> str | dict:
    if isinstance(default, knobs.DerivedDefault):
        return {"derived": default.description}
    return default


def _first_occurrences(items: list[str]) -> tuple[str, ...]:
    return tuple(dict.fromkeys(items))
