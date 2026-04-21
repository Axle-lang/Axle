# Codegen Bascule — AST → HIR

**Status: ✅ COMPLETE. C.HIR.0 through C.HIR.13b done.**

`axle_codegen` is now **HIR-only**. `Codegen<'ctx>`, `emit/`, `scope.rs`,
`helpers/`, `types/`, `runtime/functions.rs`, `runtime/stdlib_ffi.rs` have
been deleted. `Compiler` exposes only HIR-consuming entry points.
`TypedProgram` carries `{ program, hir }` — the three NodeId aux maps are gone.

---

## Audit reference

Primary: `.claude/audit/AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md`

- **§7 Phase 4→5** — codegen bascule. HIR replaces AST + NodeId maps.
- **§3.2** — HIR as the contract between sema and all consumers.

---

## Why parallel, not in-place

The audit's rule: "each commit keeps the workspace green". Rewriting
9 058 lines in place would break that. We built `hir_codegen/` as a
parallel module tree, preserved `Codegen<'ctx>` until feature parity,
then deleted it in one commit once the A/B test suite passed every sample.

---

## Phase ledger

| Phase | Commit | What it delivers |
|---|---|---|
| **C.HIR.0** | `83e5314` | `compile_hir_to_module` entry point, `HirCodegen<'ctx>`, `HirTypeMapper`, `functions::declare` + `emit_body` stubs. |
| **C.HIR.1** | `7497b73` | Leaf expressions (literals, Local, Param). `Return` + `Expression` + `VariableDecl` statements. String globals keyed by `StringId`. Param allocas. |
| **C.HIR.2** | `284ed9d` | `ops.rs` (arith/cmp/bitwise/unary) + `logic.rs` (short-circuit `&&`/`\|\|` via phi). |
| **C.HIR.3** | `1c98053` | `If`/`While`/`DoWhile`/`Break`/`Continue` via `loop_stack`. |
| **C.HIR.4** | `fa98ea3` | `control.rs` — `Ternary`/`If`-expr/`Block`-expr via shared `diamond` helper. |
| **C.HIR.5a** | `ef20fa7` | `calls.rs` — `HirCallTarget::Function` dispatch. |
| **C.HIR.6a** | `d621fd1` | `casts.rs` (every `CastKind`) + `aggregates.rs` (TupleInit/ArrayInit/This/ScopedPath). |
| **C.HIR.6b** | `1896230` | `decl_types.rs` (two-phase struct declare) + `mem.rs` (Field/Index/StructInit/HeapAlloc). |
| **C.HIR.7** | `f02044b` | `assignment.rs` — Assign/Compound/IncDec/AddrOf/Deref + `lvalue_ptr`. |
| **C.HIR.8** | `51733b8` | `misc.rs` — runtime placeholders (string_concat/async/throw/free/match/lambda). Exhaustive stmt + expr dispatchers. StackAlloc/ArenaAlloc/MallocArray. |
| **C.HIR.9** | `40238dd` | `compile_hir_to_ir` public entry point + e2e smoke test. |
| **C.HIR.10a** | `821a3a1` | Real Builtin dispatch: print/println → `axle_printf_*`; exit/sleep/now → `__axle_stdlib_system_*`. |
| **C.HIR.10b** | `911c0a0` | `HeapAlloc` invokes `Class::__ctor` after malloc+zero-init. |
| **C.HIR.10c/d/e** | `fb1bf81` | Method dispatch, ctor from `New`, `Free` → `free(ptr)`, `Throw` → `__axle_throw` + unreachable, `Match` with literal patterns. |
| **C.HIR.11** | `f579964` | `hir_ab` test suite: every compile-pass sample via both AST and HIR, `module.verify()` on both. All green. |
| **C.HIR.12** | `ee5e6fd` | `compile_to_ir` flips to HIR when `typed.hir.is_some()`. `AXLE_CODEGEN=ast` bisection escape. `compile_to_binary` also HIR (D-08). |
| **C.HIR.13a** | `8283cb1` | ABI string centralization: `axle_common::abi::mod_path`, `fn_name::AXLE_THROW`/`STRING_CONCAT_INTERNAL`, `axle_hir::naming::CTOR_NAME`/`DTOR_NAME`, `naming::ctor_of/dtor_of()` everywhere. Class reference-type semantics fix (`HeapOwned` for class names). `axle_hir::builtins` optimized. |
| **C.HIR.13b + D-04** | `dcab07e` | **AST codegen retired**: deleted `codegen.rs`, `emit/` (30 files), `scope.rs`, `helpers/`, `types/`, `runtime/functions.rs`, `runtime/stdlib_ffi.rs` (~8 500 lines). `Compiler` is HIR-only. `TypedProgram` drops `call_graph`/`field_resolution`/`ownership_map`. `TypedProgram::new(program)` takes only `program`. 3 stale invariant tests removed. |

---

## Current public API of `Compiler`

