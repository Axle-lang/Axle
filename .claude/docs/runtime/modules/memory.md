# Memory — allocators, refcount, recyclers

Every allocator `axle_runtime` owns. Sema picks the tier and codegen calls the
symbol; nothing here decides placement.

```
        sema stamps the tier                     this file provides the symbol
  ┌──────────────────────────┐              ┌──────────────────────────────────┐
  │ StackAlloc  ─▶ alloca    │              │ (none — LLVM)                    │
  │ ArenaAlloc  ─▶ bump      │ ───────────▶ │ arena.rs                         │
  │ HeapAlloc   ─▶ malloc    │              │ libc, or memory.rs above 2 MiB   │
  │ SharedAlloc ─▶ refcount  │              │ refcount.rs + shared_obj.rs      │
  └──────────────────────────┘              └──────────────────────────────────┘
                                                          │
                              blocks are recycled, not returned, by:
                              block_cache.rs ──┬─▶ shared_cache.rs  (Shared<T>)
                                               └─▶ string_cache.rs  (string buffers)
```

## `mem/arena/` — thread-local bump allocator

64 KiB chunks with a chunk free-list and a ≥ 2 MiB big-alloc fallback.

| Symbol | Role |
|---|---|
| `axle_arena_alloc_slow` | the emitted bump; on exhaustion swaps a chunk and writes the five `@axle_arena_*` globals back |
| `axle_arena_reset_to_mark` | the emitted rewind; the mark/compare/store half is inlined, only the chunk-popping cold edge is a call |
| `axle_arena_push_finalizer` / `axle_arena_finalizers_len` | the rewind-time destructor list |
| `@axle_arena_cursor` / `@axle_arena_chunk_base` / `@axle_arena_chunk_end` / `@axle_arena_chunks_len` / `@axle_arena_bigs_len` | the codegen-emitted thread-local globals the inlined fast path reads and writes |
| `axle_arena_free_all` | teardown; also called by `axle_unhandled_exception` before exit |
| `axle_arena_allocate` / `axle_arena_mark` / `axle_arena_reset` | legacy / whole-pool — codegen never emits them; see the `memory/` arena page |

OOM aborts. The slow path raises `IllegalStateException` and returns null, but
that null goes through the same checked-allocation door as the heap tiers, so
the raise is never observed — the process aborts with `arena allocation: out of
memory` before the constructor stores through the pointer. See the Limits
section below.

## `mem/shared/refcount.rs` + `mem/shared/shared_obj.rs` — the `Shared<T>` header

16-byte header: `[ strong: AtomicU32 | weak: AtomicU32 | size: u64 ]`. Arc/Weak
model — strong drops the payload at 0, and the block is freed when weak (which
the strong references collectively hold one of) also reaches 0.

| File | Symbols |
|---|---|
| `shared_obj.rs` (alloc + free + weak ops) | `axle_shared_alloc`, `axle_shared_free(ptr)` (reads `size` back from the header so call sites need not thread it through), `axle_shared_downgrade` (weak++), `axle_weak_upgrade` (CAS strong iff non-zero → ptr or null) |
| `refcount.rs` (strong-count traffic + the weak decrement) | `axle_refcount_increment`, `axle_refcount_decrement`, `axle_weak_decrement` (weak--, dealloc at 0) |

`Acquire` fence on the last drop; saturate-or-abort on counter overflow. OOM in
`axle_shared_alloc` aborts the process (`handle_alloc_error`, the policy
`Box::new` / `Rc::new` use) — it never returns null and is not catchable.

