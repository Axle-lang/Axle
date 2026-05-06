# Axle Compiler — Open Roadmap

Entry point for what's left to ship. If you are resuming after a
break, read this file, then [`remaining.md`](remaining.md) for the
Priority 1-5 ledger and [`lsp-roadmap.md`](lsp-roadmap.md) for
LSP-specific open work.

History (what got built, why, and in which commit range) lives in
`.claude/audit/` for the closed audits and in `git log` for the
rest. Don't duplicate it here — keep this file a forward-looking
ledger.

---

## Current state

- **Sema + codegen rearchitecture** — DONE. HIR is the only
  codegen path; `axle_sema::analyze*` returns `HirProgram`
  directly; all four HIR walkers ride `HirVisit`; every
  diagnostic string lives in a named `SemanticError::*` factory
  or `crate::error::msg::*`; labels / ABI symbols / naming
  centralised.
- **LSP** — L.0-L.4 shipped. `crates/axle_lsp` covers every
  handler from Phases 1-4 of the spec. Phase 5 (salsa
  incremental) is the only remaining LSP scope.
- **Import migration** — `use path::X;` is the only supported
  module-import shape. The legacy `import { X } from "path";`
  syntax has been fully removed (token, AST, parser, sema, tests).
- **Multi-wave audit work** — every wave-style audit landed
  before this revision (28-item post-v5, audit P5 A-K, refonte
  optim B-F, maintenance ultime A-E, BUG-CG-29 fix) is fully
  closed. Source of truth = git history; the per-audit
  follow-through ledgers were retired once their checklists hit
  100%.
- **User-discovered critical bugs** — BUG-SEMA-24 /
  BUG-CG-24/25/26/27/28 / cross-lib-suffix all closed with
  `EXPECTED_EXIT` regression samples under
  `tests/samples/compile_pass/`.
- **AUDIT_AXLE cleanup sweep** — 25 commits on `dev` closing 5
  sev-high bugs (BUG-1, 3, 4, 5, 7), 3 dead-code removals
  (DEAD-1, 2, 3), 6 IdTable freeze-first migrations, 8
  duplications (DUP-1..8 + BUG-6), 5 renames (RENAME-1, 2, 5, 6,
  7), 7 misplacement moves (MISP-1..7 → `transforms/` +
  `analysis/` + `ops/` + `runtime_attrs.rs`), 4 splits god-files
  (SPLIT-1 `program_codegen` 824L, SPLIT-2 `exceptions` 567L,
  SPLIT-3 `ctx` 551L, function/), and `hir_builder/checks/`
  regroupement. Residual: RENAME-8 + SPLIT-4, both cosmetic.

### What is NOT yet done

See [`remaining.md`](remaining.md) for the full breakdown.

**Recently shipped (Priority 1 polling MVP)**: function-call
throws inside `try { … }` are now caught via post-call
`axle_has_exception` polling (commits `ebe662e` + `2305c8b`).
Verified end-to-end on Windows MSVC. LLVM-EH stricte (invoke /
landingpad / resume + MSVC SEH funclets) remains a follow-up
blocked on inkwell exposing the funclet primitives — see
`remaining.md` "Priority 1".

Top open items in priority order:

1. **Audit maintenance Priority A1 + A2** (2026-05-04) — ✅ ALL
   SHIPPED (2026-05-05). 9 bugs landed in 11 commits :
   B-CG-12/13/01/04/08/11/14/05/22 + T-02 + B-SEMA-10. Plus
   3 already-fixed audit items confirmed (B-SEMA-01/07/08/09)
   and 2 skipped with rationale (B-SEMA-03 design / B-SEMA-11
   would-cause-false-positive).
2. **Audit maintenance Priority A3 quick-wins** — ✅ shipped :
   B-CG-06/17/18/21, T-03, N-01/02/03, W-03, Doc-01/02/04/05/06,
   Perf-02, H-03, Doc-04, I-01/P-01 hint, Import sentinel doc.
3. **Audit maintenance Priority A3 deferred / multi-jour** :
   - **B-CG-02/03** — cleanup ordering canonicalisation (large)
   - **B-CG-19** — linker timeout (deps decision)
   - **B-CG-20** — opt_level threading (entry-point churn)
   - **T-01** — spawn-borrow capture sema diagnostic (multi-day)
   - **T-04** — double-await linear analysis (multi-day)
   - **S-01..08** — architectural rewrites (LowerCtx split,
     program_codegen split, EmitState split, exceptions split,
     expr/ hierarchy)
   - **W-02** — cross-pass invariants test suite
   - **N-04/05, B-CG-15/16** — language-spec decisions on
     overflow / fdiv / negative count semantics
4. **LSP Phase 5 salsa** — 1-2 weeks. Debounced full re-analysis
   is the current fallback.
