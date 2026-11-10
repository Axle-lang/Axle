# Arena — bump allocator, one per execution context

**What.** A bump allocator with a chunk freelist. Chunks are a fixed 64 KiB,
and each execution context owns one arena.

**Why.** Request-scoped work allocates many small objects and releases them all
at once. A bump pointer makes each allocation a pointer add, and a rewind frees
the whole batch without visiting each object. An HTTP handler serves N requests
by bumping in the same chunk, and while its working set fits the freelist cap
(see Chunk layout) it does not reach `malloc` after warm-up.

**How.** Sema marks a function or loop body whose allocations are frame-scoped.
Codegen emits an inlined mark on entry and an inlined rewind on every exit. The
runtime owns the chunk table and the slow paths.

An execution context is a thread's own frame or a stackful task running on it.
A switch is between two contexts of **one** thread, so an arena is only ever
entered on the thread whose live globals it belongs to: the block of a task
another carrier is to run crosses before the task has allocated anything, and from
its first instruction the task stays on that carrier. What a task adds is that
a thread hosts *several* live contexts at once, and each takes its own.

**Who decides, who emits.** Sema alone decides that an object lives in the arena
(`ArenaAlloc`) and that a function or loop body needs a mark and a rewind
(`uses_arena`, `arena_per_iteration`). Codegen emits the bump, the mark and the
rewind, and reads those stamps; it never walks the HIR to find them.

| Scope | Who decides | Mark and rewind | Cold path |
|---|---|---|---|
| Per function | `escape::arena::promote_arena_allocations` plus `hir_analyses::effects::arena_usage` (`uses_arena`) | entry block and every exit | `axle_arena_reset_to_mark` when chunks or big blocks were pushed |
| Per loop iteration | `hir_analyses::memory::loop_arena_scope` (`arena_per_iteration`) | body entry and every body exit edge | the same reset |

```
 HeapAlloc ── StackPromoter kept it on the heap
      │
      ▼ escape::arena::promote_arena_allocations (frame-escape fixpoint)
 ArenaAlloc ──► alloc/arena_alloc.rs::emit_bump_check
                  ├─ fast: cursor bump, fits in chunk ──► object pointer
                  └─ slow: axle_arena_alloc_slow(...) ──► new chunk, or abort on refusal
      │   (class with a non-trivial teardown)
      ├─► axle_arena_push_finalizer(ptr, dtor)
      ▼ function or loop exit
 inlined reset: counts unchanged → store cursor
                counts moved   → axle_arena_reset_to_mark(...)  (pops chunks, runs finalizers LIFO)
```

## Public ABI

Which side of the FFI boundary each entry lives on is the load-bearing half of
this table — the hot path is emitted IR, not a call.

```
inlined in generated code
  bump of the cursor slot            → the ArenaAlloc hot path; no call, no symbol
  mark                               → (chunks_len << 48) | (bigs_len << 32) | (cursor & 0xFFFFFFFF)
  rewind, no chunk/big change        → a bare store to @axle_arena_cursor

FFI, emitted
  axle_arena_alloc_slow(size, cursor, base, end, chunks_len, bigs_len)
                                                   → full chunk / oversized request (out-pointers)
  axle_arena_reset_to_mark(mark, cursor, base, end, chunks_len, bigs_len)
                                                   → cold edge: pops + frees, writes the globals back
  axle_arena_push_finalizer(ptr, dtor)             → one call per non-Trivial promoted class

FFI, never emitted by codegen
  axle_arena_allocate(size)          → the pre-inline entry point; per-chunk legacy_cursor
  axle_arena_mark()                  → the runtime twin of the inlined pack, for the runtime's own callers
                                       (each count has 16 bits: the allocation paths refuse to push the
                                       65 535th chunk or big allocation, so a mark never names fewer
                                       entries than exist and a rewind never frees one that predates it)
  axle_arena_reset()                 → whole-pool release
  axle_arena_free_all()              → settles the context that is live (also called by axle_unhandled_exception)

FFI, emitted once
  axle_arena_ops_register(blob_new, save, load, release)
                                     → the program's four arena operations, registered from the
                                       entry prologue; the runtime calls through them around a switch

internal, emitted
  __axle_program_arena_ops_blob_new()   → one zeroed blob: the five globals as the program spells them
  __axle_program_arena_ops_save(blob)   → the live globals into the blob
  __axle_program_arena_ops_load(blob)   → the blob's globals back into the live state
  __axle_program_arena_ops_blob_release(blob) → hand one blob back
```

