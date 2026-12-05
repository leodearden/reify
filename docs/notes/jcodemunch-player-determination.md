# PLAYER determination: retired (PRD task λ, arm b)

**PRD:** `docs/prds/jcodemunch-substrate-restoration.md` task λ.
**Task:** 6116. **Measured:** 2026-12-03, by the implementer, on the
pre-retirement tree (base `15e5da71b1`, "Merge task/9183 into main").

> **Both arms of λ are a pass.** λ asked whether PLAYER earns its keep beside the
> crate-DAG gates or should be retired. It is retired. That is a delivered
> verdict, not a blocker.

---

## 0. Verdict

**Is there a class of layer violation that PLAYER catches and
`scripts/assert-crate-dag.sh` cannot? No.** On the live corpus PLAYER reports
nothing for ANY Rust rule set, including a rule that forbids every cross-file
Rust import. It is inert, not clean: the pinned jcodemunch resolves zero Rust
import edges, so `get_layer_violations` has nothing to check. Every edge PLAYER's
rules declared is either held by `scripts/assert-crate-dag.sh` or
`scripts/assert-crate-strata.py` on declared Cargo edges, made impossible by a
Cargo cycle, or held by nothing at all (PLAYER included). The class is empty, so
PLAYER is retired along with the `get_layer_violations` seam it was the only
consumer of.

---

## 1. Substrate under measurement

| Item | Value |
|---|---|
| Wheel pin | `jcodemunch-mcp==1.108.54`, interpreter `3.13` (`JC_PIN` / `JC_PYTHON` in `scripts/lib_jcodemunch_pin.sh`) |
| Identity lever | `env JCODEMUNCH_GIT_ROOT_IDENTITY=0` (`JC_IDENTITY_ENV`) |
| Repo id | `local/reify-4ae45bbd` |
| Index `source_root` | `/home/leo/src/reify` |
| Index `git_head` | `90ff274f394be170552c8c4538d83c25fd332642` |
| Index `indexed_at` | `2026-12-03T00:01:28.141707` |
| Indexed files | 4399 |
| Indexed symbols | 119314 |

Contexts the queries ran in:

- **Serve path:** `scripts/with-jcodemunch-serve.sh` on an ephemeral port,
  wrapping the `reify-audit` binary built from the pre-retirement tree (§2.1).
- **In-process path:** the pinned wheel run through `uvx`, calling the tool
  functions directly against a byte-identical copy of
  `~/.code-index/local-reify-4ae45bbd.db` (§2.2).

**Re-index refused (observed):** `scripts/jcodemunch-index-reify.sh` exited 1 with

```
error: Could not create temporary file
  Caused by: Permission denied (os error 13) at path "/home/leo/.local/share/uv/tools/.tmpqotYcs"
jcodemunch-index-reify: E_JC_INDEX_RUN_FAILED: the indexer exited non-zero for local/reify-4ae45bbd
```

The implementer's sandbox cannot write `~/.local/share/uv/tools/` or
`~/.code-index/`, so the index stayed at `90ff274f`. Relocating uv's tool dir
(`UV_TOOL_DIR=/tmp/...`) gets `uvx` running. The same sandbox makes the canonical
store read-only to sqlite: opening it fails with `attempt to write a readonly
database` on a connection pragma. That is why the canary reads a copy. The
verdict rests on resolver source facts (§2.3), which no re-index can change.

---

## 2. The live answer

### 2.1 The real `reify-audit --pattern PLAYER` run

```
UV_TOOL_DIR=/tmp/t6116-uvtools scripts/with-jcodemunch-serve.sh --port <ephemeral> -- \
  target/debug/reify-audit --pattern PLAYER --project-root /home/leo/src/reify \
  --runs-db /home/leo/src/reify/data/orchestrator/runs.db
```

Exit 125, after `JC-SERVE-READY`, from `reify-audit`'s freshness gate:

```
reify-audit: E_JC_INDEX_STALE: jcodemunch index for local/reify-4ae45bbd is stale — index_head=90ff274f394be170552c8c4538d83c25fd332642 live_head=15e5da71b1695564eb1c26bdc90245fdfd7f7be3 symbol_count=119314; re-index this checkout before querying, or pass --no-jcodemunch to skip the jcodemunch-backed detectors
```

(Without `UV_TOOL_DIR` the wrapper refused earlier, `E_JC_SERVE_SPAWN_FAILED`,
on the same uv temp-file `Permission denied`.) The shipped path therefore
produced no findings array in this run. §2.2 asks the same tool the same
question directly, without the freshness gate.

### 2.2 The discriminating canary

Run from a scratch directory outside the worktree:

```
cd /tmp/t6116-canary && CODE_INDEX_PATH=/tmp/t6116-codeindex UV_TOOL_DIR=/tmp/t6116-uvtools \
  uvx --offline --python 3.13 --from jcodemunch-mcp==1.108.54 \
  env JCODEMUNCH_GIT_ROOT_IDENTITY=0 python -I canary.py
```

