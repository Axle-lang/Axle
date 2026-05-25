# `own ↔ Shared<T>` transitions

The two ownership families do not silently cross : moving a value from a single-owner `own T` slot into a refcounted `Shared<T>` slot (or back) is an explicit operation with a typed HIR form, sema-side ownership checks, and a dedicated codegen lowering.

## Surface syntax

```axle
let buf : own Buffer = new Buffer(1024)
let shared_buf : Shared<Buffer> = Shared::wrap(buf)         // buf consumed
// shared_buf is refcounted from here, buf is no longer readable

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

Sema recognises the stdlib static methods `Shared::wrap` and `Shared::try_unwrap` via the stdlib metadata and routes them to the dedicated HIR forms rather than treating them as regular FFI calls.

## Ownership-flow rules

| Source state of the operand | `Shared::wrap` | `Shared::try_unwrap` |
|---|---|---|
| `LiveOwned` | **OK**. Operand transitions to `Consumed` ; result is a fresh `LiveShared`. | n/a (operand is `Shared`, not `own`). |
| `LiveBorrow` | **E0521** — cannot wrap a borrowed reference. Hint : `clone()` first to obtain a fresh `own T`. |
| `LiveShared` | n/a (operand is `Shared`, not `own`). | OK. Result is `Nullable<own T>`. At runtime, the speculative dec returns `Some(own T)` when the strong count was 1 ; otherwise an `Inc` undoes the dec and `None` is returned. |
| `Consumed` / `MaybeConsumed` / `Dropped` | **E0522** — wrapping a consumed value, double-consume. |
| Aliased `LiveShared` whose uniqueness cannot be proven | n/a | **E0520** — `try_unwrap` requires a uniqueness proof OR a runtime check ; sema rejects the call site when the call sees more than one live read of the operand. The runtime variant returns `Nullable::None` instead. |

## Codegen

### `emit_share_owned`

```
src_ptr = lower(inner_own)
shared_ptr = axle_shared_alloc(sizeof T)
memcpy(shared_ptr, src_ptr, sizeof T)
stamp_type_id(shared_ptr, T)
libc::free(src_ptr)             ; old heap buffer reclaimed
return shared_ptr
```

The old `HeapAlloc`'s buffer is reclaimed by the explicit `libc::free` — the operand was `Consumed` at sema time, so no scope-exit `Free` fires on it later.

### `emit_try_unwrap`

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

The `Acquire` fence on the last drop in `axle_refcount_decrement` already orders the `memcpy` against any other thread's last write through the shared handle, so no additional fence is needed.

## See also

- [`flow-lattice.md`](flow-lattice.md) — E0501-E0508 detail
- [`keywords.md`](keywords.md) — why `Shared<T>` is a type, not a prefix qualifier
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — the 16-byte refcount header layout
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0520, E0521, E0522 detail
