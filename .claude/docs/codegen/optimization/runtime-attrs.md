# Runtime attrs — catalog for runtime fns

`hir_codegen/optimization/runtime_attrs.rs` — table of pre-defined LLVM attributes for each runtime fn declaration.

## Why a separate catalog

Runtime fns (`axle_arena_allocate`, `__axle_runtime_huge_alloc`, `axle_shared_alloc`, `axle_throw`, `axle_mutex_lock`, etc.) have **fixed, known** semantics. No need to infer via sema analyses — we hardcode.

## Example

```rust
fn runtime_attrs_for(name: &str) -> &[FnAttr] {
    match name {
        "axle_arena_allocate" => &[
            FnAttr::Nounwind,
            FnAttr::NoFree,
            FnAttr::WillReturn,
            FnAttr::Memory(MemoryEffect::Write),
            ReturnAttr::NoAlias,
        ],
        "__axle_runtime_huge_alloc" => &[
            FnAttr::Nounwind, FnAttr::NoFree, FnAttr::WillReturn,
            FnAttr::Memory(MemoryEffect::None),
            ReturnAttr::NoAlias,
        ],
        "axle_shared_alloc" => &[
            FnAttr::Nounwind, FnAttr::WillReturn,
            ReturnAttr::NoAlias,
            ReturnAttr::Dereferenceable(16),
        ],
        "axle_throw" => &[FnAttr::NoReturn, FnAttr::Cold],
        // ...
    }
}
```

## Benefit

With `noalias` + `dereferenceable` on `axle_shared_alloc`'s return, LLVM proves two freshly-allocated objects don't alias. Critical for vectorisation and inter-allocation CSE.

## Extensibility

Adding a new runtime fn → add an entry. Attrs are auto-attached at declaration time via `RuntimeCall::declare_runtime_fn`.

## See also

- [`overview.md`](overview.md)
- [`attrs-fn.md`](attrs-fn.md)
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
