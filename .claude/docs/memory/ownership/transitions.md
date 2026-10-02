# `own ↔ Shared<T>` transitions

The two ownership families do not silently cross : moving a value from a single-owner `own T` slot into a refcounted `Shared<T>` slot (or back) is an explicit operation with a typed HIR form, sema-side ownership checks, and a dedicated codegen lowering.

## Surface syntax

```axle
let buf : own Buffer = new Buffer(1024)
let shared_buf : Shared<Buffer> = Shared::wrap(buf)         // buf consumed
// shared_buf is refcounted; buf is consumed and cannot be read again

if let Nullable::Some(uniq) = Shared::try_unwrap(shared_buf) {
    // uniq : own Buffer — succeeded because the strong count was 1
    process(uniq)
} else {
    // strong count > 1 — Shared<Buffer> stays live elsewhere
}
```

## HIR variants

- `HirExprKind::ShareOwned(Box<HirExpr>)` — `Shared::wrap(own x)`. Carries the source expression to be moved into the refcounted slot.
- `HirExprKind::TryUnwrapShared(Box<HirExpr>)` — `Shared::try_unwrap(s)`. Returns `Nullable<own T>` ; lowered as a diamond on the runtime strong count.

Sema recognises the stdlib static methods `Shared::wrap` and `Shared::try_unwrap` via the stdlib metadata and routes them to the dedicated HIR forms rather than treating them as regular FFI calls. The dispatch lives in `axle_sema::hir_builder::expr::dispatch::calls::shared_call::shared_transition_call`.

**An array is not a transition.** `Shared::wrap(malloc<T>(n))` produces no `ShareOwned`: `shared_transition_call` retypes the `MallocArray` itself as the handle, and `alloc_routing` places it in the shared tier (`HirAllocStrategy::SharedAlloc`), so the array is born shared and nothing is copied or freed at the call — the layout is in [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md). The two array shapes a transition would have to copy are refused there with **E0766**: `Shared::wrap` of an array allocated anywhere but inside the call, and `Shared::try_unwrap` of a `Shared<T[]>`. So is a shared array whose elements own something.

## Ownership-flow handling

The flow lattice (`hir_checks::ownership::flow`) handles the two transition variants directly in its expression walk ; there are **no dedicated diagnostic codes** for a class payload — a misuse surfaces through the existing `own`-flow codes (E0501 / E0504 / E0505 / E0506). The one dedicated code, E0766, is the array refusal above, raised before either variant is built.

