# The block recycler — a thread-local size-classed LIFO

Source: `crates/4-runtime/axle_runtime/src/mem/recycle/block_cache.rs` (the mechanism),
`mem/recycle/shared_cache.rs` and `mem/recycle/string_cache.rs` (its two instances).

**What.** A thread-local, size-classed, last-in-first-out free list that sits in
front of the global allocator for the two tiers that churn most: `Shared<T>`
blocks and string buffers.

**Why.** A churn-heavy program hands the global allocator a stream of same-size
`alloc` and `dealloc` pairs, which is a locked, general-purpose path. The
recycler serves those pairs without a lock.

**How.** `BlockCache` intercepts the pair: a freed block is pushed onto a per-thread, per-size-class
LIFO instead of being returned to the allocator, and the next allocation of the
same class pops it back. A handful of unlocked instructions take the place of a
`malloc` and `free` pair.

Two concerns control its design. Every block must be reusable across its class,
and the number of blocks a thread may hold must be bounded. Both are covered below.

The mechanism itself has no user of its own. Both ends of a given allocation
belong to whichever tier instantiates it.

## The reuse invariant

A request's `total` is rounded **up** to the next `STEP` multiple; the rounded
value is both the class key and the size actually allocated. Every block in a
class is therefore physically the same size and freely interchangeable — a block
that once served a 24-byte total can serve a later 32-byte total in the same
class.

That invariant is also the one way to get this wrong. A block allocated with the
*exact* total and then freed into a class that rounds up hands the next caller
fewer bytes than its class promises, and the write past the end is a heap
overflow, not a failed allocation. **Both ends of an allocation go through the
cache, or neither.**

`class_bytes` rounds saturating (`total.saturating_add(STEP - 1) & !(STEP - 1)`)
so both build profiles answer the same thing: a plain add panics in debug and
wraps to a *small* number in release, and a wrapped class of zero is a valid
`Layout` that `std::alloc::alloc` may not be given. Saturating leaves the size
absurd instead of small, and `class_layout` refuses it as what it is — a request
past `isize::MAX`. `class_layout` also refuses a size of **zero**, which is a
valid `Layout` and still undefined behaviour to allocate.

## Bounded by construction

Each class is depth-capped at `DEPTH_CAP = 64` blocks: past the cap a freed block
goes back to the allocator. The recycler therefore reduces the *number* of
allocator round-trips without raising the program's resident set — which is the
whole point of preferring it to a growing pool.

The cap bounds one **live** thread. It says nothing about a thread that **ends**,
and that is the other half: whatever a dying thread still holds is reachable from
nothing afterwards. Wherever the runtime creates a thread, a loop over that
creation is then a loop that retains — bounded per thread, unbounded over a
program's life. `BlockCache::drain` closes it. It is idempotent (heads nulled
and depths zeroed as the walk goes), so a teardown may run twice and a thread
may keep allocating after one.

**The drain is called, never a destructor.** `BlockCache` has no `Drop`: a
`thread_local!` whose value must be dropped emits a TLS teardown callback the
linker keeps as a root, and that root reaches std's panic printer in every
binary the compiler produces (`thread_teardown.rs` states the chain). It would
also have
nowhere to run from — the string pool is reached *during* teardown, since the
native-throw message buffer releases into it, and a thread-local being dropped
cannot be reached with `with`.

