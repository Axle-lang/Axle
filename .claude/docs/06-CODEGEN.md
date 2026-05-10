# 06 — Code generation (`axle_codegen`)

> **Scope** : HIR → LLVM IR → native binary / bitcode.
>
> **Prereq** : Sema (04) finished — input is `axle_hir::HirProgram`.
>
> **Status** : HIR-only. The legacy AST codegen and its
> `TypedProgram` wrapper were retired in full; no fallback path
> remains. `axle_codegen` has zero `axle_ast` dependency.

This file is an **architecture map**, not a code reference.
For the actual carriers / builders, the source under
`crates/axle_codegen/src/hir_codegen/` is the canonical answer.

---

## 1. Public surface

`Compiler` (in `compiler.rs`) is the only entry point. Construction
sets a module name and an optional `TargetSpec`; from there four
families of methods convert a `&HirProgram` to:

- LLVM IR text (`compile_hir_to_ir_str`).
- A native binary on disk (`compile_hir_to_binary`).
- LLVM bitcode in memory or on disk (`compile_hir_to_bitcode[_file]`).
- Bitcode merged with the embedded stdlib bitcode
  (`link_with_stdlib`, `merge_bitcodes`).

Every method returns `Result<_, Vec<CodegenError>>`. `CodegenError`
(`error/`) covers `Internal` / `Unsupported { feature }` /
`LlvmError` / `BuilderError` with a `From<inkwell::BuilderError>`
impl so inkwell failures bubble through `?`. Diagnostic message
strings are centralised under `axle_codegen::error::msg::*` — no
inline multi-line `format!(` at diagnostic sites.

---

## 2. Module layout (responsibility map)

```
crates/axle_codegen/src/
├── lib.rs                  re-exports
├── compiler.rs             Compiler builder + entry points
├── target.rs               TargetSpec — arch / OS / ABI for cross-target
├── abi_resolver.rs         StdlibMetadata → runtime symbol name lookup
├── labels.rs               60+ LLVM label constants + factories
├── error/                  CodegenError + centralised msg::*
├── binary/                 module → .o (TargetMachine) → binary (lld)
│   ├── object.rs           write_to_file(FileType::Object)
│   ├── linker.rs           lld subprocess (lld-link / ld.lld)
│   └── lib_lookup.rs       embedded stdlib + system lib resolution
├── runtime/                runtime FFI declarations (one place)
└── hir_codegen/            the lowering itself (sub-modules below)
```

### `hir_codegen/` sub-tree

```
ctx/             ProgramCodegen / ModuleCg / EmitState / EmitFnCtx
                 + cleanup chain, block-level GEP / load caches
types.rs         HirTypeMapper (HirType → BasicTypeEnum)
decl_types.rs    Pass 0: declare every user struct in topological order
functions/       Pass 1 (declare) + Pass 2 (emit_body, bind_params,
                 arena_reset, return_policy)
stmt/            statement dispatch (if / break-continue / return /
                 switch / var_decl)
expr/            expression dispatch (calls, casts, control, logic,
                 match, numeric, range_value, rtti, strings, super)
ops/             arithmetic / compare / bit / unary
assignment/      Assign / Compound / IncDec / lvalue resolution
mem/             field / index / struct_init / malloc_array
aggregates/      tuple init, array init / repeat, scoped_path, this
alloc/           heap / stack / arena / shared / refcount allocators
                 (HirAllocBuilder funnels all four)
loops/           HirLoopBuilder (While / DoWhile / For), range,
                 idiom (memset/memcpy fill loops),
                 metadata (LLVM !llvm.loop), auto_hint
builtins/        print / println, system (exit, sleep, now)
concurrency/     spawn / await / async-block thunks, args layout
exceptions/      throw, try-catch, post-call check, unwind dispatch
runtime/         RuntimeCall builder + synchronized lowering
optimization/    LLVM-level annotations: param/fn attrs, fast-math,
                 align, branch_weights, lifetime, nonnull/range/tbaa,
                 inline_hint, tail_call, invariant
slot.rs          LocalSlot / ParamSlot
spill.rs         value-to-memory spill helper
simd.rs          target-feature SIMD entry points
array_storage.rs dynamic-array layout helpers
termination.rs   ret / unreachable terminator helpers
exit.rs          process-exit (entry-point glue)
```

Each themed file or sub-directory owns one responsibility.
`hir_codegen/mod.rs` is now a thin re-export hub: per-function
state lives in `ctx::EmitState`, module-level state in
`ctx::ModuleCg` / `ctx::ProgramCodegen`.

---

## 3. Compilation pipeline

`ProgramCodegen::compile(hir)` runs three passes on the immutable
HIR:

1. **Pass 0 — declare types.** `decl_types::declare_all` registers
   every user struct / class in the LLVM context in topological
   order, so field references resolve when bodies emit.