Source: `axle_runtime/src/mem/arena/` (the `axle_runtime::arena` module path
stays flat via a `#[path]` alias in `lib.rs`) — `mod.rs` holds the C surface
above, `state.rs` the running context's arena and the one borrow that reaches
it, `slot.rs` the arena a context parks while it is not the one running,
`chunk.rs` the fixed-size block, `bump.rs` the cursor and the two ways an
oversized request is served, `legacy.rs` the whole-pool entry points no
compiled program calls (`axle_arena_allocate`, `axle_arena_reset`), and
`finalizers.rs` the destructors a rewind runs before recycling the bytes under
them.

**The mark and the common reset are inlined — no FFI call on the hot
path** (the win lands at `-O0`). Codegen packs the mark from three
thread-local globals — `(chunks_len << 48) | (bigs_len << 32) | (cursor &
0xFFFFFFFF)` — the exact layout the runtime `axle_arena_mark` produces. The
inlined reset unpacks the marked counts and, when they still equal the live
`@axle_arena_chunks_len` / `@axle_arena_bigs_len` globals (no chunk swap /
big alloc since the mark), rewinds with a bare `store` to
`@axle_arena_cursor`. `axle_arena_reset_to_mark` is entered only on the cold
edge where chunks/bigs must be popped and freed — it then writes every
global back, including the two counts. The runtime cannot name these
globals, so each slow-path call is handed their addresses.

`axle_arena_reset` is a whole-pool release and **codegen never emits
it**: see the nesting contract below.

## The arena travels with the context

### Why both halves move on every switch

A rewind reclaims chunks the *globals* name. A context that yields without
giving them up leaves its objects in the very state the next context
accumulates into: the next one's mark sits above them, and its rewind drains
the parked context's registered destructors and pops the chunk it lives in — a
use-after-free of objects its owner still holds.

So both halves of an arena move on every switch, and either alone is corrupt:

| Half | Moved alone, it hands the incoming context… |
|---|---|
| the five globals | a cursor into the outgoing one's chunk table |
| the runtime bookkeeping (`chunks` / `freelist` / `big_allocs` / `finalizers`) | a cursor into chunks the outgoing one has since returned to the freelist |

### The pair rides `ctx_extra`

The context carries the pair on one word the switch leaves untouched,
`ctx_extra` (see `TaskContext` in `crates/4-runtime/axle_runtime/src/concurrency/task/tcb.rs`). It holds an `ArenaSlot`: the blob — the
five globals as the program spells them — and the `ArenaState`.

The blob is opaque to the runtime, which is why the program offers four
operations over it (`axle_arena_ops_register`, emitted from the entry prologue)
rather than four named symbols: the globals carry `internal` linkage the
runtime could not reach. `save` moves the live globals into one context's blob,
`load` moves another's back, and the pair is an involution.

### Where each slot lives, and when it is released

| Context | Slot minted | Slot lives | Released |
|---|---|---|---|
| a thread's own frame | at the first switch-in, unconditionally | a thread-local, not the frame's `TaskContext` (which the carrier rebuilds at every switch site) | at thread teardown, beside every other per-thread cache |
| a parked task | with its control block | its control block | when that block is dropped — when the task finishes, or at thread end when the task table that files a still-parked block is cleared, which is also where those parked destructors run |

A thread's frame mints its slot unconditionally because the switch is the last
moment the question can be answered: a slot created only when an allocation
demanded one would be created by the context that found it missing, by which
time this frame's arena is already the live one with nowhere left to park.

The live arena's own registered finalizers run right after the task table is
cleared and before the reactor, the handoff inbox and the sleep object are
released, since they are user code that may reach any of them; the arena's
memory goes later.

### Registration is a whole-program question

Does any function of the final HIR allocate in the arena (`uses_arena` /
`uses_arena_finalizers`)? It is asked of the program rather than of `main`,
because the function that allocates is rarely the one that hosts the switch.
A false negative leaves the runtime holding no operations table: the switch
then moves the chunk bookkeeping while the five globals stay where they were —
an arena a parked context cannot get back, silently.

Source: `axle_runtime/src/mem/arena/slot.rs` is the context's half;
`axle_codegen/src/hir_codegen/alloc/arena_ops.rs` is the program's.

## Hot path: `reset_to_mark`

