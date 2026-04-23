# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file, then `remaining.md` for the
current open-work ledger and `lsp-roadmap.md` for LSP specifics.

---

## Current state (post `AXLE_SEMA_CODEGEN_REARCHITECTURE` — 81 % applied)

- **Sema/codegen rearchitecture audit — 34 / 42 items closed.** A / B
  / C / X phases fully applied (centralisation, helper extractions,
  HIR variants, error-factory centralisation). D (sema bugs) 8 / 12,
  E (codegen bugs) 9 / 13. The remaining eight items are tracked in
  [`remaining.md`](remaining.md) §"Sema/Codegen audit — remaining
  items". Headline gains since v5:
  - **Canonical assignability** — `axle_sema::assignability::is_assignable(from, to, ctx)` with `AssignContext::{VariableInit, CallArgument, Return, TernaryBranch, MatchArm, ArrayElement, Equality, Ordering}` replaces 7 divergent helpers.
  - **Numeric promotion + lvalue typing** — extracted into dedicated modules; inc/dec no longer hardcodes `I32`.
  - **HIR variants** — `HirType::Error`, `HirExprKind::{Global, SafeField}`, `HirPattern` replace the old `LocalId(u32::MAX)` / `TypeId(0)` / `axle_ast::Pattern` leaks.
  - **Error message centralisation** — every diagnostic lives in `crate::error::msg::` (codegen) or a named `SemanticError::` factory (sema). Grep for multi-line inline `internal_err(format!(\n` / `type_mismatch(\n    format!(\n` returns **0 matches**.
  - **Pretty type names** — `ctx.pretty_type(&HirType)` replaces `format!("{:?}", id)` in diagnostics; users see `Point` instead of `TypeId(3)`.
- **HIR construction in sema** — complete. `hir_builder` owns every
  diagnostic that used to live in `pass2_typecheck` /
  `pass2_resolution` / `pass3_typeinfer` / `synthesize_class_members`
  / `iter_element`. The legacy 6-pass analyser and its
  `SymbolTable`/`pass1_declare`/`builtins`/`imports` scaffolding were
  retired in audit v5 Phase L (~1400 lines deleted).
- **HIR builder errors fully propagate** — no `.ok()` drop. Audit v5
  Phase M removed the `TypedProgram` wrapper entirely; `axle_sema::analyze*`
  returns `HirProgram` directly.
