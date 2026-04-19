# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file first, then the status file
for the phase you need to continue.

---

## Current state (snapshot: post-audit D-01/D-02/D-03/D-05/D-06/D-07/D-08/D-12)

- **HIR construction in sema** — **DONE structurally; all sentinels carry diagnostics**.
  Every `ExpressionKind` and `StatementKind` produces a real HIR
  node. The two-pass `build_hir` populates name tables before
  lowering bodies. Class methods lower via `function::convert_method`
  with qualified names + implicit `self`. **Impl-block fix**: `ImplBlock`
  methods also use `convert_method` when the target class is known
  (sets `ctx.current_class` so `this.field` resolves correctly).
  **Sentinel fix (D-02)**: all `unwrap_or(TypeId::new(0))` / `FunctionId::new(0)`
  fallbacks in `expr/` and `type_def.rs` now emit a `SemanticError` first
  (or use `.expect()` when the pre-pass guarantees presence); the HIR
  builder only returns `Ok` when `ctx.errors` is empty.
  See [`hir-migration.md`](hir-migration.md).

- **Codegen bascule to HIR** — **COMPLETE through C.HIR.12**.
  `Compiler::compile_to_ir` and `compile_to_binary` both route through
  the HIR codegen when `typed.hir.is_some()` (D-08 / C.HIR.12).
  C.HIR.10a–e delivered all runtime FFI calls (builtins, ctor dispatch,
  string concat, free, match). C.HIR.11 A/B comparison confirmed every
  compile-pass sample produces valid IR via both paths. Remaining:
  C.HIR.13 (AST codegen retirement, ~8 500 lines) and D-04
  (`program.clone()` removal, blocked on C.HIR.13).
  See [`codegen-bascule.md`](codegen-bascule.md).

- **Builtin prelude unified (D-03)** — `axle_hir::builtins` is now the
  single source of truth for `BUILTIN_NAMES`. Both `axle_sema`
  (which assigns `BuiltinId`s) and `axle_codegen` (which dispatches on
  them via name-based matching in `classify()`) delegate to it. Adding a
  new builtin requires editing one slice in one crate.

- **Stdlib refonte** — **DONE structurally; metadata failure now fatal (D-12)**.
  `prelude.toml` drives `stdlib_meta.bin`; `axle_cli` embeds both.
  `axle_sema::analyze_with_stdlib` is always called (no silent fallback
  to `analyze()` if metadata fails — the binary panics loudly instead).
  79 `__axle_stdlib_*` FFI symbols exported. See [`stdlib-refonte.md`](stdlib-refonte.md).

- **Workspace health**: **57 test suites green**. HIR codegen is the
  production path for both `compile_to_ir` and `compile_to_binary` when
  `typed.hir` is present (which is every successful `analyze` call).

---

## Audits followed

Every phase lands against a concrete audit section. The three
architectural audits drive the work:

| Audit file | Role |
|---|---|
| `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` | §3 HIR design · §5.1 dispatcher tree · §6 invariants · §7 migration phases |
| `.claude/audit/AXLE_ARCHITECTURE_HIERARCHY.md` | Layer hierarchy, crate boundaries, side-effect rules |
| `.claude/audit/AXLE_STDLIB_REFONTE.md` | §4 directory layout · §5 build pipeline · §7 FFI mangling · §8 marshalling · §16 13-phase migration plan |

One more audit exists (`AXLE_ASYNC_AUDIT.md`) — drives the async
refactor, blocked on codegen bascule (C.HIR.10+) completing
non-async runtime linking first.

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── hir-migration.md        P.0–P.12 — HIR construction in sema
├── codegen-bascule.md      C.HIR.0–C.HIR.9 done, C.HIR.10+ pending
├── stdlib-refonte.md       S.1–S.14 + S.RE.1–11 all done
└── remaining.md            open chapters (runtime linking, AST retirement, async)
```

---

## How to resume

1. `git log --oneline | grep "Notion"` — all migration commits carry
   the `Notion <phase>` prefix.
2. `cargo test --workspace` — must return 57 green suites before
   starting new work.
3. Open the status file for the next phase you want to continue
   (usually [`codegen-bascule.md`](codegen-bascule.md)'s §
   "What's next" — C.HIR.10a first).
4. Read the audit section referenced in that phase — the audit is
   the source of truth for every design decision.

---

## Invariants to preserve across sessions

- **Parallel, not replacement.** The HIR sema work and the
  codegen bascule are both additive — the legacy AST passes still
  run under `Analyzer::analyze`, and `Compiler::compile_to_ir`
  still consumes the AST. Every commit keeps the 57-suite workspace
  green.
- **Commit cadence.** One phase = one or two commits. Split when
  the diff feels large; keep each commit testable on its own.
- **HIR builder stays non-blocking.** Any error the builder raises
  gets silently dropped in `analyze()` (look at `analyzer.rs`
  around line 290) because a few HIR-only resolvers don't have
  legacy fallbacks yet. That drop goes away once runtime linking
  lands in `hir_codegen` and we start trusting the HIR over the
  legacy maps (C.HIR.12).
- **Sentinels carry diagnostics (D-02).** Every `TypeId::new(0)` /
  `FunctionId::new(0)` remaining in the HIR builder is accompanied by
  a `ctx.err(...)` call. `grep 'TypeId::new(0)' crates/axle_sema/src/hir_builder/`
  must only appear alongside an immediately preceding `ctx.err`.
  Pre-pass–guaranteed lookups (class method/ctor/dtor FunctionIds in
  `type_def.rs`) use `.expect()` instead.
- **Stdlib metadata is load-bearing.** `stdlib_meta.bin` deserialization
  failure panics the binary (D-12). The `prelude.toml` → `stdlib_meta.bin`
  path is authoritative for what `analyze_with_stdlib` sees.
- **Builtin registry is centralised (D-03).** `axle_hir::builtins`
  owns `BUILTIN_NAMES`; sema and codegen delegate to it. `classify()` in
  `hir_codegen/builtins.rs` matches on names, not raw indices.

---

## Test counts per phase (reference for drift detection)

| Crate | Suite count |
|---|---|
| axle_common | 2 |
| axle_ast | (split across integration + comprehensive) |
| axle_parser | 2 integration + unit |
| axle_sema lib (`hir_builder::` + `analyzer::`) | ~130+ |
| axle_memory (ex-safety) | unit + cfg |
| axle_codegen lib (`hir_codegen::` 30+ + AST) | 100+ |
| axle_stdlib lib + tests (unit/marshal/system/handles + ffi_symbols + codegen_probe) | 22+3+1 |
| axle_stdlib_macros | 2 |
| axle_hir (stdlib_metadata) | 6 |
| axle_cli (integration) | 5+ |
| **Workspace total** | **57 suites** |