`axle_arena_reset_to_mark(mark)` rewinds the thread's arena to a
captured position in O(chunks-since-mark), without touching
system malloc. Chunks taken after the mark return to the freelist; the
memory stays live and is ready for reuse on the next bump. Everything
allocated *before* the mark is untouched.

An HTTP worker serves N requests:
1. First request: mark at entry, bump in chunk 0 (allocated for the first time)
2. Rewind at end: chunk 0 returns to freelist
3. Next request: bump in chunk 0 (reused, already hot in cache)

No `malloc` after warm-up.

## The nesting contract

One chunk pool is shared by **every live frame of one execution context**. A
frame that released the whole pool on exit would reclaim the arena objects the
frames below it are still holding — a use-after-free across the call boundary,
silent and unchecked.

So an arena-using frame captures the bump position it *inherited* and
rewinds to exactly that: it returns the allocator to the state it found
it in, and nothing more. That is what lets one arena function call
another.

Test: `tests/samples/compile_pass/memory/arena_nested_call_no_uaf.axle`,
and `test_reset_to_mark_nested_scopes_preserve_outer_allocation` in the
runtime.

## When sema picks the arena

Sema runs two escape passes back-to-back inside
[`hir_passes::escape`](../../../../crates/2-sema/axle_sema/src/hir_passes/memory/escape):

1. **Stack promotion** ([`promoter::StackPromoter`]) — rewrites any
   `HeapAlloc` whose `HirNodeId` does **not** appear in any escape
   position to `StackAlloc`. A `new Class(..)` **constructor argument**
   only counts as an escape when the constructor *retains* it (an `own`
   parameter stored into a field): a `borrow` read-through argument is a
   frame-local temporary and stays stack-promotable, mirroring the arena
   pass's `place_ctor_arg` and the plain-call retention check
   (`collector::mark_retained_ctor_args`, gated on `allocation_ctor_args`).