- **Sentinel fallbacks** — all four v5-audit-listed `TypeId::new(0)`
  production sites closed in v5 Phase P, plus the `LocalId(u32::MAX)`
  global-ref sentinel closed in C2. One residual sentinel remains
  (`stdlib_class.rs:383`'s `.unwrap_or_else(|| TypeId::new(0))`) —
  tracked as BUG-SEMA-21 in [`remaining.md`](remaining.md).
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
- **LSP P0 + P1 + P2 all shipped.** `crates/axle_lsp`
  covers every handler from Phases 1-4 of the spec's 5-phase
  plan: `initialize`, `publishDiagnostics`, `hover`,
  `definition`, `documentSymbol`, `completion`,
  `signatureHelp`, `references`, `rename`, `prepareRename`,
  `inlayHint`, `semanticTokens/full`, `codeAction` (quickfix
  for E0002 via Levenshtein), `workspace/symbol` (fuzzy match
  across open docs). Tracing → stderr, panic-safe handlers,
  `last_good_analysis` survives error states, 27 tests
  in-crate. Phase 5 (salsa incremental layer + VSCode
  extension + formatter) is the only remaining scope — see
  [`lsp-roadmap.md`](lsp-roadmap.md).

### What is NOT yet done

| Layer | Status | Pointer |
|---|---|---|
| `axle_codegen` | ✅ 100 % HIR-only | — |
| HIR builder error propagation | ✅ full propagation | — |
| Legacy sema passes | ✅ retired (pass2/3/4/5 + Analyzer + SymbolTable) | — |
| `TypedProgram` wrapper | ✅ retired (v5 Phase M) | — |
| Residual `TypeId::new(0)` sentinels (v5 set) | ✅ purged (v5 Phase P) | — |
| `axle_memory` crate | ✅ retired entirely (was a no-op scaffold) | commits `1519b39` + follow-up |
| Forward-reference return types | ✅ `preregister_signatures` pre-pass | commit `bf7e53d` |
| Canonical assignability + pretty types | ✅ sema+codegen audit phases B + X | commit range `80b8420..HEAD` |
| HIR `Error` / `Global` / `SafeField` / `Pattern` variants | ✅ sema+codegen audit phase C | commits `353601a`, `08ee87a`, `693bf1d`, `ae5e3ea` |
| Error-factory centralisation (every `format!` wrapped in `msg::` / `SemanticError::`) | ✅ audit X1 finale | commits `a2fdd25`, `af927d3`, `f24c2a3` |
| `scoped_path` enum variant codegen (BUG-CG-01) | ⚠️ MVP returns `i32 0` for every variant | [`remaining.md`](remaining.md) §Sema/Codegen audit E1 |
| LLVM arith widening (BUG-CG-06) | ⚠️ operand-width mismatch can still panic | [`remaining.md`](remaining.md) §Sema/Codegen audit E5 |
| `println` variadic codegen (BUG-CG-09) | ⚠️ sema accepts, codegen rejects | [`remaining.md`](remaining.md) §Sema/Codegen audit E8 |
| Cross-compile `TargetSpec` respect (BUG-CG-12/13) | ⚠️ `Compiler::with_target` ignored | [`remaining.md`](remaining.md) §Sema/Codegen audit E9 |
| User↔User subclass chain in assignability (BUG-SEMA-18) | ⚠️ currently accepts any User↔User | [`remaining.md`](remaining.md) §Sema/Codegen audit D7 |
| Pre-pass `.expect` panics → `Result` (BUG-SEMA-22) | ⚠️ 11 panic sites | [`remaining.md`](remaining.md) §Sema/Codegen audit D10 |
| Match arm guards (BUG-SEMA-12) | ⚠️ `guard: None` hardcoded | [`remaining.md`](remaining.md) §Sema/Codegen audit D6 |
| `stdlib_class.rs` TypeId(0) fallback (BUG-SEMA-21) | ⚠️ residual sentinel survives Phase P invariant | [`remaining.md`](remaining.md) §Sema/Codegen audit item 10 |
| TryCatch unwinding | ⚠️ MVP stub, no catch | [`remaining.md`](remaining.md) Priority 1 |
| LSP | ✅ P0 + P1 + P2 done; salsa (Phase 5) + extension pending | [`lsp-roadmap.md`](lsp-roadmap.md) |
| `Range<T>` | ⚠️ `Unsupported` error since v5 F/B-03 | [`remaining.md`](remaining.md) Priority 3 |
| Async refactor | ⚠️ `Unsupported` errors since v5 F | [`remaining.md`](remaining.md) Priority 4 |

---

## Audits followed

| Audit file | Role |
|---|---|
| `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE.md` | Sema + codegen rearchitecture — **81 % applied** (34 / 42 items closed). Remaining 8+2 items tracked in [`remaining.md`](remaining.md) §Sema/Codegen audit. |
| `.claude/audit/AXLE_ASYNC_AUDIT.md` | Async refactor — blocked on memory HIR migration |

Retired audits (historical, recoverable via git):
- `AXLE_AUDIT_V3_CONSOLIDATED.md` (purged after every phase landed)
- `AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` (purged with codegen bascule)
- `AXLE_STDLIB_REFONTE.md` (purged after stdlib refonte closed)
- `AXLE_AUDIT_REFONTE_v5.md` (purged after all 17 phases landed;
  see commits `f21a670 …  6378f3d`)
- `AXLE_AUDIT_V4.md`, `AXLE_SUIT_AUDIT_REPORT.md`,
  `AXLE_ARCHITECTURE_HIERARCHY.md`, `AXLE_PERF_DEBUG_GUIDE.md`
  (intentionally removed by the maintainer — do not restore).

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

1. `git log --oneline -20` — the latest 42 commits make up the
   sema+codegen rearchitecture work (`80b8420..HEAD`).
2. `cargo test --workspace` — must return all green (59 suites).
3. End-to-end smoke test:
   ```
   cargo run -p axle_cli -- build \
     tests/samples/compile_pass/control_flow/try_catch_basic.axle \
     -o try_catch_basic.exe
   ./try_catch_basic.exe   # prints "in try" then "after", exits 0
   ```
4. Highest-priority next steps (see [`remaining.md`](remaining.md) §Sema/Codegen audit for 1-4):
   - **E1** — `scoped_path` enum variant indices (critical — all
     variants currently lower to `i32 0`).
   - **D10** — retire the 11 `.expect("pre-pass registers …")`
     panics.
   - **E5 / E8 / E9** — LLVM arith widening, `println` variadic,
     cross-compile `TargetSpec` respect.
   - **D7** — User↔User base chain in `is_assignable`.
   - Then: **Real TryCatch** with LLVM landing pads (Priority 1,
     supersedes E6), LSP Phase 5 salsa, `Range<T>`, async refactor
     (blocked on TryCatch).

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
