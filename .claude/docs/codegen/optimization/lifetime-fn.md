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
`module.get_function`), called with `labels::LL_INTR_LIFETIME_START` /
`LL_INTR_LIFETIME_END` — the intrinsic name lives once in `labels.rs`, not as a
per-module literal. `emit_start` / `emit_end` return the kernel's `IrResult`: a
declaration that drifted from `void(i64, ptr)`, or a block that takes no call,
propagates to the caller.

The `<size>` operand is the **exact ABI byte-size** of the allocation, not
a `-1` whole-object sentinel — a regression-locked invariant
(`lifetime.rs`'s `emit_start_end_uses_exact_abi_size` test asserts the IR
carries no `i64 -1`).

## Granularity

**Function-scope**: `start` is emitted right after the alloca in the
entry block; `end` is emitted only on the **clean-exit** chain
(`emit_function_exit` → `Return` / `TailExpr`, `exit/clean.rs`). Throw and
`unreachable` paths **skip** the `end` marker: they are terminators LLVM
already treats as an escape, so an extra `lifetime.end` would be redundant
(`lifetime.rs` module doc).

**Lexical-scope** (roadmap): emit `start` on block entry where the binding appears, `end` on block exit. Lets LLVM **stack-color** (reuse the slot for vars that don't overlap in time).

## Invariant — no escaping alloca is registered

Only an alloca whose address does **not** escape the frame is registered with
the per-function tracker (every `entry_slot` call registers one; every clean
exit emits a matching `end`). The guarantee is sema's escape analysis, which
routes any escaping value to a non-stack tier before codegen. A `lifetime.end`
on a slot whose address has escaped — returned, or stored into a live heap
object — would make every later access UB, so such a slot must never be
registered.

## Limitation — function-scope, not lexical

A `for { let tmp = … }` allocates `tmp` in the entry block (the LLVM idiom) and
its `end` lands at the function end rather than the closing `}`, so the colourer
cannot reuse the slot for a sibling scope. Tightening this needs a HIR-side
scope tracker — the lexical-scope item below.

## Gain

At `-O0`: none — the machine code generator's stack colouring does not run,
so `entry_slot` registers nothing and emits neither marker
(`OptLevel::runs_ir_pipeline` is the gate).
At `-O1+`: the frame shrinks on functions with many short-lived bindings.

A marker on a scalar slot that `mem2reg` promotes is dead weight at `-O1+`.
`entry_slot` has no local in hand to read a stamped slot class from, so it
cannot skip those slots without re-deriving the fact in codegen.

## See also

- [`../lowering/memory.md`](../lowering/memory.md) — where allocas are emitted
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md) — why stack
- [`overview.md`](overview.md) — full optimization catalogue
