# Exit chain: what runs when a function or block leaves

**What.** The ordered cleanup a function runs at each way out: a `return`, the end of
the body, a `throw` that leaves the frame. It is the place where the releases a block
owes meet the codegen-owned steps of the exit.

**Why.** Every exit edge must release what is live, in an order that respects what
each release reads. The order is one list, so a site cannot forget a step or
reorder two of them.

**How to read it.** Sema has already placed the scope releases and the deferred
bodies as HIR statements ahead of the terminator (`hir_passes::memory::drop_insertion`).

Codegen then runs the steps that have no HIR form: unlocks, frees of library
buffers, the arena rewind. Codegen's single funnel is `ProgramCodegen::emit_function_exit`
for clean exits, and `cleanup::steps::emit` for both clean and unwind exits.

Related: [`destructors.md`](destructors.md) (index), [`defer.md`](defer.md),
[`propagated-exception.md`](propagated-exception.md) (the unwind exit).

## The chain

```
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

The returned expression is evaluated after the scope releases run. An owning local
the value reads cannot be freed first, or the value would read freed storage.
`drop_insertion`'s `Return` handler (`walk/return_exit.rs`) resolves this in three
cases:

| Case | Example | What is freed | Why |
|---|---|---|---|
| a scalar (POD) value reading an owning local | `return buf.length` | the scalar is hoisted into a temp; every owning local is freed; the temp is returned | a scalar cannot alias freed storage |
| a non-POD value reading a local that does **not** alias it: a scratch passed as a borrowed argument to a callee proven to mint its own buffer (an `OwnedStringProducers` callee such as `bytesToString`, which copies the bytes) | `return bytesToString(buffer, n)` | the result is hoisted into a temp; every owning local the result does not keep is freed (`ExitRetention::locals_kept_by`); the temp is returned | the result reaches no operand's storage, so `buffer` is freeable; without this the scratch leaks on every call |
| otherwise: the read may alias the result | `return buffer` | the free is skipped for the locals the value reads; the value is returned directly | freeing could return a dangling pointer |

"Reads a local" includes a read through a net-zero `Shared<T>` alias (`let alias = cur;`,
read once as a projection receiver). The alias owes no release, but the value it
projects lives in the object `cur` releases.

Returning a field of the alias therefore
hoists the value into a temp ahead of the source's decrement. The block-tail exit
does the same.

It also includes a read through a borrow alias of the owner (`bindings::borrow_alias`):
`let p = bufferPtr(store); return stringFromBytesRaw(p as ptr, n);` reads `store`
through `p`. The question "does a freeable scratch hide in the value" and the set of
locals the exit spares close over the same relation, so `store` is seen as read, the
value is hoisted, and `store` is released after it. The block-tail exit asks it the
same way.

Guard: `tests/samples/compile_pass/memory/net_zero_alias_projection_returned.axle`.

## Arena objects: a registration, not a walk

A rewind is a bulk free. The arena keeps no record of what lived in its chunks, so
the memory itself cannot run a destructor. What runs instead is a registration made
at allocation.

When `hir_passes::memory::escape::arena` promotes a class whose finalization is not
`Trivial`, the allocation site pushes `(ptr, destructor)` onto the arena's finalizer
list (`axle_arena_push_finalizer`).

The rewind drains that list LIFO down to the
frame's mark before the chunks are reclaimed. The drain collects the list before it
runs any destructor, so a destructor that allocates in the arena does not re-enter
the borrow.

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
