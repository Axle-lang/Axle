# Exit chain: what runs when a function or block leaves

**What.** The ordered cleanup a function runs at each way out: a `return`, the end of
the body, a `throw` that leaves the frame. It is the place where the releases a block
owes meet the codegen-owned steps of the exit.

**Why.** Every exit edge must release what is live, in an order that respects what
each release reads. The order is one list, so a site cannot forget a step or
reorder two of them.

**How to read it.** Sema places the scope releases and deferred bodies as HIR ahead of the terminator (`drop_insertion`); codegen then runs the steps with no HIR form (unlocks, library-buffer frees, the arena rewind).

## In the code

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Releases placed before a `return` | `2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/return_exit.rs` | the `Return` handler |
| Clean exit funnel | `3-codegen/axle_codegen_lowering/src/exit/clean.rs` | `ProgramCodegen::emit_function_exit` |
| Ordered codegen steps | `3-codegen/axle_codegen_lowering/src/ctx/cleanup/steps.rs` | `emit`, `is_empty` |
| Leaving a `try` | `3-codegen/axle_codegen_lowering/src/exceptions/leave_try.rs` | `LeaveTry` |

Related: [`destructors.md`](destructors.md) (index), [`defer.md`](defer.md),
[`propagated-exception.md`](propagated-exception.md) (the unwind exit).

## The chain

```text
return / tail value / fall-through of the body
        │
        ▼
  HIR, placed by sema before the terminator:
      scope releases of this frame's locals   (drop_insertion, LIFO with defers)
      deferred bodies                          (defer, interleaved with the releases)
      LeaveTry { finally, then the rest }      (one per try the exit crosses)
        │
        ▼
  codegen, emit_function_exit (exit/clean.rs):
      1. cleanup::steps::emit, in this order:
           emit_pending_cleanups               synchronized unlocks, MutexDestroy
           emit_owned_ffi_string_frees         libc buffers behind AxleStrings
           emit_caught_exception_frees         objects of the handlers being left (floor 0)
           emit_arena_rewind_if_used           rewind to the frame's mark
      2. profiler exit hook                    empty outside profiling builds
      3. alloca lifetime end, per slot
      4. terminator: ret v | ret void | __axle_exit(code) in main
```

An unwind exit (a `throw` or a propagated exception) runs the same
`cleanup::steps::emit` list. It differs in how it leaves: it branches to the
dispatch of an enclosing `try`, or propagates out of the frame. See
[`unwind-floor.md`](unwind-floor.md) and [`propagated-exception.md`](propagated-exception.md).

`steps::is_empty` folds the same list, so a caller that predicts whether the chain
emits anything cannot disagree with the emission.

### Who owns each step

| Step | What runs | Emitted by |
|---|---|---|
| `emit_pending_cleanups` | `synchronized` unlock and `MutexDestroy` for each open frame | codegen, [`synchronized`](../../codegen/runtime-interface/synchronized.md) |
| `emit_owned_ffi_string_frees` | `axle_string_free` of owned C-buffer strings | codegen |
| `emit_caught_exception_frees` | the object of each handler being left | codegen; floor 0 on a clean exit |
| `emit_arena_rewind_if_used` | `axle_arena_reset_to_mark` to the frame's mark, draining finalizers | codegen, [`../tiers/arena.md`](../tiers/arena.md) |
| scope releases, deferred bodies and the `finally` of each `try` crossed | HIR statements before the terminator | sema, `hir_passes::memory::drop_insertion` |

A `synchronized` block contributes to the chain only when its exclusion is
observable. A block sema proved vacuous (its monitor is a frame-local object nothing
else can name) emits no lock and pushes nothing.

Leaving a `try` runs the unlocks and the caught objects entered since it opened, ahead
of its `finally` (`exceptions/leave_try.rs`): a `synchronized` inside the `try` is
unlocked when the `finally` runs, as it is where the body completes.

`break` and `continue` follow the same chain, bounded to the frame of the enclosing
loop. A `defer drop p;` runs before a `synchronized` unlock that encloses it, because
the deferred body is HIR ahead of the chain.

## Freeing a scratch that the returned value reads

The returned expression is evaluated after the scope releases run, so an owning local it reads cannot be freed first. The `Return` handler (`walk/return_exit.rs`) resolves three cases:

| Case | Example | What is freed | Why |
|---|---|---|---|
| a scalar (POD) value reading an owning local | `return buf.length` | the scalar is hoisted into a temp; every owning local is freed; the temp is returned | a scalar cannot alias freed storage |
| a non-POD value reading a local it does **not** alias (a scratch lent to a callee that mints its own buffer) | `return bytesToString(buffer, n)` | result hoisted; every owning local it does not keep is freed (`ExitRetention::locals_kept_by`) | the result reaches no operand's storage; otherwise the scratch leaks on every call |
| otherwise: the read may alias the result | `return buffer` | the free is skipped for the locals the value reads; the value is returned directly | freeing could return a dangling pointer |

A callee that mints its own buffer is an `OwnedStringProducers` callee (`bytesToString` copies the bytes).

**"Reads a local" also covers aliases.** Both closures use the same relation, and the block-tail exit asks it the same way.

| Read through | Example | Effect |
|---|---|---|
| a net-zero `Shared<T>` alias | `let alias = cur;` read once as a projection receiver | the alias owes no release, so returning its field hoists the value ahead of the source's decrement |
| a borrow alias (`bindings::borrow_alias`) | `let p = bufferPtr(store); return stringFromBytesRaw(p as ptr, n);` | `store` is seen as read: the value is hoisted and `store` released after it |

Guard: `tests/samples/compile_pass/memory/net_zero_alias_projection_returned.axle`.

## Arena objects: a registration, not a walk

A rewind is a bulk free: the arena keeps no record of what lived in its chunks. What runs destructors instead is a registration made at allocation.

1. `hir_passes::memory::escape::arena` promotes a class whose finalization is not `Trivial`.
2. The allocation site pushes `(ptr, destructor)` onto the arena's finalizer list (`axle_arena_push_finalizer`).
3. The rewind drains the list LIFO down to the frame's mark before reclaiming chunks. It collects the list first, so a destructor that allocates in the arena does not re-enter the borrow.

The verdict is the class's `Finalization` (`axle_hir_core::verdict::class`):

| Verdict | Meaning | Promotion |
|---|---|---|
| `Trivial` | no destructor anywhere in the chain | promoted; nothing registered |
| `FieldRelease` | synthesised: releases owned fields and runs no user code | promoted; registered |
| `UserEffecting` | a `drop()` is reached through the chain | promoted; registered |

The verdict folds along the inheritance chain (`Finalization::join`), so `class B : A`
where `A` has a user `drop()` is `UserEffecting` even when `B`'s own destructor is
synthesised. A class whose verdict is `FieldRelease` or `UserEffecting` but which
names no destructor function stays on the heap: an internal disagreement, and
nothing would run the release. A `Trivial` class needs no destructor function.

See [`../tiers/arena.md`](../tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk)
for the tier side.

## See also

- [`destructors.md`](destructors.md): index.
- [`defer.md`](defer.md): the deferred bodies that sit ahead of the chain.
- [`../../codegen/lowering/scope-exit.md`](../../codegen/lowering/scope-exit.md): the codegen side of `emit_function_exit`.
- [`../../codegen/pipeline/overview.md`](../../codegen/pipeline/overview.md): where the exit sits in body emission.
