# Memory — allocators, refcount, recyclers

Every allocator `axle_runtime` owns.

**Sema picks the tier and codegen calls the symbol; nothing here decides
placement.**

```text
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

## Landing map

| Path | Owns | Entry symbols |
|---|---|---|
| `mem/arena/` | the bump allocator, one per execution context | `axle_arena_alloc_slow`, `axle_arena_reset_to_mark`, `axle_arena_push_finalizer`, `axle_arena_ops_register`, `axle_arena_blob_alloc`, `axle_arena_blob_free`, `axle_arena_free_all` |
| `mem/shared/refcount.rs` | strong-count traffic and the weak decrement | `axle_refcount_increment` / `_decrement`, `axle_weak_decrement` |
| `mem/shared/shared_obj.rs` | the `Shared<T>` block — alloc, free, weak ops | `axle_shared_alloc`, `axle_shared_free`, `axle_shared_dealloc`, `axle_shared_downgrade`, `axle_weak_upgrade` |
| `mem/heap/memory.rs` | the huge tier (Linux THP) | `__axle_runtime_huge_alloc` / `_calloc` / `_free` |
| `mem/recycle/block_cache.rs` | the recycler mechanism itself | `BlockCache<ALIGN, STEP, N>` |
| `mem/recycle/shared_cache.rs` | the `Shared<T>` instance of the recycler | `axle_shared_cache_alloc` / `_free` |
| `mem/recycle/string_cache.rs` | the string-buffer instance of the recycler | `axle_string_pool_alloc` / `_free` |
| `concurrency/frame_pool.rs` | spawn-args and coroutine frames | `frame_pool::alloc` / `free` |
| `mem/stats/alloc_stats.rs` | counting stand-ins, linked only under `--alloc-stats` | twelve `__axle_stats_*` shims |
| `mem/stats/alloc_track.rs` | the address tracker behind the shims: double-free abort, per-call-path charge, size of each block still out | `track_alloc`, `track_free` (`Returned`), `take_live`, `live_bytes` |
| `mem/stats/counted_strings.rs` | which string buffers the pool shim handed out, and at what size | `note_counted_string`, `take_counted_string` |
| `mem/stats/shim_guard.rs` | the per-thread re-entrancy guard every tracker map takes | `outside_shim` |
| `mem/stats/resize.rs` | the two counting stand-ins that resize a block | `__axle_stats_realloc`, `__axle_stats_buffer_realloc` |
| `mem/stats/released_fill.rs` | filling a released block, bounded by what it holds | `BlockExtent` |
| `mem/stats/alloc_report.rs` | the tally a measured process prints on exit | `report` |
| `mem/stats/live_blocks.rs` | the listing of blocks still out at exit | `report` |
| `mem/recycle/freed_fill.rs` | the freed-block pattern, shared with the recycler | `FREED_BYTE`, `fill_freed` |
| `mem/stats/module_release.rs` | the door the runtime frees module-allocated blocks through, and the hook the string recycler reports every release to | `release_module_block`, `release_module_array`, `ModuleRelease::StringBlock` |
| `mem/stats/module_release_count.rs` | the counting side of that door, installed by the shims as its hook | `record_module_release` |
| `mem/stats/recorder_slot.rs` | the one-load hook slot both doors share: a fn pointer behind an `AtomicPtr`, null until a diagnostic build installs a recorder | `RecorderSlot<Event>` |
| `mem/stats/shared_block_trace.rs` | the door `shared_cache` reports each block through; the profiler installs the recorder (`alloc_track::record_shared_block`) when its first hook runs | `trace_shared_block`, `untrace_shared_block`, `SHARED_BLOCKS` |

## `mem/arena/` — bump allocator, one per execution context

64 KiB chunks with a chunk free-list. A request larger than a chunk bypasses the
pool and is served as a big allocation, recorded in the context's list.

**One arena per execution context** — a thread's own frame, or a stackful task
running on it:

- `slot.rs` parks the arena on the context's `ctx_extra` while another runs;
- every switch site moves both halves around `axle_task_switch` (`switch_in`
  on the way in, `hand_state_back` on the way back, through
  `arena::switch_arena`) — the five globals through a blob the program
  registers four operations over, the chunk bookkeeping through the slot.

See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

| Symbol | Role |
|---|---|
| `axle_arena_alloc_slow` | the emitted bump; on exhaustion swaps a chunk and writes the five `@axle_arena_*` globals back |
| `axle_arena_reset_to_mark` | the emitted rewind; the mark/compare/store half is inlined, only the chunk-popping cold edge is a call |
| `axle_arena_push_finalizer` / `axle_arena_finalizers_len` / `axle_arena_run_finalizers_to` | the rewind-time destructor list; the rewind runs only the finalizers registered after its mark |
| `axle_arena_ops_register(blob_new, save, load, release)` | the program's four arena operations, registered from the entry prologue; the switch calls through them |
| `axle_arena_blob_alloc(size)` / `axle_arena_blob_free(blob, size)` | the block of one arena blob, called by the program's `blob_new` / `blob_release`; runtime-internal, so `--alloc-stats` counts neither end |
| `@axle_arena_cursor` / `@axle_arena_chunk_base` / `@axle_arena_chunk_end` / `@axle_arena_chunks_len` / `@axle_arena_bigs_len` | the codegen-emitted globals the inlined fast path reads and writes — thread-local storage, carrying the live context's words |
| `axle_arena_free_all` | settles the context that is live; also called by `axle_unhandled_exception` before exit |
| `axle_arena_allocate` / `axle_arena_mark` / `axle_arena_reset` | legacy / whole-pool — **codegen never emits them**; see [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md) |

### OOM aborts

When no chunk or big block can be obtained, the runtime raises `IllegalStateException` through `marshal::raise` and returns null. The two messages are `arena: out of memory allocating chunk` (`bump.rs`) and `arena: out of memory (big alloc)`.

A null from the slow path never reaches the constructor. Codegen's checked allocation door (`emit_refusable_alloc` in `axle_codegen_lowering/src/mem/array_alloc_guards.rs`) tests the result and calls `axle_panic_msg`, which prints the refusal and exits.

For the arena the message is `arena allocation: out of memory`. The process ends before the `IllegalStateException` the runtime raised could be caught.

## `mem/shared/refcount.rs` + `mem/shared/shared_obj.rs` — the `Shared<T>` header

A 16-byte header, Arc/Weak model:

```text
[ strong: AtomicU32 | weak: AtomicU32 | size: u64 ]
```

- strong drops the payload at 0;
- the block is freed when weak (which the strong references collectively hold one
  of) also reaches 0.

| File | Symbols |
|---|---|
| `shared_obj.rs` (alloc + free + weak ops) | `axle_shared_alloc`, `axle_shared_free(ptr)` (reads `size` back from the header so call sites need not thread it through), `axle_shared_downgrade` (weak++), `axle_weak_upgrade` (CAS strong iff non-zero → ptr or null) |
| `refcount.rs` (strong-count traffic + the weak decrement) | `axle_refcount_increment`, `axle_refcount_decrement`, `axle_weak_decrement` (weak--, dealloc at 0) |

- **`Acquire` fence on the last drop**; saturate-or-abort on counter overflow.
- **OOM in `axle_shared_alloc` aborts the process** (`handle_alloc_error`, the
  policy `Box::new` / `Rc::new` use) — it never returns null and is not
  catchable.

### Single-threaded classes skip the atomics

Sema's `hir_analyses::memory::thread_locality` proves, per class, that a `Shared<T>`
handle never crosses a `spawn` boundary. Codegen then emits a plain
load/add/sub/store instead of the `atomicrmw` (and skips the last-drop fence) for
that class's strong-count traffic — see
[`../../sema/analyses/lowering-stamps/layout-and-dispatch.md`](../../sema/analyses/lowering-stamps/layout-and-dispatch.md#thread_locality).

## `mem/heap/memory.rs` — the huge tier

`__axle_runtime_huge_alloc` (Linux THP path) and `__axle_runtime_huge_calloc`
(zero-fill honoured), paired with `__axle_runtime_huge_free`.

**The release side asks a registry, not the size it was handed.**
`axle_runtime::mmap_registry` records each live `mmap` block with its mapped length. `__axle_runtime_huge_free` unmaps a recorded base and calls `libc::free` on anything else.

The reason is that a huge-sized pointer can come from libc in two ordinary cases:

- a dynamic-count buffer whose tier no stamp carries;
- an `mmap` that failed under pressure and fell back to libc.

Sema cannot know which allocator served a given block, because that is decided at run time.

## `mem/recycle/block_cache.rs` — the recycler mechanism

`BlockCache<ALIGN, STEP, N>`: a thread-local, per-size-class intrusive LIFO. A
freed block is pushed instead of returned to the allocator; the next same-class
allocation pops it.

| Property | Value / rule |
|---|---|
| Depth cap | `DEPTH_CAP` = 64 per class per thread — bounds a *live* thread's resident set |
| Thread exit | `drain`, called from each tier's `teardown`, which `thread_teardown::run` calls on every runtime-spawned thread. Bounds a *dead* thread's retention. |
| OOM policy | `alloc` aborts; `try_alloc` returns null |
| `ALIGN` / `STEP` | per-instance (a property of what is stored), checked at monomorphisation by `_PARAMS_ARE_SOUND` |

Two design points the table does not carry:

- **The drain is not optional bookkeeping.** Wherever the runtime creates a
  thread, a loop over that creation is otherwise a loop that retains — bounded
  per thread, unbounded over a program's life.
- **Splitting `alloc` from `try_alloc`** is what lets one mechanism serve two
  tiers with opposite OOM policies.

Full treatment: [`../../memory/runtime/block-cache.md`](../../memory/runtime/block-cache.md).

### The two instances

| | `shared_cache.rs` | `string_cache.rs` |
|---|---|---|
| Stores | `Shared<T>` blocks | string buffers |
| `ALIGN` / `STEP` | 16 / 16 | 8 / 8 |
| Classes | 64 → totals `[16, 1024]` | 128 → totals `[8, 1024]` |
| Symbols | `axle_shared_cache_alloc` / `_free` | `axle_string_pool_alloc` / `_free` |
| OOM | aborts | returns null, so `AxleString::build` can raise |

Three invariants around them:

- Both pairs are `#[no_mangle]`, so the inlinable leaves can name them across
  the standalone-crate boundary.
