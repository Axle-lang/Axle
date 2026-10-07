# Arena — thread-local bump allocator

Bump allocator with a freelist, 64 KiB chunks by default, thread-local. Designed for request-scoped workloads: an HTTP handler serves N requests by bumping in the same chunk, never hitting `malloc` after warm-up.

## Public ABI

Which side of the FFI boundary each entry lives on is the load-bearing half of
this table — the hot path is emitted IR, not a call.

```
inlined in generated code
  bump of the cursor slot            → the ArenaAlloc hot path; no call, no symbol
  mark                               → (chunks_len << 48) | (bigs_len << 32) | (cursor & 0xFFFFFFFF)
  rewind, no chunk/big change        → a bare store to @axle_arena_cursor

FFI, emitted
  axle_arena_alloc_slow(size, cursor, base, end)   → full chunk / oversized request
  axle_arena_reset_to_mark(mark, cursor, base, end) → cold edge: pops + frees, writes the globals back
  axle_arena_push_finalizer(ptr, dtor)             → one call per non-Trivial promoted class

FFI, never emitted by codegen
  axle_arena_allocate(size)          → the pre-inline entry point; per-chunk legacy_cursor
  axle_arena_mark()                  → the runtime twin of the inlined pack, for the runtime's own callers
                                       (each count has 16 bits: the allocation paths refuse to push the
                                       65 535th chunk or big allocation, so a mark never names fewer
                                       entries than exist and a rewind never frees one that predates it)
  axle_arena_reset()                 → whole-pool release
  axle_arena_free_all()              → thread-shutdown teardown (also called by axle_unhandled_exception)
```

Source: `axle_runtime/src/mem/arena/` (the `axle_runtime::arena` module path
stays flat via a `#[path]` alias in `lib.rs`) — `mod.rs` holds the C surface
above, `state.rs` this thread's arena and the one borrow that reaches it,
`chunk.rs` the fixed-size block, `bump.rs` the cursor and the two ways an
oversized request is served, and `finalizers.rs` the destructors a rewind runs
before recycling the bytes under them.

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

One thread-local chunk pool is shared by **every live frame**. A frame
that released the whole pool on exit would reclaim the arena objects the
frames below it are still holding — a use-after-free across the call
boundary, silent and unchecked.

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
   (`collector::mark_retained_ctor_args`, gated on `ctor_retains_arg`).
2. **Arena promotion** ([`arena::promote_arena_allocations`]) — for
   every `HeapAlloc` that survived the stack pass (so it escapes
   *somewhere*), computes a **frame-escape** fixpoint over the alloc
   dependency graph (parent ctor args, struct fields, array elements,
   field writes through a local-receiver). An alloc whose only escape
   paths terminate in scope-only positions — never `return`, `throw`,
   `spawn`, a `Param`/`Deref` lvalue write, or a callee taking ownership
   — is rewritten to `ArenaAlloc`. Classes carrying **any** destructor,
   and stdlib handle classes, are skipped.

A **borrow read-through** constructor argument (the container reads its
fields and stores no reference) is NOT an arena trigger — it stack-promotes,
because the temporary never outlives the frame:

```axle
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    n : i64;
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

A container that **owns** its children (`a : Wrap` as a field) does *not*
reach the arena: it earns a *synthesised* destructor, and the arena
promoter skips every class with a dtor. So the container is either
`StackAlloc` (non-escaping) or `HeapAlloc` (escaping) — never arena — and
its owned children must **follow its tier**: stack with a stack container,
heap with an escaping one. This is a stack story, not an arena one.

The children are allocated inside the constructor, where the write target
is `self` — a receiver parameter — so the per-function escape walker would
treat them as escaping and keep them on the heap. The
`axle_sema::hir_passes::ctor_inline` pre-check pass lifts that. At a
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

For any function whose body reaches an `HirExprKind::ArenaAlloc`, codegen emits the **inlined mark** in the **entry block** — where it dominates every exit — and the **inlined reset** at every exit point. Neither is an FFI call on the hot path: the mark packs the count/cursor globals, and the reset restores the cursor with a bare `store` whenever the counts are unchanged, dropping to `axle_arena_reset_to_mark` only when chunks/bigs must be freed. The decision is made in sema : the `hir_analyses::arena_usage` pass runs a `HirVisit` walker and stamps `HirFunction.uses_arena`. Codegen reads that flag off the enclosing `HirFunction` (`current_fn().uses_arena`) and never re-walks the HIR — arena-free functions pay nothing.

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
rewind (see [`../runtime/destructors.md`](../runtime/destructors.md)); it is now
a choice rather than the only way to get cleanup out of an arena.

## Scoping

- **Per-function scope.** Every function with an `ArenaAlloc` marks its
  inherited bump position on entry and rewinds to it on every exit, so
  the chunks it took return to the freelist and its caller's stay live.
- **Per-loop scope.** When sema's `hir_analyses::loop_arena_scope::compute`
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
- **Per-thread isolation.** A value produced in thread A's arena and
  referenced from thread B must be re-allocated as `Shared<T>`. Sema
  detects the flow and either rejects the cross-thread arena
  reference or (planned) auto-promotes.

Nested `arena { … }` user-block syntax is not exposed; per-loop
scoping covers the dominant per-iteration allocation pattern.

## Chunk layout

A chunk is the full `CHUNK_SIZE` (64 KiB) backing allocation with **no in-band header** — metadata lives out of band in the Rust-side `ArenaChunk { ptr, layout, legacy_cursor }`, so the entire 64 KiB is usable. The inlined fast path tracks its own bump cursor in the codegen-emitted thread-local globals `@axle_arena_cursor` / `@axle_arena_chunk_base` / `@axle_arena_chunk_end`, plus `@axle_arena_chunks_len` / `@axle_arena_bigs_len` (the live table counts the inlined mark packs and the inlined reset compares); the legacy `axle_arena_allocate` entry point uses the per-chunk `legacy_cursor`.

The fast path does not *read* those three globals per allocation. All three live in entry-block slots whose address never escapes, so `mem2reg` promotes them to φs and a call-free allocation loop is register arithmetic with no thread-local traffic at all. LLVM cannot do this on its own at any level: the globals' addresses are handed to `axle_arena_alloc_slow`, and the loop stores through arena pointers, so alias analysis must assume a store may have written them. The cursor flows one way (the fast path bumps the slot; `sync_arena_cursor` flushes it to the global before every call, so a callee's mark sees the current position) and the chunk base / cap flow the other (the runtime is their only writer; `refill_chunk_slots` reloads them after the inlined slow path, after the cold reset branch, and after any call). Base and cap are created and refilled as a pair — a base cached against a cap that is not its own would allocate past the end of a chunk.

Chunks are kept in a per-thread freelist; a rewind returns them to it — capped at `MAX_FREELIST_CHUNKS` (8, ≈ 512 KiB resident per thread) rather than to libc, beyond which the chunk's backing alloc is dropped.

**Oversized** requests (> 64 KiB) bypass the pool and fall through to direct `malloc` — not pooled, so they don't disrupt the bump cursor.

## See also

- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch on ArenaAlloc
- [`shared-refcount.md`](shared-refcount.md) — for crossing thread boundaries
- [`../runtime/destructors.md`](../runtime/destructors.md) — LIFO defer flush before the arena rewind