| Variant | Flow-lattice effect |
|---|---|
| `ShareOwned` (`Shared::wrap(own x)`) | The operand is walked as a read, then its binding transitions to `Consumed` (`collect_transition_consumed` withholds the backing in `drop_insertion`'s release ledger, so no scope-exit cleanup can be filed against it — including the strong-refcount dec, the one release a *move* would have left in place). A subsequent read of the same local along the same path surfaces **E0501** (use-after-move). |
| `TryUnwrapShared` (`Shared::try_unwrap(s)`) | The operand is walked as a read, then **`Consumed`** — the speculative `axle_refcount_decrement` IS the drop of this handle's reference, so `s` is gone on both branches and a later read is **E0501**. |

Both transitions therefore consume their operand. Drop-insertion (`hir_passes::drop_insertion`) collects every transition operand and **excludes it from scope-exit cleanup** (the transition lowering reclaims the storage itself), so the binding is released exactly once. The unique-vs-shared decision is taken at runtime by the strong-count check below.

## Codegen — emitted

`alloc/transitions.rs::{emit_share_owned, emit_try_unwrap}` emit the IR below. Escape analysis (both the stack collector and the arena frame walker) treats the `ShareOwned` operand as frame-escaping so it stays a **real libc allocation** — never stack- or arena-promoted — because the lowering `free`s it (an arena pointer cannot be individually freed).

### `emit_share_owned`

```
src_ptr = lower(inner_own)             ; a real heap allocation (escape-pinned)
shared_ptr = axle_shared_alloc(sizeof T)
memcpy(shared_ptr, src_ptr, sizeof T)  ; copies the __type_id tag too
libc::free(src_ptr)                    ; old heap buffer reclaimed
return shared_ptr
```

The struct is memcpy'd with its RTTI tag (leading for classes, trailing for exceptions), so no separate stamp is needed. The operand is marked `Consumed` and excluded from drop-insertion; this `free` is the sole release.

`axle_shared_alloc` aborts on OOM (never returns null for a live allocation), so codegen emits **no** post-alloc `axle_has_exception()` poll — the pointer is always valid. This OOM policy (abort, no recovery) matches the arena and libc tiers, making the allocation inlinable as a native-IR leaf. A leaf that could throw would need the exception poll.

### `emit_try_unwrap`

```
shared_ptr = lower(inner_shared)
rc = axle_refcount_decrement(shared_ptr)   ; THIS is the drop of our reference
if rc == 1 {
    ; we held the last reference (count hit zero)
    own_ptr = libc::malloc(sizeof T)
    memcpy(own_ptr, shared_ptr, sizeof T)
    axle_shared_free(shared_ptr)           ; orphaned header + payload released
    return Nullable::Some(own_ptr)
} else {
    ; another reference is still live — our handle is released, no restore
    return Nullable::None
}
```

There is **no** restore-increment on the contended branch: `try_unwrap` consumes `s` uniformly. On failure, the reference is genuinely released (surviving holders free at their scope exits). `Nullable<own T>` lowers to an opaque pointer, so the merge is a single `phi` against `null`. The `Acquire` fence in `axle_refcount_decrement` on last-drop already orders the `memcpy` against another thread's last write.

**Scope-exit cleanup.** The `own T` recovered is a fresh libc allocation the escape pass cannot promote. `drop_insertion` registers it and emits a scope-exit `HirStmtKind::DropOwnedObject` (dtor + `free`, null-guarded since `Nullable<own T>`). The binding is excluded from cleanup when moved out (returned / passed / stored / re-wrapped), so `free` fires exactly once. Codegen path: `axle_codegen::hir_codegen::alloc::free::lower_drop_owned_object`.

**Owned-object fields.** A `HeapOwned<class>` *field* is released by the container's synthesised destructor, not by `drop_insertion`.

`field_cleanup::owned_field_cleanup` maps such fields to `FieldCleanup::DropObject(Option<TypeId>)` and emits:
- `HirStmtKind::DropOwnedObject` (call `__dtor` if registered, then `free`) for classes with dtors
- Plain `HirStmtKind::Free` (no dtor, POD object) otherwise

**Alias safety**: storing a `HeapOwned` object into a field (`outer.inner = new Inner()`) is sound because the escape pass force-marks the object as frame-escaping (`is_heap_owned_object` → `mark_frame`), converting it to a real heap alloc. The source local is moved out and excluded from drop-insertion (`moved_out` skip), so exactly one `free` fires through the container's dtor.

**Constructor arguments.** `new Class(args)` is a callee like any other: a value parameter the constructor parks in a field outlives the call, and from then on the object's teardown releases it. `collect_moved_out` asks `OwnershipFacts::ctor_retains_arg` for every allocation node (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`) and moves the source local out, so the scope-exit release does not race the teardown. All four tiers answer alike, because the question is what the constructor does with the argument, not where the object it builds happens to live.

A strong-refcounted argument is **co-owned rather than moved**: the field store raises a `RefcountInc` and the source keeps its own scope-exit dec, balanced against the teardown's — the same exclusion the `EnumCtor` payload makes.

The reading matters only for a constructor that is *not* spliced into its caller. `ctor_inline` splices a constructor that is a straight line of `self.field = rhs`, one per field, and nothing else; it then turns the field store into an ordinary `Assign` to a `Field` lvalue — a shape the move collector already recognises. A constructor carrying any other statement — an `if`, a loop — fails that clause, so a real allocation node survives with its arguments, and that is the shape the constructor reading answers about (`tests/samples/compile_pass/memory/array_argument_parked_in_a_constructor_field.axle`).

That dependence is itself guarded. A sample whose constructor became splicable would keep exiting 0 while exercising none of the constructor reading, so the loss would be silent; `drop_insertion::moved_out`'s `ctor_arg_tests` asserts the sample's `main` still carries an allocation node with its arguments attached, which makes it loud instead.

**A store that outlives the source.** `place = value` is a transfer whenever the place outlives the binding the value came from — the hand-written `h.w = mine` as much as the `self.w = b` a spliced constructor performs. What the store does to the source is read off the **value's type** (`Keep::of_stored_type`, the rung the parameter table also carries): a buffer or an owned object is `Sole` and the store takes it, a `Shared<T>` / `string` is `Retained` and the store only co-owns it, a value type is copied. Only `Sole` moves the binding, and the ownership walk reports the read that follows it (E0501).

Two drivers reach that verdict, each load-bearing for a shape the other cannot see. `apply_store_consume` reads the store itself — all that is left of the transfer once `ctor_inline` has spliced the constructor into the caller. `apply_alloc_consume` reads the allocation node's argument list, which is the caller's whole side of it when the constructor is **not** spliced: a derived class is kept out of that transform, and so is a call whose argument is a projection.

The value may be read out of a **field** rather than held in a binding (`new Wrapper(h.buf)`). The walk charges that transfer to the root binding, because the object it left still releases the value at its own teardown — the read is refused on a program that was already a double free there. An **element** is not that shape and is not charged: a per-slot teardown is emitted only when nothing outside the binding can reach the objects its slots hold, so `dst[0] = src[0]` abandons the object rather than releasing it twice.

## See also

- [`flow-lattice.md`](flow-lattice.md) — E0501-E0508 detail
- [`keywords.md`](keywords.md) — why `Shared<T>` is a type, not a prefix qualifier
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — the 16-byte refcount header layout
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — the active ownership-flow codes (E0501 / E0502 / E0504 / E0505 / E0506 / E0508) and the reserved E0503 / E0507 range — ids held so the live set reads as a range rather than as a sequence with holes
