# LSP Roadmap — `axle_lsp`

Reference spec: `.claude/docs/specs/12-TOOLING-LSP.md`.

L.PRE.1 through L.4 are all landed; the crate ships every handler
Phase 1-4 of the spec describes. Tests: 27 in-crate, 916
workspace-wide at last count. Phase 5 (salsa) is the remaining
scope.

---

## Phase 5 — Salsa incremental layer

Spec §6-10. The debounce (150 ms) in `analysis.rs` handles most
per-keystroke latency, but files > 1 000 lines still re-run the
full analysis pipeline on every change. True incremental
re-analysis (only re-lower changed functions) requires:

1. **Stable `FunctionId`s across edits** — `HirProgram` already
   uses monotonic `FunctionId`, but a re-parse reassigns them.
   Salsa's interning + dependency tracking gives the invariant
   "the same AST input produces the same id, cross-edit".
2. **Parse-tree diff** — identify which functions' bodies
   actually changed so their `HirFunction` slot can be
   re-lowered while siblings stay untouched.
3. **Selective re-lowering** — `HirCodegen::compile` currently
   emits every function body. With a salsa-owned
   `HirProgram`, `compile` queries each function's "dirty" flag
   and skips the clean ones; LLVM's `Module` keeps the stale
   function values from the previous build.

Ancillary polish that moves in once the salsa layer lands:
- **VSCode extension** — host the binary, expose the handlers,
  ship `.vsix` on release.
- **Formatter** (`textDocument/formatting`) — pipe through
  `axle_fmt` (future crate, not in scope for L.5 itself).
- **Find-impl** (`textDocument/implementation`) — walk
  `HirProgram` for class/interface implementations; the
  `SpanIndex` already gives the cursor's type.

Scope: 1-2 weeks. Not blocked on anything external.

---

## Spec doc corrections (for future spec update)

`.claude/docs/specs/12-TOOLING-LSP.md` still cites the old
architecture in a few places. When someone updates the spec:

| Spec | Correct |
|---|---|
| `use axle_safety` / `use axle_memory` | Drop — no dedicated safety crate; HIR walkers live in `axle_sema` |
| `TypedProgram { call_graph, field_resolution, ownership_map, hir, program }` | `HirProgram` (single type returned from `axle_sema::analyze*`) |
| `stdlib_decls: Vec<axle_ast::Declaration>` loaded at startup | Use `axle_stdlib::STDLIB_METADATA` + `bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>` + `analyze_with_stdlib` |
| `SourceMap::locate` described as missing | Already implemented in `axle_common::source`; `character` counts UTF-16 code units per LSP 3.17 |

---

## Invariants to preserve

- `Document.last_good_analysis` — survives error states so code
  actions and completion keep working while the user types. Do
  not key them off the latest analysis only.
- Panic-safe handlers — every tower-lsp entry point must catch
  panics in the work function so one bad file doesn't kill the
  server.
- Tracing → stderr (never stdout) — stdout is reserved for the
  LSP protocol frames.
