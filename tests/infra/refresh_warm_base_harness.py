"""
refresh_warm_base_harness.py — the hermetic staging shared by every unittest
that runs a COPY of scripts/refresh-warm-base.sh (task 10152):
test_refresh_warm_base_built_tree.py, test_prune_unconsulted_target.py
RefreshDelegation, test_evict_dirty_target_units.py RefreshStep,
test_drop_canon_invocation_files.py RefreshStep and
test_tree_sitter_stale_run_eviction.py RefreshStep and SeededLaneEnsure.

Not a test module itself (no `test_` prefix): run_all.sh never discovers it,
and the members import it via the sys.path idiom.

SIBLINGS: stage_refresh() copies the refresh into a fresh scripts/ dir beside
every sibling script it calls (REFRESH_SIBLINGS), each a no-op stub unless the
caller asks for the real one or for none. A new sibling call in the refresh is
added to REFRESH_SIBLINGS once, and every member stages it. A real sibling that
sources or imports other scripts/ files carries them along
(REAL_SIBLING_SOURCES).
PATH: install_cp_stub() writes a `cp` that drops --reflink=always, so the
refresh's reflink copy works on any filesystem; run_refresh() puts it first.
seed_warm_lane_harness.py reuses it for the members that run the real seed
scripts.
LANES: init_lane() and commit() make a git repository on main under an env
with no GIT_* variables and a fixed test identity.
SIDECAR: sidecar_body() is the shape of verify.sh's merge-role attempt-0 stamp,
target/SIDECAR, which the refresh's provenance guard reads; stamp_built_tree()
writes it into an advancing target for the tree a lane commit holds.
"""

import os
import shutil
import subprocess
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
REFRESH = SCRIPTS / "refresh-warm-base.sh"
REFRESH_SIBLINGS = ("drop-canon-invocation-files.py", "prune-unconsulted-target.sh",
                    "evict-dirty-target-units.py", "tree-sitter-freshness.sh")
# The scripts/ files a real copy of each sibling sources or imports from beside itself.
REAL_SIBLING_SOURCES = {
    "drop-canon-invocation-files.py": ("canon_cache.py", "canon_store.py"),
    "tree-sitter-freshness.sh": ("lib.sh", "lib_portable.sh"),
}
NO_OP_SIBLING = "#!/bin/sh\nexit 0\n"
SIDECAR = "reify-verify-attempt.json"


def env_without(*prefixes):
    return {k: v for k, v in os.environ.items() if not k.startswith(prefixes)}


def write_executable(path, body):
    path.write_text(body)
    path.chmod(0o755)


def stage_refresh(scripts_dir, real=(), absent=()):
    """Create `scripts_dir` holding a copy of the refresh and a no-op stub of
    each sibling, except the siblings named in `real` (copied from scripts/)
    and in `absent` (left out). Returns the copy's path."""
    unknown = sorted((set(real) | set(absent)) - set(REFRESH_SIBLINGS))
    if unknown or set(real) & set(absent):
        raise ValueError(f"real={real!r} absent={absent!r} must name distinct "
                         f"members of {REFRESH_SIBLINGS}")
    scripts_dir.mkdir()
    refresh = scripts_dir / REFRESH.name
    shutil.copy2(REFRESH, refresh)
    for sibling in REFRESH_SIBLINGS:
        if sibling in real:
            for name in (sibling, *REAL_SIBLING_SOURCES.get(sibling, ())):
                shutil.copy2(SCRIPTS / name, scripts_dir / name)
        elif sibling not in absent:
            write_executable(scripts_dir / sibling, NO_OP_SIBLING)
    return refresh


def install_cp_stub(stub_dir):
    write_executable(stub_dir / "cp", f"""#!/usr/bin/env bash
args=()
for a in "$@"; do
    [ "$a" = "--reflink=always" ] && continue
    args+=("$a")
done
exec {shutil.which("cp")} "${{args[@]}}"
""")


def run_refresh(refresh, stub_dir, advancing, base, landed):
    env = env_without("GIT_")
    env["PATH"] = f"{stub_dir}{os.pathsep}{env.get('PATH', '')}"
    return subprocess.run(["bash", str(refresh), str(advancing), str(base),
                           "--landed-commit", landed],
                          capture_output=True, text=True, env=env, check=False)


def git(lane, *args):
    return subprocess.run(["git", "-C", str(lane), *args], env=env_without("GIT_"),
                          check=True, capture_output=True, text=True).stdout.strip()


def init_lane(lane):
    lane.mkdir(parents=True, exist_ok=True)
    git(lane, "init", "-q", "-b", "main")


def commit(lane, *args):
    """`git commit` in `lane` as the test identity, unsigned and hook-free;
    returns the new HEAD."""
    git(lane, "-c", "user.email=warm-lane-test@localhost", "-c", "user.name=Warm Lane Test",
        "-c", "commit.gpgsign=false", "commit", "-q", "--no-verify", *args)
    return git(lane, "rev-parse", "HEAD")


def sidecar_body(tree_oid):
    """The shape of verify.sh's attempt-0 stamp; test_refresh_warm_base_built_tree.py
    WriterParity runs the writer itself."""
    return (f'{{"tree_oid":"{tree_oid}","profiles":"debug release",'
            f'"timestamp":"2026-11-01T06:20:01Z"}}\n')


def stamp_built_tree(lane, target, rev="HEAD"):
    """Stamp `target` as built from the tree `rev` holds in `lane`; returns that
    tree's oid."""
    tree_oid = git(lane, "rev-parse", f"{rev}^{{tree}}")
    Path(target).mkdir(parents=True, exist_ok=True)
    (Path(target) / SIDECAR).write_text(sidecar_body(tree_oid))
    return tree_oid