2. **Pass 1 — declare functions.** Each `HirFunction` becomes an
   LLVM `FunctionValue` with the right linkage / signature. Class
   tables (`constructors`, `class_bases`, `class_by_name`) are
   populated for the lowering of `new`, `super(...)` and `this`.
3. **Pass 2 — emit bodies.** `functions::emit_body` builds a
   fresh `EmitState`, allocates an entry block, binds parameters
   via `alloca`+`store`, dispatches the body through the
   exhaustive `stmt::dispatcher` / `expr::dispatcher`, then
   flushes pending `defer`s and emits a default terminator.

**Exhaustiveness is invariant.** The expression and statement
dispatchers do not contain wildcard arms over `HirExprKind` /
`HirStmtKind` / `HirCallTarget`. Adding a HIR variant is a
compile error in every consumer until handled. Variants that
parse and sema-check but lack lowering (currently `range_binary`,
`async_block`, `lambda`, plus a few statement-level cases like
`TryResources` / `Unset` / `NestedItem`) return
`CodegenError::Unsupported { feature }` from `expr/stubs.rs` —
explicit, never silent.

---

## 4. Loop lowering and per-loop metadata

`hir_codegen/loops/` is the unified lowering for `while` /
`do-while` / `for` (all three share `HirLoopBuilder` keyed on
`LoopShape`). Two pieces are worth calling out:

- **Vectorize / unroll hints** — every loop variant carries an
  optional `axle_common::VectorizeHint`. Source `@vectorize(width)`
  / `@unroll(factor)` annotations land on the HIR; `auto_hint`
  fills in heuristic values when the user didn't write one
  (e.g. random-access body → unroll disable, affine inner
  body → vectorize hint). At lowering time the latch branch
  receives `!llvm.loop` metadata via `metadata::attach_loop_metadata`
  so LLVM's vectoriser / unroller actually sees the request.
- **Idiom recognition** — `loops/idiom.rs` catches
  `for (i of 0..N) { dst[i] = byte; }` and lowers to a single
  `@llvm.memset.p0.i*` when the fill is a byte-replicable
  pattern for the element type. The check piggybacks on the
  same `byte_replicable_*` predicate used by `aggregates/array.rs`
  for `T[N](v)` initialisation.

---

## 5. Allocation and recent codegen-side perf wins

Every allocation, regardless of tier, flows through
`alloc/` → `HirAllocBuilder` (kind ∈ `Heap` / `Stack` / `Arena`
/ `Shared`). Memory model rationale lives in
[`09-MEMORY.md`](09-MEMORY.md); the codegen-relevant landings:

- **`__axle_runtime_huge_alloc` routing for large heaps.** When
  the codegen knows a heap allocation's byte size statically and
  it is at or above 2 MiB, the call site swaps `malloc` for
  `__axle_runtime_huge_alloc` (Linux: `mmap(MAP_ANONYMOUS)` +
  `MADV_HUGEPAGE` for THP; other platforms: libc fallback).
  This rescues large arrays from libc's 16-byte alignment, which
  the kernel refuses to back with 2 MiB pages.
- **Stack alloca for byte-replicable `T[N]` under 32 KiB.**
  `aggregates/array.rs` has a `STACK_ALLOC_BYTES_THRESHOLD` of
  32 KiB. Below it, `i32[1024]` and similar small fixed arrays
  get an entry-block `alloca` + a single `@llvm.memset` instead
  of `malloc` + memset — no allocator round-trip, no heap noise.
- **`uninit_alloc` malloc-vs-calloc.** When sema's
  `transforms::uninit_alloc` proves a `let arr = T[N];` is
  immediately overwritten in full by a fill loop, it flips
  `uninit_ok` on `HirExprKind::ArrayRepeat`. Codegen then drops
  the zero-init memset entirely and emits plain `malloc(N)`,
  saving the 40 MB memset traversal on a 10 M `i32` array. The
  pass is a pattern-match correctness gate first, perf gate
  second.
- **`monotonic_break` recognition.** Sema's
  `transforms::monotonic_break` rewrites `for { if (!flag) { … } }`
  into `for { if (flag) break; … }` when `flag` is provably
  monotonic (only ever flipped to `true`, never `&`-borrowed).
  Codegen sees the rewritten HIR and emits a real early-exit;
  on the Mandelbrot kernel that's ≈30 % of wall time recovered.

Codegen also runs a small constellation of LLVM-level annotation
helpers under `optimization/` — branch weights, fast-math flags
on math-heavy expressions, `nonnull` / `range` / `tbaa` metadata
on memory ops, function and parameter attributes for inlining and
tail-call. None of these change semantics; they widen what LLVM
can prove downstream.

---

## 6. State carriers (`ctx/`)

Lowering is split into three nested carriers so per-function
work doesn't fight the borrow checker over module-level data:

