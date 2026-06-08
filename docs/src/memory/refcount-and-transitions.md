# Refcount and transitions

`Shared<T>` is a refcounted handle. This page covers what's
actually allocated, how the atomics are ordered, and how the
explicit `Shared.wrap` / `Shared.try_unwrap` transitions lower.

Both transitions lower end-to-end: `Shared.wrap` emits the
shared allocation and copies the owned payload in; `Shared.try_unwrap`
emits the speculative atomic decrement and the unique-branch recovery
(`shared_wrap_try_unwrap.axle` and `try_unwrap_loop_no_double_free.axle`
in the sample suite exercise the path).

## Header layout

Every `Shared<T>` allocation is a single contiguous block :

```
┌──────────────────────────────────────────┬─────────────────────┐
│  16-byte refcount header                  │  payload : T        │
│  ┌───────────┬───────────┬──────────────┐ │                     │
│  │ AtomicU32 │ AtomicU32 │ u64          │ │                     │
│  │ strong    │ weak      │ payload size │ │                     │
│  └───────────┴───────────┴──────────────┘ │                     │
└──────────────────────────────────────────┴─────────────────────┘
^ the shared allocator returns this address
                                             ^ the compiler steps past
                                               the header to the payload
```

The `payload size` slot lets the matching `free` reconstruct the
exact `Layout` Rust's `dealloc` needs — no size threading
required from the call site. The `weak` count drives the
`std::sync::Arc` / `Weak` lifecycle: the strong references hold one
implicit weak (so it starts at 1), the payload is dropped at
strong 0, and the block is freed at weak 0.

## Atomic ordering

The strong and weak counts are each an `AtomicU32` (four billion
references is unreachable before OOM, so carrying both still fits the
16-byte header). Every operation uses an explicit ordering — never
`SeqCst`, never `Relaxed` for the counter itself.

| Op | Order | Why |
|---|---|---|
| Init (shared allocator returns) | `Release` store of `1` | First observer of the freshly published pointer sees the initialised header (the matching `Acquire` happens implicitly on every load that follows the publishing store) |
| `inc` (clone) | `AcqRel` `fetch_add(1)` | Strict enough to interlock with the speculative `Release` dec used by `try_unwrap` — the cloner publishes its writes through the inc and synchronises with whatever the speculator's dec published |
| `dec` (drop, count > 1) | `Release` `fetch_sub(1)` | Publishes the dropper's writes ; pairs with the last-drop fence so the eventual destructor sees them |
| `dec` (last drop, count == 1) | `Acquire` `fence` after the `Release` `fetch_sub` | The destructor about to run must observe every write any prior holder made — even on cores that haven't seen the dec yet |

The drop side mirrors Rust's `Arc<T>` exactly. The clone side
diverges : `Arc::clone` uses `Relaxed` plus the abort-on-overflow
branch, while Axle's refcount uses `AcqRel` so the speculative
dec in `Shared.try_unwrap` doesn't have to lift cloners' ordering
to enforce the happens-before chain.

The Acquire fence on the last drop is load-bearing : it
guarantees the destructor sees the fields' final values, not stale
cached copies on another core. Without it, a final write made by
a holder on one core could still be in that core's store buffer
when the destructor on another core runs — UB by way of stale
reads.

The implementation uses `fetch_sub` + branch-on-prev-value rather
than a CAS loop : it's cheaper on every architecture we target
(one atomic op vs a retry loop), and the rarely-taken last-drop
branch is colder than the common `count > 1` path.

## Overflow

The `inc` path checks the post-increment value and calls
`std::process::abort()` if it just rolled over from `u64::MAX` to
`0`. The alternative — silent wrap — would cause the next
decrement to bring a still-live object to refcount zero and free
it. A program with > 2⁶⁴ live references to one object is
already broken ; aborting is the safer failure mode. The check
costs one compare + a never-taken branch in the steady state,
both perfectly predicted.

`Arc<T>` in Rust's stdlib makes the same trade-off (saturate +
abort), so the per-clone overhead is identical.

## `Shared.wrap(own T)` lowering — planned

```axle
let owned : own Cache = new Cache();
let s     : Shared<Cache> = Shared.wrap(owned);
```

The planned emission sequence :

1. Call the shared allocator for `sizeof Cache` — fresh refcount
   header (count = 1) + uninitialised payload.
2. `memcpy` from `owned` into the new payload slot.
3. `libc::free(owned)` to release the original owned cell.
4. Return the `Shared<Cache>` pointer.

The source binding is consumed at compile time (`own` semantics) —
no scope-exit cleanup runs on it later. The class identity is
preserved bit-for-bit ; no constructor is re-invoked.

## `Shared.try_unwrap(Shared<T>)` lowering — planned

```axle
let owned : own Cache | null = Shared.try_unwrap(s);
```

The planned emission speculatively decrements the refcount and
branches on the post-dec value :

- **`old_count == 1`** (last reference) → the dec succeeded
  unconditionally. Emit a fresh owned allocation, `memcpy` the
  payload, free the shared cell, and return `Some(own T)`.
- **`old_count > 1`** → re-increment to undo the speculative dec.
  Return `None`. Other holders' `Shared<T>` references stay
  valid.

The atomic dec is the same `Release`-ordered op as any drop. The
re-increment on the `> 1` branch uses `AcqRel` to match the
clone-side ordering.

## See also

- [`Shared<T>` reference counting](./shared.md) —
  user-facing API and lifecycle.
- [Memory model](./memory.md) — when the compiler picks
  shared vs heap vs arena.
- [Escape analysis and promotion](./escape-and-promotion.md) — the
  other deep-dive page in this section.
- [Compiler internals overview](../internals/README.md) — index of all
  internals pages.
- [Concept index](../language/concept-index.md) — every shared-memory
  concept on one page.
