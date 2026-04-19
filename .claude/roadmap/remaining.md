# Remaining Work

What's left across the whole rearchitecture effort, grouped by the
audit chapter that owns the work.

**Snapshot**: commit `ea16b49`. 57 test suites green. The stdlib
refonte is fully closed (see [`stdlib-refonte.md`](stdlib-refonte.md));
what remains below sits on the final codegen retirement plus a
handful of deferred cleanups.

---

## Codegen bascule — C.HIR.13 (only remaining)

Source of truth: [`codegen-bascule.md`](codegen-bascule.md).

C.HIR.10a–e, C.HIR.11, and C.HIR.12 are **DONE**:
- All runtime FFI calls are wired (builtins, ctor dispatch, string concat, free/throw, match).
- A/B comparison (`hir_ab` test suite) passes every compile-pass sample via both paths.
- `Compiler::compile_to_ir` and `compile_to_binary` both route through HIR when
  `typed.hir.is_some()` (every successful `analyze` call).

Remaining:

- **C.HIR.13** ✋: delete the AST codegen (~8 500 lines across
  `codegen.rs` + `emit/`). Drop the three aux maps from
  `TypedProgram`. Remove `load_typed_program` and the legacy
  `compile_ast_to_binary` entry point. **Blocked only by willingness
  to do a large deletion commit.**

---

## HIR-construction deferrals (not blocking codegen)

From [`hir-migration.md`](hir-migration.md) § "What this phase
does NOT handle":

1. **Nested Declaration inside function bodies** — `fn f() { fn
   g() {} }` / class-in-fn. Would need a `NestedItemRef` lowerer
   in the stmt dispatcher that pushes the nested item onto
   `HirProgram.types` or `.functions` and emits
   `HirStmtKind::NestedItem(ref)`. Low priority — rare pattern.

2. **Builder error propagation to `analyze()`.** Today
   `crates/axle_sema/src/analyzer.rs` ~295 does
   `crate::hir_builder::build_hir(&program).ok()` — drops every
   builder diagnostic. Lift once every resolver matches the
   legacy pass's behaviour (end of C.HIR.12 at the earliest).

3. **Forward-reference return types.** `calls::resolve_return_type`
   reads `ctx.program.functions[id]` which only contains
   already-lowered functions. Call a function defined below and
   you get `Unit`. Fix: third pre-pass that collects
   `FunctionId → (param_tys, return_ty)` before body lowering.
   One commit when needed.

---

## Safety / memory pass migration

**Audit: `AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` §8.**

`axle_memory` (renamed from `axle_safety` in D.1) currently
consumes `TypedProgram.program` (the AST). Once the HIR codegen is
production, the memory pass should consume `HirProgram` instead.

Status: untouched this migration. Out of scope until codegen is
done.

---

## Async refactor

**Audit: `AXLE_ASYNC_AUDIT.md`.**

Axle's async/await today is partially plumbed in the AST codegen
(`emit/expressions/async_expr.rs`). The HIR codegen lowers `Spawn`
/ `Await` / `AsyncBlock` as placeholders (null ptr / zero of
result type). Full async support needs:

1. A coroutine representation in HIR (partially there via
   `HirType::Future` / `AsyncFuture`).
2. A runtime scheduler linked into `axle_runtime`.
3. Futures monomorphisation pass between sema and codegen.

The audit lists the full plan. **Blocked on C.HIR.10+ completing
the non-async lowering first.**

---

## Stdlib refactor

**Audit: `AXLE_STDLIB_REFONTE.md`.** ✅ **DONE** (S.1 through S.14
+ S.RE.1–11). Full end-to-end pipeline: 79 FFI symbols, merged
`stdlib.bc` + `stdlib_meta.bin` produced at stdlib build,
embedded in axle.exe via `include_bytes!`, consumed by
`axle_sema::analyze_with_stdlib`. See
[`stdlib-refonte.md`](stdlib-refonte.md) for the full phase
ledger and the final deletion work (S.14 / commit `a57605e`).

---

## Architecture hierarchy — leftover lint

**Audit: `AXLE_ARCHITECTURE_HIERARCHY.md`.**

- **A.5** — enable `wildcard_enum_match_arm = deny`. Deferred
  because turning it on surfaced 107 sites across many files.
  Still pending. Single commit once someone finds a free
  afternoon.

Everything else in the architecture audit is done (A.1–A.6
completed, see task list).

---

## Per-session deltas (historical)

The commit log is the canonical source. The condensed log of
migration phases, grouped by session:

- **Session 1** (P.0–P.6, 7 commits): HIR foundation — types,
  literals, unary, binary operators, string concat.
- **Session 2** (P.7a–P.9, 7 commits): scope env, identifier/this/
  scoped-path, all statements, HirFunction assembly, `analyze()`
  wiring.
- **Session 3** (P.10a–P.11, 6 commits): remaining expression
  variants (collections, pointer ops, control-flow-as-expr, type
  ops, assignment, calls, allocations, match, lambda), types
  population + name→id resolvers.
- **Session 4 — this one, part A** (P.12a–P.12f, 5 commits):
  builtin registry, field layouts, method tables,
  constructor/destructor/ImplBlock lowering, return-type
  propagation, TypeCheck resolution. HIR construction **closed**.
- **Session 4 — this one, part B** (C.HIR.0–C.HIR.9, 11 commits):
  parallel HIR codegen module, 16 variant handlers across
  12 new source files, exhaustive dispatchers, public entry
  point. Codegen bascule **60% scaffolding**.

---

## Resumption checklist

When a new session starts on this work:

- [ ] `git log --oneline -5` — verify last commit is `ea16b49` or later.
- [ ] `cargo test --workspace` → 57 suites green.
- [ ] Next milestone: **C.HIR.13** (AST codegen retirement).
      Start with `cargo test -p axle_codegen` to confirm test baseline,
      then delete `crates/axle_codegen/src/codegen.rs` +
      `crates/axle_codegen/src/emit/` and fix compilation.
