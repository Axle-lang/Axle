# Codegen — HIR → LLVM IR → binary

Codegen consumes `HirProgram` (produced by sema) and emits LLVM IR, which becomes an object file via `TargetMachine`, which becomes an executable via `lld`.

## Public surface

`Compiler` (in `compiler.rs`) is the only entry point. Four method families:

```rust
Compiler::new(module_name).with_target(spec)
    .compile_hir_to_ir_str(&hir)     -> String        // LLVM IR text
    .compile_hir_to_bitcode(&hir)    -> Vec<u8>       // LLVM bitcode
    .compile_hir_to_binary(&hir, &path) -> ()         // Native binary
    .link_with_stdlib(user, stdlib)  -> Vec<u8>       // Merged bitcode
```

Each method returns `Result<_, Vec<CodegenError>>`. `CodegenError` covers `Internal` / `Unsupported { feature }` / `LlvmError` / `BuilderError`.

## Layer

L3. Depends on `axle_common` + `axle_hir` **only** (R-06). Zero `axle_ast`, zero `axle_sema`, zero `axle_parser`, zero `axle_lexer`.

## Status

HIR-only. The legacy AST codegen and its `TypedProgram` wrapper were retired in full; no fallback path.

## Navigation

- [`pipeline/`](pipeline/) — 3-pass orchestration + state carriers + dispatch
- [`types/`](types/) — type mapping, naming, labels
- [`lowering/`](lowering/) — control-flow, loops, memory, exceptions, concurrency
- [`optimization/`](optimization/) — attrs-fn, attrs-param, metadata, lifetime
- [`runtime-interface/`](runtime-interface/) — RuntimeCall builder, ffi-resolver, synchronized
- [`binary/`](binary/) — target-spec, object emit, linker, lib lookup

## Invariants

1. **All dispatchers exhaustive.** No wildcard on `HirExprKind` / `HirStmtKind` / `HirCallTarget`.
2. **HIR only.** No AST fallback.
3. **No silent fallback.** Variants without lowering → `CodegenError::Unsupported`.
4. **All LLVM labels from `labels.rs`.**
5. **All runtime symbols from `axle_common::abi`.**
6. **All runtime calls through `RuntimeCall`.**
7. **All allocations through `HirAllocBuilder`.**
8. **Per-loop metadata attached at the latch branch**, never elsewhere.

## IR-shape policies

- **Zero-offset GEPs are elided.** A struct-field access at offset 0 emits no `getelementptr` instruction.
- **Zero-sized `memset` is elided.** Initialisation of empty structs / zero-length arrays produces no call.
- **Ternary phi is skipped when both arms produce the same SSA value.** The phi degenerates to the shared value.
- **Function-signature lowering** — `effective_return_type` returns `Cow<HirType>` (no clone on the cached path); `function_type` takes `&[&HirType]` (no per-call `Vec`).
- **`BlockCaches`** HashMaps are pre-sized at the entry of each function.
- **`RuntimeCall::build_basic`** returns `Result<BasicValueEnum>` directly, with no intermediate `match` on call kind.

## See also

- [`../overview/pipeline.md`](../overview/pipeline.md) — codegen's place
- [`../sema/`](../sema/) — the HIR producer
- [`../memory/runtime/allocator-routing.md`](../memory/runtime/allocator-routing.md) — how codegen routes allocs
