# Codegen Bascule — AST → HIR

**Status: production path flipped (C.HIR.0 through C.HIR.13a complete).**
Both `Compiler::compile_to_ir` and `compile_to_binary` route through
`hir_codegen` when `typed.hir.is_some()` — which is every successful
`analyze` call. All runtime FFI calls are wired. The A/B comparison
test suite passes every compile-pass sample. ABI strings are fully
centralized (C.HIR.13a). Only C.HIR.13b remains: deleting the AST
codegen (~8 500 lines).

## Audit reference

Primary: `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md`

- **§7 Phase 4→5** — codegen bascule. HIR replaces AST + NodeId
  maps as the codegen input.
- **§3.2** — HIR as the contract between sema (producer) and the
  many consumers (codegen, safety, memory, LSP).

See also: `.claude/docs/06-CODEGEN.md` for the spec of the current
AST-based codegen that we are progressively retiring.

---

## Why parallel, not in-place

The audit's rule: "each commit keeps the 51-suite workspace green".
Rewriting a 9 058-line codegen in place would break that. So we
built `hir_codegen/` as a distinct module tree under
`axle_codegen/src/`, preserved `Codegen<'ctx>` and all its
AST-consuming helpers, and added a new public method on the
`Compiler` builder. The two paths now coexist.

When `hir_codegen` reaches feature parity (runtime linking
included), `Compiler::compile_to_ir` flips to `hir_codegen` and
the AST tree becomes dead code; removing it is the final phase.

---

## Phase ledger

| Phase | Commit | What it delivers |
|---|---|---|
| **C.HIR.0** | `83e5314` | `compile_hir_to_module` entry point, `HirCodegen<'ctx>` state carrier, `HirTypeMapper` (primitives + pointers + tuples + arrays + user-type cache), `functions::declare` + `emit_body` stubs with default-return terminators. Main promoted to `int`. |
| **C.HIR.1** | `7497b73` | `expr.rs` with leaf variants (IntLiteral/FloatLiteral/BoolLiteral/CharLiteral/StringLiteral/NullLiteral/Local/Param). `stmt.rs` with `Return(Option)` + `Expression` + `VariableDecl`. Strings interned via `GlobalValue` cache keyed by `StringId`. Params bound as entry-block allocas. |
| **C.HIR.2** | `284ed9d` | `ops.rs` (arith int/float, cmp int/float, bitwise incl. signed shift-right, unary neg/not) + `logic.rs` (short-circuit `&&`/`\|\|` via basic-block branching + phi merge). |
| **C.HIR.3** | `1c98053` | Statement control flow: `If` (then/else/merge with unreachable fallback), `While` (header/body/exit), `DoWhile` (body/cond/exit), `Break` / `Continue` resolving through `loop_stack`, `Block` as statement. |
| **C.HIR.5a** | `ef20fa7` | `calls.rs` — `HirCallTarget::Function` via `cg.functions[id.0]` + `build_call`. Void returns produce an `i8 0` placeholder. Builtin/Method/Constructor/Lambda/Import return Internal error for now. |
| **C.HIR.7** | `f02044b` | `assignment.rs` — `lvalue_ptr` resolves Local/Param/Deref; Field/Index pending. `Assign`, `Compound` (int + float), `IncDec` (pre/post × inc/dec), `AddrOf` (returns alloca for lvalues; spills rvalues), `Deref`. |
| **C.HIR.4** | `fa98ea3` | `control.rs` — `Ternary` / `If` (as expression) / `Block` (as expression). Shared `diamond` helper emits `then/else/merge` with a phi. Block-expr walks stmts then evaluates `result`. |
| **C.HIR.6a** | `d621fd1` | `casts.rs` — every `CastKind` to its LLVM instruction (sext/trunc/sitofp/fptosi/fpext/bitcast/pass-through). `aggregates.rs` — TupleInit / ArrayInit via alloca + GEP; This via `Param(0)`; ScopedPath as `i32 0` placeholder. |
| **C.HIR.6b** | `1896230` | `decl_types.rs` — two-phase declare: opaque struct per `TypeId`, then `set_body`. Runs as pass 0. `mem.rs` — Field (struct GEP + load, spills value receivers), Index (array GEP + load), StructInit (alloca + per-field store + load), HeapAlloc (alloca + zero-init). |
| **C.HIR.8** | `51733b8` | `misc.rs` — behavioural placeholders for string_concat / range_binary / spawn / async_block / await_expr / type_check / match_expr / lambda / throw_stmt / free_stmt / refcount_passthrough. Statement dispatcher gains `ForLoop` (real) + `ForOf`/`ForIn` (degenerate walk) + `Switch` (LLVM switch) + `TryCatch`/`TryResources`/`Synchronized`/`Defer`/`SuperCall`/`Unset`/`NestedItem` handlers. Mem.rs gains `StackAlloc`/`ArenaAlloc`/`MallocArray`. **Both dispatchers now exhaustive.** |
| **C.HIR.9** | `40238dd` | `Compiler::compile_hir_to_ir(&TypedProgram) -> Result<String, Vec<CodegenError>>` + end-to-end smoke test (parse AST → analyze → compile via HIR → assert IR contains `@main`). |
| **C.HIR.10a** | `821a3a1` | Real `Builtin` dispatch: `print`/`println` → `printf`; `exit`/`sleep`/`now` → `__axle_stdlib_system_*` FFI. Format string derived from HIR arg type. |
| **C.HIR.10b** | `911c0a0` | `HeapAlloc` invokes `Class::__ctor` after `malloc`+zero-init. `__ctor` looked up via `functions_by_name` table threaded into `HirCodegen`. |
| **C.HIR.10c/d/e** | `fb1bf81` | Method dispatch (vtable-style), ctor dispatch from `New` expr, `Free` → `free(ptr)`, `Throw` → `__axle_throw` FFI + `unreachable`, `Match` with literal patterns (chained comparisons). |
| **C.HIR.11** | `f579964` | `hir_ab` test suite: compile every `compile_pass_samples/*.axle` via both AST and HIR paths, assert `module.verify()` on both. All samples green. |
| **C.HIR.12** | `ee5e6fd` | `Compiler::compile_to_ir` flips to `compile_hir_to_ir` when `typed.hir.is_some()`. `AXLE_CODEGEN=ast` env var forces legacy fallback for bisection. `compile_to_binary` also routes via HIR (D-08). |
| **C.HIR.13a** | `8283cb1` | ABI string centralization: `axle_common::abi::mod_path` module (`IO/SYSTEM/COLLECTIONS/CONCURRENT`), `fn_name::AXLE_THROW` + `STRING_CONCAT_INTERNAL`, `axle_hir::naming::CTOR_NAME`/`DTOR_NAME`. All `format!("{}::__ctor", ...)` patterns replaced with `naming::ctor_of/dtor_of()`. All hardcoded `"std/io"`, `"axle_throw"`, `"free"` etc. replaced with constants at every call site. `axle_hir::builtins` optimized (42 lines, merged tests). Class reference-type semantics fix: `AxleType::Named` for class names now resolves to `HirType::HeapOwned(User(id))` via `SemaCtx::class_type_ids`. |