- **A cross-thread free lands in the freeing thread's cache** — sound, because a
  block reaching that path is already dead.
- The string tier's reuse invariant holds because the layout has exactly **one
  allocation site** (`marshal::alloc_string_uninit`) and **one release site**
  (`axle_string_free`); codegen's inlined clone fast path duplicates the
  *formula*, not the allocator, so it calls the same pool symbol.

## `concurrency/frame_pool.rs` — spawn-args and coroutine frames

Thread-local pool of recycled `spawn_args` / coroutine-frame blocks, **keyed by
exact slab size** rather than by rounded class.

| Entry point | Behaviour |
|---|---|
| `frame_pool::alloc(size)` | pop a matching slab, else the global allocator |
| `frame_pool::free(ptr, size)` | push it on the freeing thread's list; a full bucket returns it to the global allocator |

Used by `axle_spawn_args_alloc` / `_free` (thread world, `concurrency/thread/spawn_args.rs`).
Coroutine frames take the same door on the allocation side: codegen's
`coro_create.rs` allocates the machine's frame through `alloc_raw_struct`,
which calls `axle_spawn_args_alloc`. Thread-local, so there is no contention.
The free-list is the *freeing* thread's, and a block freed on another thread
than the one that minted it parks there too: every block comes from the one
global allocator with the same `(size, FRAME_ALIGN)` layout, so any thread may
hand it out again or release it. Crossing costs reuse, not safety, and the
retention is bounded by `BUCKET_CAP` per size per thread, returned at the
thread's teardown.