- **`ModuleCg<'ctx>`** — `Context`, `Module`, `Builder`,
  `HirTypeMapper`, declared functions, class tables, string
  globals. Cleared once per `compile`.
- **`EmitState<'ctx>`** — per-function: `current_class`,
  `current_this`, `locals`, `params`, `loop_stack`,
  `defer_stack`, `try_catch_stack`, `cleanup_stack`,
  `function_uses_arena`, `local_load_cache`, plus block-scoped
  GEP / heap-pointer caches. Reset at the start of each body.
- **`ProgramCodegen<'ctx, 'hir>`** — owns the `ModuleCg`, the
  borrowed `&HirProgram`, the active `EmitState`, and the
  `StdlibMetadata` used to resolve internal roles
  (`StringConcat`, `Print`, …) through `AbiResolver`.

`EmitFnCtx` (in `ctx/emit_fn_ctx.rs`) is a transient view used
by helpers that need a small, fixed slice of state without
borrowing the whole codegen — a common pattern when calling
sub-builders from inside a `Builder` borrow.

---

## 7. Centralisation invariants

Three centralisation rules are enforced by `grep`-able convention
and reviewed by `@reviewer`:

- **All LLVM labels come from `labels.rs`** (`LL_ENTRY_BB`,
  `LL_IF_THEN`, `LL_WHILE_HEADER`, …, plus `ll_field_gep(i)` /
  `ll_string_global(id)` / `ll_tuple_field(i)` factories). Inline
  `format!(".str.{}", i)` outside `labels.rs` is a regression.
- **All runtime FFI symbols come from `axle_common::abi`** via
  `AbiResolver`. No raw `"axle_arena_allocate"` / `"axle_print"`
  string literals outside the ABI module.
- **All runtime calls go through `RuntimeCall`** in
  `runtime/call_builder.rs`. The "lookup-or-declare runtime fn +
  emit call" pattern is consolidated; ad-hoc copies are a
  regression. Idempotent declaration via
  `HirCodegen::declare_runtime_fn` is the only allowed escape
  hatch.

Function and class naming (`ClassName::method`,
`ClassName::__ctor`, `ClassName::__dtor`) goes through
`axle_hir::naming::{qualify, ctor_of, dtor_of, llvm_name,
SELF_PARAM_NAME}` — never hand-mangled at the call site.

---

## 8. Type mapping

`hir_codegen/types.rs::HirTypeMapper` is the only place that
turns `HirType` into a `BasicTypeEnum`. The mapping is
straightforward (integer widths preserved, `Bool` = `i1`,
`Char` = `i32` codepoint, opaque `ptr` for heap / arena /
shared / borrowed / dynamic-array references, `[N x T]` for
static arrays, anonymous struct for tuples, registered struct
for `User(TypeId)`, `Nullable<T>` shares `T`'s representation).
`Range<T>` has no representation today — see §3 stubs.

User struct types are declared in pass 0 in topological order
so a `struct A { b: B }` resolves `B` before `A`'s body emits.

---

## 9. Binary output

`compile_hir_to_binary` walks `binary/`:

1. `Module::print_to_string()` — optional, only when the caller
   asked for IR-tee.
2. `TargetMachine::write_to_file(module, FileType::Object, tmp)`
   from `binary/object.rs`. Target triple comes from
   `TargetMachine::get_default_triple()` unless the caller set
   `.with_target(TargetSpec { arch, platform })` (cross-target
   wired through `target.rs`).
3. `binary/linker.rs` spawns `lld-link` (Windows MSVC) or
   `ld.lld` (ELF / Mach-O) with the resolved object + the
   embedded `axle_stdlib` static lib + system libs from
   `binary/lib_lookup.rs`.

The `axle_cli` `--emit-*` flags tee out IR / bitcode / asm at
each stage for inspection — see [`07-CLI-BUILD.md`](07-CLI-BUILD.md).

---

## 10. Invariants (review checklist)

1. **Every dispatcher is exhaustive.** No wildcard arm on
   `HirExprKind` / `HirStmtKind` / `HirCallTarget`.
2. **Only HIR, no AST.** `axle_codegen`'s `Cargo.toml` has zero
   `axle_ast` dependency. Anything codegen needs must live in HIR.
3. **No silent fallback.** Variants without lowering return
   `CodegenError::Unsupported`. `lower_llvm_call` on a void
   callee with non-Unit expected type returns
   `CodegenError::Internal` (sema bug, loud-fail).
4. **All LLVM labels from `labels.rs`.**
5. **All runtime FFI symbols from `axle_common::abi`.**
6. **All runtime calls through `RuntimeCall`.**
7. **All allocations through `HirAllocBuilder`.**
8. **Per-loop metadata attaches at the latch branch**, never on
   an arbitrary instruction inside the body.
