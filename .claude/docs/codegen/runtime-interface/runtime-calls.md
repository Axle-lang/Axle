# RuntimeCall builder

`hir_codegen/runtime/call_builder.rs::RuntimeCall` — single entry point for calling runtime fns.

## The pattern

Before `RuntimeCall`, every site wanting to call a runtime fn had to:
1. `declare` the fn if not yet seen
2. Look up the `FunctionValue`
3. Emit the call
4. Attach attributes (`nounwind`, `noalias`, etc.)

This was duplicated everywhere. `RuntimeCall` consolidates:

```rust
RuntimeCall::new(cg, "axle_arena_allocate")
    .with_arg(size_value)
    .call_returning_ptr()
```

## API

```rust
impl<'ctx, 'hir> RuntimeCall<'ctx, 'hir> {
    pub fn new(cg: &mut ProgramCodegen<'ctx, 'hir>, name: &str) -> Self;

    pub fn with_arg(self, v: BasicValueEnum<'ctx>) -> Self;
    pub fn with_args(self, vs: &[BasicValueEnum<'ctx>]) -> Self;

    pub fn call(self) -> CallSiteValue<'ctx>;
    pub fn call_returning_ptr(self) -> PointerValue<'ctx>;
    pub fn call_returning_int(self) -> IntValue<'ctx>;
    pub fn call_returning_void(self);
}
```

## Idempotent declaration

`declare_runtime_fn` is idempotent — if the fn is already declared in the module, returns the existing `FunctionValue`. Otherwise declares with:
- Signature from `axle_common::abi::*`
- Attributes from [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md)

## Centralisation invariant

No site should call `ctx.module.add_function("axle_...", ...)` directly. Everything goes through `RuntimeCall::new(...)`. `tools/check_no_inline_abi_symbol.sh` rejects any `"__axle_*"` string literal outside `axle_common::abi`, which forces every runtime declaration through the typed table.

## See also

- [`ffi-resolver.md`](ffi-resolver.md) — resolution of stdlib symbols (non-runtime)
- [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md) — attached attrs
- [`synchronized.md`](synchronized.md) — synchronized blocks lowering via RuntimeCall
