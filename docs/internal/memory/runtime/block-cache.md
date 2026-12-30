# The block recycler — a thread-local size-classed LIFO

**What.** A thread-local, size-classed, last-in-first-out free list in front of the global allocator, for the two tiers that churn most: `Shared<T>` blocks and string buffers.

**Why.** A churn-heavy program hands the allocator a stream of same-size `alloc` / `dealloc` pairs, a locked general-purpose path. The recycler serves them with a few unlocked instructions.

**How to read it.** The mechanism first (rounding, cap, drain, OOM, parameters), then its two instances.

```text
 alloc(total) ─► class_bytes(total) ─► head of the class LIFO ─┬─ a block ─► pop it
                                                              └─ empty ──► global allocator
 free(ptr, total) ─► class full (DEPTH_CAP)? ─┬─ no ──► push onto the LIFO
                                              └─ yes ─► global allocator
```

## In the code

| Step | File (under `crates/4-runtime/axle_runtime/src/`) | Entry point |
|---|---|---|
| Mechanism | `mem/recycle/block_cache.rs` | `BlockCache::{try_alloc, alloc, free, drain}` |
| `Shared<T>` instance | `mem/recycle/shared_cache.rs` | `axle_shared_cache_alloc` / `_free` |
| String instance | `mem/recycle/string_cache.rs` | `axle_string_pool_alloc` / `_free` |
| End of a thread | `thread_teardown.rs` | `run` |
| Freed-block fill | `mem/recycle/freed_fill.rs` | `FREED_BYTE` |

The mechanism has no user of its own: both ends of an allocation belong to the tier that instantiates it.

## The reuse invariant

A request's `total` is rounded **up** to the next `STEP` multiple; the rounded value is both the class key and the size actually allocated. So every block of a class has the same physical size and is interchangeable.

**Both ends of an allocation go through the cache, or neither.** A block allocated with the exact total and freed into a rounded-up class hands the next caller fewer bytes than the class promises: a heap overflow, not a failed allocation.

Rounding is saturating (`total.saturating_add(STEP - 1) & !(STEP - 1)`): a plain add panics in debug and wraps to a small number in release, and a wrapped class of zero is a valid `Layout` that may not be allocated. `class_layout` refuses both an absurd size (past `isize::MAX`) and a size of **zero**.

## Bounded by construction

Each class is depth-capped at `DEPTH_CAP = 64` blocks: past the cap a freed block goes back to the allocator. So the recycler cuts allocator round-trips without raising the resident set, which is why it is preferred to a growing pool.

**The cap bounds a live thread only.** What a dying thread holds is reachable from nothing, and a loop creating threads would retain without bound. `BlockCache::drain` closes this; it is idempotent (heads nulled, depths zeroed), so teardown may run twice and the thread may keep allocating.

**The drain is called, never run by a destructor.** `BlockCache` has no `Drop`:

- a `thread_local!` with a destructor emits a TLS callback the linker keeps as a root, which reaches std's panic printer in every produced binary (`thread_teardown.rs` states the chain);
- it could not run anyway: the string pool is reached *during* teardown, since the native-throw message buffer releases into it.

Each tier exposes a `teardown()` run by `thread_teardown::run`, which every runtime-spawned thread calls at the end of its body. Both come **last**, after the message buffer that releases into the string pool. A thread the runtime did not spawn (main, an embedder's) keeps what it holds until process exit.

## Two out-of-memory policies, one mechanism

| Entry | On refusal | Caller |
|---|---|---|
| `alloc` | aborts (`handle_alloc_error`) | `Shared<T>` allocation |
| `try_alloc` | returns null | string buffers, so the runtime can raise `IllegalStateException` |

Splitting the policy from the mechanism lets one cache serve both.

## Parameters are per-instance, the cap is not

`ALIGN` and `STEP` follow what a tier stores: 16 for a `Shared<T>` block (its header), 8 for a string buffer (its length word). Forcing 16 on strings would double the waste on the most common allocation size. `DEPTH_CAP` is a retention policy, the same for every instance.

Three parameter facts are checked at monomorphisation (`_PARAMS_ARE_SOUND`, forced from `EMPTY` so no instance can skip it):

| Requirement | Why |
|---|---|
| `STEP` a power of two | `class_bytes` rounds with `& !(STEP - 1)`, a round-up only for a power of two. Anything else corrupts the class key rather than failing. |
| `STEP >= 8` | A cached block stores the next block's base in its own first word. The smallest class must hold a pointer. |
| `ALIGN >= 8` | That same word must be aligned for the load and store in `try_alloc` / `free`. |

**The free list is intrusive**: a dead block stores the next block's base in itself, with no side table.

In debug builds a retained block is filled with `FREED_BYTE` (`0xDD`): not zero (empty string, `false`, null), not ASCII, and as an `i64` a length or index no check accepts, so a stale read stops at the read. An `--alloc-stats` build fills a released buffer in any profile ([the shims](../../runtime/modules/memory.md#freed-blocks-are-filled)).

## The two instances

| | `shared_cache.rs` | `string_cache.rs` |
|---|---|---|
| Stores | `Shared<T>` blocks (16 B header + payload) | string buffers (`[ i64 len \| bytes \| NUL ]`) |
| `ALIGN` / `STEP` | 16 / 16 | 8 / 8 |
| Classes | 64 → totals in `[16, 1024]` | 128 → totals in `[8, 1024]` |
| ABI symbols | `axle_shared_cache_alloc` / `axle_shared_cache_free` | `axle_string_pool_alloc` / `axle_string_pool_free` |
| OOM | aborts (`alloc`) | returns null (`try_alloc`) |

Both symbol pairs are `#[no_mangle]`: the inlinable native-IR leaves reference them by stable name across the standalone-crate boundary, which a crate-local `thread_local!` could not offer. Totals above the pooled maximum, or a full class, fall through to `alloc` / `dealloc`.

### `Shared<T>` — the churn loop

- `axle_shared_alloc` calls `axle_shared_cache_alloc(total)` and re-initialises the full header on reuse.
- The free leaves (`axle_shared_free`'s last-weak drop, `axle_shared_dealloc`) call `axle_shared_cache_free(base, total)`, with `total = HEADER_SIZE + size` from the header.
- A churn loop (`share new` per iteration, previous dropped) pays the allocator once, then recycles.
- Both entry points report to `shared_block_trace`, a one-load hook slot (`recorder_slot::RecorderSlot`, also used by `module_release`). Only a profiled run installs a recorder, so an ordinary program pays one relaxed load and links no tracker.
- A **cross-thread** free lands in the freeing thread's cache. That is sound (the block is already dead: strong and weak both zero); storage migrates between caches, bounded by the cap.

Detail: [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

### Strings — the allocation this language actually makes

String buffers are the allocation the language makes most often: small, uniform, one per element ([`alloc-baseline.md`](/tests/bench/alloc-baseline.md) holds the figures). The reuse invariant holds because the layout has exactly **one** allocation site and **one** free site:

- `marshal::alloc_string_uninit` — the single owner of the
  `[ i64 len | bytes | NUL ]` layout, which `alloc_string`, `alloc_string_raw`
  and `AxleString::build` all funnel through.
- `axle_string_free` — the single drop path codegen emits, which recovers the
  length from the header and so knows the same `total` the allocation used.

Codegen's inlined string-clone fast path is a third participant: it duplicates the layout formula, so it calls `axle_string_pool_alloc` where a plain clone would call `malloc`, leaving the header stores and `memcpy` around it untouched. The grain is eight bytes because the alignment requirement is the `i64` length word.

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
