# Axle Compiler — Migration Roadmap

Entry point for the AST → HIR → codegen rearchitecture. If you are
resuming after a break, read this file first, then the status file
for the phase you need to continue.

---

## Current state (snapshot: post-commit `dcab07e` — AST codegen retired)

- **HIR construction in sema** — **structurally done; sentinels NOT yet diagnosed**.
  Every `ExpressionKind` and `StatementKind` produces a real HIR node.
  The two-pass `build_hir` populates name tables before lowering bodies.
  Class/method/ctor/dtor/ImplBlock fully lowered. ABI strings centralised.
  **⚠️ D-02 OPEN**: 6+ `unwrap_or(TypeId::new(0))` / `FunctionId::new(0)`
  sites in `hir_builder/expr/` emit no diagnostic on resolution failure.
  See §R-01 in [`remaining.md`](remaining.md).
  **⚠️ HIR errors silently dropped**: `analyzer.rs` calls
  `build_hir(&program).ok()` — if the HIR builder returns `Err`, sema
  produces a `TypedProgram` with `hir: None`, and codegen will fail
  with "TypedProgram without hir". No user-visible error is emitted.

- **Codegen bascule — ✅ COMPLETE (C.HIR.0–C.HIR.13b)**
  `axle_codegen` is now **HIR-only**. `Compiler::compile_to_ir` and
  `compile_to_binary` consume `typed.hir` directly — there is no AST
  fallback. `Codegen<'ctx>`, `emit/`, `scope.rs`, `helpers/`, `types/`,
  `runtime/functions.rs`, `runtime/stdlib_ffi.rs` have been deleted.
  `TypedProgram` carries only `{ program: Program, hir: Option<HirProgram> }`
  (D-04 done: `call_graph`/`field_resolution`/`ownership_map` removed).
  See [`codegen-bascule.md`](codegen-bascule.md).

- **Builtin prelude unified (D-03)** — `axle_hir::builtins::BUILTIN_NAMES`
  is the single source of truth. Sema assigns `BuiltinId`s from it;
  codegen dispatches on names, not indices. One slice to edit per new builtin.

- **Stdlib refonte — ✅ DONE (D-12)**
  `prelude.toml` → `stdlib_meta.bin`; embedded in `axle.exe`.
  `axle_sema::analyze_with_stdlib` is always called.
  `stdlib_metadata()` panics loudly on deserialization failure.
  79 `__axle_stdlib_*` FFI symbols exported.
  See [`stdlib-refonte.md`](stdlib-refonte.md).

- **Workspace health**: **57 test suites green**.

### What is NOT yet full HIR

| Layer | Status |
|---|---|
| `axle_codegen` | ✅ 100% HIR — no AST path exists |
| HIR builder errors | ⚠️ `.ok()` drop in `analyzer.rs` — silent if builder errors |
| `axle_memory` | ⚠️ consumes `typed.program` (AST) — not yet migrated to HIR |
| Sentinel diagnostics | ⚠️ D-02 open — 6 sites fail silently |

---

## Audits followed

| Audit file | Role |
|---|---|
| `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` | §3 HIR design · §5.1 dispatcher tree · §6 invariants · §7 migration phases |
| `.claude/audit/AXLE_ARCHITECTURE_HIERARCHY.md` | Layer hierarchy, crate boundaries, side-effect rules |
| `.claude/audit/AXLE_STDLIB_REFONTE.md` | §4 directory layout · §5 build pipeline · §7 FFI mangling · §8 marshalling · §16 13-phase migration plan |
| `.claude/audit/AXLE_SUIT_AUDIT_REPORT.md` | Cross-audit: 10 red flags R-01–R-10, priority order |

One more audit exists (`AXLE_ASYNC_AUDIT.md`) — drives the async
refactor, blocked on HIR builder error propagation landing first.

---

## File layout

```
.claude/roadmap/
├── README.md               this file (overview + navigation)
├── hir-migration.md        P.0–P.12 — HIR construction in sema
├── codegen-bascule.md      C.HIR.0–C.HIR.13b all done
├── stdlib-refonte.md       S.1–S.14 + S.RE.1–11 all done
├── remaining.md            open work: D-02, HIR error propagation,
│                           memory migration, async, SUIT flags R-03–R-10
└── lsp-roadmap.md          L.PRE.1–3 + L.0–L.4 — axle_lsp chapter
```

---

## How to resume

1. `git log --oneline | grep "Notion"` — all migration commits carry
   the `Notion <phase>` prefix.
2. `cargo test --workspace` — must return 57 green suites.
3. Highest-priority next steps (in order):
   - **Lift the `.ok()` drop** in `analyzer.rs` — bubble HIR builder
     errors through `analyze()` to the user. Unblocks reliable HIR path.
     **Also required before any LSP work can start (L.PRE.1).**
   - **D-02** — emit `SemanticError` at every `unwrap_or(TypeId::new(0))`
     site. Unblocks correct error messages when code doesn't compile.
   - **L.PRE.2 + L.PRE.3** — `span_to_lsp_range` helper + `SpanIndex`
     builder. Both are small, self-contained additions.
   - **`axle_lsp` scaffold (L.0)** — `tower-lsp` crate, `initialize`,
     empty diagnostics. See [`lsp-roadmap.md`](lsp-roadmap.md).
   - **Memory pass migration** — port `axle_memory` from AST to HIR.

---

## Invariants to preserve across sessions

- **HIR is the only codegen path.** `compile_to_ir` and `compile_to_binary`
  panic with a clear message if `typed.hir` is `None`. There is no silent
  AST fallback. Do not re-add one.
- **Commit cadence.** One phase = one commit. Keep each testable on its own.
- **Sentinels (D-02 — OPEN).** Multiple `TypeId::new(0)` / `FunctionId::new(0)`
  sites in `hir_builder/expr/` still silently fall back with no diagnostic.
  See `remaining.md` §R-01. Do not assume absence of sentinels.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics on bad
  deserialization (D-12). The `prelude.toml` → `stdlib_meta.bin` path
  is authoritative for `analyze_with_stdlib`.
- **Builtin registry is centralised (D-03).** `axle_hir::builtins` owns
  `BUILTIN_NAMES`. `classify()` in `hir_codegen/builtins.rs` matches on
  names (`fn_name::PRINT` etc.), not raw indices.

---

## Test counts per phase (reference for drift detection)

| Crate | Suite count |
|---|---|
| axle_common | 2 |
| axle_ast | integration + comprehensive |
| axle_parser | integration + unit |
| axle_sema (`hir_builder::` + `analyzer::`) | ~130+ |
| axle_memory | unit + cfg |
| axle_codegen (HIR-only, `hir_codegen::` 30+) | ~50+ |
| axle_stdlib (unit/marshal/system/handles + ffi_symbols + codegen_probe) | 22+3+1 |
| axle_stdlib_macros | 2 |
| axle_hir | 6 |
| axle_cli (integration) | 5+ |
| **Workspace total** | **57 suites** |