```rust
impl Compiler {
    pub fn new(module_name) -> Self;
    pub fn with_target(self, TargetSpec) -> Self;

    // Production paths (all HIR):
    pub fn compile_to_ir(&self, &TypedProgram) -> Result<String, Vec<CodegenError>>;
    pub fn compile_hir_to_ir(&self, &TypedProgram) -> Result<String, Vec<CodegenError>>;
    pub fn compile_to_binary(&self, &TypedProgram, &Path) -> Result<(), Vec<CodegenError>>;

    // Stdlib build pipeline:
    pub fn compile_hir_to_bitcode(&self, &HirProgram) -> Result<Vec<u8>, Vec<CodegenError>>;
    pub fn compile_hir_to_bitcode_file(&self, &HirProgram, &Path) -> Result<(), Vec<CodegenError>>;
    pub fn link_with_stdlib(&self, &HirProgram, &[u8]) -> Result<Vec<u8>, Vec<CodegenError>>;
    pub fn merge_bitcodes(&self, &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>>;
}
```

`compile_to_ir` and `compile_to_binary` both return `Err` with a clear
message if `typed.hir` is `None`. There is no silent AST fallback.

---

## Key source locations

```
crates/axle_codegen/src/
├── compiler.rs             public Compiler builder (HIR-only)
├── binary/mod.rs           module_to_binary + ir_to_binary helpers
├── error.rs                CodegenError enum
├── target.rs               TargetSpec / Arch / Platform
├── runtime/mod.rs          (empty stub, FFI helpers deleted)
└── hir_codegen/
    ├── mod.rs              entry point + HirCodegen<'ctx> + 3-pass compile
    ├── types.rs            HirType → LLVM BasicTypeEnum
    ├── decl_types.rs       pass 0 — declare user struct types
    ├── functions.rs        declare() + emit_body() + bind_parameters()
    ├── expr.rs             expression dispatcher (exhaustive match)
    ├── stmt.rs             statement dispatcher (exhaustive match)
    ├── ops.rs              arith / cmp / bit / unary
    ├── logic.rs            short-circuit && / ||
    ├── assignment.rs       Assign / Compound / IncDec / AddrOf / Deref
    ├── control.rs          Ternary / If-expr / Block-expr
    ├── casts.rs            CastKind → LLVM instruction
    ├── aggregates.rs       TupleInit / ArrayInit / This / ScopedPath
    ├── calls.rs            HirCallTarget dispatch
    ├── builtins.rs         print/println/exit/sleep/now
    ├── mem.rs              Field / Index / StructInit / HeapAlloc / ...
    └── misc.rs             string_concat / throw / free / match / ...
```

---

## Behavioural placeholders still in `misc.rs`

These lower to semantically-wrong-but-LLVM-valid IR. Real programs using
them compile but don't run correctly.

| Variant | Today | Should do |
|---|---|---|
| `StringConcat` | return null ptr | call `axle_string_concat(n, parts...)` |
| `RangeBinary` | return `i8 0` | allocate `Range<T>` struct |
| `Spawn(e)` | return null ptr | call `axle_spawn(fn_ptr, ...)` |
| `AsyncBlock` | walk block, null ptr | allocate coroutine frame |
| `Await` | return zero-of-T | call `axle_future_await(handle, timeout)` |
| `TypeCheck` | return `i1 false` | walk vtable, compare `TypeId` |
| `Lambda(id)` | return null ptr | emit lambda body + closure struct |
| `ForOf` / `ForIn` | walk body once | generate iterator boilerplate |

Fixing each = one commit "C.HIR.10.X: replace `<variant>` placeholder".

---

## What's next

The codegen bascule is **done**. The next work items are in
[`remaining.md`](remaining.md):

1. **Lift the `.ok()` drop** — `analyzer.rs` must propagate HIR builder
   errors through `analyze()` instead of silently returning `hir: None`.
2. **D-02** — sentinel diagnostics in `hir_builder/expr/`.
3. **Memory pass migration** — port `axle_memory` from `typed.program`
   (AST) to `HirProgram`.

---

## Testing

- 30+ unit tests under `hir_codegen::` across all submodules.
- e2e smoke: `cargo test -p axle_codegen compile_hir_to_ir`.
- The `hir_ab` suite in `axle_codegen::tests::hir_ab` is deleted
  (no more AST path to compare against).

### Adding a test for a variant

```rust
#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::*;
    use inkwell::context::Context;

    #[test]
    fn variant_compiles() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(/* minimal HirFunction */);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
```

---

## Gotchas

- **Unit type** — `i8` in value position, `void` for function returns.
  Never return an `i8` value from a `void` LLVM function.
- **Opaque pointers** — all pointer-shaped `HirType` variants lower to
  the same LLVM opaque pointer. Type safety is a sema/runtime concern.
- **`current_block_is_terminated`** — check before emitting fall-through
  branches in any new statement lowerer that can produce `Return`/`Throw`.
- **Scope state** — `locals`/`params`/`loop_stack` are cleared by
  `functions::emit_body`. Clear new per-function state there too.
