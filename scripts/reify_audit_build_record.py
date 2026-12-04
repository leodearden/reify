#!/usr/bin/env python3
"""
reify_audit_build_record.py — the build record of an installed reify-audit,
and the source-closure predicate over it. The record (`<binary>.build-record`,
JSON) names the commit the binary was built from and the closure pathspecs
derived from `cargo metadata` at build time. For every path package reachable
from reify-audit over normal and build edges: the whole package directory when
it has a build script (a build script may read any file there, as
tree-sitter-reify's reads grammar.js), otherwise its manifest, `src/` tree,
out-of-`src` non-test targets and package-root build.rs (recorded although
absent, since cargo adopts one unasked). Plus the workspace Cargo.toml,
Cargo.lock, rust-toolchain.toml and .cargo/config.toml.
The binary is judged current at a later commit when
`git diff --name-only <recorded commit> <later commit> -- <pathspecs>` is empty.
`check` exits 0 CURRENT, 1 CHANGED, 2 NO_RECORD, 3 BAD_RECORD, 4 UNCOMPARABLE.
Rationale and limits: docs/architecture-audit/f-infra-design.md §11.1.6.
"""

import argparse
import enum
import json
import os
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

RECORD_SUFFIX = ".build-record"
RECORD_FORMAT = 1
DEFAULT_PACKAGE = "reify-audit"
CHANGED_PATHS_SHOWN = 3
# Workspace-root files that decide every package's build: the manifest, the
# lock, the toolchain pin and cargo's config.
WORKSPACE_BUILD_INPUTS = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml")

# The bash mirror of these is REIFY_GIT_ENV_SCRUB_VARS in
# scripts/lib_git_env_scrub.sh: each redirects which repository an explicit
# `git -C` reads. The pathspec-magic variables would contradict
# --literal-pathspecs.
GIT_ENV_REMOVED = (
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_WORK_TREE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
)
_COMMIT_SHA = re.compile(r"[0-9a-f]{40}|[0-9a-f]{64}")
_NOT_BUILT_INTO_THE_BINARY = {"test", "bench", "example"}


class Verdict(enum.IntEnum):
    CURRENT = 0
    CHANGED = 1
    NO_RECORD = 2
    BAD_RECORD = 3
    UNCOMPARABLE = 4


class RecordError(ValueError):
    """A build record that violates the record format."""


class ClosureError(ValueError):
    """cargo metadata from which no source closure can be derived."""


def record_path(binary):
    return Path(str(binary) + RECORD_SUFFIX)


@dataclass(frozen=True)
class BuildRecord:
    package: str
    commit: str
    pathspecs: tuple

    def __post_init__(self):
        if not isinstance(self.package, str) or not self.package:
            raise RecordError("package: must be a non-empty string")
        if not isinstance(self.commit, str) or not _COMMIT_SHA.fullmatch(self.commit):
            raise RecordError(f"commit: {self.commit!r} is not 40 or 64 lowercase hex digits")
        if not isinstance(self.pathspecs, tuple) or not self.pathspecs:
            raise RecordError("pathspecs: must be a non-empty list")
        for spec in self.pathspecs:
            if not isinstance(spec, str) or not _is_relative_inside(spec):
                raise RecordError(f"pathspecs: {spec!r} is not a non-empty relative path without '..'")


def _is_relative_inside(spec):
    path = PurePosixPath(spec)
    return bool(spec) and not path.is_absolute() and ".." not in path.parts


def parse_record(text, origin):
    try:
        data = json.loads(text)
    except json.JSONDecodeError as exc:
        raise RecordError(f"{origin}: not JSON ({exc})") from exc
    if not isinstance(data, dict):
        raise RecordError(f"{origin}: not a JSON object")
    found_format = data.get("format")
    if type(found_format) is not int or found_format != RECORD_FORMAT:
        raise RecordError(f"{origin}: format: expected {RECORD_FORMAT}, found {found_format!r}")
    pathspecs = data.get("pathspecs")
    try:
        return BuildRecord(
            package=data.get("package"),
            commit=data.get("commit"),
            pathspecs=tuple(pathspecs) if isinstance(pathspecs, list) else pathspecs,
        )
    except RecordError as exc:
        raise RecordError(f"{origin}: {exc}") from exc


