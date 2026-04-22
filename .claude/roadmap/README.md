# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file, then `remaining.md` for the
current open-work ledger and `lsp-roadmap.md` for LSP specifics.

---

## Current state (post `AXLE_AUDIT_REFONTE_v5`)

- **HIR construction in sema** — complete. `hir_builder` owns every
  diagnostic that used to live in `pass2_typecheck` /
  `pass2_resolution` / `pass3_typeinfer` / `synthesize_class_members`
  / `iter_element`. The legacy 6-pass analyser and its
  `SymbolTable`/`pass1_declare`/`builtins`/`imports` scaffolding were
  retired in audit v5 Phase L (~1400 lines deleted).
- **HIR builder errors fully propagate** — no `.ok()` drop. Audit v5
  Phase M removed the `TypedProgram` wrapper entirely; `axle_sema::analyze*`
  returns `HirProgram` directly.
- **Sentinel fallbacks** — all four audit-listed `TypeId::new(0)`
  production sites closed in v5 Phase P. Remaining matches are only
  in `#[cfg(test)]` blocks.
- **Codegen bascule** — complete and HIR-only since `dcab07e`. The
  three transitional `Compiler::compile_to_ir*` wrappers retired in
  v5 Phase M; `compile_hir_to_ir_str` / `compile_hir_to_binary` are
  the only surface.
- **Walkers** — all four HIR walkers (`escape`, `ownership_check`,
  `exception_check`, `type_check`) ride on `HirVisit` since v5 Phase J
  (-900 lines). Adding a new `HirExprKind`/`HirStmtKind` variant is a
  compile error in every consumer.
- **TryCatch** — MVP shape. The try body compiles and runs; catch
  clauses are sema-checked but not wired for unwinding. Real
  `invoke`/`landingpad` work is [`remaining.md`](remaining.md)
  Priority 2.
- **Stdlib refonte** — DONE. All 14 phases landed; the dedicated
  roadmap file (`stdlib-refonte.md`) and its audit
  (`AXLE_STDLIB_REFONTE.md`) were retired after v5.
- **Builtin prelude unified** — `axle_hir::builtins::BUILTIN_NAMES`
  is the single source of truth.
- **LSP foundations** — L.PRE.1 (HIR error propagation), L.PRE.2
  (`span_to_lsp_range`), L.PRE.3 (`SpanIndex`) all done. **L.0
  scaffold landed**: `crates/axle_lsp` compiles, hosts an
  `axle-lsp` stdio binary, and reacts to
  `textDocument/{didOpen,didChange,didClose}` with an empty
  diagnostic publication. Next is L.1 (dynamic stdlib completion
  + hover) — see [`lsp-roadmap.md`](lsp-roadmap.md).

### What is NOT yet done

| Layer | Status | Pointer |
|---|---|---|
| `axle_codegen` | ✅ 100 % HIR-only | — |
| HIR builder error propagation | ✅ full propagation | — |
| Legacy sema passes | ✅ retired (pass2/3/4/5 + Analyzer + SymbolTable) | — |
| `TypedProgram` wrapper | ✅ retired (v5 Phase M) | — |
| Residual `TypeId::new(0)` sentinels | ✅ purged (v5 Phase P) | — |
| `axle_memory` crate | ✅ retired entirely (was a no-op scaffold) | commits `1519b39` + follow-up |
| Forward-reference return types | ✅ `preregister_signatures` pre-pass | commit `bf7e53d` |
| TryCatch unwinding | ⚠️ MVP stub, no catch | [`remaining.md`](remaining.md) Priority 1 |
| LSP | ⚠️ L.0 scaffold landed, L.1+ pending | [`lsp-roadmap.md`](lsp-roadmap.md) L.1+ |
| `Range<T>` | ⚠️ `Unsupported` error since v5 F/B-03 | [`remaining.md`](remaining.md) Priority 3 |
| Async refactor | ⚠️ `Unsupported` errors since v5 F | [`remaining.md`](remaining.md) Priority 4 |

---

## Audits followed

| Audit file | Role |
|---|---|
| `.claude/audit/AXLE_AUDIT_V4.md` | **Vivant** — phase ledger. Most items closed by v5; remaining: H.6 real TryCatch + memory HIR migration + A.5 / R-09 cleanups |
| `.claude/audit/AXLE_SUIT_AUDIT_REPORT.md` | **Vivant** — 10 red flags with their current status |
| `.claude/audit/AXLE_ARCHITECTURE_HIERARCHY.md` | Layer hierarchy, crate boundaries — reference |
| `.claude/audit/AXLE_ASYNC_AUDIT.md` | Async refactor — blocked on memory HIR migration |
| `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` | Performance / LLVM inspection / debugging guide |

Retired audits (historical, recoverable via git):
- `AXLE_AUDIT_V3_CONSOLIDATED.md` (purged after every phase landed)
- `AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` (purged with codegen bascule)
- `AXLE_STDLIB_REFONTE.md` (purged after stdlib refonte closed)
- `AXLE_AUDIT_REFONTE_v5.md` (purged after all 17 phases landed;
  see commits `f21a670 …  6378f3d`)

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── remaining.md            open work — Priority 1-5 ledger
└── lsp-roadmap.md          L.PRE.1–3 done, L.0–L.4 remaining
```

Retired roadmap files (historical, recoverable via git):
- `hir-migration.md` (P.0–P.12 all done)
- `codegen-bascule.md` (C.HIR.0–C.HIR.13b all done)
- `stdlib-refonte.md` (S.1–S.14 + S.RE.1–11 all done)

---

## How to resume

1. `git log --oneline -20` — latest should be `6378f3d` or later
   (the v5 Phase O commit).
2. `cargo test --workspace` — must return all green (57 suites).
3. End-to-end smoke test:
   ```
   cargo run -p axle_cli -- build \
     tests/samples/compile_pass/control_flow/try_catch_basic.axle \
     -o try_catch_basic.exe
   ./try_catch_basic.exe   # prints "in try" then "after", exits 0
   ```
4. Highest-priority next steps (see [`remaining.md`](remaining.md)):
   - **Priority 1** — `axle_memory` HIR migration
   - **Priority 2** — H.6 real TryCatch with LLVM `invoke` /
     `landingpad`
   - **Priority 3** — LSP: L.0 `axle_lsp` crate scaffold
   - **Priority 4** — stdlib `Range<T>` + real `range_binary`
   - **Priority 5** — async refactor (blocked on #1)

---

## Invariants to preserve across sessions

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly (Phase M). Do not re-add an AST fallback or
  a TypedProgram-style wrapper.
- **Commit cadence.** One phase = one commit. Keep each testable on
  its own.
- **`try_catch_basic.axle` compiles + runs end-to-end.** Any rewrite
  of the TryCatch lowering must preserve at least the happy-path
  sample.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics on
  bad deserialisation. The `prelude.toml` → `stdlib_meta.bin` path is
  authoritative for `analyze_with_stdlib`.
- **Builtin registry is centralised.** `axle_hir::builtins` owns
  `BUILTIN_NAMES`. `classify()` in `hir_codegen/builtins.rs` matches
  on names, not raw indices.
- **All HIR walkers ride `HirVisit`.** Adding a new variant to
  `HirExprKind` / `HirStmtKind` / `DeclarationKind` triggers a
  compile error in every consumer until all walkers / dispatchers
  update. Do not re-introduce hand-rolled match cascades.
- **No production-code `TypeId::new(0)` sentinels.** Phase P purged
  them; the grep invariant is that the only matches in
  `crates/axle_sema/src/hir_builder/` are inside `#[cfg(test)]`.
