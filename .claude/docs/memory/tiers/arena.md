# Arena — thread-local bump allocator

Bump allocator with a freelist, 64 KiB chunks by default, thread-local. Designed for request-scoped workloads: an HTTP handler serves N requests by bumping in the same chunk, never hitting `malloc` after warm-up.

## Public ABI

```
axle_arena_allocate(size)   → bump pointer; malloc fallback if size > chunk
axle_arena_reset()          → return all chunks to freelist (memory live)
axle_arena_free_all()       → free every chunk (thread shutdown)
```

Source: `axle_runtime/src/arena.rs`.

## Hot path: `reset`

`axle_arena_reset()` returns all of the current thread's chunks to the freelist in O(chunks) without touching system malloc. The memory stays live; the chunks are ready for reuse on the next bump.

An HTTP worker serves N requests:
1. First request: bump in chunk 0 (allocated for the first time)
2. `reset` at end: chunk 0 returns to freelist
3. Next request: bump in chunk 0 (reused, already hot in cache)

No `malloc` after warm-up.

## When sema picks the arena

Sema runs two escape passes back-to-back inside
[`hir_passes::escape`](../../../../crates/axle_sema/src/hir_passes/escape):

1. **Stack promotion** ([`promoter::StackPromoter`]) — rewrites any
   `HeapAlloc` whose `HirNodeId` does **not** appear in any escape
   position to `StackAlloc`.
2. **Arena promotion** ([`arena::promote_arena_allocations`]) — for
   every `HeapAlloc` that survived the stack pass (so it escapes
   *somewhere*), computes a **frame-escape** fixpoint over the alloc
   dependency graph (parent ctor args, struct fields, array elements,
   field writes through a local-receiver). An alloc whose only escape
   paths terminate in scope-only positions — never `return`, `throw`,
   `spawn`, a `Param`/`Deref` lvalue write, or a callee taking ownership
   — is rewritten to `ArenaAlloc`. Classes with a user destructor or
   stdlib handle classes are explicitly skipped.

The canonical pattern that fires the promotion:

```axle
fn work(n : i64) : i64 {
    let acc : i64 = 0;
    let i   : i64 = 0;
    while (i < n) {
        // Pair → StackAlloc (no escape).
        // Each `new Wrap(...)` is a child of the Pair's
        // constructor args. Pair stays in-frame, so the Wraps
        // are scope-only-escaping → ArenaAlloc.
        let p : Pair = new Pair(new Wrap(i), new Wrap(i + 1));
        acc = acc + p.a.value + p.b.value;
        i = i + 1;
    }
    return acc;
}
```

Before the wiring, both `new Wrap(...)` sites emitted `malloc`
calls that were never freed (they escaped via ctor args, and no
destructor was emitted). With the arena promotion they bump-allocate
in the thread-local arena and the `axle_arena_reset()` at `work`'s
exit reclaims them in one O(chunks) call.

## When codegen emits the reset

Codegen emits exactly one `call void @axle_arena_reset()` per return point of any function whose body reaches an `HirExprKind::ArenaAlloc`. The decision is made in sema : the `hir_analyses::arena_usage` pass runs a `HirVisit` walker and stamps `HirFunction.uses_arena`. Codegen reads that flag (mirrored onto `current_fn_uses_arena` at `emit_body`) and never re-walks the HIR — arena-free functions pay nothing.

Emit order at return:
1. Flush pending `defer`s (LIFO)
2. `axle_arena_reset()`
3. `ret`

The `unreachable` terminator (panic / abort fall-through) does **not** emit a reset.

## ⚠ No destructors on reset — by design

`axle_arena_reset()` is a **bulk free**: chunks are returned to the freelist as raw bytes. The runtime has no record of what objects lived in them, so **no destructor runs**. This is intentional — it's the whole point of the arena's O(chunks) reset cost — but it means:

- Classes that own an OS resource (file handle, socket, mmap, mutex, child process) **must not** be allocated in an arena. The arena-promotion pass (`hir_passes::escape::arena`) never promotes a class that carries a user destructor — such allocations stay on the heap and follow the normal `dtor + free` path, so the destructor still runs.
- For arena-allocated objects that do need cleanup, use an explicit `defer obj.close()` — `defer`s flush LIFO **before** the arena reset (see [`../runtime/destructors.md`](../runtime/destructors.md)).
- Long-lived collections, anything threaded, anything with a non-trivial dtor → use `Shared<T>`, not the arena.

This is **not** a roadmap item to fix — running per-object dtors would defeat the bulk-reset performance model. The fix is the type-system check that routes resource-owning classes away from the arena.

## Scoping

- **Per-function reset.** Every function with an `ArenaAlloc` ends on
  `axle_arena_reset` so the chunks return to the freelist.
- **Per-loop scope.** When sema's `hir_analyses::loop_arena_scope::compute`
  proves a loop body allocates into the arena without leaking refs
  past the iteration boundary, it stamps `arena_per_iteration = true` and
  codegen wraps the body between `axle_arena_mark()` and
  `axle_arena_reset_to_mark(mark)`. Peak arena RSS stays bounded by one
  iteration's footprint rather than growing across the loop. The two
  primitives are exposed by the runtime (`axle_runtime/src/arena.rs`).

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

  A `for-of` loop is the exception: it lowers through `loops::for_of_range`,
  which builds its induction phi outside `HirLoopBuilder` and carries no
  per-iteration mark. Sema therefore stamps `arena_per_iteration = false`
  on every `ForOf` — stamping `true` would promise a per-iteration reset
  codegen never emits, a sema↔codegen drift where the flag lies. The
  function-exit `axle_arena_reset` still bounds total RSS; the
  per-iteration bound simply does not apply until the range lowering
  wires mark/reset.
- **Per-thread isolation.** A value produced in thread A's arena and
  referenced from thread B must be re-allocated as `Shared<T>`. Sema
  detects the flow and either rejects the cross-thread arena
  reference or (planned) auto-promotes.

Nested `arena { … }` user-block syntax is not yet exposed; per-loop
scoping covers the dominant per-iteration allocation pattern.

## Chunk layout

A chunk is the full `CHUNK_SIZE` (64 KiB) backing allocation with **no in-band header** — metadata lives out of band in the Rust-side `ArenaChunk { ptr, layout, legacy_cursor }`, so the entire 64 KiB is usable. The inlined fast path tracks its own bump cursor in the codegen-emitted thread-local globals `@axle_arena_cursor` / `@axle_arena_chunk_base` / `@axle_arena_chunk_end`; the legacy `axle_arena_allocate` entry point uses the per-chunk `legacy_cursor`.

Chunks are kept in a per-thread freelist; `reset` returns them to it — capped at `MAX_FREELIST_CHUNKS` (8, ≈ 512 KiB resident per thread) rather than to libc, beyond which the chunk's backing alloc is dropped.

**Oversized** requests (> 64 KiB) bypass the pool and fall through to direct `malloc` — not pooled, so they don't disrupt the bump cursor.

## See also

- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch on ArenaAlloc
- [`shared-refcount.md`](shared-refcount.md) — for crossing thread boundaries
- [`../runtime/destructors.md`](../runtime/destructors.md) — LIFO defer flush before arena reset
