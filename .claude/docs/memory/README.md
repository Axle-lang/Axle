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
| **Arena** | Request-scoped, ≥1 lifetime crossing | `axle_arena_allocate` | `axle_arena_reset` (O(chunks)) | none |
| **Heap (owned)** | `new T(...)` that's neither stack nor arena | `__axle_runtime_huge_alloc` (≥2 MiB) or `malloc` | `free` / dtor | none |
| **Shared** | Long-lived collections, threaded `spawn`, ctor return | `axle_shared_alloc` | refcount → `axle_shared_free(ptr)` | 16 B (strong `AtomicU64` + payload `size`) |

The HIR has one variant per tier (`HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`). Codegen routes each through `alloc/heap.rs::lower_alloc`, which dispatches on an internal `AllocKind`.

## Navigation

- [`philosophy.md`](philosophy.md) — why no GC / no borrow checker
- [`tiers/`](tiers/) — one file per tier (stack, heap, huge-alloc, arena, shared-refcount) + overview
- [`ownership/`](ownership/) — keywords, escape analysis, flow lattice E0501-E0508, `own ↔ Shared<T>` transitions
- [`runtime/`](runtime/) — allocator routing, destructors + defer, ABI parameter attributes

## Pipeline guarantees

Each statement below is an invariant the memory subsystem upholds end-to-end :

- **Four storage tiers**, one HIR variant each (`StackAlloc` / `ArenaAlloc` / `HeapAlloc` / `SharedAlloc`). The tier is chosen by sema ; codegen transcribes.
- **Escape analysis** runs as a two-pass collector + promoter (`hir_passes::escape`). A shared `OriginMap` peels `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` chains, so both stack and arena promotion see the same alias graph.
- **Cleanup** for every owning binding is inserted by `hir_passes::drop_insertion` at each exit edge of its scope : fall-through, `Return`, `Throw`, `Break`, `Continue`, and `defer` bodies flushed at scope exit. Classification is driven by the binding's `HirType` and emits one of `HirExprKind::RefcountDec` (for `HeapShared`), `HirStmtKind::Free` (libc `free` on a dynamic `T[]` / heap object), `HirStmtKind::FreeArray { element_cleanup }` (a dynamic array whose elements carry an `ArrayElementCleanup` of `RefcountDec` / `DtorThenFree(class)` / `None`), `HirStmtKind::StringFree`, `HirStmtKind::MutexDestroy`, or `HirStmtKind::StackDtor` (a stack-promoted class with `~Class()`).
- **Refcount balance** : `hir_passes::refcount_balance` inserts `RefcountInc` at every alias site of a `HeapShared` binding (`let q = p`, `q = p`, argument passed to a `HeapShared` parameter). The `ownership::flow` lattice tracks `LiveShared` and emits **E0508** when retains ≠ releases on a binding.
- **Origin collapse** : `hir_passes::drop_insertion` resolves each new binding's init through the shared `OriginMap` ; bindings that alias an already-tracked origin do not receive an independent cleanup, eliminating the double-free on `let a : T[] = b`.
- **Per-loop arena scope** : loops whose body's `ArenaAlloc`s are provably iteration-local emit `axle_arena_mark` at body entry and `axle_arena_reset_to_mark` at every exit edge of the body. Outer-function `axle_arena_reset` remains the catch-all.
- **`own ↔ Shared<T>` transitions** : `Shared::wrap(own x)` and `Shared::try_unwrap(s)` are dedicated HIR variants (`ShareOwned` / `TryUnwrapShared`). The flow lattice models `ShareOwned` as consuming its operand (a later read surfaces E0501) and treats `TryUnwrapShared` as a conservative read ; codegen lowers both in `alloc/transitions.rs`.
- **`StackAlloc` destructors** : a user class with `~Class()` promoted to the stack runs its destructor at frame pop via the `StackDtor` cleanup kind. Codegen emits a direct `<class>::__dtor(ptr)` without `free`.
- **Mutex registry hygiene** : every `let lock = new Mutex()` binding registers a `MutexDestroy` cleanup ; the runtime registry never grows past the live lock set.
- **String FFI ownership** : strings returned from a `#[axle_native]` shim flagged `owns_ffi_string` are released by `axle_string_free` at scope exit and at every loop-exit edge.
- **Refcounted / dtor-bearing array elements** : `T[]` whose element is `Shared<U>` or a user class with `~U()` walks the elements before `libc::free(arr)` ; refcount headers and destructors fire per slot.

