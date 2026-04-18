# Codegen Bascule — AST → HIR

**Status: 60% scaffolding (C.HIR.0 through C.HIR.9 complete).** The
parallel `axle_codegen::hir_codegen` module exists, both dispatchers
are match-exhaustive, `Compiler::compile_hir_to_ir` is a public
entry point. What remains is (a) replacing behavioural
placeholders with real runtime-linked lowerings, (b) comparing
HIR-produced IR against AST-produced IR across the sample
programs, (c) swapping the production path, (d) deleting the
AST codegen.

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
    pub fn compile_ast_to_ir(&self, &Program) -> Result<String, Vec<CodegenError>>;        // legacy, production
    pub fn compile_to_ir(&self, &TypedProgram) -> Result<String, Vec<CodegenError>>;       // legacy + maps, production
    pub fn compile_hir_to_ir(&self, &TypedProgram) -> Result<String, Vec<CodegenError>>;   // NEW — HIR path
    pub fn compile_ast_to_binary(&self, &Program, &Path) -> Result<(), Vec<CodegenError>>; // legacy
    pub fn compile_to_binary(&self, &TypedProgram, &Path) -> Result<(), Vec<CodegenError>>;// legacy + maps
}
```

There is **no** `compile_hir_to_binary` yet — that's a C.HIR.10+
task once the placeholders are replaced and the HIR path is
actually runnable.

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

### C.HIR.10 — runtime linking (multi-session)

The hard prerequisite: decide whether `hir_codegen` declares its
own runtime FFI or reuses the existing
`crate::runtime::stdlib_ffi::declare_stdlib_imports`. The AST
codegen uses the latter. Easiest: reuse, add a small helper
module `hir_codegen/runtime.rs` that wraps
`declare_stdlib_imports` and exposes lookups by name.

Recommended order inside C.HIR.10:

1. **C.HIR.10a** — runtime FFI imports (print, println, malloc,
   free, exit). Swap `Builtin` placeholders to real calls.
2. **C.HIR.10b** — `HeapAlloc` invokes `Class::__ctor` via
   `functions_by_name["Class::__ctor"]`. Requires the
   `functions_by_name` table to survive into the HIR (currently
   only lives on `SemaCtx`).
3. **C.HIR.10c** — `StringConcat` via runtime helper.
4. **C.HIR.10d** — `Free` via `free(...)` FFI call.
5. **C.HIR.10e** — `Match` with literal patterns (chained
   comparisons).

### C.HIR.11 — A/B comparison

Add a test `compile_both_paths_match` that walks every
`compile_pass_samples/*.axle` program, compiles it via both
paths, and diffs the LLVM IR text. Not expecting byte-equal
output (label numbering differs), but structurally equivalent.
Failing samples get a `#[ignore]` with a TODO pointing at the
unimplemented variant.

### C.HIR.12 — production bascule

Change `Compiler::compile_to_ir` and `compile_to_binary` to call
`hir_codegen` when `typed.hir.is_some()`. Keep the AST fallback.
Ship behind a feature flag (`--features hir-codegen`?) first.

### C.HIR.13 — AST codegen retirement

Once sample programs match and nothing regresses, delete
`crates/axle_codegen/src/codegen.rs` +
`crates/axle_codegen/src/emit/` (~8500 lines). Drop
`load_typed_program` and the three NodeId-keyed aux maps from
`TypedProgram`. `Compiler::compile_ast_to_ir` stays as a thin
wrapper over `analyze` + `compile_hir_to_ir`.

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
