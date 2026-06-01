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

Sema recognises the stdlib static methods `Shared.wrap` and `Shared.try_unwrap` via the stdlib metadata and routes them to the dedicated HIR forms rather than treating them as regular FFI calls. The dispatch lives in `axle_sema::hir_builder::expr::dispatch::calls::method::shared_transition_call`.

## Ownership-flow handling

The flow lattice (`hir_checks::ownership::flow`) handles the two transition variants directly in its expression walk ; there are **no dedicated diagnostic codes** for them — a misuse surfaces through the existing `own`-flow codes (E0501 / E0504 / E0505 / E0506).

| Variant | Flow-lattice effect |
|---|---|
| `ShareOwned` (`Shared.wrap(own x)`) | The operand is walked as a read, then its binding transitions to `Consumed`. A subsequent read of the same local along the same path surfaces **E0501** (use-after-move). |
| `TryUnwrapShared` (`Shared.try_unwrap(s)`) | Modelled conservatively as a single read of `s` ; the binding state is left unchanged (the runtime returns ownership only on the unique branch, which the lattice does not split). |

There is no separate uniqueness-proof rejection for `try_unwrap` ; the unique-vs-shared decision is deferred to the runtime strong-count check in the (planned) codegen lowering.

## Codegen — planned, not yet emitted

`alloc/transitions.rs` declares `emit_share_owned` / `emit_try_unwrap`, but neither emits IR yet : both return the unsupported-feature error. Source code that calls `Shared.wrap` / `Shared.try_unwrap` therefore lowers cleanly through sema and surfaces a `CodegenError::Unsupported` at codegen. The intended IR shapes are :

### `emit_share_owned` (planned)

```
src_ptr = lower(inner_own)
shared_ptr = axle_shared_alloc(sizeof T)
memcpy(shared_ptr, src_ptr, sizeof T)
stamp_type_id(shared_ptr, T)
libc::free(src_ptr)             ; old heap buffer reclaimed
return shared_ptr
```

The old `HeapAlloc`'s buffer would be reclaimed by the explicit `libc::free` — the operand is `Consumed` at sema time, so no scope-exit `Free` fires on it later.

### `emit_try_unwrap` (planned)

```
shared_ptr = lower(inner_shared)
rc = axle_refcount_decrement(shared_ptr)
if rc == 1 {
    ; uniqueness confirmed
    own_ptr = libc::malloc(sizeof T)
    memcpy(own_ptr, shared_ptr, sizeof T)
    axle_shared_free(shared_ptr)         ; header released without dtor
    return Nullable::Some(own_ptr)
} else {
    ; another live reference exists
    axle_refcount_increment(shared_ptr)   ; undo speculative dec
    return Nullable::None
}
```

The `Acquire` fence on the last drop in `axle_refcount_decrement` already orders the `memcpy` against any other thread's last write through the shared handle, so no additional fence would be needed.

## See also

- [`flow-lattice.md`](flow-lattice.md) — E0501-E0508 detail
- [`keywords.md`](keywords.md) — why `Shared<T>` is a type, not a prefix qualifier
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — the 16-byte refcount header layout
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — the active ownership-flow codes (E0501 / E0504 / E0505 / E0506 / E0508) and the reserved E0520-E0522 range
