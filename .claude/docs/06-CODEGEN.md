# 06 — Code generation (`axle_codegen`)

> **Scope** : HIR → LLVM IR → native binary / bitcode.
>
> **Prereq** : Sema (04) complete — input is an
> `axle_hir::HirProgram`.
>
> **Status** : HIR-only since `dcab07e`. The legacy AST codegen
> (`Codegen<'ctx>`, `emit/`, `scope.rs`, …) was retired in full;
> no fallback path remains.

---

## 1. Public surface

```rust
// crates/axle_codegen/src/compiler.rs

pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
}

impl Compiler {
    pub fn new(name: impl Into<String>) -> Self;
    pub fn with_target(self, TargetSpec) -> Self;

    // HIR → LLVM IR text.
    pub fn compile_hir_to_ir_str(&self, &HirProgram)
        -> Result<String, Vec<CodegenError>>;

    // HIR → native binary (via llc + lld).
    pub fn compile_hir_to_binary(&self, &HirProgram, output: &Path)
        -> Result<(), Vec<CodegenError>>;

    // HIR → LLVM bitcode bytes (stdlib build uses this).
    pub fn compile_hir_to_bitcode(&self, &HirProgram)
        -> Result<Vec<u8>, Vec<CodegenError>>;
    pub fn compile_hir_to_bitcode_file(&self, &HirProgram, &Path)
        -> Result<(), Vec<CodegenError>>;

    // User HIR + embedded stdlib bitcode → merged bitcode.
    pub fn link_with_stdlib(&self, &HirProgram, stdlib_bc: &[u8])
        -> Result<Vec<u8>, Vec<CodegenError>>;

    // Fold N bitcode blobs into one.
    pub fn merge_bitcodes(&self, &[&[u8]])
        -> Result<Vec<u8>, Vec<CodegenError>>;
}
```

All entry points take `&HirProgram`. The transitional
`compile_to_ir` / `compile_hir_to_ir` / `compile_to_binary`
methods that consumed the retired `TypedProgram` wrapper have
been removed; there is no AST-driven path left.

`CodegenError` is an enum (see `error.rs`) with `Internal`,
`Unsupported`, `LlvmError`, `BuilderError(…)`, plus a
`From<BuilderError>` impl so inkwell failures propagate via `?`.

---

## 2. Module layout

```
crates/axle_codegen/src/
├── lib.rs                    // re-exports
├── compiler.rs               // Compiler builder + entry points
├── target.rs                 // TargetSpec (arch / platform)
├── error.rs                  // CodegenError + From<BuilderError>
├── labels.rs                 // 60+ LLVM label constants + factories
├── abi_resolver.rs           // StdlibMetadata → symbol name lookup
├── binary/mod.rs             // module → .o → binary via lld
├── runtime/mod.rs            // runtime FFI declarations
└── hir_codegen/
    ├── mod.rs                // re-exports + module wiring
    ├── ctx/                  // ProgramCodegen / EmitState / EmitFnCtx /
    │                         // cleanup_chain — the lowering carriers (§8)
    ├── types.rs              // HirTypeMapper (HirType → LLVM type)
    ├── decl_types.rs         // Pass 1: declare LLVM struct types
    ├── functions/            // Pass 2+3: declare signatures, emit bodies
    ├── dispatch_expr.rs      // HirExprKind dispatcher (exhaustive)
    ├── dispatch_stmt.rs      // HirStmtKind dispatcher (exhaustive)
    ├── runtime_call.rs       // RuntimeCall builder (§4.1)
    ├── allocation.rs         // HirAllocBuilder + AllocKind (§4.2)
    ├── alloca.rs             // build_entry_alloca + emit_memset_zero
    ├── loops/                // HirLoopBuilder + LoopShape (§4.3)
    ├── aggregates/           // TupleInit / ArrayInit / This / ScopedPath
    ├── array_storage.rs      // dynamic-array layout helpers
    ├── assignment/           // Assign / Compound / IncDec / Deref / AddrOf
    ├── calls.rs              // HirCallTarget dispatch + lower_llvm_call
    ├── args.rs               // call-site argument packing / spilling
    ├── casts.rs              // Cast lowering (CastKind → LLVM op)
    ├── control.rs            // Ternary / If-expr / Block-expr
    ├── logic.rs              // Short-circuit && / ||
    ├── mem/                  // field / index / struct_init / malloc_array
    ├── ops/                  // arith / cmp / bit / unary
    ├── builtins/             // print / println / exit / sleep / now
    ├── strings.rs            // string_concat (§4.4)
    ├── numeric.rs            // overflow-checked numeric helpers
    ├── match_expr.rs         // Match expression lowering
    ├── exceptions/           // throw + try_catch + unwind dispatch
    ├── synchronized.rs       // synchronized_stmt + mutex_call
    ├── concurrency/          // spawn / async_block / await lowering
    ├── rtti.rs               // `is T` / `!is T` runtime tag check
    ├── refcount.rs           // RefcountInc / RefcountDec ops
    ├── free_stmt.rs          // free_stmt
    ├── super_call.rs         // super-constructor chaining
    ├── stubs.rs              // residual variants → Unsupported
    ├── stmt/                 // statement-specific helpers
    ├── slot.rs               // LocalSlot / ParamSlot
    ├── spill.rs              // value-to-memory spill helpers
    ├── inline_hint.rs        // alwaysinline annotation
    ├── param_attrs.rs        // LLVM parameter attributes
    ├── exit.rs               // process-exit helpers (entry-point)
    └── termination.rs        // return / unreachable terminator helpers
```

