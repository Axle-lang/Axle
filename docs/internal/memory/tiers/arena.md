# Arena — bump allocator, one per execution context

**What.** A bump allocator with a chunk freelist. Chunks are a fixed 64 KiB,
and each execution context owns one arena.

**Why.** Request-scoped work allocates many small objects and releases them all
at once. A bump pointer makes each allocation a pointer add, and a rewind frees
the whole batch without visiting each object. An HTTP handler serves N requests
by bumping in the same chunk, and while its working set fits the freelist cap
(see Chunk layout) it does not reach `malloc` after warm-up.

**How to read it.** Sema marks a function or loop body whose allocations are frame-scoped, codegen emits an inlined mark on entry and rewind on every exit, and the runtime owns the chunk table and slow paths.

| Question | Section |
|---|---|
| What is emitted, what is a runtime call? | [Public ABI](#public-abi) |
| Which allocations go to the arena? | [When sema picks the arena](#when-sema-picks-the-arena) |
| Tasks and switches? | [The arena travels with the context](#the-arena-travels-with-the-context) |
| Destructors? | [Destructors on rewind](#destructors-on-rewind--a-registration-not-a-walk) |
| Loops? | [Scoping](#scoping), [Scratch buffers](#scratch-buffers--new-tn-in-the-arena) |

## In the code

| Step | Path (under `crates/`) |
|---|---|
| Tier decision | `2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/` |
| `uses_arena` / per-loop stamp | `hir_analyses::effects::arena_usage`, `hir_analyses::memory::loop_arena_scope` |
| Bump, mark, reset | `3-codegen/axle_codegen_lowering/src/alloc/` (`arena_alloc.rs`, `arena_inline.rs`, `arena_ops.rs`) |
| Runtime | `4-runtime/axle_runtime/src/mem/arena/` |

**Execution contexts.** A context is a thread's own frame or a stackful task running on it. A switch is between two contexts of **one** thread, so an arena is only entered on the thread whose live globals it belongs to: the block of a task another carrier will run crosses before the task allocates anything. A thread may host several live contexts, each with its own arena.

**Who decides, who emits.** Sema alone decides that an object lives in the arena
(`ArenaAlloc`) and that a function or loop body needs a mark and a rewind
(`uses_arena`, `arena_per_iteration`). Codegen emits the bump, the mark and the
rewind, and reads those stamps; it never walks the HIR to find them.

| Scope | Who decides | Mark and rewind | Cold path |
|---|---|---|---|
| Per function | `escape::arena::promote_arena_allocations` plus `hir_analyses::effects::arena_usage` (`uses_arena`) | entry block and every exit | `axle_arena_reset_to_mark` when chunks or big blocks were pushed |
| Per loop iteration | `hir_analyses::memory::loop_arena_scope` (`arena_per_iteration`) | body entry and every body exit edge | the same reset |

```text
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

```text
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
  axle_arena_mark(cursor)            → the runtime twin of the inlined pack, for the runtime's own callers
                                       (each count has 16 bits: the allocation paths refuse to push the
                                       65 535th chunk or big allocation, so a mark never names fewer
                                       entries than exist and a rewind never frees one that predates it)
  axle_arena_reset()                 → whole-pool release
  axle_arena_free_all()              → settles the context that is live (also called by axle_unhandled_exception)

FFI, emitted once
  axle_arena_ops_register(blob_new, save, load, release)
                                     → the program's four arena operations, registered from the
                                       entry prologue; the runtime calls through them around a switch

FFI, emitted (the blob's block; runtime-internal, never counted by `--alloc-stats`)
  axle_arena_blob_alloc(size)        → the block of one blob, `ALLOCATION_ALIGN`-aligned; aborts rather than answer null
  axle_arena_blob_free(blob, size)   → hand the block back, with the size it was reserved at

internal, emitted
  __axle_program_arena_ops_blob_new()   → one zeroed blob: the five globals as the program spells them
  __axle_program_arena_ops_save(blob)   → the live globals into the blob
  __axle_program_arena_ops_load(blob)   → the blob's globals back into the live state
  __axle_program_arena_ops_blob_release(blob) → hand one blob back
```

Runtime sources, in `axle_runtime/src/mem/arena/` (`axle_runtime::arena` stays flat via a `#[path]` alias in `lib.rs`):

| File | Holds |
|---|---|
| `mod.rs` | the C surface above |
| `state.rs` | the running context's arena and its one borrow |
| `slot.rs` | the arena a parked context holds |
| `blob.rs` | `axle_arena_blob_alloc` / `_free` |
| `chunk.rs`, `bump.rs` | the fixed block; the cursor and oversized requests |
| `legacy.rs` | `axle_arena_allocate`, `axle_arena_reset`: no compiled program calls them |
| `finalizers.rs` | destructors a rewind runs before recycling bytes |

**The mark and the common reset are inlined: no FFI call on the hot path**, at `-O0` too.

- Codegen packs the mark as `(chunks_len << 48) | (bigs_len << 32) | (cursor & 0xFFFFFFFF)`, the layout `axle_arena_mark` produces.
- The inlined reset compares the marked counts with the live `@axle_arena_chunks_len` / `@axle_arena_bigs_len`; unchanged, it rewinds with a bare `store` to `@axle_arena_cursor`.
- `axle_arena_reset_to_mark` is entered only when chunks or big blocks must be popped. The runtime cannot name the globals, so each slow call is handed their addresses, and it writes all of them back.
- `axle_arena_reset` releases the whole pool and **codegen never emits it** (see [the nesting contract](#the-nesting-contract)).

## The arena travels with the context

### Why both halves move on every switch

A rewind reclaims the chunks the *globals* name. A context yielding without giving them up leaves its objects where the next one accumulates: that one's rewind drains the parked destructors and pops their chunk, a use-after-free.

So both halves of an arena move on every switch, and either alone is corrupt:

| Half | Moved alone, it hands the incoming context… |
|---|---|
| the five globals | a cursor into the outgoing one's chunk table |
| the runtime bookkeeping (`chunks` / `freelist` / `big_allocs` / `finalizers`) | a cursor into chunks the outgoing one has since returned to the freelist |

### The pair rides `ctx_extra`

The context carries the pair on a word the switch leaves untouched, `ctx_extra` (`TaskContext` in `axle_runtime/src/concurrency/stack/switch/context.rs`): an `ArenaSlot` of the blob (the five globals as the program spells them) and the `ArenaState`.

- The blob is opaque to the runtime: the globals are `internal`, so the program registers four operations (`axle_arena_ops_register`, entry prologue). `save` and `load` are an involution.
- The block comes from the runtime (`axle_arena_blob_alloc` / `_free`), not the module's `malloc`, so it stays out of the `--alloc-stats` tally: the main thread's frame releases its own only at process end and would show as a leak.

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
`axle_codegen_lowering/src/alloc/arena_ops.rs` is the program's.

## Hot path: `reset_to_mark`

`axle_arena_reset_to_mark(mark, cursor, base, end, chunks_len, bigs_len)` rewinds to a captured position in O(chunks since mark), without touching `malloc`. Chunks taken after the mark return to the freelist; everything allocated before it is untouched.

An HTTP worker serves N requests:
1. First request: mark at entry, bump in chunk 0 (allocated for the first time)
2. Rewind at end: chunk 0 returns to freelist
3. Next request: bump in chunk 0 (reused, already hot in cache)

No `malloc` after warm-up.

## The nesting contract

One chunk pool is shared by **every live frame of one execution context**. Releasing the whole pool on exit would reclaim objects the frames below still hold.

So a frame captures the bump position it **inherited** and rewinds to exactly that, which is what lets one arena function call another.

Test: `tests/samples/compile_pass/memory/arena_nested_call_no_uaf.axle`,
and `test_reset_to_mark_nested_scopes_preserve_outer_allocation` in the
runtime.

## When sema picks the arena

Sema runs two escape passes back-to-back inside
[`hir_passes::escape`](/crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape):

1. **Stack promotion** ([`promoter::StackPromoter`]) — rewrites any
   `HeapAlloc` whose `HirNodeId` does **not** appear in any escape
   position to `StackAlloc`. A `new Class(..)` **constructor argument**
   only counts as an escape when the constructor *retains* it (an `own`
   parameter stored into a field): a `borrow` read-through argument is a
   frame-local temporary and stays stack-promotable.

   This mirrors the arena pass's `place_ctor_arg` and the plain-call retention check
   (`collector::mark_retained_ctor_args`, gated on `allocation_ctor_args`).
2. **Arena promotion** ([`arena::promote_arena_allocations`]) — for
   every `HeapAlloc` that survived the stack pass (so it escapes
   *somewhere*), computes a **frame-escape** fixpoint over the alloc
   dependency graph (parent ctor args, struct fields, array elements,
   field writes through a local-receiver).

   An alloc whose only escape
   paths terminate in scope-only positions — never `return`, `throw`,
   `spawn`, a `Param`/`Deref` lvalue write, or a callee taking ownership
   — is rewritten to `ArenaAlloc`. A class with a destructor is promoted
   with a registered finalizer (see
   [Destructors on rewind](#destructors-on-rewind--a-registration-not-a-walk));
   a stdlib handle class, and a class whose non-trivial verdict names no
   destructor function, are skipped.

A constructor argument the object **keeps** (an `own` parameter) never lands in
the arena, and neither does anything it carries. The object's destructor frees
the argument with `libc::free`, and an arena block cannot be freed that way.

| Handed to an `own` constructor parameter | What stays off the arena |
|---|---|
| `new Node(..)` | the `Node` |
| `Slot::Full(new Node(..))` | the payload `Node`, freed by the enum teardown in the destructor |
| `Pair { s: Slot::Full(new Node(..)), k: 2 }` | every allocation a field holds, nested payloads included |

The operands come from `HirExpr::aggregate_flow`. Guards:
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/kept_aggregate_tests.rs`,
`tests/samples/compile_pass/memory/enum_payload_handed_to_an_own_constructor_parameter_lives_on_the_heap.axle`
and
`tests/samples/compile_pass/memory/struct_literal_handed_to_an_own_constructor_parameter_keeps_its_fields_on_the_heap.axle`.

A **borrow read-through** constructor argument (the container reads its
fields and stores no reference) is NOT an arena trigger — it stack-promotes,
because the temporary never outlives the frame:

```axle
class Wrap { value : i64; Wrap(v : i64) { self.value = v; } }
class Pair {
    pub n : i64;
    Pair(a : Wrap, b : Wrap) { self.n = a.value + b.value; }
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

A **nullable** owned field (`cur : Node | null`) is the same: the container
releases it with the same `free` under a null guard, so a value stored into one
stays heap-resident (`HirType::is_heap_owned_object` reads through the
`| null`). An arena block there would be freed by the destructor and again by
the reset.

The arena fires for an object that genuinely **escapes its lexical block but not the frame**: its reference is stored into a frame-local aggregate (array, struct field, enum payload) that itself never leaves the frame.

Those storage arms
(`StructInit`, `ArrayInit`, `EnumCtor`) mark the child as escaped, it
survives the stack pass, and the arena pass's frame-escape fixpoint proves it
scope-only → `ArenaAlloc`.

### Scratch buffers — `new T[n]` in the arena

A `new T[n]` of plain scalars whose local the body only indexes, measures or
lends is confined to its frame (`hir_passes::escape::frame_confinement`). A
constant count under `STACK_ALLOC_BYTES_MAX` takes a frame slot; any other
count is bumped in the arena (`HirNewArray::lives_in_arena`), but only where a
rewind closes every run of its declaration:

| Declared | Reclaimed by | Bumped when |
|---|---|---|
| outside every loop | the function's rewind | always |
| in the body of a loop the per-iteration descent reaches | that loop's rewind, at the end of each turn | the turn keeps its arena storage to itself |
| anywhere else under a loop: a `for` init, a block-valued expression | nothing before the function returns | never: the heap frees it each turn |

The rewind is stamped by `loop_arena_scope` in the analyses phase, after
`drop_insertion` has decided the buffer owes no release.

So the escape pass asks
the loop's question first, through the same engine and the same descent:

```
 escape_analyse (pre-check)                    loop_arena_scope (analyses)
   walk_iteration_scopes                         walk_iteration_scopes
     each loop: IterationArena::of(body,           each loop: IterationArena::of(body,
                 ArenaStorage::Placeable)                      ArenaStorage::Placed)
     innermost loop Confined?                      Confined? ──► meta.arena_per_iteration
       │ yes ──► buffer Confined ──► ArenaBump,
       │         no release, uses_arena
       └ no  ──► buffer stays on the heap, released each turn
```

`Placeable` counts every allocation that may still reach the arena: a
`new T()` object `escape_promote` has not judged yet, and a buffer of the
arena's shape whatever its verdict.

`Placed` counts what the tiers say once they
are stamped. The first set holds the second and every gate of the check is
monotone in it, so a loop whose buffer was bumped is a loop the late pass
stamps. A loop the early reading refuses keeps its buffer on the heap, freed
every turn, which is what a turn that cannot rewind needs.

Only the innermost loop's rewind matters: an enclosing loop rewinds once per
its own turn, after the inner declaration ran many times. A loop whose body
stores an object outside it (`last = new Cell(…)`) cannot rewind, so its buffer
stays on the heap.

Guards: `crates/6-tools/axle_cli/tests/integration/loop_arena_array_ir.rs`
(a mark per turn, no allocator call, and the controls that keep the allocator)
and the `loop_arena_array_*` samples under `tests/samples/compile_pass/memory/`.

### The owned object graph — the child's tier follows the container's

A container that **owns** its children (`a : Wrap` as a field) earns a *synthesised* destructor that frees each child with `libc::free`, so an owned child is an arena object only where that destructor never runs.

The arena
walker force-marks a `HeapOwned<class>` value stored into a field as
frame-escaping, except for the spliced containers described in
[Children of a spliced container](#children-of-a-spliced-container). Its owned
children **follow the container's tier** when it is stack — stack with a stack
container — and when it is an admitted arena container; they stay heap
otherwise.

The children are allocated inside the constructor, where the write target
is `self` — a receiver parameter — so the per-function escape walker would
treat them as escaping and keep them on the heap. The
`axle_sema_passes::hir_passes::dispatch::ctor_inline` pre-check pass lifts that.

At a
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
doesn't escape.

When **every** owned field is promoted the container is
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

A function whose body reaches `HirExprKind::ArenaAlloc` gets the **inlined mark** in its **entry block** (dominating every exit) and the **inlined reset** at every exit.

- `hir_analyses::effects::arena_usage` stamps `HirFunction.uses_arena`; codegen reads `current_fn().uses_arena` and never re-walks, so arena-free functions pay nothing.
- The pass runs ahead of rewrites that claim to destroy no fact, so the claim is checked: `axle_sema/tests/arena_stamp_agreement.rs` recomputes it over every corpus function and refuses an arena allocation under a `false` stamp.

Emit order at return:
1. Flush pending `defer`s (LIFO)
2. the inlined reset (fast `store`, or the cold `axle_arena_reset_to_mark`)
3. `ret`

Unwind exits run the same chain (`ctx::cleanup::steps::emit`), so a `throw` crossing an arena frame rewinds it. The `unreachable` terminator (panic / abort fall-through) emits neither — the chain would itself be unreachable.

### A nested scope marks where its enclosing scope stands

**Rule:** a function has one cursor slot, and only its first mark reads the cursor global. Every later mark (a per-iteration scope, however nested) reads the slot.

The global lags behind the slot between calls (see [Chunk layout](#chunk-layout)). A turn marked from the global would rewind below a buffer bumped before the loop and bump scratch over it; a second slot per scope fails the same way after the loop.

Scopes nest strictly, so one slot serves them all: each rewind stores its own mark back into it. Source: `live_cursor` in `crates/3-codegen/axle_codegen_lowering/src/alloc/arena_inline.rs`. The guards are `crates/6-tools/axle_cli/tests/integration/loop_arena_array_ir.rs` and the `loop_arena_array_*` samples, which read the pre-loop buffer back.

## The constructor disposition survives the promotion

`ctor_inline` splices a constructor body at a `HeapAlloc` before the tier is decided, and empties the node's arguments. Promotion to `ArenaAlloc` carries `HirArenaAllocation::ctor` with `ctor_fid`, or codegen would call the constructor over consumed arguments. `HirExpr::alloc_ctor_disposition` answers "was this container spliced?" for every tier.

## Children of a spliced container

`C::__dtor` is shared by every allocation of the class and frees its owned
children. A child may therefore live in the arena only at a site where that
destructor is never called. An inlined container the arena takes is such a site:
it registers no finalizer, the rewind reclaims the container and its children
together, and the children are promoted beside it.

```
 let p = HeapAlloc P  (ctor InlinedAtSite)        owned_arena plan, per body
 p.a = HeapAlloc W                                 ├─ gate holds? ──► p is a child host
 p.n = scalar                                      │
      │                                            ▼
      ▼ frame-escape fixpoint                    store p.a = <owned W>  ⇒  add_local_dep(p)
 p escapes?  ── yes ──► p and W stay HeapAlloc, destructor kept
      │ no
      ▼
 p = ArenaAlloc { finalizer: None }      W = ArenaAlloc        (both reclaimed by the rewind)
```

The plan admits a container when all of these hold, and refuses it whole
otherwise:

| Condition | What refuses it |
|---|---|
| a site `ctor_inline` spliced, still a `HeapAlloc` when planned | a constructor call: the stores sit inside it, where nothing ties the child to a tier |
| teardown is the synthesised field release, with a destructor to name | a user `drop()` in the chain keeps its finalizer; a stdlib handle class is never promoted |
| every owned field is a non-nullable owned class, every other field a by-value primitive | a nullable owner, a string, an array or a `Shared<T>` the dropped destructor would leak |
| each owned field is written once, by a fresh `new` of exactly the declared class | a reassignment, a compound update, an address taken, a value that is not an allocation, a subclass |
| the child class has no destructor and is not a stdlib handle class | a child that owns heap or runs a `drop()` |
| no body of the program writes that field outside a construction | a store through a parameter, a method of the class or an alias — it would free the child it displaces |

The same table is the stack twin's gate: both tiers read `owned_graph`, so a
clause one tier needs is a clause both hold. An arena child folded into its parent
by `field_inline` is a sub-object of the parent's storage, and `field_inline`
clears the finalizer on the node that constructs it.

The last row is whole-program because the per-body count sees only stores
through the container's own binding. A store is a construction when it is the
first plain store of a field of a constructor's `self`, or of a spliced
container (`escape/overwritten_fields.rs`); any other store marks the
`(class, field)` pair and refuses every container of the class.

**What stays unchanged.** The container and its children share one fate through `held_by_local`: a container that escapes, or a child read that escapes (`return p.a`, which peels to `p`), keeps both on the heap with the destructor.

A child local copy (`let w = p.a`) resolves to the container's origin
through `OriginMap`. `drop_insertion` files no release for an `ArenaAlloc`
container or its children, and the function still rewinds because `arena_usage`
sees the `ArenaAlloc`.

**What it costs.** A loop whose body stores an arena child into a container
field is no longer a candidate for the per-iteration scope: the checker rejects
an arena value written through a field lvalue. The function-level rewind still
reclaims it.

The unspliced case is a different problem and stays heap: a `new C(args)` that
calls its constructor stores through `self`, so the children are allocated where
no tier is known.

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
bulk-reclaim model holds, because the list holds only what needs it.

The frame's
finalizer count is a separate fact, read by a real call (`axle_arena_finalizers_len`)
rather than another field of the mark word — a count that must be
re-read after any nested registration has no inlined fast path to justify
widening the word for it. A frame with no finalizer therefore keeps its
rewind-by-`store`, and the watermark call is emitted only when the frame registers a finalizer.

The drain collects into a local vector *before* running anything, outside the
thread-local borrow: a destructor may itself allocate in the arena, and running
it while the list is borrowed would re-enter.

What decides promotion is the taxonomy, not a single `has_dtor` bit:

| `ClassFacts::finalization` | Meaning | Arena |
|---|---|---|
| `Trivial` | no destructor anywhere in the chain | promoted, no registration |
| `FieldRelease` | synthesised: releases owned fields, runs no user code | promoted, registered — except a [container whose children share its tier](#children-of-a-spliced-container), which registers nothing |
| `UserEffecting` | a `drop()` is reached through the chain — arbitrary effects | promoted, registered |

The verdict is folded along the inheritance chain, so `class B : A` where `A`
has a user `drop()` is `UserEffecting` even when `B`'s own destructor is
synthesised. A class whose verdict allows promotion but which registers no
destructor **function** is not promoted — there would be nothing to push, and
refusing the tier is the direction that cannot skip an effect.

A value a store supersedes keeps the tier of the slot's other values. `prev =
cur`, and a loop that stores each turn's object into an outer local, put every
value the slot ever held in the arena: the store releases nothing, and the
rewind drains them all, newest first. A `drop()` the program observes therefore
runs late there — the contract the user pages state for the arena — never at
the store.

Keeping such a class on the heap at an overwrite would hold one
slot's values in two tiers and release them in two shapes, which is how the
heap path came to free one object of `prev = cur` and skip the other.

`defer obj.close()` remains available and still flushes LIFO **before** the
rewind (see [`../runtime/destructors.md`](../runtime/destructors.md)); it is a
choice, not the only way to get cleanup out of an arena.

## Scoping

### Per function

Every function with an `ArenaAlloc` marks its inherited bump position on entry and rewinds to it on every exit, so its chunks return to the freelist and the caller's stay live.

### Per loop

When `loop_arena_scope::compute` proves a loop body allocates in the arena without leaking refs past the iteration boundary, it stamps `arena_per_iteration = true` and codegen wraps the body in the mark and reset. Peak arena memory is then one iteration's footprint.

**The verdict keys on allocation origin, not the `ArenaRef` type.** Promotion rewrites `HeapAlloc` to `ArenaAlloc` but keeps `.ty = HeapOwned<T>`, so a type test would miss every auto-promoted value.

1. `ArenaOrigins` (on `axle_sema_kernel::dataflow::propagate`) finds arena-origin locals: a value flowing from an `ArenaAlloc` or a `new T[n]` routed `ArenaBump`, through `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf`, or typed `HirType::ArenaRef`.
2. `loop_arena_scope/checker.rs` disqualifies the loop when an arena value:

| Disqualifying use | Note |
|---|---|
| is returned or thrown | |
| is passed at a call position that does not lend it (`OwnershipFacts::lends_arg`) | lends when the result is a number, `bool`, `char`, `void`, or a `string` copied by a callee whose result alias is `NoInput`; a lane operation (`VectorBuiltin`) always lends |
| is handed to a task | |
| is embedded in an aggregate (`StructInit`, `ArrayInit`, `TupleInit`, `EnumCtor`, `ArrayRepeat`), taken by `&`, or laundered through a `Cast` | |
| is assigned through any lvalue other than a body-local | a field, index, deref, param or outer local; `prev = cur` would be read after the reset |

The same rule is asked earlier by the escape pass to decide whether a scratch buffer in the body is bumped ([Scratch buffers](#scratch-buffers--new-tn-in-the-arena)).

Every loop form is stamped by the one rule (`while`, `do-while`, `for`, `for-of` over a `Range`); `loops::range::for_of_range` builds its own blocks but wires the same mark/rewind pair and reads the same flag.

### Per context

A context holds its own globals and bookkeeping while another runs, and the pair moves at every switch, so a parked task's objects stay in chunks nothing rewinds past.

| Guard | What it drives |
|---|---|
| `test_switch_arena_parks_one_contexts_arena_and_restores_the_others` (`slot.rs`) | the switch itself: each context keeps its destructors |
| `test_a_neighbours_rewind_leaves_a_parked_contexts_arena_alone` | a parked task's destructor survives a neighbour's rewind, and runs when it resumes and exits |
| `tests/samples/compile_pass/concurrency/arena_across_suspend.axle` | end to end through `spawn` / `await`; asserts only that both contexts' destructors run |

**Cross-context references.** A value of one context's arena referenced from another must be re-allocated as `Shared<T>` (a sibling task is as foreign as another thread). The arena walker keeps every allocation reaching a context boundary (a `spawn` argument, a returned or thrown value) off the arena.

Nested `arena { … }` user-block syntax is not exposed. Per-loop scoping covers
the dominant per-iteration allocation pattern.

## Chunk layout

A chunk is the whole `CHUNK_SIZE` (64 KiB) allocation with **no in-band header**; metadata lives in the Rust-side `ArenaChunk { ptr, layout, legacy_cursor }`. The globals `@axle_arena_cursor` / `_chunk_base` / `_chunk_end` / `_chunks_len` / `_bigs_len` are the inlined path's state (`legacy_cursor` serves only `axle_arena_allocate`).

**Slots, not loads.** Cursor, base and end live in entry-block slots whose address never escapes, so `mem2reg` makes them φs and a call-free allocation loop has no thread-local traffic. LLVM cannot do it alone: the globals' addresses are handed to the slow path and the loop stores through arena pointers.

| Value | Direction |
|---|---|
| cursor | the fast path bumps the slot; `sync_arena_cursor` flushes it before every call |
| chunk base and cap | the runtime writes them; `refill_chunk_slots` reloads after the slow path, the cold reset and any call, always as a pair |
| exception: a runtime call that writes nothing (exception poll, string header read) | neither flushed nor refilled |

- A rewind returns chunks to a per-context freelist capped at `MAX_FREELIST_CHUNKS` (8, about 512 KiB resident), beyond which the chunk is freed.
- **Oversized** requests (above `CHUNK_SIZE`) come from the global allocator, recorded in the context's big-allocation list and released by the rewind. The cursor is left alone.

## The bump arithmetic

`emit_bump_check` (`alloc/arena_alloc.rs`) rounds the cursor up to the site's
alignment and compares the new cursor against the chunk end.

**The round-up stays.** `align` is per site (`abi_alignment(st)` clamped to `ARENA_ALIGN`): after a `class P { var a : i32 }` the cursor is a multiple of 4, and a following `class Q` holding an `i64` needs the mask.

Eliding it would need a whole-module floor over every site's alignment, which is not a local fact, not codegen's to derive (CONV-001) and not sema's (an LLVM-layout fact). Rounding the size up to `ARENA_ALIGN` instead would lose the dense packing of a `{ i64 }` leaf.

**Both bumps carry `nsw nuw`**, a claim whose violation would yield `poison` read by the `fits` branch. It rests on bounds: every writer of the cursor leaves it in `[0, CHUNK_SIZE]`, `align - 1 <= ARENA_ALIGN - 1`, and `size_const` is one object's `store_size`, so both sums stay under `CHUNK_SIZE + ARENA_ALIGN + sizeof(T)`. The flags let SCEV fold the round-up across successive allocations.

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
| Arena allocation in a body that waits | Keeps a stack: no machine is cloned from it. | The machine lowering would have to carry the frame's mark across suspension points. |
