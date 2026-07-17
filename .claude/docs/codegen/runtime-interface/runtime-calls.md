# `RuntimeCall` builder

`hir_codegen/runtime/call_builder.rs::RuntimeCall` — fluent single
entry point for emitting runtime-function calls.

## The pattern

Emitting a runtime-function call is four steps:

1. `declare` the fn if not yet seen
2. Look up the `FunctionValue`
3. Build the call site
4. Unwrap the `Option<BasicValueEnum>` (or assert it's `None` for void)

`RuntimeCall` consolidates all four behind a fluent API so no site
open-codes them.

## API

```rust
pub(crate) enum RuntimeReturn<'ctx> {
    Void,
    Basic(BasicTypeEnum<'ctx>),
}

impl<'cg, 'ctx, 'hir> RuntimeCall<'cg, 'ctx, 'hir> {
    pub fn new(
        cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
        symbol: &'cg str,
        ret: RuntimeReturn<'ctx>,
    ) -> Self;

    // Argument shapes
    pub fn arg(self, value: BasicMetadataValueEnum<'ctx>,
                     ty:    BasicMetadataTypeEnum<'ctx>) -> Self;
    pub fn arg_ptr(self, ptr: PointerValue<'ctx>)        -> Self;
    pub fn arg_int(self, v:   IntValue<'ctx>)            -> Self;

    // Terminal builders
    pub fn build(self, label: &str)
        -> Result<Option<BasicValueEnum<'ctx>>, CodegenError>;
    pub fn build_basic(self, label: &str)
        -> Result<BasicValueEnum<'ctx>, CodegenError>;
}
```

Typical call:

```rust
RuntimeCall::new(cg, symbol::ARENA_ALLOCATE,
                 RuntimeReturn::Basic(ptr_ty.as_basic_type_enum()))
    .arg_int(size_value)
    .build_basic(labels::LL_ARENA_ALLOC)?;
```

For void:

```rust
RuntimeCall::new(cg, symbol::PANIC_MSG, RuntimeReturn::Void)
    .arg_ptr(msg_ptr)
    .build(label)?;
```

`build` returns `Result<Option<_>, _>` so the caller can pattern-match
both void and value-returning variants. `build_basic` is the
convenience wrapper for `RuntimeReturn::Basic` — it folds the
"value must be present" `ok_or_else` boilerplate and embeds the symbol
name in the diagnostic.

The typed shortcuts (`arg_ptr`, `arg_int`) cover the only argument
shapes the runtime ABI uses today. `arg` is the escape hatch for
unusual signatures — no `arg_float` / `arg_struct` exists because no
runtime primitive needs them.

## Sibling helpers in the same module

| Helper | Purpose |
|---|---|
| `emit_panic_msg(cg, msg, label)` | `axle_panic_msg(c_string); unreachable;` — used by codegen-synthesised guards (array-size, signed-div overflow) where no user exception is in flight |
| `emit_runtime_guard(cg, bad_i1, panic_label, ok_label, abort_label, msg)` | `if bad { axle_panic_msg(msg); unreachable; }` + reposition builder at the OK continuation. |
| `emit_oob_guard(cg, bad_i1, index, len, panic_label, ok_label, call_label)` | `if bad { axle_panic_oob(index, len); unreachable; }` + reposition builder at the OK continuation — the `arr[i]` array-bounds trap, naming the offending index + length. |

Both guard helpers share the `emit_guard_with` skeleton, which attaches
the `RuntimeErrorGuard` branch-weight profile (so LLVM keeps the panic
block off the hot path) and the `@llvm.assume(!bad)` on the OK
continuation.

## Idempotent declaration

`ProgramCodegen::declare_runtime_fn(symbol, fn_ty)` is idempotent —
returns the existing `FunctionValue` if the module already binds the
symbol, otherwise `module.add_function(symbol, fn_ty, None)` followed
by `apply_runtime_purity_attrs` from
[`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md).
Bypasses `ModuleCg::declare_function` (and its freeze assert) by
design — runtime externs are addressed by symbol name, never by
`FunctionId`.

The cache-hit path is **type-checked**: it compares the cached
function's type against the requested `fn_ty` and returns
`Err(internal_err(msg::runtime_signature_conflict(…)))` when they
diverge. Dedup is by *name*, so without this guard a second site
requesting a different C-ABI signature (arg count / arg types /
return type) would silently receive the first declaration's
`FunctionValue` and build its call against the wrong signature — a
codegen↔runtime drift that corrupts the IR with no diagnostic. The
signature is therefore the SSOT for the runtime symbol's *shape*,
mirroring `axle_common::abi::*` for its *name*. Every caller
propagates the `Result` via `?`.

## Centralisation invariant

No site calls `cg.mcg.module.add_function("axle_…", …)` directly.
Every runtime declaration funnels through `RuntimeCall::new(...)` (or
the two sibling helpers above). `tools/watchdogs/check_no_inline_abi_symbol.sh`
rejects any `"axle_*"` / `"__axle_*"` string literal outside
`axle_common::abi::symbol`, which forces every site to import the
typed constant.

## See also

- [`ffi-resolver.md`](ffi-resolver.md) — resolution of stdlib symbols (non-runtime)
- [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md) — attached attributes
- [`synchronized.md`](synchronized.md) — synchronized blocks lowering via RuntimeCall