Each themed file or sub-directory owns one responsibility. The
flat carrier file `mod.rs` is now a re-export hub; per-function
state lives in `ctx::EmitState`, module-level state in
`ctx::ModuleCg` / `ctx::ProgramCodegen` (see §8).

---

## 3. Compilation pipeline

```rust
// hir_codegen::ProgramCodegen::compile(hir)
//
// Pseudocode — real entry lives in ctx/program_codegen.rs.

fn compile(&mut self, hir: &HirProgram) -> Result<(), Vec<CodegenError>> {
    self.strings = hir.strings.clone();        // seed string pool

    // Pass 0: declare every user struct / class type in LLVM.
    decl_types::declare_all(self, hir)?;

    // Pass 1: declare every function signature.
    for f in &hir.functions {
        functions::declare(self, f)?;
    }

    // Populate ctor / class-bases / class-by-name tables for
    // heap_alloc + super_call + this_expr.
    self.populate_class_tables(hir);

    // Pass 2: emit each body. EmitState is rebuilt fresh per fn.
    for (i, f) in hir.functions.iter().enumerate() {
        functions::emit_body(self, i, f)?;
    }

    Ok(())
}
```

`functions::emit_body` wires up:

- Entry basic block (`LL_ENTRY_BB = "entry"`).
- Per-function state reset: `locals` / `params` maps, `current_this`
  (from `SELF_PARAM_NAME` lookup), `current_class` (from name
  prefix via `naming::strip_qualifier`), `defer_stack` frame push.
- Parameter bindings (`alloca` + `store`).
- Delegation to `stmt::lower_block` for the body.
- `flush_pending_defers()` + default return if the block isn't
  terminated.

Expression dispatch (`dispatch_expr.rs`) and statement dispatch
(`dispatch_stmt.rs`) are **exhaustive over `HirExprKind` /
`HirStmtKind`** — no wildcard arm. Adding a HIR variant is a
compile error until handled. Lambda / async-block / range-binary
variants that the runtime doesn't yet support return
`CodegenError::Unsupported` explicitly via `stubs.rs`. RTTI
(`is T` / `!is T`), spawn, and await are now implemented (see
`rtti.rs` and `concurrency/`).

---

## 4. Key builders

### 4.1 `RuntimeCall`

```rust
RuntimeCall::new(cg, symbol, RuntimeReturn::Void)
    .arg_ptr(ptr)
    .build(label)?;
```

One fluent builder for every "lookup-or-declare runtime fn + emit
call" site: `refcount_inc/dec`, `free_stmt`, `throw_stmt`, mutex
lock / unlock, arena / shared alloc, string concat. Idempotent
declaration via `HirCodegen::declare_runtime_fn`. Return shape
(`Void` / `Basic(BasicTypeEnum)`) selects the `fn_type`.

### 4.2 `HirAllocBuilder`

```rust
pub enum AllocKind { Heap, Stack, Arena, Shared }

// One-shot: allocate, zero-init, invoke ctor if registered.
HirAllocBuilder::new(cg, kind, ty).build(args)?;
```

All four allocation strategies funnel through the same builder.
`Heap` uses `build_malloc`, `Stack` uses `build_alloca`, `Arena`
and `Shared` go through `RuntimeCall` with `axle_arena_allocate`
/ `axle_shared_alloc`. Each path ends with `emit_memset_zero` +
`invoke_ctor`.