So each tier exposes a `teardown()` and both are participants of
`thread_teardown::run`, which every runtime-spawned thread calls at the end of
its body. They come **last** in that list, after the message buffer that
releases into the string pool — drained before it, a recycler would retain again
on the way out. A thread this runtime did not spawn (the main thread, an
embedder's) keeps what it last held until process exit, the same bargain
`thread_teardown` makes for every other per-thread cache.

## Two out-of-memory policies, one mechanism

`try_alloc` returns null; `alloc` calls `handle_alloc_error`. Two callers want
opposite things and neither is wrong — a `Shared<T>` allocation aborts like
`Rc::new`, while a string buffer's null return is what lets the runtime raise
`IllegalStateException` instead of killing the process. Splitting the policy from
the mechanism is what lets one cache serve both.

## Parameters are per-instance, the cap is not

`ALIGN` and `STEP` are properties of what a given tier stores, not policy: a
`Shared<T>` block is 16-byte aligned because its header is, and a string buffer
is 8-byte aligned because its length word is. Forcing one instance's granularity
on the other would round every 8-byte string to 16 — doubling the waste on the
single most common allocation size in the bench corpus. `DEPTH_CAP` is the
opposite: a retention policy, the same for every instance.

Three parameter facts are checked when an instance is monomorphised
(`_PARAMS_ARE_SOUND`, forced from `EMPTY` so no instance can skip it) rather than
stated in prose, because the reader who breaks one is the one writing the *third*
instance, who has no reason to read this page first:

| Requirement | Why |
|---|---|
| `STEP` a power of two | `class_bytes` rounds with `& !(STEP - 1)`, a round-up only for a power of two. Anything else corrupts the class key rather than failing. |
| `STEP >= 8` | A cached block stores the next block's base in its own first word. The smallest class must hold a pointer. |
| `ALIGN >= 8` | That same word must be aligned for the load and store in `try_alloc` / `free`. |

A cached block's link living *in the block* is what makes the free-list intrusive:
the block is dead, so reusing its storage is sound, and it costs no side table.
In debug builds a retained block is filled with `FREED_BYTE` (`0xDD`,
`mem/recycle/freed_fill.rs`) — not zero (an empty string, a `false`, a null), not ASCII,
and as a repeated `i64` a length no allocation could have and an index no bounds
check would pass. A value wrong in every reading is what makes a stale read stop
at the read. An `--alloc-stats` build fills a released buffer in any profile
([the shims](../../runtime/modules/memory.md#freed-blocks-are-filled)).

## The two instances

| | `shared_cache.rs` | `string_cache.rs` |
|---|---|---|
| Stores | `Shared<T>` blocks (16 B header + payload) | string buffers (`[ i64 len \| bytes \| NUL ]`) |
| `ALIGN` / `STEP` | 16 / 16 | 8 / 8 |
| Classes | 64 → totals in `[16, 1024]` | 128 → totals in `[8, 1024]` |
| ABI symbols | `axle_shared_cache_alloc` / `axle_shared_cache_free` | `axle_string_pool_alloc` / `axle_string_pool_free` |
| OOM | aborts (`alloc`) | returns null (`try_alloc`) |

Both symbol pairs are `#[no_mangle]`: the inlinable native-IR leaves reference
them by stable name across the standalone-crate boundary exactly as they
reference `__rust_alloc`, and a crate-local `thread_local!` could not be named
that way. Totals above the pooled maximum, or a full class, fall straight through
to `alloc` / `dealloc`.

### `Shared<T>` — the churn loop

`axle_shared_alloc` calls `axle_shared_cache_alloc(total)`; the free leaves
(`axle_shared_free`'s last-weak drop, `axle_shared_dealloc`) call
`axle_shared_cache_free(base, total)`, with `total = HEADER_SIZE + size`
reconstructed from the header's `size`. A churn loop (`share new` per iteration,
previous dropped) pays the allocator once to warm the class, then recycles.
`axle_shared_alloc` re-initialises the full header on reuse. Detail:
[`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

Both entry points also report the block to `shared_block_trace`, a one-load hook
slot (`recorder_slot::RecorderSlot`, the slot `module_release` uses too). Only a
profiled run installs a recorder, so an ordinary program pays one relaxed load per
call and links neither the address tracker nor its lock from this path.

A **cross-thread** free lands in the freeing thread's cache. That is sound — a
block reaching the free path is already dead (strong and weak both zero), so any
thread may recycle its raw storage — and the only effect is that storage migrates
between per-thread caches, bounded by the per-class cap.

### Strings — the allocation this language actually makes

String buffers are the allocation that the language makes most often: they are
small, of a uniform size, and taken and released one per element. The per-benchmark
allocation figures live in
[`tests/bench/alloc-baseline.md`](/tests/bench/alloc-baseline.md).

The invariant holds here because the layout has exactly **one** allocation site
and **one** free site:

- `marshal::alloc_string_uninit` — the single owner of the
  `[ i64 len | bytes | NUL ]` layout, which `alloc_string`, `alloc_string_raw`
  and `AxleString::build` all funnel through.
- `axle_string_free` — the single drop path codegen emits, which recovers the
  length from the header and so knows the same `total` the allocation used.

Codegen's inlined string-clone fast path is the third participant: it duplicates
the *formula*, not the allocator, so it calls `axle_string_pool_alloc` where a
plain heap clone would call `malloc`. The swap is shape-preserving — one
out-of-line call before, one after — so the inlined header stores and the
`memcpy` around them are untouched.

The grain is eight bytes, not sixteen: a string buffer's alignment requirement is
its `i64` length word, and the dominant allocation in the corpus is an 8-byte
total.

## What is *not* recycled here

- The frame pool, in `crates/4-runtime/axle_runtime/src/concurrency/frame_pool.rs`,
  is a separate thread-local pool for `spawn_args` and coroutine frames. It is
  keyed by the exact slab size, not by a rounded class.
- The arena, in `mem/arena/`, recycles whole chunks through its own free list.
Neither rides `BlockCache`, and neither is reachable by
[`--alloc-stats`](../../overview/introspection.md) — an allocation Rust code
performs *inside* the staticlib makes no module-level call for the redirect to
rename.

## See also

- [`allocator-routing.md`](allocator-routing.md) — which HIR variant reaches which allocator
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — the `Shared<T>` header and its ordering
- [`../tiers/heap.md`](../tiers/heap.md) — the owned-heap tier
- [`../../overview/introspection.md`](../../overview/introspection.md) — counting what a run actually allocated

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Frame pool for `spawn` arguments and coroutine frames | Separate from the recycler and not on this mechanism. | `concurrency/frame_pool.rs`. |
| Arena chunks | Recycled through their own free list, not through `BlockCache`. | `mem/arena/`. |
| Allocations made inside the staticlib | Not counted by `--alloc-stats`. The redirect cannot rename a call the runtime makes itself. | `axle_runtime::alloc_stats`. |
| Per-thread caches of a thread the runtime did not spawn | Kept until process exit (the main thread and an embedder's). | `thread_teardown::run`, if a host thread ever needs a hook. |
