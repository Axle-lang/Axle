# Remaining Work

What's left across the whole rearchitecture effort, grouped by the
audit chapter that owns the work.

**Snapshot**: commit `8283cb1`. 57 test suites green. The stdlib
refonte is fully closed (see [`stdlib-refonte.md`](stdlib-refonte.md));
what remains below sits on the final codegen retirement plus the
open SUIT audit red flags (R-01 to R-10).

---

## Codegen bascule — C.HIR.13b (AST retirement, only remaining)

Source of truth: [`codegen-bascule.md`](codegen-bascule.md).

C.HIR.10a–e, C.HIR.11, C.HIR.12, and **C.HIR.13a** are **DONE**:
- All runtime FFI calls are wired (builtins, ctor dispatch, string concat, free/throw, match).
- A/B comparison (`hir_ab` test suite) passes every compile-pass sample via both paths.
- `Compiler::compile_to_ir` and `compile_to_binary` both route through HIR when
  `typed.hir.is_some()` (every successful `analyze` call).
- C.HIR.13a (`8283cb1`): all ABI strings centralized into `axle_common::abi::mod_path`,
  `fn_name` (extended), `axle_hir::naming`. No more hardcoded `"std/io"`, `"axle_throw"`,
  `"__ctor"` etc. across hir_codegen and sema.

Remaining:

- **C.HIR.13b** ✋: delete the AST codegen (~8 500 lines across
  `codegen.rs` + `emit/`). Drop the three aux maps from
  `TypedProgram`. Remove `load_typed_program` and the legacy
  `compile_ast_to_binary` entry point. **Blocked only by willingness
  to do a large deletion commit.**

---

---

## SUIT audit open red flags (R-01 to R-10)

Source of truth: `.claude/audit/AXLE_SUIT_AUDIT_REPORT.md`.

These were identified against `hir_plus_stdlib.diff` and remain open
after commit `8283cb1`. Ordered by severity (audit §1).

### R-01 — Sentinel fallbacks without diagnostics (D-02 open) 🔴

`grep 'unwrap_or(TypeId::new(0))'` in `hir_builder/expr/` returns 6+
production hits: `access.rs:70`, `lvalue.rs:55`, `scoped_path.rs:33/39`,
`function.rs:189`, `types.rs:105`, `type_ops.rs:59`. None emit a
`SemanticError`. A failed method/field/type resolution silently produces
`TypeId(0)`, which the codegen may treat as the first declared class.

**Fix (D-02)**: replace each `unwrap_or(TypeId::new(0))` with an
`Option`-returning pattern + `ctx.err(SemanticError::…(…))` + early
`return HirExpr::error(…)`. Add error codes E0015–E0018 to `axle_sema/src/error.rs`.

### R-03 — `program.clone()` at `analyzer.rs:312` 🔴

`let mut program = program.clone();` still present. Clones the entire
AST on every `analyze` call. Blocked on C.HIR.13b (AST codegen
retirement): once `analyze` produces only `HirProgram`, the input
`Program` can be consumed.

### R-06 — Dead HIR variants (`ArenaAllocate`, `RefcountInc/Dec`) 🟠

`HirExprKind::ArenaAllocate` / `RefcountInc` / `RefcountDec` are declared
in `axle_hir/src/expr.rs` but never emitted by the sema HIR builder
(`hir_builder/expr/allocation.rs` emits `HeapAlloc` for everything).
Dead enum variants are misleading and prevent exhaustive match in
downstream consumers.

**Fix**: either wire the arena/refcount paths in sema, or remove the
variants if the feature is deferred (document with a `// TODO(arena):`
comment).

### R-07 — `build.rs` parses `.axle` via regex, not `axle_parser` 🟠

`crates/axle_stdlib/build.rs::collect_axle_native_names` uses
`strip_prefix` / string matching to extract native function names
instead of calling `axle_lexer::tokenize` + `axle_parser::parse`.
Fragile and a violation of SSOT (audit §1.1 / §5.1).

**Fix**: add `axle_parser` as a build-dep of `axle_stdlib` and parse
each `.axle` file properly. Wire native function names through
`StdlibMetadata` instead of a parallel ad-hoc scan.

### R-08 — `method_tables` duplicated in sema and codegen 🟠

`SemaCtx.method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>`
and `HirCodegen.method_tables: HashMap<u32, Vec<u32>>` coexist. Two
tables for the same concept; an update to one does not propagate.

**Fix**: `HirProgram` should carry the authoritative method table
(already has `HirTypeDef::Class { methods: Vec<FunctionId> }`).
Codegen reads from `HirProgram.types`, not from a parallel cache.

### R-09 — 72 `TODO/FIXME/MVP` comments, 15 active `MVP` 🟡

Audit §4 found 72 occurrences in `axle_sema` + `axle_codegen` +
`axle_hir`. The 15 marked `MVP` are the highest-risk: they mark known
incorrect behaviour (e.g., `storage_strategy` always returning `Heap`,
`throw_ctx_stack` being a stub).

**Fix**: track each in `remaining.md` or in Notion tasks; replace
the comments with proper implementation or an issue reference.

### R-10 — No uniqueness check in `types_by_name` / `functions_by_name` 🟡

`preregister_ids` in `hir_builder/mod.rs` does `HashMap::insert`
without checking for pre-existing keys. Two functions with the same
name silently overwrite each other; the second one is unreachable.

**Fix**: `if ctx.functions_by_name.insert(name, id).is_some() { ctx.err(…duplicate…) }`
at each insertion site.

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

- [ ] `git log --oneline -5` — verify last commit is `8283cb1` or later.
- [ ] `cargo test --workspace` → 57 suites green.
- [ ] Next milestone: **D-02** (sentinel diagnostics) or **C.HIR.13b** (AST codegen retirement).
      For D-02: add E0015–E0018 to `axle_sema/src/error.rs`, then fix
      each `unwrap_or(TypeId::new(0))` site in `hir_builder/expr/`.
      For C.HIR.13b: `cargo test -p axle_codegen` to confirm test baseline,
      then delete `crates/axle_codegen/src/codegen.rs` +
      `crates/axle_codegen/src/emit/` and fix compilation.
