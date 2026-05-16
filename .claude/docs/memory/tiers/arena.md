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

## When codegen emits the reset

Codegen emits exactly one `call void @axle_arena_reset()` per return point of any function whose body reaches an `HirExprKind::ArenaAlloc`. Detection is done by a `HirVisit` walker at `emit_body` time, cached on `EmitState::function_uses_arena` — arena-free functions pay nothing.

Emit order at return:
1. Flush pending `defer`s (LIFO)
2. `axle_arena_reset()`
3. `ret`

The `unreachable` terminator (panic / abort fall-through) does **not** emit a reset.

## Current limits

- **Per-function granularity.** Reset happens at the function return that contains the `ArenaAlloc`. Nested `arena { … }` blocks (per-scope arena pinning) are not wired; tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md).
- **No destructors.** Arena reset throws chunks away without re-running destructors. Any class with an external resource must use `shared<T>` or be released explicitly.
- **Per-thread.** A value produced in thread A's arena and referenced from thread B must be promoted to `shared<T>`. Sema detects the flow and either auto-promotes or rejects depending on context.

## Chunk layout

```
[ chunk header 64 B ]
[ bump pointer | end | next chunk ]
[ ----- 64 KiB - 64 B usable ----- ]
```

The initial pool starts with 1 chunk. Additional chunks are allocated via `libc::malloc(64 KiB)` on demand and returned to the freelist by `reset` (not to libc).

**Oversized** requests (> 64 KiB) bypass the pool and fall through to direct `malloc` — not in the freelist, so they don't disrupt the bump pointer.

## See also

- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — HirAllocBuilder dispatch on ArenaAlloc
- [`shared-refcount.md`](shared-refcount.md) — for crossing thread boundaries
- [`../runtime/destructors.md`](../runtime/destructors.md) — LIFO defer flush before arena reset
