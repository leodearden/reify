#!/usr/bin/env python3
"""
reify-audit-reinstall-escalate.py — file AT MOST ONE escalate_info per failing
reify-audit source version when scripts/reify-audit-reinstall.sh cannot
install the binary.

The dedupe key is the newest commit at or before the failing main that touched
the installed binary's recorded source closure (reify_audit_build_record
.source_commit), or "unrecorded" when the binary has no usable record. A
landing that leaves the closure alone (a baseline-only commit) therefore keeps
the key and files nothing new; a new source version files once more. The state
file (JSON {key, id, failing_commit}) is written only after a successful
filing, and the installer deletes it on every successful install.

Exit: 0 filed or already filed for this key; 1 the filing failed (state left
untouched, so the next failure retries); 125 no usable escalation endpoint in
the --mcp-config file.
"""

import argparse
import http.client
import json
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from escalation_mcp import (  # noqa: E402  (after sys.path manipulation)
    EscalationError,
    McpConfigError,
    McpSession,
    escalation_url_from_mcp_config,
)
from reify_audit_build_record import RecordError, parse_record, record_path, source_commit  # noqa: E402

CLIENT_NAME = "reify-audit-reinstall"
UNRECORDED = "unrecorded"
UNRESOLVED_MAIN = "unresolved-main"
LOG_TAIL_LINES = 60
LOG_TAIL_CHARS = 4000
EXIT_FILE_FAILED = 1
EXIT_NO_ENDPOINT = 125


def dedupe_key(repo, binary, failing_commit):
    if not failing_commit:
        return UNRESOLVED_MAIN
    return source_commit(repo, record_path(binary), failing_commit) or UNRECORDED


def recorded_commit(binary):
    try:
        return parse_record(record_path(binary).read_text(), str(record_path(binary))).commit
    except (RecordError, OSError, UnicodeDecodeError):
        return None


def log_tail(log_path):
    try:
        lines = Path(log_path).read_text(errors="replace").splitlines()
    except OSError as error:
        return f"<log unreadable: {error}>"
    return "\n".join(lines[-LOG_TAIL_LINES:])[-LOG_TAIL_CHARS:]


def read_state(state_file):
    try:
        state = json.loads(Path(state_file).read_text())
    except (OSError, ValueError):
        return None
    return state if isinstance(state, dict) else None


def write_state(state_file, state):
    path = Path(state_file)
    handle = tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=f".{path.name}.", delete=False)
    try:
        with handle:
            handle.write(json.dumps(state) + "\n")
        os.replace(handle.name, path)
    except BaseException:
        os.unlink(handle.name)
        raise


def escalation_arguments(args, key):
    main_sha = args.failing_commit or "<unresolved>"
    return {
        "task_id": "audit",
        "agent_role": CLIENT_NAME,
        "category": "infra_issue",
        "summary": (
            f"[reify-audit-reinstall] {args.stage} failed building {args.bin} from main {main_sha[:12]}; "
            "the pre-done hook keeps running the previously installed binary"
        ),
        "detail": json.dumps(
            {
                "failing_commit": args.failing_commit,
                "stage": args.stage,
                "source_key": key,
                "recorded_commit": recorded_commit(args.bin),
                "log_path": args.log,
                "log_tail": log_tail(args.log),
            }
        ),
        "evidence": [
            {"observation": f"{args.stage} failed", "measured_at": f"main={main_sha}", "ref": args.log},
        ],
        "suggested_action": (
            f"Read {args.log}, fix the cause on main, then re-run `bash scripts/reify-audit-reinstall.sh` "
            "from the main checkout (it also re-runs on the next landing); earlier runs: "
            "`journalctl --user -u reify-audit-reinstall`."
        ),
        "terminal_state_is_the_bug": True,
    }


def file_escalation(url, arguments):
    session = McpSession(url, CLIENT_NAME)
    session.open()
    return session.call_tool("escalate_info", arguments)


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="File one escalate_info per failing reify-audit source version for a failed reinstall."
    )
    parser.add_argument("--mcp-config", required=True, help=".mcp.json declaring mcpServers.escalation.url")
    parser.add_argument("--state-file", required=True, help="dedupe state of the last filing")
    parser.add_argument("--bin", required=True, help="the installed reify-audit, whose build record keys the dedupe")
    parser.add_argument("--repo", required=True, help="the main checkout")
    parser.add_argument("--failing-commit", required=True, help="the main sha the install failed at ('' if unresolved)")
    parser.add_argument("--stage", required=True, help="the installer stage that failed")
    parser.add_argument("--log", required=True, help="the installer's build log")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    key = dedupe_key(args.repo, args.bin, args.failing_commit)
    state = read_state(args.state_file)
    if state is not None and state.get("key") == key:
        print(f"already escalated as {state.get('id')} for source {key}")
        return 0
    try:
        url = escalation_url_from_mcp_config(args.mcp_config)
    except McpConfigError as error:
        print(f"reify-audit-reinstall-escalate: {error}", file=sys.stderr)
        return EXIT_NO_ENDPOINT
    try:
        record = file_escalation(url, escalation_arguments(args, key))
    except (EscalationError, OSError, ValueError, http.client.HTTPException) as error:
        print(f"reify-audit-reinstall-escalate: could not file the escalation at {url}: {error}", file=sys.stderr)
        return EXIT_FILE_FAILED
    filed = {"id": record.get("id"), "status": record.get("status"), "level": record.get("level")}
    try:
        write_state(args.state_file, {"key": key, "id": filed["id"], "failing_commit": args.failing_commit})
    except OSError as error:
        print(f"reify-audit-reinstall-escalate: filed, but could not record it in {args.state_file}: {error}",
              file=sys.stderr)
    print(json.dumps(filed))
    return 0


if __name__ == "__main__":
    sys.exit(main())
