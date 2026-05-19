# Runtime attrs — catalog for runtime fns

`hir_codegen/optimization/attrs/runtime_attrs.rs` — table of pre-defined LLVM attributes for each runtime fn declaration. The table is internal; callers reach it through `apply_runtime_purity_attrs(ctx, symbol, fn_val)` (the helper invoked by `declare_runtime_fn`).

## Why a separate catalog

Runtime fns (`axle_arena_allocate`, `__axle_runtime_huge_alloc`, `axle_shared_alloc`, `axle_throw`, `axle_mutex_lock`, etc.) have **fixed, known** semantics. No need to infer via sema analyses — we hardcode.

## Shape

There is no public `FnAttr` / `ReturnAttr` enum — the module builds
inkwell `Attribute` values directly and attaches them to the
`FunctionValue` (or its return slot) via the inkwell API:

```rust
// optimization/attrs/runtime_attrs.rs (sketch)
pub(crate) fn apply_runtime_purity_attrs(
    ctx: &Context,
    symbol: &str,
    f: FunctionValue<'_>,
) {
    match symbol {
        s if s == symbol::ARENA_ALLOCATE => {
            attach_fn_attr(ctx, f, "nounwind");
            attach_fn_attr(ctx, f, "willreturn");
            attach_fn_attr(ctx, f, "memory(write)");
            attach_ret_attr(ctx, f, "noalias");
        }
        s if s == symbol::THROW => {
            attach_fn_attr(ctx, f, "noreturn");
            attach_fn_attr(ctx, f, "cold");
        }
        // ...
    }
}
```

The symbol literals come from `axle_common::abi::symbol::*` — never
hand-typed at the call site.

## Benefit

With `noalias` + `dereferenceable` on `axle_shared_alloc`'s return, LLVM proves two freshly-allocated objects don't alias. Critical for vectorisation and inter-allocation CSE.

## Extensibility

Adding a new runtime fn → add an entry to `apply_runtime_purity_attrs`. Attrs are auto-attached at declaration time by `ProgramCodegen::declare_runtime_fn`, which is the only path used by `RuntimeCall` and the panic / guard helpers.

## See also

- [`overview.md`](overview.md)
- [`attrs-fn.md`](attrs-fn.md)
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
