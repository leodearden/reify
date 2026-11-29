#!/usr/bin/env python3
"""
reify_audit_closure_fixture.py — hermetic stand-ins shared by the suites that
drive the reify-audit build record, its installer and the deploy script:

  - make_workspace(): a minimal cargo workspace committed on `main` in a fresh
    git repository, whose dependency graph exercises every edge kind the
    source-closure predicate distinguishes (normal, build, dev, none);
  - cargo_metadata(): the `cargo metadata --format-version 1` document real
    cargo would print for that workspace;
  - StubCargo: an executable `cargo` that answers `metadata` with that
    document and follows real cargo on which file a `build` writes, recording
    every build it is asked for;
  - git_env() / git(): git isolated from the invoking user's and hook's
    environment.

Not a test module itself (no `test_` prefix): run_all.sh never discovers it,
and the suites import it via the sys.path idiom. The bash suites reach it
through the CLI at the bottom (`workspace`, `metadata`, `commit`).
"""

import json
import os
import stat
import subprocess
import sys
from pathlib import Path

FIXTURE_DIR = Path(__file__).resolve().parent

# The repository-redirect variables of scripts/lib_git_env_scrub.sh, plus the
# variables through which an invoking `git -c` reaches a child git.
_GIT_ENV_REMOVED = (
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_WORK_TREE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
)
_GIT_IDENTITY = {
    "GIT_AUTHOR_NAME": "Fixture Author",
    "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
    "GIT_COMMITTER_NAME": "Fixture Committer",
    "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
}

REGISTRY_SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
STUB_BUILD_FAILURE_EXIT = 101
STUB_REFUSAL_EXIT = 97


def git_env(base=None):
    env = dict(os.environ if base is None else base)
    for name in list(env):
        if name in _GIT_ENV_REMOVED or name.startswith(("GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_")):
            del env[name]
    env["GIT_CONFIG_GLOBAL"] = os.devnull
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    env.update(_GIT_IDENTITY)
    return env


def git(root, *args):
    result = subprocess.run(
        ["git", "-C", str(root), *args],
        env=git_env(),
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout.strip()


# ── The workspace ─────────────────────────────────────────────────────────────


def _manifest(name, deps=(), build_deps=(), dev_deps=(), registry_deps=(), extra=""):
    def section(title, names, registry=()):
        if not names and not registry:
            return ""
        lines = "".join(f'{dep} = "1"\n' for dep in registry)
        lines += "".join(f'{dep} = {{ path = "../{dep}" }}\n' for dep in names)
        return f"\n[{title}]\n{lines}"

    return (
        f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{extra}'
        + section("dependencies", deps, registry_deps)
        + section("build-dependencies", build_deps)
        + section("dev-dependencies", dev_deps)
    )


WORKSPACE_FILES = {
    ".gitignore": "/target\n",
    "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n',
    "Cargo.lock": "# fixture lock file\nversion = 3\n",
    "crates/reify-audit/Cargo.toml": _manifest(
        "reify-audit", deps=("dep-a",), dev_deps=("dev-only",), registry_deps=("serde",)
    ),
    "crates/reify-audit/src/lib.rs": "pub fn audit() {}\n",
    "crates/reify-audit/src/bin/reify-audit.rs": "fn main() { reify_audit::audit() }\n",
    "crates/reify-audit/src/bin/ptodo-baseline-gen.rs": "fn main() {}\n",
    "crates/reify-audit/ptodo-baseline.txt": "baseline-row-1\n",
    "crates/reify-audit/tests/cli.rs": "#[test]\nfn cli() {}\n",
    "crates/dep-a/Cargo.toml": _manifest("dep-a", deps=("dep-b",)),
    "crates/dep-a/src/lib.rs": "pub fn a() {}\n",
    "crates/dep-b/Cargo.toml": _manifest("dep-b", build_deps=("build-helper",), extra='build = "build.rs"\n'),
    "crates/dep-b/build.rs": "fn main() {}\n",
    "crates/dep-b/src/lib.rs": "pub fn b() {}\n",
    "crates/build-helper/Cargo.toml": _manifest("build-helper"),
    "crates/build-helper/src/lib.rs": "pub fn helper() {}\n",
    "crates/dev-only/Cargo.toml": _manifest("dev-only"),
    "crates/dev-only/src/lib.rs": "pub fn dev() {}\n",
    "crates/unrelated/Cargo.toml": _manifest("unrelated"),
    "crates/unrelated/src/lib.rs": "pub fn unrelated() {}\n",
}


def make_workspace(root):
    """Write the fixture workspace into `root`, commit it on `main`, return HEAD."""
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    for relpath, text in WORKSPACE_FILES.items():
        path = root / relpath
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    git(root, "init", "-q", "-b", "main")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "fixture workspace")
    return head(root)


def commit(root, relpath, text, message):
    """Overwrite `relpath` with `text`, commit it, return the new HEAD."""
    path = Path(root) / relpath
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    git(root, "add", "--", relpath)
    git(root, "commit", "-q", "-m", message)
    return head(root)