**Unverified:** the release that pairs a coroutine frame with the pool. The
codegen emissions of `axle_spawn_args_free` are the argument-block free shared
by the thunk and the reclaim function (`concurrency/launch/args_block.rs`), and the
composite-result unbox (`concurrency/await_op.rs`).

## `mem/stats/alloc_stats.rs` — counting stand-ins

**Linked only when `axle build --alloc-stats` is on.**

### What the tally counts

A release counts only for a block a shim handed out.

| Event | `allocs` | `frees` | Reported apart |
|---|---|---|---|
| a block handed out | +1 | | |
| an allocation that came back empty | | | |
| release of a known block | | +1 | |
| release of null | | | |
| release of a block no shim knows | | | `foreign_frees` |
| second release of one block | | | abort, `DOUBLE FREE` |
| resize of a known block | +1 | +1 | |
| resize from null | +1 | | |
| resize to zero | | +1 | |

The tracker leaves no tombstone for an address it never saw.

### Freed blocks are filled

A known block is overwritten with `FREED_BYTE` before it goes back.

| Release | Bound of the fill |
|---|---|
| libc block (`free`, a module release, a resize) | requested size, and never past the allocator's usable size |
| huge tier | requested size, and never past the stated size |
| string buffer | requested size, then the recycler writes its free-list link |

