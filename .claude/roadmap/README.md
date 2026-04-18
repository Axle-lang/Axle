# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file first, then the status file
for the phase you need to continue.

---

## Current state (snapshot: commit `a57605e`)

- **HIR construction in sema** — **DONE** (P.0 through P.12f).
  Every `ExpressionKind` and `StatementKind` produces a real HIR
  node; every placeholder `TypeId(0)` / `FunctionId(0)` has been
  replaced with a real lookup through the name tables populated by
  the two-pass `build_hir`. Class methods lower via
  `function::convert_method` with qualified `ClassName.methodName`
  names + implicit `self : HeapOwned<T>` as `Param(0)`. See
  [`hir-migration.md`](hir-migration.md).

- **Codegen bascule to HIR** — **60% scaffolding + field lvalue +
  native-skip**. All dispatchers are match-exhaustive.
  `Compiler::compile_hir_to_ir(&TypedProgram)` is a public entry
  point. `LValue::Field` / `LValue::Index` assignments work.
  `is_native` functions emit as extern declarations only. Runtime-
  dependent variants (Builtin dispatch, Spawn, HeapAlloc ctor call,
  Free, Match, Lambda) still emit behaviourally-vapid
  placeholders — that's the C.HIR.10 chantier. See
  [`codegen-bascule.md`](codegen-bascule.md).

- **Stdlib refonte** — **DONE end-to-end** (S.1 through S.14 +
  S.RE.1–11). `prelude.toml` is the single source of truth; all
  hardcoded catalogs deleted; `axle_stdlib/build.rs` emits
  `stdlib.bc` (merged LLVM bitcode, 5/5 modules) + `stdlib_meta.bin`
  (bincode-serialized `StdlibMetadata` with real param/return
  signatures + prelude + internal roles); `axle_cli` embeds both
  via `include_bytes!` and calls `axle_sema::analyze_with_stdlib`.
  79 `__axle_stdlib_*` FFI symbols exported. `stdlib_loader.rs` +
  `axle_common::stdlib` deleted. See [`stdlib-refonte.md`](stdlib-refonte.md).

- **Workspace health**: **57 test suites green**. Legacy AST codegen
  still consumes the AST as the production path; the HIR codegen
  runs in parallel behind `Compiler::compile_hir_to_ir`.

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
- **Placeholders are `unwrap_or(default)`, never unconditional.**
  `grep 'TypeId::new(0)' crates/axle_sema/src/hir_builder/` should
  return only fallback positions, never the happy path.
- **Stdlib artefacts are authoritative.** `axle/prelude.toml` is
  the single source of truth for prelude names + internal roles;
  `stdlib_meta.bin` is serialized from it at build time; sema
  consumes the embedded blob. No hardcoded duplicate in
  `axle_common` / `axle_sema` / `axle_codegen` sources.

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
