# 09 — Memory model: ownership, allocation tiers, escape analysis

> **Scope** : the conceptual model for Axle memory + a map of
> where each piece is implemented. Detailed code references stay
> in the source; this file is the architectural through-line.
>
> **Audience** : sema / codegen / runtime contributors. End-user
> documentation of the keywords lives in
> [`specs/11-LANGUAGE-DESIGN.md`](specs/11-LANGUAGE-DESIGN.md).
>
> **Status** : arena and refcount runtimes are production-ready;
> escape analysis with stack promotion is live in `axle_sema`;
> codegen dispatches on the four HIR allocation variants
> (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`).

---

## 1. Design in one page

Axle rejects both garbage collection and a borrow checker.
Instead:

- **Ownership is expressed at parameter sites with three keyword
  modifiers** — borrowed (default), `mut<T>`, `own<T>`,
  `shared<T>`. These cover the common patterns of "read",
  "mutate", "consume", "share".
- **Storage tier is picked by the compiler.** Four tiers (stack,
  arena, malloc-heap, shared/refcount), keyed off the HIR
  allocation variant produced by sema.
- **Zero fragmentation in the hot path.** Arenas are bump
  allocators that reset in O(1) at scope exit. Refcounted
  objects use a 16-byte header (two `AtomicU64`s) on top of
  malloc / mmap.
- **No GC pauses, no lifetime annotations.** The compiler runs
  escape analysis; the runtime gives deterministic cleanup
  through RAII, `defer`, and destructors.

### The four tiers

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local (doesn't escape) | LLVM `alloca` | Frame pop | none |
| **Arena** | Request-scoped, ≥1 lifetime crossing | `axle_arena_allocate(size)` | `axle_arena_reset` | none |
| **Heap (owned)** | `new T(...)` whose escape position rules out arena/stack | `__axle_runtime_huge_alloc` for known-large, libc malloc otherwise | explicit `free` / dtor | none |
| **Shared** | Stored in long-lived collections, threaded across `spawn`, returned from constructors | `axle_shared_alloc(size)` | atomic refcount → `axle_shared_free` | 16 B (strong + weak `AtomicU64`) |

The HIR carries one variant per tier
(`HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`).
Codegen dispatches on the variant via the
`alloc/HirAllocBuilder` family — see
[`06-CODEGEN.md`](06-CODEGEN.md) §5.

---

## 2. Ownership keywords (parameter modifiers)

| Keyword | Semantics | Compile-time enforcement |
|---|---|---|
| (none) | Borrow read-only. Caller retains ownership. | Writes to a non-`mut` borrow are rejected by the lvalue lowerer. Zero-cost, just a pointer copy. |
| `mut<T>` | Borrow with permission to mutate. Caller retains ownership. | E0281 — `mut<T>` parameter that is never mutated in the body (`checks/ownership/mutate.rs`). |
| `own<T>` | Move / consume. Callee takes ownership. | E0280 — `own<T>` parameter referenced more than once in the body (`checks/ownership/consume.rs`, count over `HirExprKind::Param(id)` + `HirLValue::Param(id)`). |
| `shared<T>` | Refcounted shared reference. | Auto-applied to elements of long-lived collections (`ArrayList<T>`, `HashMap<K, V>`). Refcount ops are atomic so cross-thread is safe. |

Subtleties beyond the table: passing a `mut<T>` across `spawn`
is rejected, returning a value that closes over an `own<T>`
escapes the callee frame (escape analysis sees the flow), and
ownership-flow dataflow (E0501–E0508) catches use-after-move
and double-move patterns the simple consume counter misses.
Implementation lives in `checks/ownership/flow/` as a fixpoint
walker over `BindingKey` states.

---

## 3. Arena runtime (`axle_runtime/src/arena.rs`)

Thread-local bump allocator with a freelist, chunked at 64 KiB
by default. Oversized requests bypass the chunk pool and
malloc-fall-back so they don't derail the bump pointer.

### Public ABI

```
axle_arena_allocate(size)   → bump pointer, malloc fallback if size > chunk
axle_arena_reset()          → return all chunks to freelist (memory live)
axle_arena_free_all()       → free every chunk (thread shutdown)
```

The hot path is `reset`: an HTTP worker serves N requests by
bumping inside the same 64 KiB chunk, never hitting `malloc`
after warm-up.

### When codegen emits the reset

Codegen emits exactly one `call void @axle_arena_reset()` per
return point of every function whose body reaches an
`HirExprKind::ArenaAlloc`. Whether arena is reachable is
detected by a `HirVisit` walker once at `emit_body` time and
cached on `EmitState::function_uses_arena` — arena-free
functions pay nothing. Ordering is: pending defers first, then
arena reset, then `ret`. The `unreachable` terminator (panic /
abort fall-through) does not emit a reset.

Granularity is per-function today. Per-scope `arena { … }`
blocks would need a finer hook and are tracked as a roadmap
item.

---

## 4. Shared / refcount runtime (`axle_runtime/src/refcount.rs`)

### Layout

```
[ AtomicU64 strong | AtomicU64 weak ] [ user payload, 16-B aligned ]
                                      ^ pointer returned to user code
```

`axle_shared_alloc(size)` calls `malloc(size + 16)`, zeroes the
header, sets strong=1 / weak=0, returns the payload pointer.
`axle_shared_free(ptr)` decrements strong, runs the destructor
if strong hits zero, frees if weak is also zero. Increments and
decrements use plain atomic `fetch_add` / `fetch_sub` — same
shape as Rust's `Arc`, no extra indirection.

### Codegen integration

Codegen lowers four HIR variants through the shared
`runtime/call_builder.rs::RuntimeCall` builder:

| HIR variant | LLVM call |
|---|---|
| `HirExprKind::SharedAlloc(...)` | `axle_shared_alloc(sizeof T)` + ctor |
| `HirExprKind::RefcountInc(inner)` | `axle_refcount_increment(ptr)` |
| `HirExprKind::RefcountDec(inner)` | `axle_refcount_decrement(ptr)` |
| `HirStmtKind::Free(ptr)` | libc `free(ptr)` |

### Cross-thread sharing

`shared<T>` is safe to send across `spawn` because its refcount
ops are atomic. Arenas are not — a spawned task gets its own
thread-local arena. A value produced in thread A's arena but
referenced from thread B must be promoted to `shared<T>`; sema
detects the flow and either auto-promotes or rejects depending
on context.

---

## 5. Heap (`new T(...)`) and the THP path

`HirExprKind::HeapAlloc` is the raw path for `new T(args)` that
neither escape analysis (§6) nor the request-scope rules push
to a tighter tier. It lowers via `alloc/HirAllocBuilder` →
`AllocKind::Heap` → `build_malloc` plus `emit_memset_zero` plus
`invoke_ctor`.

### `__axle_runtime_huge_alloc` — Linux Transparent Huge Pages

For statically-sized heap allocations at or above 2 MiB, codegen
swaps `malloc` for `__axle_runtime_huge_alloc` (defined in
`axle_runtime/src/memory.rs`). The runtime path is:

- **Linux ≥ 2 MiB** — `mmap(MAP_ANONYMOUS, MAP_PRIVATE)` returns
  a page-aligned region; `madvise(MADV_HUGEPAGE)` immediately
  after lets the kernel back the region with 2 MiB pages on
  first touch (eager THP, not the lazy `khugepaged` path).
- **Linux < 2 MiB or non-Linux** — fall through to libc
  `malloc` / `calloc`. Below 2 MiB an mmap allocation rounds up
  to a 4 KiB page, which is pure waste.

Why a custom allocator at all: libc malloc returns 16-byte
aligned pointers, and the kernel only promotes regions whose
*start* is on a 2 MiB page boundary. A `madvise` after `malloc`
silently no-ops in practice. mmap fixes alignment by
construction.

The runtime exposes a paired `__axle_runtime_huge_free(ptr,
size)` for when an explicit-free path lands; codegen will need
to track the allocator origin per binding to know which
deallocator to use. The benchmark-style "allocate once, never
free" pattern is sound today because the kernel reclaims mmap
regions on process exit.

### `uninit_alloc` — drop the zero-fill when proven safe

When a `let arr = T[N];` is provably overwritten in full by an
immediately-following fill loop, sema's
`transforms::uninit_alloc` flips `uninit_ok` on
`HirExprKind::ArrayRepeat`. Codegen drops the calloc / memset
and emits plain `malloc`. The match is intentionally narrow
(top-level `local[idx] = expr` inside the canonical
`for (idx of 0..N)` head, no aliasing of `local`, no nested
conditional store) — a single false positive would expose
uninitialised memory to user code.

### Stack-alloca for small byte-replicable `T[N]`

`aggregates/array.rs` carries a 32 KiB stack-budget threshold:
fixed-size arrays under 32 KiB whose initialiser is a
byte-replicable pattern (zero, or a value that repeats cleanly
across element bytes) get an entry-block `alloca` + a single
`@llvm.memset` instead of a malloc round-trip. Larger or
non-byte-replicable initialisers stay on the heap.

---

## 6. Escape analysis & stack promotion

### Where it runs

`crates/axle_sema/src/hir_builder/transforms/escape/` —
`promote_stack_allocations` runs after `lower_declarations` and
before the safety walkers. It is a `HirVisit` (read) plus
`HirVisitMut` (rewrite) pair.

### Two sub-passes

1. **`EscapeCollector`** marks the `HirNodeId` of every
   `HeapAlloc` that lands in an *escape position*:
   - Returned from the function (return / throw payload).
   - Passed to a callee whose parameter could plausibly retain
     it (`Owned`, `Shared`, or unknown). `Borrowed` / `Mutable`
     params do *not* escape — a `new T(...)` flowing into a
     read-only borrow stays on the stack.
   - Stored in a struct field (assignment or `StructInit`).
   - Placed in a collection (`ArrayInit`, `TupleInit`).
   - Bound to a `try-resources` declaration.
   - Materialised as either branch of `Ternary` / `If`.
   - Passed to `spawn` (auto-promoted to shared).
2. **`StackPromoter`** rewrites every `HeapAlloc` *not* in the
   escaped set in place to `StackAlloc`. The `HirAllocation`
   payload is preserved verbatim — codegen dispatches on the
   variant, not the type.

### Downstream

Codegen sees four allocation variants in the HIR and routes
each through `alloc/HirAllocBuilder`:

```
HirExprKind::HeapAlloc(...)      → AllocKind::Heap   → malloc / huge_alloc
HirExprKind::StackAlloc(...)     → AllocKind::Stack  → alloca
HirExprKind::ArenaAlloc(...)     → AllocKind::Arena  → axle_arena_allocate
HirExprKind::SharedAlloc(...)    → AllocKind::Shared → axle_shared_alloc
```

Common tail across all four: zero-init (or skipped for
`uninit_ok`) + `invoke_ctor`.

---

## 7. Destructors, `defer`, RAII

- **Destructors.** A class with `~ClassName()` compiles to a
  synthetic `ClassName::__dtor(self)` (mangled by
  `axle_hir::naming::dtor_of`). Arena objects do not run
  destructors on `axle_arena_reset` — the arena resets blindly,
  so anything that owns an external resource must be
  `shared<T>` or freed explicitly.
- **`defer stmt`.** Registers a `HirStmt` in the enclosing
  function's `defer_stack`. Flushed LIFO before every `return`
  via `flush_pending_defers`, and before the default tail
  terminator in `functions::emit_body`.
- **`try-resources`.** Sema accepts and lowers; codegen returns
  `CodegenError::Unsupported` until the real lowering lands.
  Bodies that don't need resource cleanup compile fine via
  plain `try`.

A planned **drop elaboration** pass will fold per-binding
destructor calls + arena reset + refcount-dec + `defer` flushes
into a single ordered cleanup chain at each exit point. Today
those concerns live as ad-hoc emissions in
`functions/return_policy.rs` and the `EmitState::cleanup_stack`;
unifying them is tracked in
[`../roadmap/remaining.md`](../roadmap/remaining.md).

---

## 8. Why this over a borrow checker or GC

- **Borrow checkers are correct but expensive to learn.** Axle
  targets TypeScript-shaped ergonomics with zero GC; three
  parameter keywords cover the common patterns without
  closures-of-lifetimes.
- **Garbage collection ruins p99.** STW pauses are incompatible
  with 100 k req/s tails.
- **Arenas match HTTP semantics.** Allocate, run, release. The
  compiler infers this shape without annotations —
  request-scoped is the default, cross-request gets `shared<T>`.
- **Escape analysis cleans up the residue.** Provably-local
  objects fall to `alloca`; the rest stay on heap or shared.

---

## 9. Implementation surface — quick map

### HIR variants (`axle_hir`)

```
HirExprKind::HeapAlloc(HirAllocation)        new ClassName(args)
HirExprKind::StackAlloc(HirAllocation)       escape-promoted
HirExprKind::ArenaAlloc(HirArenaAllocation)  request-scoped
HirExprKind::SharedAlloc(HirAllocation)      refcount-managed
HirExprKind::MallocArray(HirMallocArray)     malloc<T>(count)
HirExprKind::RefcountInc / RefcountDec       atomic ref ops

HirType::HeapOwned / HeapShared / ArenaRef / Borrow
```

### Sema pipeline (`axle_sema/hir_builder`)

```
preregister_ids
preregister_signatures
lower_declarations
# Pre-check transforms (transforms::pipeline::run_pre_check)
transforms::const_fold::run
transforms::peephole::run
transforms::abs_idiom::run
transforms::array_idioms::run
transforms::escape::promote_stack_allocations
# Blocking checks
checks::ownership::{consume,mutate,flow}::check
checks::exception_check::check
checks::return_type::check
checks::flow::check
checks::range_check::check
checks::double_await::check
checks::unsupported_features::check
# Post-check transforms (transforms::pipeline::run_post_check)
transforms::inline_trivial::run
transforms::strength_reduce::run
transforms::dce::run
transforms::uninit_alloc::run
transforms::monotonic_break::run
transforms::slot_class::run
```

### Runtime symbols (`axle_common::abi::symbol`)

| Symbol | Crate / file | Purpose |
|---|---|---|
| `axle_arena_allocate` / `_reset` / `_free_all` | `axle_runtime::arena` | Bump allocator |
| `__axle_runtime_huge_alloc` / `_huge_calloc` / `_huge_free` | `axle_runtime::memory` | Linux THP path |
| `axle_shared_alloc` / `_free` | `axle_runtime::refcount` | malloc + 16 B header |
| `axle_refcount_increment` / `_decrement` | `axle_runtime::refcount` | atomic counter ops |
| `axle_throw` / `_personality` | `axle_runtime::exception` | Exception runtime (MVP) |
| `axle_mutex_lock` / `_unlock` | `axle_runtime::mutex` | `synchronized` blocks |

---

## 10. Status checklist

- [x] Arena runtime — thread-local, 64 KiB chunks, freelist, big-alloc fallback.
- [x] Refcount runtime — 16 B header, atomic strong + weak.
- [x] HIR variants for all four allocation tiers + refcount ops.
- [x] `HirAllocBuilder` — single funnel for Heap / Stack / Arena / Shared.
- [x] Escape analysis (`transforms/escape/`) — `HirVisit` + `HirVisitMut`.
- [x] Ownership diagnostics (E0280 / E0281 / E0501–E0508).
- [x] `__axle_runtime_huge_alloc` THP path on Linux ≥ 2 MiB.
- [x] `uninit_alloc` — skip zero-fill when overwrite is provable.
- [x] Stack alloca for small byte-replicable `T[N]` under 32 KiB.
- [x] `monotonic_break` — `for { if (!flag) … }` → early-exit rewrite.
- [x] `defer` stack with LIFO flush at `return`.
- [ ] **Drop elaboration pass** — unify dtor / arena-reset / refcount-dec / defer at exit points.
- [ ] **Per-scope arena pinning** — today reset is per-function; nested `arena { … }` needs a finer hook.
- [ ] **Auto-RefcountInc on collection insertion** — sema sees the flow but doesn't synthesise the inc.
- [ ] **Destructor emission for arena objects** — arenas reset blindly today.
- [ ] **`try-resources` lowering in codegen** — sema lowers; codegen still returns Unsupported.
- [ ] **`__axle_runtime_huge_free` codegen integration** — paired free path needs allocator-origin tracking per binding.

Open items are tracked in
[`../roadmap/remaining.md`](../roadmap/remaining.md). None affect
the correctness of the landed pipeline; they bound coverage of
less-common patterns.