```text
  release of ptr
      │
      ▼
  tracker: live?  ──no──▶  nothing written
      │ yes
      ▼
  tombstone ─▶ fill ─▶ real release
```

- A resize of a known block always **moves** it (new block, copy, fill, release),
  so every stale pointer reads the pattern. A failed allocation leaves the old
  block live.
- A profiled run fills nothing and resizes through the real door.
- The fill cannot help once the allocator hands the address out again.
- A build without `--alloc-stats` reaches none of this.

### Blocks still live

Printed after the histogram, only when a block is still out.

```text
axle-alloc-stats: live_blocks=<n> live_bytes=<n>
axle-alloc-stats: live size=<n> count=<n> kind=block|string
axle-alloc-stats: live_other groups=<n> live_blocks=<n> live_bytes=<n>
```

Groups are one size and one kind, largest holding first, bounded by
`LIVE_GROUPS_SHOWN`. No allocation site is named: the redirect renames
declarations, so no call site passes one.

### The shims

- twelve `__axle_stats_*` shims — the libc four, the huge trio, the buffer grow,
  the string-pool pair, the owned-string drop (`axle_string_free` reaches the
  recycler from inside the staticlib, so it is redirected itself), the exception
  free (a thrown object is a counted `malloc` that the runtime releases);
- a string release is counted only for a buffer the string-pool shim handed out
  (a map in `counted_strings.rs`, apart from the double-free tracker because
  the recycler reuses addresses). A string the runtime built inside the staticlib
  is counted at neither end, so the two ends of one block always share a mechanism;
- a release the runtime makes itself of a block the module allocated is counted
  through `mem/stats/module_release.rs`: `release_module_block` (a task's owned
  result, an owned frame slot) and `release_module_array` (a join's children
  buffer). Each performs the release it
  always did, preceded by one relaxed load of a hook the shims install on their
  first allocation; with none installed that is all it costs. The hook counts the
  release only when the tracker knows the block as handed out by a shim, so a
  block the module never counted adds nothing on return. The test and the
  tombstone are one critical section (`take_live`), so two threads releasing one
  block cannot both count it;
- every string release reaches `string_cache::axle_string_pool_free`, which
  records `ModuleRelease::StringBlock` through the same hook before the block
  goes back: the counting stand-ins, the exception free and payload release,
  thread teardown, `printf` and the marshalling helpers are counted by one door,
  so a counted base leaves the membership set on its first release and a base
  the recycler reissues to a runtime-built string is never counted back;
- feeding five atomic counters plus a 32-band power-of-two histogram of
  requested sizes;
- printed at exit as fixed-shape lines. `report` always answers in a
  measured build, a zero tally included — silence read as an unwired flag.

See [`../../overview/introspection.md`](../../overview/introspection.md).

## Limits

- **`frame_pool` and the arena are invisible to `--alloc-stats` as allocators.**
  The redirect renames module-level declarations; an allocation Rust code
  performs *inside* the staticlib makes no such call. What the runtime *releases*
  of a block the module allocated (a coroutine frame's owned slot, a join's
  children buffer) is counted through `module_release`. The arena's chunks, `Shared<T>`'s
  blocks, the frame pool's argument blocks and frames, and task stacks are out
  of the allocator counters' reach; a program made only of them reports `allocs=0`.
- **The huge tier is Linux-only.** Every other platform, and every
  under-pressure fallback, returns a libc pointer, which is why release
  consults the mapping registry.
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

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Arena OOM exception | The runtime raises `IllegalStateException`, but the codegen null check exits the process first, so the exception is not catchable on the emitted path. | `axle_codegen_lowering/src/alloc/arena_alloc.rs` (`ARENA_REFUSAL`) and `mem/arena/bump.rs`. |
| Coroutine frame release through the pool | Unverified: the allocation side is `axle_spawn_args_alloc`; the pairing release was not located. | The coroutine frame's release path, once located. |
| Huge tier off Linux | Not provided. Every other target falls back to libc. | A Windows large-page path (needs a privilege token) or a macOS hint. |