def render_record(record):
    document = {
        "format": RECORD_FORMAT,
        "package": record.package,
        "commit": record.commit,
        "pathspecs": sorted(record.pathspecs),
    }
    return json.dumps(document, indent=2) + "\n"


# ── The closure ───────────────────────────────────────────────────────────────


def _path_package_named(metadata, package):
    found = [p for p in metadata["packages"] if p["name"] == package and p["source"] is None]
    if len(found) != 1:
        raise ClosureError(f"cargo metadata holds {len(found)} path packages named {package!r}, expected 1")
    return found[0]


def _builds_into_dependent(dep):
    return any(kind["kind"] in (None, "build") for kind in dep["dep_kinds"])


def _reachable_package_ids(metadata, start_id):
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    reached = {start_id}
    pending = [start_id]
    while pending:
        for dep in nodes[pending.pop()]["deps"]:
            if dep["pkg"] not in reached and _builds_into_dependent(dep):
                reached.add(dep["pkg"])
                pending.append(dep["pkg"])
    return reached


def _package_pathspecs(package, workspace_root):
    package_dir = Path(os.path.normpath(Path(package["manifest_path"]).parent))
    src_dir = package_dir / "src"

    def relative(path):
        try:
            return str(Path(os.path.normpath(path)).relative_to(workspace_root))
        except ValueError:
            raise ClosureError(
                f"path package {package['name']!r} reaches {path}, outside the workspace root {workspace_root}"
            ) from None

    if any("custom-build" in target["kind"] for target in package["targets"]):
        return {relative(package_dir)}
    # build.rs although absent: cargo adopts a package-root build.rs unasked.
    specs = {relative(package_dir / "Cargo.toml"), relative(src_dir), relative(package_dir / "build.rs")}
    for target in package["targets"]:
        if _NOT_BUILT_INTO_THE_BINARY.intersection(target["kind"]):
            continue
        src_path = Path(os.path.normpath(target["src_path"]))
        if src_dir not in src_path.parents:
            specs.add(relative(src_path))
    return specs


def closure_pathspecs(metadata, package):
    """The repo-relative pathspecs whose content decides the binary `package` builds."""
    workspace_root = Path(os.path.normpath(metadata["workspace_root"]))
    start = _path_package_named(metadata, package)
    packages = {p["id"]: p for p in metadata["packages"]}
    specs = set(WORKSPACE_BUILD_INPUTS)
    for package_id in _reachable_package_ids(metadata, start["id"]):
        reached = packages[package_id]
        if reached["source"] is None:
            specs |= _package_pathspecs(reached, workspace_root)
    return tuple(sorted(specs))


def other_bin_targets(metadata, package, keep):
    """Names of `package`'s bin targets other than `keep`."""
    start = _path_package_named(metadata, package)
    return [t["name"] for t in start["targets"] if "bin" in t["kind"] and t["name"] != keep]


# ── Comparing a record with a commit ──────────────────────────────────────────


def _git(repo, *args):
    env = {name: value for name, value in os.environ.items() if name not in GIT_ENV_REMOVED}
    return subprocess.run(
        ["git", "--literal-pathspecs", "-C", str(repo), *args],
        env=env,
        capture_output=True,
        text=True,
    )


def _first_line(text):
    lines = text.strip().splitlines()
    return lines[0] if lines else "no diagnostic"


def _read_record(record_file):
    return parse_record(Path(record_file).read_text(), str(record_file))


def verdict(repo, record_file, rev):
    """(Verdict, one sentence of evidence) for the binary recorded in `record_file` at `rev`."""
    record_file = Path(record_file)
    if not record_file.exists():
        return Verdict.NO_RECORD, f"no build record at {record_file}"
    try:
        record = _read_record(record_file)
    except (RecordError, OSError, UnicodeDecodeError) as exc:
        return Verdict.BAD_RECORD, f"build record {record_file} is unusable: {exc}"
    resolved = _git(repo, "rev-parse", "--verify", "--quiet", f"{rev}^{{commit}}")
    if resolved.returncode != 0:
        return Verdict.UNCOMPARABLE, f"cannot resolve {rev} in {repo}: {_first_line(resolved.stderr)}"
    rev_sha = resolved.stdout.strip()
    diff = _git(repo, "diff", "--no-renames", "--name-only", record.commit, rev_sha, "--", *record.pathspecs)
    if diff.returncode != 0:
        return Verdict.UNCOMPARABLE, (
            f"cannot compare recorded commit {record.commit} with {rev} ({rev_sha}) in {repo}: "
            f"{_first_line(diff.stderr)}"
        )
    changed = diff.stdout.splitlines()
    if not changed:
        return Verdict.CURRENT, (
            f"recorded commit {record.commit} is current at {rev} ({rev_sha}): "
            f"nothing changed under its {len(record.pathspecs)} closure pathspecs"
        )
    shown = ", ".join(changed[:CHANGED_PATHS_SHOWN])
    rest = len(changed) - CHANGED_PATHS_SHOWN
    more = f" and {rest} more" if rest > 0 else ""
    return Verdict.CHANGED, (
        f"the {record.package} source closure changed between recorded commit {record.commit} "
        f"and {rev} ({rev_sha}): {shown}{more}"
    )


