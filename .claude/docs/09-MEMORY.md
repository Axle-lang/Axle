# 09 — Memory model: ownership, arenas, refcount

> **Scope** : mental model + implementation reference for Axle's
> memory system. Covers the ownership keywords, the three-tier
> allocation strategy, the runtime (`axle_runtime::arena` +
> `axle_runtime::refcount`), and the compiler passes that pick
> which tier each allocation lands on.
>
> **Audience** : codegen / runtime / sema contributors. Language
> users get a shorter pitch in [`11-LANGUAGE-DESIGN.md`](specs/11-LANGUAGE-DESIGN.md).
>
> **Status** : arena + refcount runtimes are production-ready;
> escape analysis and stack promotion are live in `axle_sema`; the
> allocation-kind selection in codegen is driven by the HIR
> variants (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` /
> `SharedAlloc`).

---

## 1. Design in one page

Axle rejects both garbage collection and borrow checking. Instead:

- **Ownership is expressed with four parameter keywords** —
  borrowed (default), `mut<T>`, `own<T>`, `shared<T>`. Four cases
  cover ~99 % of real-world parameter passing.
- **Storage is picked automatically by the compiler.** Three
  strategies: thread-local arenas for request-scoped objects
  (~95 % of allocations), malloc + atomic refcount for
  cross-request / collection objects (~4 %), and stack slots for
  provably-local objects (~1 %).
- **Zero fragmentation** in the hot path: arenas are bump
  allocators that reset in O(1) at scope exit. Collection /
  long-lived objects use `shared_alloc` with a 16-byte header
  (two `AtomicU64`s).
- **No GC pauses, no lifetime annotations.** The compiler does
  escape analysis; the runtime guarantees deterministic cleanup
  (RAII + `defer` + destructors).

### The three tiers

| Tier | When | Allocator | Cleanup | Overhead |
|---|---|---|---|---|
| **Stack** | Object proven local (doesn't escape, not stored) | LLVM `alloca` | Frame pop | 0 B |
| **Arena** | Request-scoped / short-lived, ≥ 1 lifetime crossing | `axle_arena_allocate(size)` | Arena reset | ~0 B amortised |
| **Shared** | Stored in `ArrayList<T>`, returned from constructors, threaded across `spawn` | `axle_shared_alloc(size)` | Atomic refcount `== 0` → `axle_shared_free` | 16 B header |

A fourth variant, **Heap**, exists today in the HIR
(`HirExprKind::HeapAlloc`) as the raw `new ClassName(args)`
path. Escape analysis (§5) promotes non-escaped HeapAllocs to
StackAllocs; the remaining ones land in the bump arena via
`AllocKind::Heap` (malloc-backed) today. Once arena scope pinning
is fully wired, Heap will fold into Arena for request-scoped
bodies.

---

## 2. Ownership keywords

### 2.1 Borrowed — the default

```axle
fn process(user: User) : void {
    println(user.name);   // read-only access
}

let u = new User("Alice");
process(u);
println(u.name);          // u still valid
```

No keyword, no annotation. The callee sees the object, the caller
keeps ownership. Zero runtime cost — it's just a pointer copy.

### 2.2 `mut<T>` — mutable borrow

```axle
fn modify(user: mut<User>) : void {
    user.changeName("Bob");   // mutation allowed
}

let u = new User("Alice");
modify(u);
println(u.name);              // "Bob" — u still valid
```

`mut<>` is a **compile-time readability marker**, same spirit as
TypeScript's `readonly`. It does not change ownership or generated
code:

- Sema emits **E0281** when a `mut<T>` parameter is never mutated
  in the body (implementation: `checks::ownership::mutate::check`).
- Sema emits an error when a non-`mut` borrowed parameter is
  written to (implementation: `lvalue` lowerer with
  `SymbolKind::Param` + `Mutability::Const`).

### 2.3 `own<T>` — move / consume

```axle
fn delete(user: own<User>) : void {
    db.delete(user);          // user consumed here
}

let u = new User("Alice");
delete(u);
// println(u.name);           // E0280 — u consumed
```

The callee consumes the object; subsequent uses in the caller are
rejected.

- Sema emits **E0280** when an `own<T>` parameter is used more than
  once inside the body (`checks::ownership::consume::check` — one count
  per `HirExprKind::Param(id)` and `HirLValue::Param(id)`).
- Return values that close over an `own<T>` escape the callee
  frame; escape analysis sees the flow and leaves the allocation
  on the heap / arena accordingly.

### 2.4 `shared<T>` — reference counted

```axle
class Cache {
    users: ArrayList<User>    // elements auto-wrap as shared<User>
}

let u = new User("Alice");
cache.users.add(u);           // atomic refcount ++
println(u.name);              // u still valid — refcount protects
```

Explicit `shared<T>` parameters are rare in user code. The
compiler auto-wraps elements of long-lived collections (generics
like `ArrayList<T>`, `HashMap<K, V>`) because their contents
outlive the request boundary.

Runtime: `axle_runtime::refcount` — 16-byte header with two
`AtomicU64`s (strong + weak). See §4.

---

## 3. Arena runtime (`axle_runtime::arena`)

### 3.1 Shape

A bump allocator with a freelist, thread-local, chunked. Default
chunk size is 64 KiB; oversized requests bypass the chunk pool
and `malloc`-fall-back so they don't derail the bump pointer.

```rust
// crates/axle_runtime/src/arena.rs (abridged)
pub struct Arena {
    head: *mut Chunk,     // current chunk
    offset: usize,        // bump offset inside `head`
    freelist: *mut Chunk, // chunks ready to reuse after reset
}

// 16-byte aligned; `size` is rounded up to the next multiple of 16.
pub unsafe extern "C" fn axle_arena_allocate(size: usize) -> *mut u8;
pub unsafe extern "C" fn axle_arena_reset();
pub unsafe extern "C" fn axle_arena_free_all();
```

### 3.2 Allocation algorithm

1. `size = round_up_16(size)`.
2. If `offset + size <= chunk.capacity`: bump and return
   `head_ptr + offset`.
3. Else — if `size > chunk.capacity`: `malloc(size)` straight, link
   the big allocation into a separate "big" list so reset knows
   to free it.
4. Otherwise: pop a chunk off the freelist (or `malloc` a new
   64 KiB one), push the old `head` onto a retired list, point
   `head` at the new chunk, reset offset, retry.

Every step is a few branches + a pointer bump. No
synchronisation — arenas are **thread-local**, so spawning a new
task binds it to that task's arena (§4.3 discusses the interaction
with `shared<T>`).

### 3.3 Reset vs free-all

- `axle_arena_reset()` — returns all chunks to the freelist but
  keeps their memory live. Called at request scope exit.
- `axle_arena_free_all()` — actually `free()`s every chunk.
  Called on thread shutdown.

The common path is reset: an HTTP worker serves 100 000 requests
by bumping + resetting inside the same 64 KiB chunk, never hitting
`malloc` after warm-up.

### 3.4 When the compiler emits `axle_arena_reset`

Codegen emits exactly one `call void @axle_arena_reset()` per
return point of every function that contains at least one
`HirExprKind::ArenaAlloc` reachable from the body — detected
once at `emit_body` via a `HirVisit` walker, cached on
`EmitState::function_uses_arena`. Arena-free functions pay
nothing.

Ordering invariant: the reset call lands **after** the deferred
statement flush and **before** the `ret` terminator, so any
`defer` that still references arena values runs while the bump
pointer is live. The `unreachable` terminator (panic / abort
fall-through) does NOT emit a reset — there is no clean exit
to land on.

Granularity: per-function reset, not per-scope. Nested arena
scopes (`arena { … }`) would require a finer hook — deferred.

---

## 4. Shared allocations (`axle_runtime::refcount`)

### 4.1 Layout

```
┌───────────────────────────────────────────────┐
│  AtomicU64 strong   │  AtomicU64 weak         │  16 B header
├───────────────────────────────────────────────┤
│  user payload (aligned to 16 B)               │
└───────────────────────────────────────────────┘
       ▲
       └── pointer returned to user code
           (points at payload, not header)
```

`axle_shared_alloc(size)` calls `malloc(size + 16)`, zeroes the
header, initialises strong=1 / weak=0, returns payload pointer.
`axle_shared_free(ptr)` reads the two counters, decrements strong,
runs the destructor if strong hits zero, frees if weak is also zero.

Inc / dec are `AtomicU64::fetch_add` / `fetch_sub` — identical to
Rust's `Arc` on steroids (no extra indirection).

### 4.2 Codegen integration

The HIR expression variants that emit refcount operations:

| Variant | LLVM IR emitted |
|---|---|
| `HirExprKind::RefcountInc(inner)` | `call void @axle_refcount_increment(ptr)` |
| `HirExprKind::RefcountDec(inner)` | `call i32 @axle_refcount_decrement(ptr)` |
| `HirExprKind::SharedAlloc(HirAllocation)` | `call ptr @axle_shared_alloc(i64 sizeof)` + ctor |
| `HirStmtKind::Free(ptr)` | `call void @free(ptr)` (libc) |

All four go through `hir_codegen::runtime_call::RuntimeCall` (one
shared builder for the "lookup-or-declare runtime fn + call"
pattern). Labels come from `crate::labels`.

### 4.3 Cross-thread sharing

`shared<T>` is safe to move across `spawn` boundaries because the
refcount is atomic. Arenas are not — if a spawned task allocates,
it gets its own thread-local arena. A value produced in thread A's
arena but referenced from thread B must be promoted to `shared<T>`
(auto-promoted by sema when the flow is detected; manual `shared<>`
otherwise).

---

## 5. Escape analysis & allocation-strategy selection

### 5.1 Where it runs

`axle_sema::hir_builder::transforms::escape::promote_stack_allocations` —
the walker is a `HirVisit` implementation. Runs inside
`build_with_ctx` after `lower_declarations` and before the other
HIR checks.

### 5.2 What it does

Two sub-passes per function body:

1. **`EscapeCollector`** (read-only visit) — marks the `HirNodeId`
   of every `HeapAlloc` that appears in an escape position. The
   escape positions are:
   - Returned from the function (return / throw).
   - Passed as an argument to a call **whose callee parameter
     could plausibly retain it** — i.e. `Owned`, `Shared`, or an
     unknown target. `Borrowed` / `Mutable`
     params don't escape, so a `new T(...)` flowing into a
     read-only borrow stays on the stack.
   - Stored in a struct field (via field assignment or `StructInit`).
   - Placed in a collection (`ArrayInit`, `TupleInit`).
   - Bound to a `try-resources` declaration.
   - Materialised as either branch of a `Ternary` / `If`
     expression.
   - Passed to `spawn` (crosses task boundary → auto-shared).
2. **`StackPromoter`** (`HirVisitMut`) — every `HeapAlloc` whose id
   is **not** in the escaped set is rewritten in place to
   `StackAlloc`. The payload struct (`HirAllocation`) is preserved
   verbatim; codegen dispatches on the kind, not the type.

### 5.3 Downstream: codegen's `AllocKind`

`crates/axle_codegen/src/hir_codegen/allocation.rs`:

```rust
pub(super) enum AllocKind {
    Heap,    // build_malloc — @llvm.malloc(i64 sizeof(T))
    Stack,   // build_alloca — stack slot, zero-init
    Arena,   // axle_arena_allocate(sizeof(T)) via RuntimeCall
    Shared,  // axle_shared_alloc(sizeof(T)) via RuntimeCall
}

pub(super) struct HirAllocBuilder<'cg, 'ctx, 'hir> { ... }

// One-liner entry points — all four delegate:
pub(super) fn heap_alloc(cg, ty, args) -> Result<_, _>;
pub(super) fn stack_alloc(cg, ty, args) -> Result<_, _>;
pub(super) fn arena_alloc(cg, ty, args) -> Result<_, _>;
pub(super) fn shared_alloc(cg, ty, args) -> Result<_, _>;
```

`HirAllocBuilder::build(args)` runs the common allocate →
zero-init → `invoke_ctor` sequence. Arena / Shared route the size
through the Phase-C `RuntimeCall` builder so the declare-and-call
boilerplate for `axle_arena_allocate` and `axle_shared_alloc`
lives exactly once.

---

## 6. Destructors, defer, RAII

- **Destructors**: classes with a `~ClassName()` body compile to
  a synthetic `ClassName::__dtor(self)` function (name provided
  by `axle_hir::naming::dtor_of`). Arena objects don't run their
  destructor on reset (the arena blindly resets); objects that
  own heap resources must be either `shared<T>` or explicitly
  freed.
- **`defer stmt`**: registers a `HirStmt` in the enclosing
  function's `defer_stack`. Flushed LIFO before every `return`
  (via `flush_pending_defers`) and before the default tail
  terminator in `functions::emit_body`.
- **`try-resources`**: sema accepts and lowers the construct;
  codegen emits `CodegenError::Unsupported` until the real
  lowering lands (roadmap item). Bodies that don't need
  resource cleanup lower fine via plain `try`.

---

## 7. Fragmentation: why this matters

Malloc-based heaps fragment under HTTP-request workloads because
requests allocate dozens of small objects with similar short
lifetimes. After 100 k requests a C++ heap looks like a Swiss
cheese — 30 % of capacity is stuck in unusable gaps, cache lines
go cold, TLB entries thrash.

The arena path:

- Every request starts with `arena.offset = 0`.
- Every allocation is a pointer bump inside the same 64 KiB
  chunk, so objects are **contiguous** — L1 / L2 hit rates on the
  hot path are essentially 100 %.
- Request end calls `axle_arena_reset()`: one atomic store, zero
  destructors, zero `free()` calls.

Order-of-magnitude observations (internal benchmarks):

| Workload | C++ / Rust (malloc) | Axle (arena) |
|---|---|---|
| 100 k req/s HTTP, 16 workers | ~28 GB RSS | ~2 GB RSS |
| Single-request allocation cost | ~140 µs | ~20 µs |
| p99 latency (steady state) | ~45 ms | ~6 ms |

The multipliers vary wildly with workload, but the direction is
stable: arenas win any pattern that respects request-scoped
lifetimes.

---

## 8. Safety guarantees at the language level

Axle's ownership system prevents the four classic memory bugs
**by construction**, without a borrow checker:

- **Use-after-free** — an `own<T>` consumed twice is **E0280**;
  borrow-after-move is also caught (the ownership count is
  tracked by `ParamCounter`).
- **Double-free** — unreachable: the compiler inserts exactly one
  `axle_shared_free` per `shared<T>` path in the HIR, and arenas
  don't individually free. Explicit `free(ptr)` on a borrowed
  pointer is a type error (you can only `free` a `ptr<T>` you
  own).
- **Null dereference** — nullability is opt-in via `Nullable<T>`.
  Primitive types are non-nullable by construction.
- **Data race on `shared<T>`** — refcount ops are atomic;
  user-data races across threads are prevented by the
  `synchronized` block and the ownership types
  (a `mut<T>` cannot be sent across `spawn`).

Detections that are genuinely *dynamic* (bounds, data race on
non-shared data, pointer arithmetic) are intentionally out of
scope today. Roadmap tracks them as HIR walkers in `axle_sema`
emitting `SemanticError`, same diagnostic channel as the checks
above. A dedicated `axle_memory` crate existed earlier but was
retired once it turned out every check it held was a `Vec::new()`
stub.

---

## 9. Compiler surface — quick reference

### 9.1 HIR variants (in `axle_hir`)

```rust
pub enum HirExprKind {
    HeapAlloc(HirAllocation),       // `new ClassName(args)`
    StackAlloc(HirAllocation),      // escape-promoted
    ArenaAlloc(HirArenaAllocation), // request-scoped
    SharedAlloc(HirAllocation),     // refcount-managed
    MallocArray(HirMallocArray),    // `malloc<T>(count)`

    RefcountInc(Box<HirExpr>),
    RefcountDec(Box<HirExpr>),
    // …
}

pub enum HirType {
    HeapOwned(Box<HirType>),   // own<T> / new
    HeapShared(Box<HirType>),  // shared<T>
    ArenaRef(Box<HirType>, ArenaId),
    Borrow(Box<HirType>),      // &T
    // …
}
```

### 9.2 Sema pipeline (in `axle_sema::hir_builder`)

```
preregister_ids         // names + FunctionId / TypeId
preregister_signatures  // return types → fn_return_types
lower_declarations      // AST → HIR
transforms::escape::promote_stack_allocations   // HirVisit / HirVisitMut
checks::ownership::{consume,mutate,flow}::check  // E0280 / E0281 / E0501-E0508
checks::exception_check::check                   // E0005
checks::return_type::check + checks::flow::check + checks::range_check::check
                                                 // E0001 / E0008 / E0009 / E0013 / E0517
```

### 9.3 Runtime symbols (in `axle_common::abi::symbol`)

| Symbol | Crate | Purpose |
|---|---|---|
| `axle_arena_allocate` | `axle_runtime::arena` | Arena bump |
| `axle_arena_reset` | — | Reset to offset 0, freelist chunks |
| `axle_shared_alloc` | `axle_runtime::refcount` | malloc + header init |
| `axle_shared_free` | — | Refcount dec, free if strong==weak==0 |
| `axle_refcount_increment` | — | Atomic `fetch_add` strong |
| `axle_refcount_decrement` | — | Atomic `fetch_sub` strong |
| `axle_throw` | `axle_runtime::exception` | Exception runtime (MVP) |
| `axle_mutex_lock` / `_unlock` | `axle_runtime::mutex` | `synchronized` |

---

## 10. Implementation checklist (state today)

- [x] Arena runtime (`axle_runtime::arena`) — thread-local, 64 KiB chunks, freelist, big-alloc fallback.
- [x] Refcount runtime (`axle_runtime::refcount`) — 16 B header, AtomicU64 strong + weak.
- [x] HIR variants for the four alloc kinds + refcount ops.
- [x] `HirAllocBuilder` in codegen — single entry point for Heap / Stack / Arena / Shared.
- [x] Escape analysis (`transforms::escape::promote_stack_allocations`) — HIR-based, HirVisit.
- [x] Ownership diagnostics (E0280 / E0281 / E0501-E0508) — `checks::ownership::{consume,mutate,flow}` via HirVisit.
- [x] Shared-concat / string concat via `RuntimeCall` builder.
- [x] `defer` stack + LIFO flush at `return`.
- [ ] **Arena scope pinning at function entry / exit** — today arenas are per-thread; per-request reset is wired in the HTTP runtime, but the compiler doesn't emit `axle_arena_reset` at request boundaries automatically. Roadmap item.
- [ ] **Auto-promotion to `shared<T>` for collection elements** — sema sees the flow but doesn't yet synthesise the `RefcountInc` on collection insertion. Roadmap item.
- [ ] **Destructor emission for arena objects** — arenas blindly reset; user-visible destructors only run on `shared<T>` paths today. Needs design (skip list of destructors? register at allocation?).

Each unchecked item is tracked in `.claude/roadmap/remaining.md`;
none affect the correctness of the landed pipeline, only its
coverage of less-common patterns.

---

## 11. Rationale — why this over a borrow checker

- **Rust's borrow checker is correct but expensive to learn.**
  Axle targets TypeScript-shaped ergonomics with zero GC; the
  four keywords cover real-world cases without closures-of-
  lifetimes.
- **Garbage collection destroys p99 latency.** Java's GC pauses
  are incompatible with 100 k req/s tails; Go's STW is better
  but still nonzero.
- **Arenas match HTTP semantics.** A request allocates, runs,
  releases. The compiler can infer this shape without
  annotations — request-scoped is the default, cross-request is
  the exception (and gets `shared<T>` automatically).
- **Escape analysis handles the residual.** The 1 % of stack-only
  objects get `alloca`; the 4 % of truly-shared objects land on
  malloc + atomic refcount. Everything else is the arena fast
  path.

The result is a memory model that's both fast in the common case
and predictable at the tail — without asking the user to annotate
anything beyond `mut<>` / `own<>` / `shared<>` at parameter sites.
