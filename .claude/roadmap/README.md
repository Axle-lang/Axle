# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file first, then the status file
for the phase you need to continue.

---

## Current state (snapshot: commit `a01953a`)

- **HIR construction in sema** — **complete**. `hir_builder` owns
  every diagnostic that used to live in pass2_typecheck /
  pass2_resolution / pass3_typeinfer / synthesize_class_members /
  iter_element (all retired in `875792a`, −3180 lines).
- **HIR builder errors fully propagate** — no `.ok()` drop. Legacy
  filter in `analyzer.rs` gone (F.1 / G.6.6 in `eefd6f1`).
- **Sentinel fallbacks** — D-02 partially closed; remaining sites
  listed in [`remaining.md`](remaining.md) §Priority 3.
- **Codegen bascule — ✅ COMPLETE (C.HIR.0–C.HIR.13b).** `axle_codegen`
  is HIR-only. See [`codegen-bascule.md`](codegen-bascule.md).
- **TryCatch — MVP shape.** The try body compiles and runs; catch
  clauses are sema-checked but not wired for unwinding. Real
  `invoke`/`landingpad` work is [`remaining.md`](remaining.md)
  §Priority 1.
- **Stdlib refonte — ✅ DONE.** See [`stdlib-refonte.md`](stdlib-refonte.md).
- **Builtin prelude unified (D-03)** — `axle_hir::builtins::BUILTIN_NAMES`
  is the single source of truth.
- **LSP foundations — ✅ DONE.** L.PRE.1 (HIR error propagation, in
  G.6.6), L.PRE.2 (`span_to_lsp_range` in `bc7e79a`), L.PRE.3
  (`SpanIndex` in `a01953a`). Scaffold (L.0) is the next step.
- **Workspace health**: **1005 tests passed / 0 failed / 6 pre-existing
  ignored**, 58 test suites green.

### What is NOT yet done

| Layer | Status | Pointer |
|---|---|---|
| `axle_codegen` | ✅ 100% HIR | — |
| HIR builder error propagation | ✅ full propagation | `eefd6f1` |
| Legacy sema passes (pass2/3/4/5) | ✅ retired | `875792a` |
| `axle_memory` | ⚠️ still walks `typed.program` AST | [`remaining.md`](remaining.md) §Priority 2 |
| TryCatch unwinding | ⚠️ MVP stub, no catch | [`remaining.md`](remaining.md) §Priority 1 |
| Sentinel diagnostics | ⚠️ ~7 sites still silent | [`remaining.md`](remaining.md) §Priority 3 |
| LSP | ⚠️ foundations ready, no scaffold | [`lsp-roadmap.md`](lsp-roadmap.md) L.0+ |
| Async refactor | ⚠️ null/zero placeholders | [`remaining.md`](remaining.md) §Priority 6 |
| `Range<T>` | ⚠️ i8-zero placeholder | [`remaining.md`](remaining.md) §Priority 5 |

---

## Audits followed

| Audit file | Role |
|---|---|
| `.claude/audit/AXLE_AUDIT_V4.md` | **Vivant** — phase ledger (A/B/C/D/E/F/G/H/I/R-NN) avec cartouche de statut à jour |
| `.claude/audit/AXLE_SUIT_AUDIT_REPORT.md` | **Vivant, annoté** — 10 red flags R-01–R-10 avec leur statut actuel en tête |
| `.claude/audit/AXLE_ARCHITECTURE_HIERARCHY.md` | Layer hierarchy, crate boundaries, side-effect rules — reference d'hygiène |
| `.claude/audit/AXLE_ASYNC_AUDIT.md` | Async refactor — bloqué sur memory pass migration (G.6.7) |
| `.claude/audit/AXLE_STDLIB_REFONTE.md` | **Stub historique** — refonte stdlib close ; détails dans git history |

`AXLE_AUDIT_V3_CONSOLIDATED.md` et `AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md`
ont été retirés en avril 2026 après que toutes leurs phases soient landed
(commit de purge identifiable par `git log --diff-filter=D
.claude/audit/`).

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── hir-migration.md        P.0–P.12 — HIR construction in sema (historical)
├── codegen-bascule.md      C.HIR.0–C.HIR.13b all done (historical)
├── stdlib-refonte.md       S.1–S.14 + S.RE.1–11 all done (historical)
├── remaining.md            open work — Priority 1-6 ledger
└── lsp-roadmap.md          L.PRE.1–3 done, L.0–L.4 remaining
```

The auto-memory file [`memory/audit_v4_progress.md`] has the full DONE
ledger with per-phase commit hashes.

---

## How to resume

1. `git log --oneline -15` — latest should be `a01953a` or later.
2. `cargo test --workspace` — must return 1005 passed, 0 failed, 6
   ignored, 58 suites green.
3. End-to-end smoke test:
   ```
   cargo run -p axle_cli -- build \
     tests/samples/compile_pass/control_flow/try_catch_basic.axle \
     -o try_catch_basic.exe
   ./try_catch_basic.exe   # prints "in try" then "after", exits 0
   ```
4. Highest-priority next steps (see [`remaining.md`](remaining.md) for
   details):
   - **Priority 1** — H.6 real TryCatch with LLVM `invoke`/`landingpad`
   - **Priority 2** — `axle_memory` HIR migration + G.6.7 TypedProgram
     simplification
   - **Priority 3** — R-01 / D-02 sentinel diagnostics at ~7 remaining
     sites in `hir_builder/expr/`
   - **Priority 4** — LSP: L.0 `axle_lsp` crate scaffold
   - **Priority 5** — stdlib `Range<T>` + H.3 range_binary lowering
   - **Priority 6** — Async refactor (blocked on Priority 2)

---

## Invariants to preserve across sessions

- **HIR is the only codegen path.** `compile_to_ir` and `compile_to_binary`
  panic with a clear message if `typed.hir` is `None`. There is no silent
  AST fallback. Do not re-add one.
- **Commit cadence.** One phase = one commit. Keep each testable on its own.
- **No `#[ignore = "G.6.5 TODO"]`.** Every test the bulk-delete marked
  ignored has been ported or retired. Don't re-introduce that category.
- **`try_catch_basic.axle` compiles + runs end-to-end.** Any rewrite of
  H.6 must preserve at least the happy-path sample.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics on bad
  deserialization. The `prelude.toml` → `stdlib_meta.bin` path is
  authoritative for `analyze_with_stdlib`.
- **Builtin registry is centralised (D-03).** `axle_hir::builtins` owns
  `BUILTIN_NAMES`. `classify()` in `hir_codegen/builtins.rs` matches on
  names, not raw indices.

---

## Test counts per phase (reference for drift detection)

| Crate | Suite count |
|---|---|
| axle_common | 2 (including LSP helper tests) |
| axle_ast | integration + comprehensive |
| axle_parser | integration + unit |
| axle_sema (`hir_builder::` + `analyzer::` + `span_index::`) | ~330+ |
| axle_memory | unit + cfg |
| axle_codegen (HIR-only, `hir_codegen::` 30+) | ~50+ |
| axle_stdlib (unit/marshal/system/handles + ffi_symbols + codegen_probe) | 22+3+1 |
| axle_stdlib_macros | 2 |
| axle_hir | 6 |
| axle_runtime (including exception + mutex) | 16 |
| axle_cli (integration + hir_ab) | 8+ |
| **Workspace total** | **58 suites** (1005 passed / 6 ignored) |