5. **stdlib `Range<T>`** — blocked on design (inclusive flag?
   iterator trait?).
6. **Async refactor** — TryCatch polling unblocks panic
   propagation; remaining spawn / async-block items are
   independent.
7. **Polling follow-ups** — `readonly` attr on
   `axle_has_exception` (blocked by inkwell exposing the typed
   `memory(read)` builder) + spawn-thunk coverage. Per-fn
   `may_throw` analysis already shipped (Opt H).
8. **Real LLVM-EH** — re-open when inkwell exposes MSVC SEH
   funclets.

---

## Audits referenced

| File | Role |
|---|---|
| `.claude/audit/sema_codegen_map.md` | Architecture map for sema + codegen (module tree + invariants) |
| `.claude/audit/refonte/stdlib_redesign.md` | Multi-phase stdlib redesign (Java-style classes, System/Process split) — Phase 1+2 landed |
| `.claude/audit/maintenance/AXLE_PERF_DEBUG_GUIDE.md` | Reference manual: LLVM inspection, performance profiling, debugging |
| `.claude/audit/failures/axle_unfinished_audit.md` | Features manquantes + zones grises L01-L17 + concerns techniques + résiduel cosmétique AUDIT_AXLE (RENAME-8, SPLIT-4, BUG-8/9/10) |
| `.claude/audit/failures/axle_simd_spec.md` | Forward-looking SIMD spec (Phase 0/1 done, 2/3/4 à faire) |
| `.claude/audit/failures/rapport-audit-axle-sema-codegen.md` | **Audit maintenance #1 (2026-05-04)** — sema/hir/codegen exhaustif : B-CG-01..09, B-SEMA-01..08, S-01..08, W-01..04, D-01..06, T-01..03, plan refacto 8 étapes |
| `.claude/audit/failures/rapport-audit-axle-sema-codegen-2.md` | **Audit maintenance #2 (2026-05-04)** — complément : B-CG-10..22, B-SEMA-09..11, N-01..05 (UB num), T-01..04 (thread-safety), P-01..05 (portabilité), Doc-01..08, Perf-01..05, V-01..05, I-01..05, H-01..05, plan tests stress |
| `.claude/audit/failures/notation-audit-axle.md` | **Synthèse chiffrée (2026-05-04)** — note globale 70/100, par crate (hir 85, sema 70, codegen 65), par thème (concurrency 45, num safety 45, tests E2E 35, invariants 20). Priorités 1-4 explicites |

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── remaining.md            open work — Priority 1-5 ledger
└── lsp-roadmap.md          Phase 5 salsa + spec doc corrections
```

---

## How to resume

1. `git log --oneline -40` — the last ~40 commits on `dev` carry
   the post-v5 polish sweep, the import → use migration, the
   audit P5 / maintenance ultime work, and residual fixes
   (SafeField lowering, range rejection, ScopeEnv rev-indices,
   BUG-CG-29 stack alloca, …).
2. `cargo test --workspace` — must return green. Baseline:
   sema 388, codegen 66, hir 45, common 27, parser 73+, lexer 14,
   LSP 7+, CLI integration 6/6.
3. `cargo build --workspace` — zero warnings.
4. End-to-end smoke test:
   ```
   cargo run -p axle_cli -- build \
     tests/samples/compile_pass/control_flow/try_catch_basic.axle \
     -o try_catch_basic.exe
   ./try_catch_basic.exe   # prints "in try" then "after", exits 0
   ```
5. Next steps in [`remaining.md`](remaining.md) §"Resumption checklist".

---

## Invariants to preserve across sessions

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add an AST fallback or a
  TypedProgram-style wrapper.
- **Commit cadence.** One logical phase = one commit. Keep each
  testable on its own.
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
  Any rewrite of the exception lowering must preserve all three:
  no-throw, direct in-scope throw, and cross-call throw via
  polling.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation. The `prelude.toml` → `stdlib_meta.bin`
  path is authoritative for `analyze_with_stdlib`.
- **Builtin registry is centralised.** `axle_hir::builtins`
  owns `BUILTIN_NAMES`. `classify()` in
  `hir_codegen/builtins.rs` matches on names, not raw indices.
- **All HIR walkers ride `HirVisit`.** Adding a new variant to
  `HirExprKind` / `HirStmtKind` / `DeclarationKind` triggers a
  compile error in every consumer until all walkers /
  dispatchers update. Do not re-introduce hand-rolled match
  cascades.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant is that the only matches in
  `crates/axle_sema/src/hir_builder/` are inside `#[cfg(test)]`
  blocks.
- **`use path::X;` is the only module-import shape.** The legacy
  `import { X } from "path";` token + AST + parser + sema arm have
  been removed; `import` / `export` / `from` are no longer
  reserved keywords.