`CODE_INDEX_PATH` and `UV_TOOL_DIR` exist only for the sandbox described in §1.
Where `~/.code-index` is writable, leave both unset and the script reads the
canonical store.

```python
import json
import os
from jcodemunch_mcp import config
from jcodemunch_mcp.storage import IndexStore
from jcodemunch_mcp.tools.get_layer_violations import get_layer_violations
from jcodemunch_mcp.tools.get_dependency_graph import _build_adjacency

REPO = "local/reify-4ae45bbd"
STORE = os.environ.get("CODE_INDEX_PATH")  # None = ~/.code-index, as the serve does
config.load_config()
config.load_all_project_configs()

TS_CONTROL = [
    {"name": "app", "paths": ["gui/src/App.tsx"], "may_not_import": ["viewport"]},
    {"name": "viewport", "paths": ["gui/src/viewport"], "may_not_import": []},
]
RUST_CANARY = [
    {"name": "everything_rust", "paths": ["crates", "gui/src-tauri"],
     "may_not_import": ["everything_rust"]},
]

for label, rules in (("committed", None), ("ts_control", TS_CONTROL),
                     ("rust_canary", RUST_CANARY)):
    r = get_layer_violations(repo=REPO, rules=rules, storage_path=STORE)
    print(label, json.dumps({
        "layer_count": r.get("layer_count"),
        "violation_count": r.get("violation_count"),
        "first_row": (r.get("violations") or [None])[0],
        "note": r.get("note"), "error": r.get("error"),
    }))

idx = IndexStore(base_path=STORE).load_index("local", "reify-4ae45bbd")
adj = _build_adjacency(idx.imports, frozenset(idx.source_files),
                       getattr(idx, "alias_map", None), getattr(idx, "psr4_map", None))
rs = {f: v for f, v in idx.imports.items() if f.endswith(".rs")}
print("census", json.dumps({
    "rs_importer_files": len(rs),
    "rs_specifiers": sum(len(v) for v in rs.values()),
    "rs_edges": sum(len(t) for f, t in adj.items() if f.endswith(".rs")),
    "ts_tsx_edges": sum(len(t) for f, t in adj.items() if f.endswith((".ts", ".tsx"))),
    "sample_rs_specifier": next(iter(rs.values()))[0]["specifier"] if rs else None,
}))
print("index", json.dumps({
    "git_head": getattr(idx, "git_head", None),
    "indexed_at": getattr(idx, "indexed_at", None),
    "source_root": getattr(idx, "source_root", None),
    "source_files": len(idx.source_files),
    "symbols": len(getattr(idx, "symbols", []) or []),
}))
```

`config.load_config()` followed by `config.load_all_project_configs()` is the
serve's own startup sequence. Without it the committed rules are never loaded,
and the committed-rules call answers "No layer rules defined".

Results:

| Query | Result |
|---|---|
| Committed `.jcodemunch.jsonc` rules (`rules=None`) | `layer_count` 7, `violation_count` 0 |
| TS control (`app` may not import `viewport`) | `violation_count` **3**; first row `{"file": "gui/src/App.tsx", "file_layer": "app", "import_target": "gui/src/viewport/index.ts", "target_layer": "viewport", "rule_violated": "app may_not_import viewport"}` |
| Rust canary (`everything_rust` may not import itself) | `violation_count` **0** |
| Adjacency census | 2600 `.rs` importer files, 7391 Rust specifiers, **0** Rust-sourced edges; **1279** TS/TSX-sourced edges |

The TS control proves the tool, the index and layer analysis are all live. The
Rust canary forbids every cross-file Rust import in `crates/` and
`gui/src-tauri/` and still fires nothing. These numbers match the architect's
independent run against the same index.

### 2.3 Why: the pinned wheel, by symbol

- `parser/imports.py::_extract_rust_imports` records the raw `use` path before
  any `{`, such as `reify_ast` or `reify_core::ModulePath`, as the specifier.
- `parser/imports.py::_RUST_USE` is anchored at line start (`^use\s+...`), so
  `pub use` and indented `use` (inside `mod tests`, inside a function) are never
  extracted at all.