def head(root):
    return git(root, "rev-parse", "HEAD")


# ── cargo metadata ────────────────────────────────────────────────────────────

# name -> (targets as (kind, target name, path relative to the package dir),
#          deps as (dependency name, dep kind))
_PATH_PACKAGES = {
    "reify-audit": (
        (
            ("lib", "reify_audit", "src/lib.rs"),
            ("bin", "reify-audit", "src/bin/reify-audit.rs"),
            ("bin", "ptodo-baseline-gen", "src/bin/ptodo-baseline-gen.rs"),
            ("test", "cli", "tests/cli.rs"),
        ),
        (("dep-a", None), ("serde", None), ("dev-only", "dev")),
    ),
    "dep-a": ((("lib", "dep_a", "src/lib.rs"),), (("dep-b", None),)),
    "dep-b": (
        (("lib", "dep_b", "src/lib.rs"), ("custom-build", "build-script-build", "build.rs")),
        (("build-helper", "build"),),
    ),
    "build-helper": ((("lib", "build_helper", "src/lib.rs"),), ()),
    "dev-only": ((("lib", "dev_only", "src/lib.rs"),), ()),
    "unrelated": ((("lib", "unrelated", "src/lib.rs"),), ()),
}
_SERDE_ID = f"{REGISTRY_SOURCE}#serde@1.0.0"


def _path_package_id(root, name):
    return f"path+file://{root}/crates/{name}#0.1.0"


def _target(kind, name, src_path):
    return {
        "kind": [kind],
        "crate_types": ["bin" if kind == "bin" else "lib"],
        "name": name,
        "src_path": str(src_path),
        "edition": "2021",
        "doc": kind in ("lib", "bin"),
        "doctest": kind == "lib",
        "test": kind in ("lib", "bin", "test"),
    }


def cargo_metadata(root):
    """The document `cargo metadata --format-version 1` prints for the workspace at `root`."""
    root = str(root)
    ids = {name: _path_package_id(root, name) for name in _PATH_PACKAGES}
    ids["serde"] = _SERDE_ID
    packages = []
    nodes = []
    for name, (targets, deps) in _PATH_PACKAGES.items():
        package_dir = Path(root) / "crates" / name
        packages.append(
            {
                "name": name,
                "version": "0.1.0",
                "id": ids[name],
                "source": None,
                "manifest_path": str(package_dir / "Cargo.toml"),
                "targets": [_target(kind, tname, package_dir / rel) for kind, tname, rel in targets],
                "dependencies": [],
                "features": {},
            }
        )
        nodes.append(
            {
                "id": ids[name],
                "dependencies": [ids[dep] for dep, _ in deps],
                "deps": [
                    {
                        "name": dep.replace("-", "_"),
                        "pkg": ids[dep],
                        "dep_kinds": [{"kind": kind, "target": None}],
                    }
                    for dep, kind in deps
                ],
                "features": [],
            }
        )
    serde_dir = "/nonexistent-registry/serde-1.0.0"
    packages.append(
        {
            "name": "serde",
            "version": "1.0.0",
            "id": _SERDE_ID,
            "source": REGISTRY_SOURCE,
            "manifest_path": f"{serde_dir}/Cargo.toml",
            "targets": [_target("lib", "serde", f"{serde_dir}/src/lib.rs")],
            "dependencies": [],
            "features": {},
        }
    )
    nodes.append({"id": _SERDE_ID, "dependencies": [], "deps": [], "features": []})
    members = [ids[name] for name in _PATH_PACKAGES]
    return {
        "packages": packages,
        "workspace_members": members,
        "workspace_default_members": members,
        "resolve": {"nodes": nodes, "root": None},
        "target_directory": f"{root}/target",
        "version": 1,
        "workspace_root": root,
        "metadata": None,
    }


# ── The stub cargo ────────────────────────────────────────────────────────────

_STUB_SOURCE = """#!{python}
import sys
sys.path.insert(0, {fixture_dir!r})
from reify_audit_closure_fixture import stub_cargo_main
sys.exit(stub_cargo_main({config!r}, sys.argv[1:]))
"""


