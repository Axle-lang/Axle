# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file first, then the status file
for the phase you need to continue.

---

## Current state (snapshot: commit `40238dd`)

- **HIR construction in sema** — **DONE** (P.0 through P.12f, 27
  commits, 129 `hir_builder` unit tests, 2 analyzer smoke tests).
  Every `ExpressionKind` and `StatementKind` produces a real HIR
  node; every placeholder `TypeId(0)` / `FunctionId(0)` has been
  replaced with a real lookup through the name tables populated by
  the two-pass `build_hir`. See [`hir-migration.md`](hir-migration.md).

- **Codegen bascule to HIR** — **60% scaffolding** (C.HIR.0 through
  C.HIR.9, 11 commits, 30 `hir_codegen` unit tests, 1 end-to-end
  smoke test). Both expression and statement dispatchers are
  match-exhaustive. `Compiler::compile_hir_to_ir(&TypedProgram)` is
  a public entry point. Runtime-dependent variants (string concat,
  async, exceptions, RTTI, lambda) emit well-formed but
  behaviourally-vapid placeholders. See
  [`codegen-bascule.md`](codegen-bascule.md).

- **Stdlib refonte** — **13 of 13 audit phases wired.** 17
  commits. Every audit §16 phase has a working implementation:
  `axle_stdlib_macros` crate, directory reorg, **79
  `__axle_stdlib_*` FFI symbols** exported in the staticlib
  (prelude + io/net/concurrent class methods via a handle-table
  registry), `build.rs` with enumerate + parse + FFI coherence
  validator, serde `StdlibMetadata` type-contract, `SemaCtx`
  consumes metadata (inline fallback), `Visibility::Private` +
  `__`-prefix + prelude-shadow rules enforced, real FFI
  signatures for the prelude in the legacy codegen, HIR codegen
  emits a real `__string_concat` call, `Compiler::compile_hir_to_bitcode`
  + `link_with_stdlib` for the full bitcode → merged-bitcode
  pipeline, shared FFI mangler in
  `axle_common::abi::stdlib_symbol`. Only **S.14** (deletion of
  the legacy hardcoded catalog) remains — blocked on the
  codegen bascule flipping the HIR path into production
  (C.HIR.12). See [`stdlib-refonte.md`](stdlib-refonte.md).

- **Workspace health**: 51 test suites green, zero regression
  throughout the migration. Legacy AST codegen is untouched and
  remains the production path.

---

## Audits followed

Every phase lands against a concrete audit section. The two
architectural audits drive the work:

| Audit file | Role |
|---|---|
| `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` | §3 HIR design · §5.1 dispatcher tree · §6 invariants (I11 etc.) · §7 migration phases |
| `.claude/audit/AXLE_ARCHITECTURE_HIERARCHY.md` | Layer hierarchy, crate boundaries, side-effect rules |
| `.claude/audit/AXLE_STDLIB_REFONTE.md` | §4 directory layout · §5 build pipeline · §7 FFI mangling · §8 marshalling · §16 13-phase migration plan |

One more audit exists (`AXLE_ASYNC_AUDIT.md`) — drives the async
refactor, blocked on codegen bascule (C.HIR.10+) and stdlib
concurrent module FFI.

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── hir-migration.md        P.0–P.12 — HIR construction in sema
├── codegen-bascule.md      C.HIR.0–C.HIR.9+ — codegen → HIR
├── stdlib-refonte.md       S.1–S.3 done, S.4–S.14 remaining — stdlib precompilation
└── remaining.md            open chapters (runtime linking, AST retirement, async)
```

---

## How to resume

1. `git log --oneline | grep Notion` — all migration commits carry
   the `Notion <phase>` prefix.
2. `cargo test --workspace` — must return 51 green suites before
   starting new work.
3. Open the status file for the next phase you want to continue
   (usually [`codegen-bascule.md`](codegen-bascule.md)'s §
   "What's next").
4. Read the audit section referenced in that phase — the audit is
   the source of truth for every design decision.

---

## Invariants to preserve across sessions

- **Parallel, not replacement.** The HIR sema work and the
  codegen bascule are both additive — the legacy AST passes still
  run under `Analyzer::analyze`, and `Compiler::compile_to_ir`
  still consumes the AST. Every commit keeps the 51-suite workspace
  green.
- **Commit cadence.** One phase = one or two commits. Split when
  the diff feels large; keep each commit testable on its own.
- **HIR builder stays non-blocking.** Any error the builder raises
  gets silently dropped in `analyze()` (look at `analyzer.rs`
  around line 290) because several HIR-only resolvers don't have
  legacy fallbacks yet. That drop goes away once runtime linking
  lands in `hir_codegen` and we start trusting the HIR over the
  legacy maps.
- **Placeholders are `unwrap_or(default)`, never unconditional.**
  `grep TypeId::new\(0\) crates/axle_sema/src/hir_builder/` should
  return only fallback positions, never the happy path.

---

## Test counts per phase (reference for drift detection)

| Crate | Test count after last phase | Commit |
|---|---|---|
| `axle_sema` lib (`hir_builder::`) | 129 | `d3fd214` |
| `axle_sema` lib (analyzer smoke) | 2 | `46c8589` |
| `axle_codegen` lib (`hir_codegen::`) | 30 | `40238dd` |
| `axle_codegen` lib (AST tests) | unchanged from pre-migration | — |
| `axle_stdlib` lib (unit + marshal + system + handles) | 22 | `3eade19` |
| `axle_stdlib_macros` lib (integration) | 2 | `f3fe278` |
| `axle_hir` lib (stdlib_metadata) | +6 over baseline | `462920e` |
| Workspace total | **54 suites** | after S.1 onwards |
