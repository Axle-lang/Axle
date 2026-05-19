# Lifetime intrinsics — function-scope

`hir_codegen/optimization/intrinsics/lifetime.rs` — emits `@llvm.lifetime.start.p0` / `@llvm.lifetime.end.p0` around `alloca`s.

## Format

```llvm
%slot = alloca %T, align <N>
call void @llvm.lifetime.start.p0(i64 <size>, ptr %slot)
; ... uses of %slot ...
call void @llvm.lifetime.end.p0(i64 <size>, ptr %slot)
```

## Granularity

**Function-scope** today: `start` is emitted right after the alloca in the entry block, `end` is emitted right before each `ret` / `unreachable`.

**Lexical-scope** (roadmap): emit `start` on block entry where the binding appears, `end` on block exit. Lets LLVM **stack-color** (reuse the slot for vars that don't overlap in time).

## Gain

At `-O0`: none (LLVM doesn't do stack-coloring).
At `-O2+`: 5-15% stack frame size reduction on functions with many short-lived bindings.

## See also

- [`../lowering/memory.md`](../lowering/memory.md) — where allocas are emitted
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md) — why stack
- [`overview.md`](overview.md) — full optimization catalog
