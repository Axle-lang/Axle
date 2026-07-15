# Lifetime intrinsics — function-scope

`hir_codegen/optimization/intrinsics/lifetime.rs` — emits `@llvm.lifetime.start.p0` / `@llvm.lifetime.end.p0` around `alloca`s.

## Format

```llvm
%slot = alloca %T, align <N>
call void @llvm.lifetime.start.p0(i64 <size>, ptr %slot)
; ... uses of %slot ...
call void @llvm.lifetime.end.p0(i64 <size>, ptr %slot)
```

Both markers are declared through the one shared helper
`declare_lifetime_intrinsic(context, module, name)` (memoised on
`module.get_function`), called with `INTR_LIFETIME_START` /
`INTR_LIFETIME_END`. Those two spellings are aliases of
`labels::LL_INTR_LIFETIME_START` / `LL_INTR_LIFETIME_END` — the
intrinsic name lives once in `labels.rs`, not as a per-module literal.

The `<size>` operand is the **exact ABI byte-size** of the allocation, not
a `-1` whole-object sentinel — a regression-locked invariant
(`lifetime.rs`'s `emit_start_end_uses_exact_abi_size` test asserts the IR
carries no `i64 -1`).

## Granularity

**Function-scope** today: `start` is emitted right after the alloca in the
entry block; `end` is emitted only on the **clean-exit** chain
(`emit_function_exit` → `Return` / `TailExpr`, `exit.rs`). Throw and
`unreachable` paths **skip** the `end` marker: they are terminators LLVM
already treats as an escape, so an extra `lifetime.end` would be redundant
(`lifetime.rs` module doc).

**Lexical-scope** (roadmap): emit `start` on block entry where the binding appears, `end` on block exit. Lets LLVM **stack-color** (reuse the slot for vars that don't overlap in time).

## Gain

At `-O0`: none (LLVM doesn't do stack-coloring).
At `-O2+`: 5-15% stack frame size reduction on functions with many short-lived bindings.

## See also

- [`../lowering/memory.md`](../lowering/memory.md) — where allocas are emitted
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md) — why stack
- [`overview.md`](overview.md) — full optimization catalog