Sema's `hir_analyses::thread_locality` proves, per class, that a `Shared<T>`
handle never crosses a `spawn` boundary. Codegen then emits a plain
load/add/sub/store instead of the `atomicrmw` (and skips the last-drop fence)
for that class's strong-count traffic — see
[`../../sema/analyses/lowering-stamps/layout-and-dispatch.md`](../../sema/analyses/lowering-stamps/layout-and-dispatch.md#thread_locality).

## `mem/heap/memory.rs` — the huge tier

`__axle_runtime_huge_alloc` (Linux THP path) and `__axle_runtime_huge_calloc`
(zero-fill honoured), paired with `__axle_runtime_huge_free`.

The release side discriminates on the pointer's **alignment**, not on the size
it was handed: only an `mmap` base is 2 MiB-aligned, and the platform axis plus
the under-pressure fallback both leave a libc pointer under a huge size. Whether
*this* pointer came from `mmap` is the one fact sema cannot have, because it is
decided after sema stamped the tier.

## `mem/recycle/block_cache.rs` — the recycler mechanism

`BlockCache<ALIGN, STEP, N>`: a thread-local, per-size-class intrusive LIFO. A
freed block is pushed instead of returned to the allocator; the next same-class
allocation pops it.

| Property | Value / rule |
|---|---|
| Depth cap | `DEPTH_CAP` = 64 per class per thread — bounds a *live* thread's resident set |
| Thread exit | `drain`, called from each tier's `teardown` — a `thread_teardown::run` participant, and the last two — bounds a *dead* thread's |
| OOM policy | `alloc` aborts; `try_alloc` returns null |
| `ALIGN` / `STEP` | per-instance (a property of what is stored), checked at monomorphisation by `_PARAMS_ARE_SOUND` |

The drain is not optional bookkeeping: in a language whose `spawn` is an OS
thread, a loop that spawns is otherwise a loop that retains — bounded per
thread, unbounded over a program's life. Splitting `alloc` from `try_alloc` is
what lets one mechanism serve two tiers with opposite OOM policies. Full
treatment: [`../../memory/runtime/block-cache.md`](../../memory/runtime/block-cache.md).

### The two instances

| | `shared_cache.rs` | `string_cache.rs` |
|---|---|---|
| Stores | `Shared<T>` blocks | string buffers |
| `ALIGN` / `STEP` | 16 / 16 | 8 / 8 |
| Classes | 64 → totals `[16, 1024]` | 128 → totals `[8, 1024]` |
| Symbols | `axle_shared_cache_alloc` / `_free` | `axle_string_pool_alloc` / `_free` |
| OOM | aborts | returns null, so `AxleString::build` can raise |

Both pairs are `#[no_mangle]` so the inlinable leaves can name them across the
standalone-crate boundary. A cross-thread free lands in the freeing thread's
cache — sound, because a block reaching that path is already dead. The string
tier's reuse invariant holds because the layout has exactly one allocation site
(`marshal::alloc_string_uninit`) and one release site (`axle_string_free`);
codegen's inlined clone fast path duplicates the *formula*, not the allocator,
so it calls the same pool symbol.

## `concurrency/frame_pool.rs` — spawn-args and coroutine frames

Thread-local pool of recycled `spawn_args` / coroutine-frame blocks, keyed by
exact slab size rather than by rounded class.

| Entry point | Behaviour |
|---|---|
| `frame_pool::alloc(size)` | pop a matching slab, else `malloc` |
| `frame_pool::free(ptr, size)` | push it back |

Used by `axle_spawn_args_alloc` / `_free` (thread world) and `axle_coro_create`
/ `Done`-cleanup (async world). Thread-local, so there is no contention; blocks
that cross threads are reclaimed on the consuming thread.

## `mem/stats/alloc_stats.rs` — counting stand-ins

Linked only when `axle build --alloc-stats` is on. Nine `__axle_stats_*` shims
(the libc four, the huge trio, the string-pool pair) feed five atomic counters
plus a 32-band power-of-two histogram of requested sizes, printed at exit as two
fixed-shape lines. `report` prints when there is something to print and is
silent otherwise. See
[`../../overview/introspection.md`](../../overview/introspection.md).

## Limits

- **`frame_pool` and the arena are invisible to `--alloc-stats`.** The redirect
  renames module-level declarations; an allocation Rust code performs *inside*
  the staticlib makes no such call. The arena's chunks and `Shared<T>`'s blocks
  are out of its reach.
- **The huge tier is Linux-only.** Every other platform, and every
  under-pressure fallback, returns a libc pointer — which is why release
  discriminates on alignment.
- **The recycler's invariant is unenforced across the boundary.** A block
  allocated with an exact total and freed into a rounding class hands the next
  caller fewer bytes than the class promises. Both ends go through the cache, or
  neither; nothing in the type system checks this.
- **`drain` bounds a thread the runtime spawned.** It runs from
  `thread_teardown::run`, which the main thread and any thread this runtime did
  not spawn never call, so for those the cap is the only live bound. Harmless at
  exit, since the process reclaims the same memory.

## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`concurrency.md`](concurrency.md) — threads, tasks, the event loop
- [`ffi-and-exceptions.md`](ffi-and-exceptions.md) — marshalling and exception dispatch
- [`native-ir-leaves.md`](native-ir-leaves.md) — which of these leaves are inlined into user code
- [`../../memory/`](../../memory/) — the model these allocators implement
