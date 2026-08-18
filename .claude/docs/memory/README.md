# Memory model

The Axle memory model on one page.

Axle rejects **both** GC and user-facing borrow checker. Instead:

- **Ownership** is expressed with 2 prefix keywords on parameters (`mut`, `own`) plus the `Shared<T>` type wrapper for refcounted handles. Default (no prefix) = borrowed read-only. See [`ownership/keywords.md`](ownership/keywords.md).
- The **storage tier** (stack / arena / heap / shared) is picked by the compiler via escape analysis.
- **Cleanup** is deterministic: RAII + `defer` + destructors, never a GC pause.

## The four tiers

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local (doesn't escape) | LLVM `alloca` | Frame pop | none |
| **Arena** | Request-scoped, ≥1 lifetime crossing | inlined bump pointer (`axle_arena_alloc_slow` on chunk exhaustion) | `axle_arena_reset_to_mark` (O(chunks-since-mark); codegen never emits the whole-pool `axle_arena_reset`) | none |
| **Heap (owned)** | `new T(...)` that's neither stack nor arena | `malloc` (single objects; large `T[]` buffers use the huge tier — see [`tiers/huge-alloc.md`](tiers/huge-alloc.md)) | `free` / dtor | none |
| **Shared** | Long-lived collections, threaded `spawn`, ctor return | `axle_shared_alloc` | refcount → `axle_shared_free(ptr)` | 16 B (strong + weak `AtomicU32` + payload `size`) |

The HIR has one variant per tier (`HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`). Codegen routes each through `alloc/heap.rs::lower_alloc`, which dispatches on an internal `AllocKind`.

## Navigation

- [`philosophy.md`](philosophy.md) — why no GC / no borrow checker
- [`tiers/`](tiers/) — one file per tier (stack, heap, huge-alloc, arena, shared-refcount) + overview
- [`ownership/`](ownership/) — keywords, escape analysis, flow lattice E0501-E0508, `own ↔ Shared<T>` transitions
- [`runtime/`](runtime/) — allocator routing, the block recycler, destructors + defer, ABI parameter attributes
- **Not allocating twice** — the tier a site got says which allocator it
  reaches, not how often it reaches it. A churn loop's `alloc` / `free` pairs
  are intercepted by a thread-local size-classed recycler shared by the
  `Shared<T>` tier and by string buffers:
  [`runtime/block-cache.md`](runtime/block-cache.md).
- **Not allocating at all** — an owned child that lives and dies with its
  parent needs no allocation of its own. Which ones qualify, and how the
  remaining fields are then packed:
  [`../sema/analyses/object-layout.md`](../sema/analyses/object-layout.md).
- **Measuring it** — the tier a site got is static and readable from the HIR;
  how many times that site *ran* is not. `axle build --alloc-stats` counts the
  produced program's allocations (stdlib and runtime included) and prints the
  tally at exit: [`../overview/introspection.md`](../overview/introspection.md).

## Pipeline guarantees

The memory subsystem upholds the following invariants end-to-end:

### Tier selection and escape analysis

**Four storage tiers**, one HIR variant each: `StackAlloc` / `ArenaAlloc` / `HeapAlloc` / `SharedAlloc`. The tier is chosen by sema; codegen transcribes.

**Escape analysis** (`hir_passes::escape`) is a two-pass collector + promoter using a shared `OriginMap` to peel alias chains (`Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` / `Block`-tail). This gives both stack and arena promotion the same view. The arena walker treats only the function-body block's tail as an implicit-return escape (`is_fn_body_tail`); nested value-position blocks promote when their bound value does not itself escape.

### Cleanup dispatch

Every owning binding receives cleanup at each scope exit edge (fall-through, `Return`, `Throw`, `Break`, `Continue`, and `defer` body flush). The classification is driven by the binding's `HirType`:

| Type | Cleanup kind | Dispatch |
|---|---|---|
| `HeapShared<T>` | `RefcountDec` | Decrement strong count; call `T::__dtor()` and `axle_shared_free` on last-strong drop |
| `HeapOwned<T>` (single object) | `DropOwnedObject` / `Free` | Call `T::__dtor()` (if registered), then `libc::free` |
| `T[]` (dynamic array) | `FreeArray { element_cleanup }` | Walk elements per their cleanup kind, then free buffer base |
| `T[]` (element-specific) | `RefcountDec` / `DtorThenFree` / `FreeString` / `None` | Per-element cleanup (see [`tiers/dynamic-arrays.md`](tiers/dynamic-arrays.md)) |
| Stack-promoted class | `StackDtor` | Call `T::__dtor()` at frame pop, no `free` |
| `string` (local) | `StringFree` | Release via `axle_string_free` |
| `Weak<T>` | `WeakDec` | Weak half release |

### Refcount balance

`hir_passes::refcount_balance` inserts `RefcountInc` at every alias site of a `HeapShared<T>` binding (new binding via pure projection, reassignment, co-ownership store into field or array). Each projection creates a fresh reference needing a matching increment. Projection chains with side effects (e.g., calls) are left un-incremented. The flow lattice counts per-binding retains/releases and raises **E0508** if unbalanced.

### Scope and deallocation

**Origin collapse**: bindings that alias the same tracked origin share a single cleanup (e.g., `let a : T[] = b` with no double-free).

**Per-loop arena**: bodies whose `ArenaAlloc`s are provably iteration-local emit `axle_arena_mark` at entry and `axle_arena_reset_to_mark` at every exit edge. Function-level `axle_arena_reset` is the fallback.

### Ownership transitions

`Shared::wrap(own x)` and `Shared::try_unwrap(s)` are dedicated HIR variants (`ShareOwned` / `TryUnwrapShared`). Both consume their operand (a later read raises E0501), and a transition-consumed local is excluded from scope-exit cleanup. The binding is released exactly once via its transition lowering in `alloc/transitions.rs`.

### Inline unions and special types

**Enum payloads** are inline value types (tagged union `{ tag, storage }`), never heap-allocated. Owning fields are freed by a tag-keyed `HirStmtKind::DropEnumPayload` at scope exit. The local is registered as a single value-owner, so aliases do not double-free.

**Mutex registry**: runtime mutexes are self-evicting. Each entry tracks reference count; the final `axle_mutex_unlock` evicts at zero. `axle_mutex_destroy` is defensive, not synthesised.

### Special cases

**String FFI ownership**: strings from `#[axle_native]` shims flagged `owns_ffi_string` are released by `axle_string_free`. The flag is conservatively dropped when the buffer moves (to `own` parameter, unresolvable call, or any method call), accepting leaks over dangling.

**Array element ownership**: `T[]` with `Shared<U>` or dtor-bearing elements walks all slots before `libc::free(arr)`. Collection-backed `string[]` fields walk with `axle_string_free` per slot. Overwrites in collection mutators are reclaimed before store via `HirStmtKind::ReclaimSlot`.

**Unwind safety**: every throwing call — plus allocation-with-ctor, `Await`, and `AwaitTimeout` — carries active owned-local cleanup descriptors in `HirProgram::call_site_unwind_cleanups`. On unwind, codegen re-emits them so abandoned scopes release what they owned. See [`runtime/destructors.md`](runtime/destructors.md) §"Owned-local cleanup on a propagated exception".

## Allocation / liberation pipeline

```
sema.escape → HIR alloc-kind → codegen.lower_alloc → runtime allocator
                   │                                          │
                   ├── StackAlloc  → alloca                  ─→ frame pop
                   ├── ArenaAlloc  → inlined bump            ─→ axle_arena_reset_to_mark (per-fn + per-loop rewind) / axle_arena_free_all (process exit, unhandled throw)
                   ├── HeapAlloc   → malloc                  ─→ free / dtor
                   └── SharedAlloc → axle_shared_alloc (16 B refcount header)        ─→ refcount_dec → axle_shared_free
```

Escape analysis runs as a two-pass collector + promoter in `crates/2-sema/axle_sema/src/hir_passes/escape/`. The shared `OriginMap` peels `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` / `Block`-tail chains, so `let x = obj.field.subfield` (and `let x = { …; new T() }`) does not by itself prevent promotion of the inner alloc.

## Known incomplete paths

Items intentionally outside the current memory subsystem :

- **Automatic cycle detection** — strong refcounting alone does not break cycles, and the compiler does not detect them. A cycle whose every edge is `Shared<T>` (strong) leaks its backing storage. The tool to break a cycle by hand exists — `Weak<T>` (see below) — but choosing the weak edge is the user's responsibility; there is no automatic cycle collector.
- **`Weak<T>` references** — implemented (`HirType::HeapWeak`, `crates/4-runtime/axle_runtime/src/mem/refcount.rs`). The 16-byte header is `[strong: AtomicU32 | weak: AtomicU32 | size: u64]` — both counts fit in `u32`, so the weak slot was added at zero ABI cost. `shared.downgrade()` mints a non-owning `Weak<T>` (`axle_shared_downgrade`); `weak.upgrade()` returns `Nullable<Shared<T>>` (null once the payload dropped); the block is reclaimed when both counts reach 0. See [`tiers/shared-refcount.md`](tiers/shared-refcount.md).
- **Auto-promotion of long-lived collection elements to `Shared<T>`** — collections that outlive their container's frame would benefit from automatic refcount conversion of their elements. The current contract requires the user to opt in via the `Shared<T>` annotation or `new shared T(...)` constructor.
- **Per-scope arena pinning** — `arena { … }` nested blocks (sub-arena with its own reset boundary) are not implemented. The granularity is per-function and per-loop only.
- **Destructors on arena objects** — `axle_arena_reset` is a bulk free by design ; per-object dtors do not run on reset. Classes owning OS resources must use `Shared<T>` or explicit `defer …close()`.
- **`try-resources`** — sema **rejects** `try (resource) { … }` outright with **E0703** (`hir_checks::unsupported_features`, `SemanticError::try_resources_not_implemented`). A `TryResources` node reaching codegen is therefore a sema↔codegen drift, surfaced as a typed `internal_err(msg::TRY_RESOURCES_LEAKED_PAST_SEMA)` — never `CodegenError::Unsupported`. Resource cleanup is expressed with plain `try` + `defer`.

## Runtime safety guarantees

- **Refcount increment** saturates or aborts on overflow — never silent wrap.
- **Last refcount drop** emits an `Acquire` fence before the destructor / free, blocking racy reads of soon-to-be-freed memory.
- **`NEXT_HANDLE`** (the global handle counter) is overflow-checked.
- **`axle_shared_alloc`** uses `checked_add(HEADER_SIZE, user_size)`; the header offset cannot wrap. OOM **aborts** the process (`handle_alloc_error`) — the policy `Box::new` / `Rc::new` use — so it never returns a null the caller must test. A `new shared` OOM is unrecoverable by construction, and the abort is what lets the allocation fold in as an inlinable native-IR leaf with no post-alloc exception poll.
- **`axle_arena_allocate`** surfaces OOM the same way — `raise(IllegalStateException, ...)` then null — so codegen-emitted fast paths see a null cursor and propagate cleanly.
- **`axle_shared_free(ptr)`** recovers the original allocation size from the header. The codegen call site carries no `size` argument, so it cannot drift from the alloc-time value.
- **`axle_native_throw`** emits a diagnostic when the exception class is unregistered, rather than entering UB.
- **`axle_unhandled_exception`** calls `axle_arena_free_all` before `exit(1)` — no thread-local arena chunks leak at abnormal termination.
- **Refcount header** is 16 B: a strong `AtomicU32`, a weak `AtomicU32`, and the user-payload `size` (`u64`, used to rebuild the dealloc `Layout`). The strong refs collectively hold one implicit weak (the `Arc` / `Weak` model): the payload is dropped at strong 0, the block freed at weak 0. See [`tiers/shared-refcount.md`](tiers/shared-refcount.md).
- **`axle_string_free(ptr)`** releases buffers produced by `AxleString::from_rust`. The owned vs. borrowed direction is split at the FFI signature, not at runtime — codegen emits the call site for owned returns.
- **`axle_arena_reset`** recycles the tracked chunks (held in a `Vec` / freelist on the Rust side, not an in-band linked list) and resets the bump cursor; it is safe to call on an empty arena.
- **`huge_calloc`** honours `zeroed: true` on its `malloc` fallback path.
- **Ownership walker** descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`.
- **`axle_arena_allocate(0)`** returns `null`; no header is consumed.
- **Test-only state.** `last_raised::set` is gated behind `#[cfg(test)]`; no test-helper symbol ships in production artefacts.