2. **Arena promotion** ([`arena::promote_arena_allocations`]) — for
   every `HeapAlloc` that survived the stack pass (so it escapes
   *somewhere*), computes a **frame-escape** fixpoint over the alloc
   dependency graph (parent ctor args, struct fields, array elements,
   field writes through a local-receiver). An alloc whose only escape
   paths terminate in scope-only positions — never `return`, `throw`,
   `spawn`, a `Param`/`Deref` lvalue write, or a callee taking ownership
   — is rewritten to `ArenaAlloc`. A class with a destructor is promoted
   with a registered finalizer (see
   [Destructors on rewind](#destructors-on-rewind--a-registration-not-a-walk));
   a stdlib handle class, and a class whose non-trivial verdict names no
   destructor function, are skipped.

A **borrow read-through** constructor argument (the container reads its
fields and stores no reference) is NOT an arena trigger — it stack-promotes,
because the temporary never outlives the frame:

```axle
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    pub n : i64;
    constructor(a : Wrap, b : Wrap) { self.n = a.value + b.value; }
}

fn work(k : i64) : i64 {
    let p : Pair = new Pair(new Wrap(k), new Wrap(k + 1));
    return p.n;
}
```

Post-`escape_promote` HIR — all three stack, so LLVM SROA dissolves them to
registers (the same elision C++/Rust perform on such temporaries):

```
let p : Pair* = stack Pair(stack Wrap(param#0), stack Wrap((param#0 + 1)));
```

The arena fires instead for an object that genuinely **escapes its lexical
block but not the frame** — e.g. its reference is stored into a frame-local
aggregate (an array / struct field / enum payload) that itself does not
`return`, `throw`, or otherwise leave the frame. Those storage arms
(`StructInit`, `ArrayInit`, `EnumCtor`) mark the child as escaped, it
survives the stack pass, and the arena pass's frame-escape fixpoint proves it
scope-only → `ArenaAlloc`.

### The owned object graph — the child's tier follows the container's

A container that **owns** its children (`a : Wrap` as a field) earns a
*synthesised* destructor that frees each child with `libc::free`, so an owned
child can never be an arena object: the arena walker force-marks a
`HeapOwned<class>` value stored into a field as frame-escaping. Its owned
children must therefore **follow the container's tier** when it is stack —
stack with a stack container — and stay heap otherwise. This is a stack story,
not an arena one.

The children are allocated inside the constructor, where the write target
is `self` — a receiver parameter — so the per-function escape walker would
treat them as escaping and keep them on the heap. The
`axle_sema::hir_passes::dispatch::ctor_inline` pre-check pass lifts that. At a
`let p = new C(pure args)` site whose class `C` is a base-less
**synth-only-dtor** container with a straight-line constructor (one
`self.field = new LeafChild(...)` or pure-leaf per field), it splices the
constructor body in as explicit statements:

```
let p : Pair* = stack Pair();          // ctor call elided (recorded site)
p.a = stack Wrap(v1);                    // self → local receiver
p.b = stack Wrap(v2);                    // follows the stack container
```

`self` becomes the container local, so `p.a = new Wrap(...)` is a store
through a **local** receiver. The `owned_stack` step (between the stack
pass and the arena sub-pass) then promotes each single-write owned-heap
**leaf** child of a `StackAlloc` container to `StackAlloc` too — no
fixpoint needed, since the container being stack is itself the proof it
doesn't escape. When **every** owned field is promoted the container is
stamped `HirLocal::frame_reclaims_owned_graph` and `drop_insertion`
**elides** its `StackDtor`: promotion of every child ⟺ elision of the
destructor is one atomic fact — a stack child freed by `libc::free` would
corrupt the frame, and eliding the dtor is also what unblocks SROA on the
container alloca (the `__dtor(&self)` call would otherwise take its
address, so LLVM collapses the whole graph to registers). A child that
itself owns heap (a nested container), a user-dtor class, a reassigned
field, or an escaping container all keep the heap path unchanged.

The un-inlined `C::__ctor` stays in the program: an escaping
`new C(...)` (returned / stored / thrown) still calls it and frees on the
normal `dtor + free` path. Where the fold applies, the per-iteration
`malloc`/`free` pair disappears entirely — the micro-benchmark that holds this
is `tests/bench/memory/arena_micro/arena_micro.axle`.

## When codegen emits the mark and the rewind

For any function whose body reaches an `HirExprKind::ArenaAlloc`, codegen emits the **inlined mark** in the **entry block** — where it dominates every exit — and the **inlined reset** at every exit point. Neither is an FFI call on the hot path: the mark packs the count/cursor globals, and the reset restores the cursor with a bare `store` whenever the counts are unchanged, dropping to `axle_arena_reset_to_mark` only when chunks/bigs must be freed. The decision is made in sema: the `hir_analyses::effects::arena_usage` pass walks each body once and stamps `HirFunction.uses_arena`. Codegen reads that flag off the enclosing `HirFunction` (`current_fn().uses_arena`) and never re-walks the HIR — arena-free functions pay nothing.

Emit order at return:
1. Flush pending `defer`s (LIFO)
2. the inlined reset (fast `store`, or the cold `axle_arena_reset_to_mark`)
3. `ret`

Unwind exits run the same chain (`ctx::cleanup::steps::emit`), so a `throw` crossing an arena frame rewinds it. The `unreachable` terminator (panic / abort fall-through) emits neither — the chain would itself be unreachable.

## Destructors on rewind — a registration, not a walk

A rewind is a **bulk free**: chunks return to the freelist as raw bytes, and the
runtime has no record of what objects lived in them. So nothing about the
*memory* can find a destructor to run, and a rewind that walked its objects
would defeat the O(chunks) reclaim cost the tier exists for.

What runs instead is a **list the allocation sites build**. When
`hir_passes::escape::arena` promotes a class whose finalization is not
`Trivial`, the site emits `axle_arena_push_finalizer(ptr, dtor)`; the rewind
drains the list LIFO down to the frame's mark before reclaiming the chunks. One
push per object that *carries* a destructor, nothing for the POD case — so the
bulk-reclaim model holds, because the list holds only what needs it. The frame's
finalizer count is a separate fact, read by a real call (`axle_arena_finalizers_len`)
rather than another field of the mark word — a count that must be
re-read after any nested registration has no inlined fast path to justify
widening the word for it. A frame with no finalizer therefore keeps its
rewind-by-`store` and pays one call, and the call answers zero.

The drain collects into a local vector *before* running anything, outside the
thread-local borrow: a destructor may itself allocate in the arena, and running
it while the list is borrowed would re-enter.

What decides promotion is the taxonomy, not a single `has_dtor` bit:

| `ClassFacts::finalization` | Meaning | Arena |
|---|---|---|
| `Trivial` | no destructor anywhere in the chain | promoted, no registration |
| `FieldRelease` | synthesised: releases owned fields, runs no user code | promoted, registered |
| `UserEffecting` | a `drop()` is reached through the chain — arbitrary effects | promoted, registered |

The verdict is folded along the inheritance chain, so `class B : A` where `A`
has a user `drop()` is `UserEffecting` even when `B`'s own destructor is
synthesised. A class whose verdict allows promotion but which registers no
destructor **function** is not promoted — there would be nothing to push, and
refusing the tier is the direction that cannot skip an effect.

`defer obj.close()` remains available and still flushes LIFO **before** the
rewind (see [`../runtime/destructors.md`](../runtime/destructors.md)); it is a
choice, not the only way to get cleanup out of an arena.

## Scoping

- **Per-function scope.** Every function with an `ArenaAlloc` marks its
  inherited bump position on entry and rewinds to it on every exit, so
  the chunks it took return to the freelist and its caller's stay live.
- **Per-loop scope.** When sema's `hir_analyses::memory::loop_arena_scope::compute`
  proves a loop body allocates into the arena without leaking refs
  past the iteration boundary, it stamps `arena_per_iteration = true` and
  codegen wraps the body between the inlined mark and the inlined reset.
  Peak arena RSS stays bounded by one
  iteration's footprint rather than growing across the loop. The two
  primitives are exposed by the runtime (`axle_runtime/src/mem/arena/`).

  The escape verdict keys on allocation **origin**, not on the `ArenaRef`
  type. Auto-promotion (`escape::arena::promote`) rewrites a
  `HeapAlloc` to `ArenaAlloc` but keeps the value's original
  `.ty = HeapOwned<T>` annotation, so a type-only test is blind to every
  auto-promoted arena value — the dominant case. `loop_arena_scope`
  therefore first collects the body's arena-origin locals
  (`collect_arena_origin_locals`): a value is arena when it flows from an
  `ArenaAlloc` node, peeling a `Cast` / `Local` / `Field` / `SafeField` /
  `Index` / `Deref` / `AddrOf` chain back to it (or carries the explicit
  `HirType::ArenaRef`). The `Checker` (`loop_arena_scope/checker.rs`) then
  disqualifies the loop when any arena value is returned/thrown, passed to
  a call, embedded in an aggregate (`StructInit` / `ArrayInit` /
  `TupleInit` / `EnumCtor` / `ArrayRepeat`), taken by `&`, laundered
  through a `Cast`, or assigned through any lvalue other than a body-local
  (a field / index / deref / param / outer-in-frame local). Without the
  origin gate a value smuggled to an outer-in-frame local via `prev = cur`
  would be freed by the per-iteration reset then read on the next
  iteration — a use-after-free.

  Every loop form is stamped by that one rule — `while`, `do-while`,
  `for`, and `for-of` over a `Range`. The last carries its induction as a
  header φ and so builds its own blocks (`loops::range::for_of_range`)
  rather than riding `HirLoopBuilder`, but it wires the same mark/rewind
  pair around the body and reads the same stamped flag.
- **Per-context isolation.** A context holds its own globals and its own
  bookkeeping while another runs; the pair moves at every switch, so a task
  that parks leaves its objects live in a chunk nothing else rewinds past.
  Three guards, at three distances. `slot.rs`'s
  `test_switch_arena_parks_one_contexts_arena_and_restores_the_others` drives
  the switch itself and asserts each context comes back holding the
  destructors it registered. The carrier's own test module reaches the same
  property through a real driver, in
  `test_a_neighbours_rewind_leaves_a_parked_contexts_arena_alone`: a task parks
  with a registered destructor, a neighbour runs on that carrier and rewinds
  its own arena, and the parked context's destructor is still there — until
  that context resumes and exits, where it runs. So "two contexts on one
  thread" is held deterministically by the runtime, which owns that schedule.
  `tests/samples/compile_pass/concurrency/arena_across_suspend.axle` drives the
  same invariant end to end through `spawn` and `await`; which task reaches its
  rewind first is the pool's to decide, so the sample asserts nothing about the
  order, only that both contexts' destructors run.
- **Cross-context references.** A value produced in one execution context's
  arena and referenced from another must be re-allocated as `Shared<T>` — a
  sibling task on the same thread is as foreign as another thread. The arena
  walker keeps every allocation that reaches a context boundary — a `spawn`
  argument, a returned or thrown value — off the arena, so no arena pointer
  is handed across one.

Nested `arena { … }` user-block syntax is not exposed. Per-loop scoping covers
the dominant per-iteration allocation pattern.

## Chunk layout

A chunk is the full `CHUNK_SIZE` (64 KiB) backing allocation with **no in-band header** — metadata lives out of band in the Rust-side `ArenaChunk { ptr, layout, legacy_cursor }`, so the entire 64 KiB is usable. The inlined fast path tracks its own bump cursor in the codegen-emitted thread-local globals `@axle_arena_cursor` / `@axle_arena_chunk_base` / `@axle_arena_chunk_end`, plus `@axle_arena_chunks_len` / `@axle_arena_bigs_len` (the live table counts the inlined mark packs and the inlined reset compares); the legacy `axle_arena_allocate` entry point uses the per-chunk `legacy_cursor`.

The fast path does not *read* those three globals per allocation. All three live in entry-block slots whose address never escapes, so `mem2reg` promotes them to φs and a call-free allocation loop is register arithmetic with no thread-local traffic at all. LLVM cannot do this on its own at any level: the globals' addresses are handed to `axle_arena_alloc_slow`, and the loop stores through arena pointers, so alias analysis must assume a store may have written them. The cursor flows one way (the fast path bumps the slot; `sync_arena_cursor` flushes it to the global before every call, so a callee's mark sees the current position) and the chunk base / cap flow the other (the runtime is their only writer; `refill_chunk_slots` reloads them after the inlined slow path, after the cold reset branch, and after any call). The one exception is a runtime call whose catalogue row writes nothing — the exception poll, a string header read: it can neither mark nor swap a chunk, so the runtime-call door neither flushes before it nor refills after it. Base and cap are created and refilled as a pair — a base cached against a cap that is not its own would allocate past the end of a chunk.

Chunks are kept in a per-context freelist; a rewind returns them to it — capped at `MAX_FREELIST_CHUNKS` (8, ≈ 512 KiB resident per context) rather than to libc, beyond which the chunk's backing alloc is dropped.

**Oversized** requests (above `CHUNK_SIZE`, 64 KiB) bypass the pool. The runtime serves them from the global allocator and records each block in the context's big-allocation list, which the rewind releases. The bump cursor is left alone, so a later small request keeps bumping in the previous chunk.

## The bump arithmetic

`emit_bump_check` (`alloc/arena_alloc.rs`) rounds the cursor up to the site's
alignment and compares the new cursor against the chunk end.

**The round-up stays.** It looks redundant, since every writer of the cursor
leaves it a multiple of *some* site's alignment, but `align` is per site:
`abi_alignment(st)` clamped to `ARENA_ALIGN`. After a `class P { var a : i32 }`
the cursor is a multiple of 4, and a following `class Q` holding an `i64` needs
the mask or it receives a misaligned slot. Eliding it would need a whole-module
floor over every arena site's clamped alignment. That is neither a local fact
(the cursor's reaching definitions include the entry mark and the slow-path
load), nor one codegen may derive (CONV-001), nor one sema can compute, being an
LLVM-layout fact. Rounding the *size* up to `ARENA_ALIGN` instead would give up
the dense packing a `{ i64 }` leaf gets at an 8-byte stride.

**Both bumps carry `nsw nuw`.** A no-wrap flag is a claim, and a wrong one
yields `poison` that the `fits` branch would read, which is immediate UB. The
claim rests on the arena's bounds: every writer of `@axle_arena_cursor` leaves it
in `[0, CHUNK_SIZE]` (the fast path stores a `new_cur` the branch has just proven
`<= end`, the slow path stores the runtime's `aligned + size` under the same
ceiling), `align - 1` is at most `ARENA_ALIGN - 1`, and `size_const` is one
object's `store_size`. Both sums stay under `CHUNK_SIZE + ARENA_ALIGN +
sizeof(T)`, far below `i64::MAX` signed or unsigned. The flags are what let
SCEV fold the round-up across a chunk's successive allocations.

## See also

- [`overview.md`](overview.md) — the four tiers and the decision path
- [`stack.md`](stack.md) — the tier an object takes when no escape position reaches it at all
- [`heap.md`](heap.md) — the tier an object keeps when the arena pass declines it
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch on ArenaAlloc
- [`shared-refcount.md`](shared-refcount.md) — for crossing thread boundaries
- [`../runtime/destructors.md`](../runtime/destructors.md) — LIFO defer flush before the arena rewind

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Nested `arena { ... }` blocks with their own reset boundary | Not exposed in the surface syntax. Scope is per function and per loop. | A block form in the parser, then a per-block mark in sema. |
| Arena allocation inside an `async fn` body | Refused by sema with **E0725**: "arena allocation is not supported in an `async fn` body". | The async lowering would have to carry the frame's mark across suspension points. |
