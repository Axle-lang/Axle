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

### What is NOT yet done

See [`remaining.md`](remaining.md) for the full breakdown. Top
open items in priority order:

1. **Real TryCatch** with LLVM landing pads — Priority 1, 1-2
   weeks. `try_catch_basic.axle` compiles but `catch` clauses
   are dropped at codegen time.
2. **LSP Phase 5 salsa** — Priority 2, 1-2 weeks. Debounced
   full re-analysis is the current fallback.
3. **stdlib `Range<T>`** — Priority 3, blocked on design
   decision (inclusive flag? iterator trait?).
4. **Async refactor** — Priority 4, blocked on TryCatch.

---

## Audits referenced

| File | Role |
|---|---|
| `.claude/audit/sema_codegen_map.md` | Architecture map for sema + codegen (post-refactor — module tree + invariants) |
| `.claude/audit/stdlib_redesign.md` | Multi-phase stdlib redesign (Java-style classes, System/Process split) — Phase 1+2 landed |
| `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` | Reference manual: LLVM inspection, performance profiling, debugging |

Historical audits (`AXLE_AUDIT_REPORT.md`, `axle_audit (1).md`,
`axle_audit_optim.md`, plus all earlier per-topic ledgers
folded into them) have been retired now that every item they
catalogued is closed. Their content is recoverable via
`git log --oneline` on the dev branch — each audit item maps to
an atomic commit there.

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
- **`try_catch_basic.axle` compiles + runs end-to-end.** Any
  rewrite of Priority 1 must preserve at least the happy-path
  sample.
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