class StubCargo:
    """An executable `cargo` in `bin_dir` that runs only under `allowed_root`."""

    def __init__(self, bin_dir, allowed_root):
        self.bin_dir = Path(bin_dir)
        self.bin_dir.mkdir(parents=True, exist_ok=True)
        self.path = self.bin_dir / "cargo"
        self.config_path = self.bin_dir / "cargo-stub.json"
        self.log_path = self.bin_dir / "cargo-stub-builds.jsonl"
        self._write_config(
            {
                "allowed_root": os.path.realpath(allowed_root),
                "log": str(self.log_path),
                "fail": False,
                "before_first_build": None,
                "before_first_build_done": False,
            }
        )
        self.path.write_text(
            _STUB_SOURCE.format(python=sys.executable, fixture_dir=str(FIXTURE_DIR), config=str(self.config_path))
        )
        self.path.chmod(self.path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    def _read_config(self):
        return json.loads(self.config_path.read_text())

    def _write_config(self, config):
        self.config_path.write_text(json.dumps(config))

    def builds(self):
        if not self.log_path.exists():
            return []
        return [json.loads(line) for line in self.log_path.read_text().splitlines() if line.strip()]

    def set_fail(self, fail):
        config = self._read_config()
        config["fail"] = bool(fail)
        self._write_config(config)

    def set_before_first_build(self, argv):
        config = self._read_config()
        config["before_first_build"] = list(argv)
        config["before_first_build_done"] = False
        self._write_config(config)


def _flag_value(argv, long_name, short_name=None):
    """The value of the last `--name V` / `--name=V` (or `-sV` / `-s V`) in argv."""
    value = None
    for i, arg in enumerate(argv):
        names = (long_name,) + ((short_name,) if short_name else ())
        for name in names:
            if arg == name and i + 1 < len(argv):
                value = argv[i + 1]
            elif name.startswith("--") and arg.startswith(name + "="):
                value = arg[len(name) + 1 :]
            elif not name.startswith("--") and arg.startswith(name) and len(arg) > len(name):
                value = arg[len(name) :]
    return value


def _flag_values(argv, long_name):
    values = []
    for i, arg in enumerate(argv):
        if arg == long_name and i + 1 < len(argv):
            values.append(argv[i + 1])
        elif arg.startswith(long_name + "="):
            values.append(arg[len(long_name) + 1 :])
    return values


def _workspace_root_of(start):
    for candidate in (start, *start.parents):
        if (candidate / "Cargo.lock").is_file():
            return candidate
    return None


def _writes_release_reify_audit(argv):
    release = "--release" in argv or _flag_value(argv, "--profile") == "release"
    package = _flag_value(argv, "--package", "-p") == "reify-audit"
    return release and package and "reify-audit" in _flag_values(argv, "--bin")


def _target_dir(argv, cwd, tree):
    chosen = _flag_value(argv, "--target-dir") or os.environ.get("CARGO_TARGET_DIR")
    if not chosen:
        return tree / "target"
    return Path(cwd) / chosen


def _record_build(config, argv, cwd, tree):
    tree_head = git(tree, "rev-parse", "HEAD")
    dirty = bool(git(tree, "status", "--porcelain"))
    entry = {
        "argv": argv,
        "cwd": str(cwd),
        "head": tree_head,
        "dirty": dirty,
        "rustc_wrapper": os.environ.get("RUSTC_WRAPPER"),
    }
    with open(config["log"], "a") as log:
        log.write(json.dumps(entry) + "\n")
    return tree_head


def stub_cargo_main(config_path, argv):
    config = json.loads(Path(config_path).read_text())
    cwd = Path(os.getcwd()).resolve()
    allowed = Path(config["allowed_root"])
    if cwd != allowed and allowed not in cwd.parents:
        sys.stderr.write(f"stub cargo: refusing to run in {cwd}, outside {allowed}\n")
        return STUB_REFUSAL_EXIT
    subcommand = argv[0] if argv else ""
    manifest = _flag_value(argv, "--manifest-path")
    tree = _workspace_root_of(Path(manifest).resolve().parent if manifest else cwd)
    if subcommand == "metadata":
        if tree is None:
            sys.stderr.write("error: could not find `Cargo.toml`\n")
            return STUB_BUILD_FAILURE_EXIT
        sys.stdout.write(json.dumps(cargo_metadata(tree)))
        return 0
    if subcommand != "build":
        return 0
    if tree is None:
        sys.stderr.write("error: could not find `Cargo.toml`\n")
        return STUB_BUILD_FAILURE_EXIT
    tree_head = _record_build(config, argv, cwd, tree)
    if config["before_first_build"] and not config["before_first_build_done"]:
        config["before_first_build_done"] = True
        Path(config_path).write_text(json.dumps(config))
        subprocess.run(config["before_first_build"], check=True, env=git_env())
    if config["fail"]:
        sys.stderr.write(f"error: stub compile failure at {tree_head}\n")
        return STUB_BUILD_FAILURE_EXIT
    if _writes_release_reify_audit(argv):
        binary = _target_dir(argv, cwd, tree) / "release" / "reify-audit"
        binary.parent.mkdir(parents=True, exist_ok=True)
        binary.write_text(f"#!/bin/sh\necho stub-reify-audit {tree_head}\n")
        binary.chmod(0o755)
    return 0


# ── CLI for the bash suites ───────────────────────────────────────────────────


def main(argv):
    usage = "usage: reify_audit_closure_fixture.py {workspace DIR | metadata DIR | commit DIR RELPATH TEXT MESSAGE}"
    if len(argv) == 2 and argv[0] == "workspace":
        print(make_workspace(argv[1]))
    elif len(argv) == 2 and argv[0] == "metadata":
        print(json.dumps(cargo_metadata(Path(argv[1]))))
    elif len(argv) == 5 and argv[0] == "commit":
        print(commit(argv[1], argv[2], argv[3], argv[4]))
    else:
        sys.stderr.write(usage + "\n")
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