Escape analysis in sema (see `04-SEMA.md` §5.1) rewrites
non-escaped `HeapAlloc` variants to `StackAlloc` before codegen
sees them.

### 4.3 `HirLoopBuilder`

```rust
pub enum LoopShape { While, DoWhile, For }

HirLoopBuilder::new(cg, LoopShape::While)
    .with_condition(&w.condition)
    .build(&w.body)
```

One builder for `while` / `do-while` / `for`. Shape picks label
prefix (`LL_WHILE_HEADER` / `LL_DO_COND` / `LL_FOR_HEADER`) +
where `continue` lands. `for-loop` adds optional `init` / `update`
hooks. `ForOf` / `ForIn` still go through the degenerate stub
until iterator-protocol lowering lands.

### 4.4 `strings::string_concat`

Folds `"a" + "b" + "c"` into a chain of
`__axle_stdlib_io___string_concat(a, b)` calls. Symbol resolved
via `AbiResolver::resolve_internal(InternalRole::StringConcat)`
so a custom stdlib can override.

---

## 5. Unsupported surface

`hir_codegen::stubs.rs` groups every variant that parses +
sema-checks but fails at codegen today. Each returns
`CodegenError::Unsupported { feature: "…" }`:

- `range_binary` — `0..N` / `0..=N` outside a for-of head. Needs
  stdlib `Range<T>` as a value type.
- `async_block` — block-level async lowering (spawn + await are
  implemented in `concurrency/`).
- `lambda` — closure lowering + env capture.

Plus a few statement-level Unsupporteds in the `stmt/` dispatcher:
`TryResources`, `Unset`, `NestedItem`. Removing these restrictions
is tracked in `.claude/roadmap/remaining.md`.

The B-04 check in `calls::lower_llvm_call` returns
`CodegenError::Internal` when the callee is void but the HIR
expected a non-Unit return — a sema bug that should never happen
in a well-formed compile, but loud-fail instead of silently
synthesising a zero.

---

## 6. HIR → LLVM type mapping

`hir_codegen/types.rs::HirTypeMapper` handles the `HirType`
enum:

| HirType | LLVM |
|---|---|
| `I8` / `I16` / `I32` / `I64` | `i8` / `i16` / `i32` / `i64` |
| `F32` / `F64` | `float` / `double` |
| `Bool` | `i1` |
| `Char` | `i32` (Unicode codepoint) |
| `Unit` | `i8` (placeholder — see §7) |
| `String` | `ptr` (opaque; runtime carries the struct) |
| `HeapOwned<T>` / `HeapShared<T>` / `ArenaRef<T>` / `Borrow<T>` | `ptr` |
| `Array { elem, size: Static(n) }` | `[n x elem]` |
| `Array { elem, size: Dynamic }` | `ptr` (heap-backed) |
| `Tuple(ts)` | anonymous struct |
| `User(TypeId)` | registered struct type |
| `Function(sig)` | function pointer |
| `Nullable<T>` | same as `T` (null = 0-bits) |
| `Range<T>` | Unsupported today (see §5) |

User struct types are declared in pass 0 (`decl_types::declare_all`)
in topological order so field references resolve.

---

## 7. Labels & naming centralisation

Every LLVM label comes from `crates/axle_codegen/src/labels.rs`:

```rust
pub const LL_ENTRY_BB: &str = "entry";
pub const LL_IF_THEN: &str = "if.then";
pub const LL_WHILE_HEADER: &str = "while.header";
pub const LL_HEAP_ALLOC: &str = "heap.alloc";
// … 60+ constants …

pub fn ll_field_gep(i: u32) -> String { format!("f.{}", i) }
pub fn ll_string_global(id: u32) -> String { format!(".str.{}", id) }
pub fn ll_tuple_field(i: usize) -> String { format!("t.{}", i) }
// … factories for indexed labels …
```

`grep -rn 'format!(".str.' crates/axle_codegen/src` returns zero
matches outside `labels.rs` itself.

Symbol names (runtime FFI) live in `axle_common::abi::fn_name`
and `symbol`, resolved through `AbiResolver` so the stdlib build
can override internal roles.

Function / class naming (`ClassName::method`, `ClassName::__ctor`,
`ClassName::__dtor`) goes through `axle_hir::naming::{qualify,
ctor_of, dtor_of, llvm_name, SELF_PARAM_NAME}`.

---

## 8. State carriers

The carrier was split in two so per-function lowering doesn't
fight the borrow checker over module-level data:

