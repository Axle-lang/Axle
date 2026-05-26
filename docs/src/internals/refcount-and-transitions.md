# Refcount and transitions

`Shared<T>` is a refcounted handle. This page covers what's
actually allocated, how the atomics are ordered, and how the
explicit `Shared.wrap` / `Shared.try_unwrap` transitions lower.

> **Status.** The HIR variants (`ShareOwned` / `TryUnwrapShared`)
> are wired and sema dispatches `Shared.wrap(...)` /
> `Shared.try_unwrap(...)` onto them. The codegen lowering
> described below is the planned shape ; today it surfaces as
> `CodegenError::Unsupported` (the inkwell emission of the
> memcpy + atomic dance is the open follow-up). User code that
> calls these methods compiles through sema and trips on the
> codegen error.

## Header layout

Every `Shared<T>` allocation is a single contiguous block :

```
┌───────────────────────────────┬──────────────────────────────┐
│  16-byte refcount header      │  payload : T                 │
│  ┌─────────────┬────────────┐ │                              │
│  │ AtomicU64   │ u64        │ │                              │
│  │ strong cnt  │ payload sz │ │                              │
│  └─────────────┴────────────┘ │                              │
└───────────────────────────────┴──────────────────────────────┘
^ axle_shared_alloc returns this address
                                ^ codegen GEPs through the header
                                  to reach the payload
```

The `payload size` slot lets `axle_shared_free(ptr)` reconstruct
the exact `Layout` Rust's `dealloc` needs — no size threading
required from the call site.

## Atomic ordering

| Op | Order | Why |
|---|---|---|
| Init (`axle_shared_alloc`) | `Release` store of `1` | First observer of the freshly published pointer sees the initialised header |
| `inc` (clone, `fetch_add`) | `AcqRel` | Strict enough to interlock with the speculative `Release` dec used by `try_unwrap` |
| `dec` (drop, count > 1) | `Release` `fetch_sub` | Publishes the dropper's writes ; pairs with the last-drop fence |
| `dec` (last drop, count == 1) | `Acquire` `fence` after the `Release` `fetch_sub` | The destructor about to run must observe every write any prior holder made |

The drop side mirrors `Rust`'s `Arc<T>` exactly. The clone side
diverges : `Arc::clone` uses `Relaxed` plus the abort-on-overflow
branch, while the Axle refcount uses `AcqRel` so the speculative
dec in `Shared.try_unwrap` doesn't have to lift cloners' ordering
to enforce the happens-before chain.

The Acquire fence on the last drop is load-bearing : it
guarantees the destructor sees the fields' final values, not stale
cached copies on another core.

## Overflow

Reaching `u64::MAX` calls `abort()`. The alternative —
wrap-to-zero — would cause the next decrement to free a still-live
object. A program with > 2⁶⁴ live references to one object is
already broken ; aborting is the safer failure mode.

## `Shared.wrap(own T)` lowering — planned

```axle
let owned : own Cache = new Cache();
let s     : Shared<Cache> = Shared.wrap(owned);
```

The planned codegen sequence :

1. `axle_shared_alloc(sizeof Cache)` — fresh refcount header
   (count = 1) + uninitialised payload.
2. `memcpy` from `owned` into the new payload slot.
3. `libc::free(owned)` to release the original owned cell.
4. Return the `Shared<Cache>` pointer.

The source binding is consumed at sema time (`own` semantics) —
no scope-exit cleanup runs on it later. The class identity is
preserved bit-for-bit ; no constructor is re-invoked. Today the
emit lands as `CodegenError::Unsupported` ; the wire-up is the
open follow-up.

## `Shared.try_unwrap(Shared<T>)` lowering — planned

```axle
let owned : own Cache? = Shared.try_unwrap(s);
```

The planned codegen speculatively decrements the refcount and
branches on the post-dec value :

- **`old_count == 1`** (last reference) → the dec succeeded
  unconditionally. Codegen `malloc`s a fresh owned cell, memcpy's
  the payload, frees the shared cell via `axle_shared_free`, and
  returns `Nullable::Some(own T)`.
- **`old_count > 1`** → re-increment to undo the speculative dec.
  Returns `Nullable::None`. Other holders' `Shared<T>` references
  stay valid.

The atomic dec is the same `Release`-ordered op as any drop. The
re-increment on the `> 1` branch uses `AcqRel` to match the
clone-side ordering.

Same `CodegenError::Unsupported` status as `wrap` ; sema sees the
shape, codegen wiring is pending.

## See also

- [`Shared<T>` reference counting](../language/shared.md) —
  user-facing API and lifecycle.
- [Memory model](../language/memory.md) — when the compiler picks
  shared vs heap vs arena.