---

## Key source locations

```
crates/axle_codegen/src/hir_codegen/
├── mod.rs          entry point + HirCodegen<'ctx> + 3-pass compile
├── types.rs        HirType → LLVM BasicTypeEnum + function_type helper
├── decl_types.rs   pass 0 — declare user struct types (two-phase)
├── functions.rs    declare() + emit_body() + bind_parameters()
├── expr.rs         expression dispatcher (match-exhaustive)
├── stmt.rs         statement dispatcher (match-exhaustive) + If/While/DoWhile/ForLoop/Switch
├── ops.rs          arith / cmp / bit / unary
├── logic.rs        short-circuit && / ||
├── assignment.rs   Assign / Compound / IncDec / AddrOf / Deref + lvalue_ptr
├── control.rs      Ternary / If-expr / Block-expr (all via `diamond` helper)
├── casts.rs        CastKind → LLVM instruction
├── aggregates.rs   TupleInit / ArrayInit / This / ScopedPath
├── calls.rs        HirCallTarget::Function → build_call
├── mem.rs          Field / Index / StructInit / HeapAlloc / StackAlloc / ArenaAlloc / MallocArray
└── misc.rs         runtime-dependent placeholders (strings, async, exceptions, RTTI, lambda)
```

Entry points on the public `Compiler` builder (in `compiler.rs`):

```rust
impl Compiler {
    pub fn compile_ast_to_ir(&self, &Program) -> Result<String, Vec<CodegenError>>;        // legacy (kept for tooling)
    pub fn compile_to_ir(&self, &TypedProgram) -> Result<String, Vec<CodegenError>>;       // PRODUCTION — routes via HIR when typed.hir.is_some()
    pub fn compile_hir_to_ir(&self, &TypedProgram) -> Result<String, Vec<CodegenError>>;   // HIR path (called by compile_to_ir)
    pub fn compile_ast_to_binary(&self, &Program, &Path) -> Result<(), Vec<CodegenError>>; // legacy (to be deleted C.HIR.13)
    pub fn compile_to_binary(&self, &TypedProgram, &Path) -> Result<(), Vec<CodegenError>>;// PRODUCTION — routes via HIR when typed.hir.is_some()
    pub fn compile_hir_to_bitcode(&self, &HirProgram) -> Result<Vec<u8>, Vec<CodegenError>>; // stdlib build pipeline
    pub fn link_with_stdlib(&self, &HirProgram, &[u8]) -> Result<Vec<u8>, Vec<CodegenError>>; // stdlib linking
    pub fn merge_bitcodes(&self, &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>>;           // stdlib merging
}
```

---

## Behavioural placeholders (what each does today vs. what it should do)