```rust
// crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs

pub(crate) struct ModuleCg<'ctx> {
    pub(crate) context: &'ctx Context,
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: Builder<'ctx>,
    pub(crate) type_mapper: HirTypeMapper<'ctx>,

    pub(crate) functions: Vec<FunctionValue<'ctx>>,
    pub(crate) constructors: HashMap<u32, usize>,
    pub(crate) class_bases: HashMap<u32, Option<u32>>,
    pub(crate) class_by_name: HashMap<String, u32>,
    pub(crate) strings: Vec<String>,
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
}

pub(crate) struct ProgramCodegen<'ctx, 'hir> {
    pub(crate) module_cg: ModuleCg<'ctx>,
    pub(crate) hir: &'hir HirProgram,
    pub(crate) state: EmitState<'ctx>,    // per-function (see below)
    pub(crate) stdlib_meta: StdlibMetadata,
}

// crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs

pub(crate) struct EmitState<'ctx> {
    pub(crate) current_class: Option<u32>,
    pub(crate) current_this: Option<u32>,
    pub(crate) locals: HashMap<u32, slot::LocalSlot<'ctx>>,
    pub(crate) params: HashMap<u32, slot::ParamSlot<'ctx>>,
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    pub(crate) defer_stack: Vec<Vec<HirStmt>>,
    pub(crate) try_catch_stack: Vec<TryScope<'ctx>>,
    pub(crate) function_uses_arena: bool,
    pub(crate) cleanup_stack: Vec<Vec<Cleanup<'ctx>>>,
    pub(crate) local_load_cache: HashMap<u32, BasicValueEnum<'ctx>>,
    // … plus per-block GEP / heap-pointer caches.
}
```

Small helper methods:

- `zero_of(ty)` — zero / null constant for any `BasicTypeEnum`.
- `as_ptr_or_spill(val, label)` — ensures the value is a pointer,
  spilling into a fresh alloca otherwise.
- `emit_memset_zero(ptr, st)` — store-const-zero pattern.
- `current_block_is_terminated()` — used before emitting
  fall-through branches.
- `current_function()` — `FunctionValue` of the enclosing body.
- `if_live(|cg| …)` — skip the closure when the current block is
  already terminated.
- `resolve_function(id)` / `resolve_method(class, method)` —
  bounds-checked id → `FunctionValue` lookup (no mirror table;
  methods come from `cg.hir.types[class].methods` directly).
- `declare_runtime_fn(symbol, fn_ty)` — idempotent
  `module.get_function().or(add_function)`.
- `flush_pending_defers()` — LIFO-emit the current frame's deferred
  statements before a `return` / default terminator.

---

## 9. Binary output

`compile_hir_to_binary` goes through `binary::module_to_binary`:

1. `Module::print_to_string()` optional (debug only).
2. `TargetMachine::write_to_file(module, FileType::Object, tmp_path)`.
3. Spawn `lld-link` (Windows MSVC) or `ld.lld` (ELF / Mach-O)
   with the embedded `axle_stdlib` static lib + the object file.

The target triple comes from `TargetMachine::get_default_triple()`
unless the caller set `.with_target(TargetSpec { arch, platform })`.
The `axle_cli` `--emit-*` flags tee out IR / bitcode / asm at
each stage for inspection.

---

## 10. Invariants

1. **Every dispatcher is exhaustive.** No wildcard match arms on
   `HirExprKind` / `HirStmtKind` / `HirCallTarget`. A new variant
   breaks the build in every relevant file until handled.
2. **Only HIR, no AST.** `axle_codegen` has zero `axle_ast`
   dependency. Anything the codegen needs must be captured in the
   HIR.
3. **No silent fallbacks.** Variants that don't have real
   lowering return `CodegenError::Unsupported` with a specific
   feature string. `range_binary` / `lambda` / `async_block`
   explicitly fail via `stubs.rs`. `lower_llvm_call` on a void
   callee with non-Unit expected type returns
   `CodegenError::Internal`.
4. **All LLVM labels come from `labels.rs`.** `format!("foo.{}", i)`
   inline is a regression — use or add a factory.
5. **All runtime FFI symbols come from `axle_common::abi`** via
   `AbiResolver`. No raw `"axle_arena_allocate"` string literals
   outside the ABI module.
6. **All runtime calls go through `RuntimeCall`.** The
   "lookup-or-declare + build_call" pattern is consolidated; ad-hoc
   copies are a regression.