## Allocation / liberation pipeline

```
sema.escape → HIR alloc-kind → codegen.lower_alloc → runtime allocator
                   │                                          │
                   ├── StackAlloc  → alloca                  ─→ frame pop
                   ├── ArenaAlloc  → axle_arena_allocate     ─→ axle_arena_reset (per-fn) / axle_arena_free_all (process exit, unhandled throw)
                   ├── HeapAlloc   → __axle_runtime_huge_alloc (≥ 2 MiB) or malloc ─→ free / dtor
                   └── SharedAlloc → axle_shared_alloc (16 B refcount header)        ─→ refcount_dec → axle_shared_free
```

Escape analysis runs as a two-pass collector + promoter in `crates/axle_sema/src/hir_passes/escape/`. The shared `OriginMap` peels `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` chains, so `let x = obj.field.subfield` does not by itself prevent promotion of the inner alloc.

## Known incomplete paths

Items intentionally outside the current memory subsystem :

- **Cycle detection** — strong refcounting alone does not break cycles. Two `Shared<T>` values pointing at each other leak the backing storage. The user breaks cycles by hand today (typically `Nullable<T>` indirection on the back edge) ; a `Weak<T>` layer or cycle detector is not implemented.
- **`Weak<T>` references** — no companion to `Shared<T>` for non-owning refcounted views. The 16-byte header currently stores only the strong count and payload size ; a weak count would need a second atomic and a layout migration.
- **Auto-promotion of long-lived collection elements to `Shared<T>`** — collections that outlive their container's frame would benefit from automatic refcount conversion of their elements. The current contract requires the user to opt in via the `Shared<T>` annotation or `new shared T(...)` constructor.
- **Per-scope arena pinning** — `arena { … }` nested blocks (sub-arena with its own reset boundary) are not implemented. The granularity is per-function and per-loop only.
- **Destructors on arena objects** — `axle_arena_reset` is a bulk free by design ; per-object dtors do not run on reset. Classes owning OS resources must use `Shared<T>` or explicit `defer …close()`.
- **`try-resources` codegen lowering** — sema accepts and lowers the construct ; codegen returns `CodegenError::Unsupported` until the real resource-cleanup machinery lands. Bodies that do not need it compile fine via plain `try`.
- **`__axle_runtime_huge_free` codegen integration** — the runtime symbol exists, but codegen does not yet track allocator-origin per binding to decide between `munmap` and `libc::free` at release time. Today, the kernel reclaims `mmap` regions at process exit.

## Runtime safety guarantees

- **Refcount increment** saturates or aborts on overflow — never silent wrap.
- **Last refcount drop** emits an `Acquire` fence before the destructor / free, blocking racy reads of soon-to-be-freed memory.
- **`NEXT_HANDLE`** (the global handle counter) is overflow-checked.
- **`axle_shared_alloc`** uses `checked_add(HEADER_SIZE, user_size)`; the header offset cannot wrap. OOM raises `IllegalStateException` and returns null instead of aborting.
- **`axle_arena_allocate`** surfaces OOM the same way — `raise(IllegalStateException, ...)` then null — so codegen-emitted fast paths see a null cursor and propagate cleanly.
- **`axle_shared_free(ptr)`** recovers the original allocation size from the header. The codegen call site carries no `size` argument, so it cannot drift from the alloc-time value.
- **`axle_native_throw`** emits a diagnostic when the exception class is unregistered, rather than entering UB.
- **`axle_unhandled_exception`** calls `axle_arena_free_all` before `exit(1)` — no thread-local arena chunks leak at abnormal termination.
- **Refcount header** is 16 B: a strong `AtomicU64` plus the user-payload `size` (used to rebuild the dealloc `Layout`).
- **`axle_string_free(ptr)`** releases buffers produced by `AxleString::from_rust`. The owned vs. borrowed direction is split at the FFI signature, not at runtime — codegen emits the call site for owned returns.
- **`axle_arena_reset`** null-pointer-guards every linked-list traversal.
- **`huge_calloc`** honours `zeroed: true` on its `malloc` fallback path.
- **Ownership walker** descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`.
- **`axle_arena_allocate(0)`** returns `null`; no header is consumed.
- **Test-only state.** `last_raised::set` is gated behind `#[cfg(test)]`; no test-helper symbol ships in production artefacts.