| Variant | Today | Should do |
|---|---|---|
| `StringConcat { parts }` | Evaluate parts, return null pointer. | Call `axle_string_concat(n, parts...)` runtime fn. |
| `RangeBinary { lo, hi, inclusive }` | Evaluate endpoints, return `i8 0`. | Allocate a `Range<T>` struct from stdlib, store endpoints. |
| `Spawn(e)` | Evaluate, return null pointer. | Call `axle_spawn(fn_ptr, ...)` scheduler hook. |
| `AsyncBlock(b)` | Walk the block, return null ptr. | Allocate a coroutine frame, return future handle. |
| `Await { future, timeout }` | Evaluate, return zero-of-T. | Call `axle_future_await(handle, timeout)` + extract result. |
| `TypeCheck { expr, against }` | Return `i1 false`. | Load vtable pointer, walk class hierarchy, compare `TypeId`. |
| `Match { scrutinee, arms }` | Evaluate scrutinee, return zero. | Chain of comparisons for literal patterns; switch on enum tag. |
| `Lambda(id)` | Return null ptr. | Emit the lambda's body as an LLVM function, allocate a closure struct with captured locals, return its pointer. |
| `Throw(e)` | Evaluate, emit `unreachable`. | Call `axle_throw(exception_ptr)` + leave a landing pad on the enclosing try. |
| `Free(e)` | Evaluate, drop. | Call `free(ptr)`. |
| `RefcountInc/Dec(e)` | Pass value through unchanged. | Call `axle_refcount_inc(ptr)` / `_dec(ptr)`. |
| `HeapAlloc { ty, args }` | Alloca + zero-init. | `malloc(sizeof(T))` + invoke `Class::__ctor(ptr, args...)`. |
| `ForOf` / `ForIn` | Walk body once. | Generate iterator boilerplate from `HirProgram.types` of the iterable. |

Fixing each of these is ONE commit of the form "C.HIR.10.X:
replace <variant> placeholder with runtime call". Order is
independent — do the ones that unblock real programs first
(`StringConcat`, `HeapAlloc` with ctor invoke, `Throw` with
landing pad, `Free`).

---

## What's next

### C.HIR.13b — AST codegen retirement ✋ (only remaining task)

Delete `crates/axle_codegen/src/codegen.rs` +
`crates/axle_codegen/src/emit/` (~8 500 lines). Concretely:

1. Remove `Codegen<'ctx>` struct and all its `emit/` helpers.
2. Remove `load_typed_program` / `compile_ast_to_binary` from `Compiler`.
3. Drop `call_graph`, `field_resolution`, `ownership_map` from `TypedProgram`
   (they were only consumed by the AST codegen). `TypedProgram` becomes
   `{ program: Program, hir: HirProgram }`.
4. Update `axle_memory` to consume `HirProgram` instead of the AST aux maps.
5. Remove `compile_ast_to_ir` or keep as a thin `analyze`+`compile_hir_to_ir`
   wrapper for tooling.

Pre-condition: `cargo test --workspace` stays green throughout.
Use `AXLE_CODEGEN=ast` during the deletion to confirm no AST-path
test was relying on it; then remove that env-var branch too.

---

## Testing

- 30 unit tests under `hir_codegen::` across the submodules.
- 1 end-to-end smoke test in `axle_codegen::tests` that goes
  AST → sema → `compile_hir_to_ir` and verifies the IR string.
- `cargo test -p axle_codegen hir_codegen` must return `30 passed`.
- `cargo test -p axle_codegen compile_hir_to_ir` is the e2e smoke.

### Adding a new test for a variant

Pattern used throughout (`hir_codegen/calls.rs` tests module is a
good reference):

```rust
#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::*;
    use inkwell::context::Context;

    #[test]
    fn <variant>_compiles() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        // Build a minimal HirFunction exercising the variant.
        hir.push_function(/* … */);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
```

Verify LLVM IR validity via `module.verify()` — don't try to
execute the code yet (no runtime linked).

---

## Known-broken cases (won't verify even if LLVM compiles)

None today — every variant that lowers produces LLVM-valid IR.
But several produce **semantically wrong** IR (see the
placeholder table). A real program that uses `println`,
instantiates a class, or throws an exception will compile but
not execute correctly.

---

## Gotchas

- **Unit type.** Mapped to `i8` for value position, `void` for
  function returns. See `types.rs::function_type`. Don't try to
  return an `i8` value from a `void` LLVM function — the caller
  helper returns `i8 0` as a stand-in when they encounter one.
- **Opaque pointers.** All pointer-shaped `HirType` variants
  (`HeapOwned` / `HeapShared` / `ArenaRef` / `Borrow` / `Nullable`
  / `Range` / `Future` / `AsyncFuture` / `Function`) lower to the
  same opaque LLVM pointer. The distinction is a runtime / safety
  concern, not an LLVM-type concern.
- **`current_block_is_terminated`.** Every control-flow helper
  checks this before emitting a fall-through branch. If you write
  a new statement lowerer that can produce a terminated block
  (like `Return` or `Throw`), make sure callers use that helper
  instead of blindly emitting a branch.
- **Scope state.** `HirCodegen.locals` / `.params` / `.loop_stack`
  are cleared by `functions::emit_body` between functions. If you
  add new per-function state, clear it there too.
