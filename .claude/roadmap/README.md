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
- **AUDIT_AXLE Sprints 1-6 partial** — 18 commits on `dev`
  closing 5 sev-high bugs (BUG-1, 3, 4, 5, 7), 3 dead-code
  removals (DEAD-1, 2, 3), 6 IdTable freeze-first migrations,
  6 duplications (DUP-1..6 + BUG-6), 3 renames (RENAME-2, 5, 7),
  6 misplacement moves (MISP-1..6 → `transforms/` + `analysis/`
  + `ops/`). Residual: SPLIT-1, 2, 3 + DUP-7, DUP-8 + RENAME-1,
  6, 8 — see `remaining.md` for the per-item status.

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

1. **AUDIT_AXLE god-file splits (residual)** —
   `.claude/audit/failures/AUDIT_AXLE.md`. Sprints 1-6 partial
   (18 commits landed); residual is 3 splits at 500-800L each:
   SPLIT-3 `ctx.rs` sema, SPLIT-1 `program_codegen.rs` codegen,
   SPLIT-2 `exceptions.rs` codegen. Each warrants its own PR.
2. **LSP Phase 5 salsa** — Priority 2, 1-2 weeks. Debounced
   full re-analysis is the current fallback.
3. **stdlib `Range<T>`** — Priority 3, blocked on design
   decision (inclusive flag? iterator trait?).
4. **Async refactor** — Priority 4. TryCatch polling unblocks
   panic propagation; remaining spawn / async-block items are
   independent.
5. **Polling follow-ups** — `readonly` attr on
   `axle_has_exception`, per-fn may_throw analysis, spawn-thunk
   coverage.
6. **Real LLVM-EH** — re-open when inkwell exposes MSVC SEH
   funclets.

---

## Audits referenced

| File | Role |
|---|---|
| `.claude/audit/sema_codegen_map.md` | Architecture map for sema + codegen (module tree + invariants) |
| `.claude/audit/refonte/stdlib_redesign.md` | Multi-phase stdlib redesign (Java-style classes, System/Process split) — Phase 1+2 landed |
| `.claude/audit/maintenance/AXLE_PERF_DEBUG_GUIDE.md` | Reference manual: LLVM inspection, performance profiling, debugging |
| `.claude/audit/failures/AUDIT_AXLE.md` | Master cleanup audit (bugs, dups, splits, dead code, target architecture) |
| `.claude/audit/failures/axle_unfinished_audit.md` | Features manquantes + zones grises L01-L17 + concerns techniques résiduels |
| `.claude/audit/failures/axle_simd_spec.md` | Forward-looking SIMD spec (Phase 0/1 done, 2/3/4 à faire) |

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
