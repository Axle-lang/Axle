# Pre-passes — preregister + lower_declarations

Three sequential walkers over the AST, before any body is fully lowered. Avoids declaration-order constraints — a fn may call another defined below, an interface impl may precede the interface.

## The 3 passes

| Pass | Role |
|---|---|
| `preregister_ids` | Allocate `TypeId` for each struct/class/interface/enum/alias and `FunctionId` for each fn (incl. mangled class methods). Bodies untouched. |
| `preregister_signatures` | Resolve parameter / return types so call-site type checks have signatures available before bodies are walked. |
| `lower_declarations` | Walks bodies. Builds `HirFunction` / `HirType` payloads in the reserved slots. |

## `freeze()` after `lower_declarations`

```rust
ctx.naming.ids.freeze()
```

Locks the name → id tables. Every typed setter on `IdTable` asserts `assert_unfrozen` so transforms can't accidentally mint a new id codegen wouldn't recognise.

## Source

- `crates/axle_sema/src/hir_builder/passes/preregister_ids.rs`
- `crates/axle_sema/src/hir_builder/passes/preregister_signatures.rs`
- `crates/axle_sema/src/hir_builder/passes/lower_declarations.rs`

## See also

- [`overview.md`](overview.md) — full orchestration
- [`../lowering/lower-ctx.md`](../lowering/lower-ctx.md) — LowerCtx state during the walk
- [`../lowering/type-resolution.md`](../lowering/type-resolution.md) — IdTable lookup