- `parser/imports.py::resolve_specifier` has no Rust or Cargo arm. Its arms
  handle only relative `.` paths, PHP PSR-4 `\` namespaces, direct path
  candidates, dotted Python module paths, tsconfig aliases, and bare `.sql`
  stems. Nothing maps a `::` crate path to a file.
- So `tools/get_dependency_graph.py::_build_adjacency` drops every Rust import,
  and `tools/get_layer_violations.py::get_layer_violations` iterates an
  adjacency with no Rust source files in it.

### 2.4 A second, independent fault in reify's decoder

`layer_violations_from_wire` in `crates/reify-audit/src/jcodemunch_client.rs`
read the keys `from`, `to`, `rule_index`, `from_symbol`, `to_symbol` and
`allowed`, and its `v.get("from")?` drops a row that lacks `from`. The pinned
upstream emits `file`, `file_layer`, `import_target`, `target_layer` and
`rule_violated` (the TS control row in §2.2), so every real row would have been
dropped even had Rust edges existed. The CLI tests could not see this, because
`tests/fixtures/jcodemunch/get_layer_violations_populated.json` was hand-authored
in the non-upstream shape.

A healthy empty PLAYER run and an inert one cannot be told apart, because every
PLAYER run is inert.

---

## 3. The overlap, edge by edge

One row per edge the retired `.jcodemunch.jsonc` declared forbidden. Its layer
`application` covered reify-cli, reify-lsp, reify-mcp, reify-runtime,
reify-doc-build and reify-gui. In `scripts/crate-strata.json`, reify-runtime is
an `engine` crate and reify-doc-build a `language` crate, so the rows split
those two out.

| PLAYER layer → forbidden target | Gate that holds it |
|---|---|
| `core` → anything | `scripts/assert-crate-dag.sh` B1 (reify-core has zero reify-* normal/build deps) |
| `ast` → ir_syntax, expr, compiler, eval, application | `scripts/assert-crate-dag.sh` B2 (normal/build deps == {reify-core}), plus B5 |
| `ir_syntax` → expr, compiler, eval, application | `scripts/assert-crate-dag.sh` B3 (reify-ir) and B4 (reify-syntax): deps ⊆ {reify-core, reify-ast} |
| `expr` → compiler | `scripts/assert-crate-strata.py` crate rule `expr-compiler-independent` |
| `expr` / `compiler` → eval, runtime, cli, lsp, mcp, gui | `scripts/crate-strata.json` strata: `language` may not depend on `engine` or `frontend` |
| `eval` → cli, lsp, mcp, gui | strata: `engine` may not depend on `frontend` |
| `compiler` → reify-doc-build | Impossible: reify-doc-build has a normal dependency on reify-compiler, so the reverse edge is a Cargo cycle |
| `eval` → reify-runtime | Impossible: reify-runtime has a normal dependency on reify-eval, a Cargo cycle |
| `expr` → reify-doc-build | **UNGATED**: `language` → `language` is intra-stratum, so allowed |
| `eval` → reify-doc-build | **UNGATED**: `engine` may depend on `language` |

The two UNGATED edges were never enforced by PLAYER either (§2), so retiring it
loses no enforcement. Whether they belong in `scripts/crate-strata.json` is a
layering-policy question routed to follow-up ticket
`tkt_0RXQH323BRP9WJM8MFVR9VXJ2M`.

Both crate gates run in `crates/reify-build-utils/tests/crate_dag_assertion.rs`,
over `cargo metadata` normal and build edges. Declared-edge gating is the
stronger instrument for this question. A Rust `use` of another workspace crate
cannot compile without a declared dependency, so every import-level edge PLAYER
could ever see is already a declared edge. A declared-but-unused dependency also
counts, where import analysis would miss it.

The one cross-crate coupling invisible to `cargo metadata` is source inclusion by
path. `include!("../../reify-ir/src/box_triangle_indices.rs")` appears in
`crates/reify-kernel-manifold/src/test_fixtures.rs`,
`crates/reify-kernel-openvdb/src/test_fixtures.rs` and
`crates/reify-test-support/src/mesh_fixtures.rs` (and in
`crates/reify-test-support/tests/box_index_block_ratchet.rs`). PLAYER cannot see
this either: jcodemunch's Rust extractor reads only `use` lines. All three crates
may depend on reify-ir anyway (`kernel-crate-deps`; test-support sits above the
spine).

---

## 4. What retirement removed, and what stays

**Removed (task 6116):**

- the detector `crates/reify-audit/src/player.rs` and its tests, the `PLAYER`
  pattern token, and the `PLayerViolation` / `PLayerViolationUnexamined`
  Pattern and Kind variants;
- the `get_layer_violations` seam: `LayerViolation`,
  `JCodemunchOps::get_layer_violations`, the mock setters, the client decoder,
  both `get_layer_violations*.json` fixtures, and the `REQUIRED_TOOLS` entry;
- `.jcodemunch.jsonc`, whose only content was PLAYER's layer rules, and the
  infra assertion that read it;
- the PLAYER prose in the `/audit` skill docs.

**Stays:**

- `decode_tool_result`'s plain-JSON route, a generic MUNCH-vs-JSON router with
  its own test;
- the `.jcodemunch.jsonc` line in `.gitignore`. It predates PLAYER, and
  jcodemunch's adaptive-language config can write that file into an indexed root;
- the D2 / §4.3 freshness gate and the jcodemunch harness for PDEAD and
  PUNTESTED (decisions and sections of
  `docs/prds/jcodemunch-substrate-restoration.md`);
- D6's advisory-severity discipline for both, unchanged.

---

## 5. Reconsider when

A future pin's adjacency census (§2.2) shows more than 0 Rust-sourced edges.
Even then, a crate-layering rule belongs in `scripts/crate-strata.json`, asserted
by `scripts/assert-crate-strata.py`, not in a jcodemunch config.
