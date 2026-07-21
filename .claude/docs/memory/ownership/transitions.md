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

## Ownership-flow handling

The flow lattice (`hir_checks::ownership::flow`) handles the two transition variants directly in its expression walk ; there are **no dedicated diagnostic codes** for them — a misuse surfaces through the existing `own`-flow codes (E0501 / E0504 / E0505 / E0506).

| Variant | Flow-lattice effect |
|---|---|
| `ShareOwned` (`Shared::wrap(own x)`) | The operand is walked as a read, then its binding transitions to `Consumed`. A subsequent read of the same local along the same path surfaces **E0501** (use-after-move). |
| `TryUnwrapShared` (`Shared::try_unwrap(s)`) | The operand is walked as a read, then **`Consumed`** — the speculative `axle_refcount_decrement` IS the drop of this handle's reference, so `s` is gone on both branches and a later read is **E0501**. |

Both transitions therefore consume their operand. Drop-insertion (`hir_passes::drop_insertion`) collects every transition operand and **excludes it from scope-exit cleanup** (the transition lowering reclaims the storage itself), so the binding is released exactly once. The unique-vs-shared decision is taken at runtime by the strong-count check below.

## Codegen — emitted

`alloc/transitions.rs::{emit_share_owned, emit_try_unwrap}` emit the IR below. Escape analysis (both the stack collector and the arena frame walker) treats the `ShareOwned` operand as frame-escaping so it stays a **real libc allocation** — never stack- or arena-promoted — because the lowering `free`s it (an arena pointer cannot be individually freed).

### `emit_share_owned`

```
src_ptr = lower(inner_own)             ; a real heap allocation (escape-pinned)
shared_ptr = axle_shared_alloc(sizeof T)
if axle_has_exception() { unwind }     ; OOM is a catchable exception (null ptr)
memcpy(shared_ptr, src_ptr, sizeof T)  ; copies the __type_id tag too
libc::free(src_ptr)                    ; old heap buffer reclaimed
return shared_ptr
```

The whole struct is memcpy'd, so the RTTI tag (leading for a normal class, trailing for a throwable one) rides along and no separate stamp is needed. The operand is `Consumed` and excluded from drop-insertion, so the `free` here is the sole release. `axle_shared_alloc` surfaces OOM as a catchable Axle exception and returns null, so the lowering polls `axle_has_exception()` right after the allocation — before the memcpy dereferences the slot — routing the exception into the enclosing try-scope (or frame propagation) instead of writing into null. On that unwind edge the consumed source buffer is not reclaimed; a one-buffer leak on the already-failing allocation path is the bounded cost of a catchable exception over a null dereference.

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

There is **no** restore-increment on the contended branch: `try_unwrap` consumes `s` uniformly, so on failure the reference is genuinely released (the surviving holders free the object at their own scope exits — leak-free) rather than retained. `Nullable<own T>` lowers to an opaque pointer (`null == None`), so the merge is a single `phi` of `own_ptr` against `null`. The `Acquire` fence on the last drop in `axle_refcount_decrement` already orders the `memcpy` against another thread's last write through the shared handle.

**Scope-exit cleanup.** The `own T` recovered on the unique branch is a fresh libc allocation the escape pass cannot stack-promote. `drop_insertion` registers it (its init is `TryUnwrapShared`) and emits a scope-exit `HirStmtKind::DropOwnedObject` — `<class>::__dtor` then `libc::free`, under a null guard since the binding is `Nullable<own T>` (a `None` frees nothing). The recovery is excluded when it is itself moved out (returned, via the return-referenced skip; passed as an argument / stored / re-wrapped, via the `moved_out` / `transition_consumed` skips), so the `free` is the sole release — never a double-free. The path is `axle_sema::hir_passes::drop_insertion` → `axle_codegen::…::alloc::free::lower_drop_owned_object`.

**Owned-object fields.** A `HeapOwned<class>` *field* (`class Outer { inner : Inner }`) is released by the **container's synthesised destructor**, not by `drop_insertion`. `hir_builder::synth_dtor::owned_field_cleanup` maps such a field to `FieldCleanup::DropObject(Option<TypeId>)`: it emits `HirStmtKind::DropOwnedObject` carrying the field class's `__dtor` when the inner class owns a destructor, else a plain `HirStmtKind::Free` (a header-less POD object). The same `DropOwnedObject` node and codegen path as the scope-exit case apply. Soundness against the alias trap (`let inner = new Inner(); … outer.inner = inner;` — the field aliases the still-live local) is enforced upstream by the **escape pass**: storing a `HeapOwned<class>` object value into a field force-marks it frame-escaping (`escape/arena/frame_util.rs::is_heap_owned_object` → `escape.rs::mark_frame`), so the assigned `new Inner()` stays a real heap allocation while the source local is moved out — `drop_insertion`'s `moved_out` skip suppresses its scope-exit drop. Exactly one `free` fires, through the container's dtor.

## See also

- [`flow-lattice.md`](flow-lattice.md) — E0501-E0508 detail
- [`keywords.md`](keywords.md) — why `Shared<T>` is a type, not a prefix qualifier
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — the 16-byte refcount header layout
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — the active ownership-flow codes (E0501 / E0504 / E0505 / E0506 / E0508) and the reserved E0520-E0522 range