def source_commit(repo, record_file, rev):
    """The newest commit at or before `rev` that touched the recorded closure, or None."""
    try:
        record = _read_record(record_file)
    except (RecordError, OSError, UnicodeDecodeError):
        return None
    found = _git(repo, "log", "-1", "--format=%H", rev, "--", *record.pathspecs)
    if found.returncode != 0 or not found.stdout.strip():
        return None
    return found.stdout.strip()


# ── Writing a record ──────────────────────────────────────────────────────────


def write_atomically(path, text):
    """Replace `path` with `text` in one rename, synced first; on failure leave it as it was."""
    path = Path(path)
    handle = tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=f".{path.name}.", delete=False)
    try:
        with handle:
            handle.write(text)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(handle.name, path)
    except BaseException:
        os.unlink(handle.name)
        raise


def _load_metadata(metadata_file):
    return json.loads(Path(metadata_file).read_text())


def write_record(binary, commit, metadata_file, package):
    metadata = _load_metadata(metadata_file)
    record = BuildRecord(package=package, commit=commit, pathspecs=closure_pathspecs(metadata, package))
    write_atomically(record_path(binary), render_record(record))


# ── CLI ───────────────────────────────────────────────────────────────────────


def _cmd_write(args):
    try:
        write_record(args.bin, args.commit, args.metadata, args.package)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"reify_audit_build_record: write failed, {record_path(args.bin)} left as it was: {exc!r}", file=sys.stderr)
        return 1
    return 0


def _cmd_check(args):
    code, line = verdict(args.repo, record_path(args.bin), args.rev)
    print(line)
    return int(code)


def _cmd_other_bins(args):
    try:
        names = other_bin_targets(_load_metadata(args.metadata), args.package, args.keep)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"reify_audit_build_record: other-bins failed: {exc!r}", file=sys.stderr)
        return 1
    for name in names:
        print(name)
    return 0


def _parser():
    parser = argparse.ArgumentParser(
        description="Write and check the build record of an installed reify-audit binary.",
    )
    commands = parser.add_subparsers(dest="command", required=True)

    write = commands.add_parser("write", help="record the commit and source closure a binary was built from")
    write.add_argument("--bin", required=True, help="the installed binary; the record is written beside it")
    write.add_argument("--commit", required=True, help="full sha of the commit the binary was built from")
    write.add_argument("--metadata", required=True, help="`cargo metadata --format-version 1` output of that commit")
    write.add_argument("--package", default=DEFAULT_PACKAGE)
    write.set_defaults(run=_cmd_write)

    check = commands.add_parser(
        "check",
        help="compare the binary's record with a commit; exit 0 CURRENT, 1 CHANGED, 2 NO_RECORD, "
        "3 BAD_RECORD, 4 UNCOMPARABLE",
    )
    check.add_argument("--bin", required=True)
    check.add_argument("--repo", required=True, help="git repository holding both commits")
    check.add_argument("--rev", required=True, help="the commit to compare the record with")
    check.set_defaults(run=_cmd_check)

    other = commands.add_parser("other-bins", help="list the package's bin targets other than --keep")
    other.add_argument("--metadata", required=True)
    other.add_argument("--package", default=DEFAULT_PACKAGE)
    other.add_argument("--keep", default=DEFAULT_PACKAGE)
    other.set_defaults(run=_cmd_other_bins)
    return parser


def main(argv=None):
    args = _parser().parse_args(argv)
    return args.run(args)


if __name__ == "__main__":
    sys.exit(main())
