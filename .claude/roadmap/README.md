# Axle Compiler — Open Roadmap

Entry point for what's left to ship. If you are resuming after a
break, read this file, then [`remaining.md`](remaining.md) for the
open-work ledger and [`lsp-roadmap.md`](lsp-roadmap.md) for
LSP-specific scope.

History (what got built, why, in which commit) lives in
`git log` and `.claude/audit/` snapshots. Don't duplicate it
here — keep this file forward-looking.

---

## Current state

- **Sema + codegen rearchitecture** — DONE.
- **LSP** — L.0-L.4 shipped. Phase 5 (salsa incremental) is the
  only LSP scope left.
- **Import migration** — `use path::X;` is the only supported
  module-import shape.
- **Multi-wave audit work** — every wave-style audit landed
  before this revision is closed; per-audit follow-through
  ledgers were retired once their checklists hit 100%.
- **Audit maintenance (2026-05-04)** — Priorities A1, A2, and
  A3 quick-wins shipped in 41+ commits. Remaining items are
  multi-day refactors, deferred-with-rationale, or design
  decisions; see [`remaining.md`](remaining.md) §"Audit
  maintenance — open items".
- **Cross-pass invariants** — 9 starter tests in
  `crates/axle_sema/tests/invariants.rs` lock the pass-ordering
  contract.

---

## Top open items

1. **LSP Phase 5 salsa** — 1-2 weeks. Debounced full re-analysis
   is the current fallback.
2. **stdlib `Range<T>`** — blocked on design (inclusive flag?
   iterator trait?).
3. **Async refactor** — TryCatch polling unblocks panic
   propagation; remaining spawn / async-block items are
   independent.
4. **Real LLVM-EH** — re-open when inkwell exposes MSVC SEH
   funclets.
5. **Audit-maintenance multi-day items** — B-CG-02/03 cleanup
   canonicalisation, B-SEMA-02/06 ownership refinements,
   T-01/T-04 sema features, S-01..08 architectural rewrites.
6. **Stdlib redesign** — Phases 3-9 (strings, IO, collections,
   concurrent, math, optional/result, docs).

See [`remaining.md`](remaining.md) for the full breakdown.

---

## Audit references

| File | Role |
|---|---|
| `.claude/audit/sema_codegen_map.md` | Architecture map for sema + codegen |
| `.claude/audit/refonte/stdlib_redesign.md` | Multi-phase stdlib redesign — Phases 1-2 landed |
| `.claude/audit/maintenance/AXLE_PERF_DEBUG_GUIDE.md` | Reference manual: LLVM inspection, profiling, debugging |
| `.claude/audit/failures/axle_unfinished_audit.md` | Features manquantes + zones grises (open items only) |
| `.claude/audit/failures/axle_simd_spec.md` | SIMD spec (Phase 0/1/2/4 done; Phase 3 open) |
| `.claude/audit/failures/rapport-audit-axle-sema-codegen.md` | Audit #1 snapshot (2026-05-04) |
| `.claude/audit/failures/rapport-audit-axle-sema-codegen-2.md` | Audit #2 snapshot (2026-05-04) |
| `.claude/audit/failures/notation-audit-axle.md` | Synthèse chiffrée (2026-05-04, 70/100) |

The two `rapport-*` snapshots reflect their state at audit time;
current shipped/open status is tracked in `remaining.md` and
`git log`.

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── remaining.md            open-work ledger
└── lsp-roadmap.md          Phase 5 salsa scope
```

---

## How to resume

1. `git log --oneline -40` — recent commits.
2. `cargo test --workspace` — must return green. Baseline:
   ≈1174 tests across 64 suites including 9 cross-pass
   invariants (`crates/axle_sema/tests/invariants.rs`) and 1
   visitor regression (`HirVisit::visit_expr_post`).
3. `cargo build --workspace` — zero warnings.
4. `cargo clippy --workspace -- -D warnings` — clean.
5. End-to-end smoke test:
   ```
   cargo run -p axle_cli -- build \
     tests/samples/compile_pass/control_flow/try_catch_basic.axle \
     -o try_catch_basic.exe
   ./try_catch_basic.exe   # prints "in try" then "after", exits 0
   ```
6. Pick from [`remaining.md`](remaining.md) — Top open items
   above lists the priority order.

---

## Invariants to preserve across sessions

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly.
- **Commit cadence.** One logical phase = one commit.
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle`** must keep compiling +
  running end-to-end.
- **Stdlib metadata is load-bearing.** `prelude.toml` →
  `stdlib_meta.bin` is authoritative.
- **Builtin registry is centralised.** `axle_hir::builtins::BUILTIN_NAMES`.
- **All HIR walkers ride `HirVisit`.** New variants must fail to
  compile until consumers update.
- **No production-code `TypeId::new(0)` sentinels.**
- **`use path::X;` is the only module-import shape.**
- **Errors sorted deterministically** by `(span.start, code)`.
- **6 cross-pass invariants pass** —
  `crates/axle_sema/tests/invariants.rs`.
