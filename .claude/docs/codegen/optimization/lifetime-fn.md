# Lifetime intrinsics — function-scope

**What.** `hir_codegen/optimization/intrinsics/lifetime.rs` emits `@llvm.lifetime.start.p0` / `@llvm.lifetime.end.p0` around the stack slots codegen allocates.

**Why.** The markers tell LLVM when a slot's bytes are live, so the backend's stack colouring can share one slot between values whose lifetimes do not overlap.

**How.** Every stack slot is registered when it is allocated. The entry block gets `start` after the alloca, and each clean exit gets `end`.

```text
ProgramCodegen::entry_slot(ty)                       emit_function_exit(reason)
--------------------------------                     -----------------------------------
alloca in entry block                                finally bodies, cleanup chain, arena rewind
  |                                                    |
  +-- runs_ir_pipeline()? no (-O0) -> stop             v
  +-- emit lifetime.start(size, slot)                 for each registered slot:
  +-- push LifetimeSlot onto scope stack ---------->    emit lifetime.end(size, slot)
                                                       then the terminator
```

## Format

```llvm
%slot = alloca %T, align <N>
call void @llvm.lifetime.start.p0(i64 <size>, ptr %slot)
; ... uses of %slot ...
call void @llvm.lifetime.end.p0(i64 <size>, ptr %slot)
```

Both markers are declared through the one shared helper
`declare_lifetime_intrinsic`, which goes through the kernel's
`module::get_or_declare_fn` with the signature `void(i64, ptr)`. The names
come from `labels::LL_INTR_LIFETIME_START` / `LL_INTR_LIFETIME_END`, so the
intrinsic name lives once in `labels/`. `emit_start` / `emit_end` return the
kernel's `IrResult`: a declaration that drifted from `void(i64, ptr)`, or a
block that takes no call, propagates to the caller.

The `<size>` operand is the **exact ABI byte-size** of the allocation, not a
`-1` whole-object sentinel. The unit test `emit_start_end_uses_exact_abi_size`
(in `intrinsics/lifetime.rs`) asserts that an `i32` slot yields `i64 4` and
that the IR carries no `i64 -1`.

## Fact table

| Marker | Emitted on | Licensing fact | Stamped by | Read by |
|---|---|---|---|---|
| `llvm.lifetime.start` | the entry-block alloca of a slot, at `-O1` and above | the slot's address does not escape the frame (an escaping alloca is never registered) | sema escape analysis, whose verdict rides on the allocation node as `AllocEscape` | `ProgramCodegen::entry_slot` (`alloc/stack.rs`) |
| `llvm.lifetime.end` | each clean function exit, for every registered slot | the same registration, drained on exit | the same | `emit_function_exit` (`exit/clean.rs`), reached by `ExitReason::Return` and `ExitReason::TailExpr` |
| the size operand | both markers | the exact ABI byte size of the allocated type | codegen, from the ABI layout oracle | `intrinsics/lifetime.rs::emit_marker` |
| (no marker) | every slot at `-O0` | `OptLevel::runs_ir_pipeline` is false: stack colouring does not run | the optimisation level | `entry_slot` returns before building the marker |

## Granularity

**Function-scope.** `start` is emitted right after the alloca in the entry
block. `end` is emitted only on the **clean-exit** chain, from
`emit_function_exit` in `exit/clean.rs` (reached by `Return` and `TailExpr`).
Throw and `unreachable` paths skip the `end` marker: they are terminators LLVM
already treats as an escape, so an extra `lifetime.end` would be redundant
(see the `//!` of `intrinsics/lifetime.rs`).

Lexical scope is **not** built. A binding's `start` is not placed at its block
entry, and its `end` is not placed at its block exit. Every marker spans the
whole function. See the Limits / Uncabled section below.

## Invariant — no escaping alloca is registered

Only an alloca whose address does **not** escape the frame is registered with
the per-function tracker (`entry_slot` pushes it onto
`scopes.lifetime_slots`; every clean exit drains the list and emits a matching
`end`). The guarantee is sema's escape analysis, which routes any escaping
value to a non-stack tier before codegen. A `lifetime.end` on a slot whose
address has escaped — returned, or stored into a live heap object — would make
every later access UB, so such a slot must never be registered.

## Limitation — function-scope, not lexical

A `for { let tmp = … }` allocates `tmp` in the entry block (the LLVM idiom) and
its `end` lands at the function end rather than the closing `}`, so the colourer
cannot reuse the slot for a sibling scope. Tightening this needs a HIR-side
scope tracker (see the Limits / Uncabled section below).

## Gain

At `-O0`: none. The machine code generator's stack colouring does not run, so
`entry_slot` returns before the marker is built: it registers nothing and emits
neither marker. The gate is `OptLevel::runs_ir_pipeline`. The IR-shape test
`crates/6-tools/axle_cli/tests/integration/lifetime_marker_floor_ir.rs` pins this. At `-O1` and above the frame shrinks on
functions with many short-lived bindings.

A marker on a scalar slot that `mem2reg` promotes is dead weight at `-O1+`.
`entry_slot` has no local in hand to read a stamped slot class from, so it
cannot skip those slots without re-deriving the fact in codegen.

## See also

- [`../lowering/memory.md`](../lowering/memory.md) — where allocas are emitted
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md) — why stack
- [`overview.md`](overview.md) — full optimization catalogue

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Lexical-scope lifetime markers (`start` at a binding's block entry, `end` at its block exit) | not built; every marker is function-scope | a HIR-side scope tracker in sema that stamps each binding's scope, read by the `intrinsics/lifetime.rs` emitters in place of the entry block |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The `AllocEscape` verdict is read by `ProgramCodegen::entry_slot` | `entry_slot` reads no escape stamp; it registers every alloca it is handed, so the no-escape rule rests on its callers | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/stack.rs` (`entry_slot`), `crates/2-sema/axle_sema/src/hir_passes/memory/escape/stamp.rs` (`EscapeStamper`) |
