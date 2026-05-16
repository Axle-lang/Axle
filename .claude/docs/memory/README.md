# Memory model

The Axle memory model on one page.

Axle rejects **both** GC and user-facing borrow checker. Instead:

- **Ownership** is expressed with 3 keywords on parameters: `mut<T>`, `own<T>`, `shared<T>`. Default = borrowed read-only.
- The **storage tier** (stack / arena / heap / shared) is picked by the compiler via escape analysis.
- **Cleanup** is deterministic: RAII + `defer` + destructors, never a GC pause.

## The four tiers

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local (doesn't escape) | LLVM `alloca` | Frame pop | none |
| **Arena** | Request-scoped, ≥1 lifetime crossing | `axle_arena_allocate` | `axle_arena_reset` (O(chunks)) | none |
| **Heap (owned)** | `new T(...)` that's neither stack nor arena | `__axle_runtime_huge_alloc` (≥2 MiB) or `malloc` | `free` / dtor | none |
| **Shared** | Long-lived collections, threaded `spawn`, ctor return | `axle_shared_alloc` | refcount → `axle_shared_free` | 16 B (strong + weak `AtomicU64`) |

The HIR has one variant per tier (`HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`). Codegen dispatches via `alloc/HirAllocBuilder`.

## Navigation

- [`philosophy.md`](philosophy.md) — why no GC / no borrow checker
- [`tiers/`](tiers/) — one file per tier (stack, heap, huge-alloc, arena, shared-refcount) + overview
- [`ownership/`](ownership/) — keywords, escape analysis, flow lattice E0501-E0508
- [`runtime/`](runtime/) — allocator routing (HirAllocBuilder), destructors + defer, ABI parameter attributes

## Status checklist

- [x] Arena runtime (thread-local, 64 KiB chunks, freelist, big-alloc fallback)
- [x] Refcount runtime (16 B header, atomic strong + weak)
- [x] HIR variants for the 4 tiers + refcount ops
- [x] `HirAllocBuilder` — single funnel Heap/Stack/Arena/Shared
- [x] Escape analysis (`transforms/escape/` — collector + promoter)
- [x] Ownership diagnostics (E0280 / E0281 / E0501-E0508)
- [x] `__axle_runtime_huge_alloc` THP path (Linux ≥ 2 MiB)
- [x] `uninit_alloc` — skip zero-fill when overwrite proven
- [x] Stack alloca for byte-replicable `T[N]` < 32 KiB
- [x] `monotonic_break` — `for { if (!flag) … }` → early-exit
- [x] `defer` stack with LIFO flush at `return`
- [x] **Automatic `ArenaAlloc` promotion** — `transforms/escape/arena.rs` runs after stack promotion. Allocs whose only escape is scope-local (held by a non-frame-escaping outer alloc or local container) are routed to `axle_arena_allocate`; the per-function reset reclaims them in O(chunks). Classes with a user destructor and stdlib handle classes are skipped.
- [x] `axle_arena_free_all` runtime entry point — releases every thread-local chunk + big-alloc; complements `axle_arena_reset`'s chunk-recycle path.
- [ ] **Per-loop iteration arena scope** — when an arena-allocated value is provably loop-iteration-local, emit `axle_arena_mark` / `axle_arena_reset_to_mark` at the loop body boundary. Today the reset only fires at function exit; a hot loop in a long-running function accumulates the per-iteration arena bytes until then (the `arena_micro` bench exposed this: 5M iterations × ~32 B ≈ 160 MiB peak RAM until restructured as a per-call helper).
- [ ] Drop elaboration pass — unify dtor / arena-reset / refcount-dec / defer
- [ ] Per-scope arena pinning (`arena { … }` nested)
- [ ] Auto-RefcountInc on collection insertion
- [ ] Destructor emission for arena objects
- [ ] `try-resources` codegen lowering
- [ ] `__axle_runtime_huge_free` codegen integration (allocator-origin tracking)

Open items in [`.claude/roadmap/remaining.md`](../../roadmap/remaining.md).
