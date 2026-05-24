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

The HIR has one variant per tier (`HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`). Codegen dispatches via `alloc/HirAllocBuilder`.

## Navigation

- [`philosophy.md`](philosophy.md) — why no GC / no borrow checker
- [`tiers/`](tiers/) — one file per tier (stack, heap, huge-alloc, arena, shared-refcount) + overview
- [`ownership/`](ownership/) — keywords, escape analysis, flow lattice E0501-E0508
- [`runtime/`](runtime/) — allocator routing (HirAllocBuilder), destructors + defer, ABI parameter attributes

## Status checklist

- [x] Arena runtime (thread-local, 64 KiB chunks, freelist, big-alloc fallback)
- [x] Refcount runtime (16 B header: atomic strong + payload size; `axle_shared_free(ptr)` recovers size from the header)
- [x] HIR variants for the 4 tiers + refcount ops
- [x] `HirAllocBuilder` — single funnel Heap/Stack/Arena/Shared
- [x] Escape analysis (`transforms/escape/` — collector + promoter)
- [x] Ownership diagnostics (E0281 / E0501-E0508; E0280 is a retired alias on E0501)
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

## Allocation / liberation pipeline

```
sema.escape → HIR alloc-kind → codegen.HirAllocBuilder → runtime allocator
                   │                                          │
                   ├── StackAlloc  → alloca                  ─→ frame pop
                   ├── ArenaAlloc  → axle_arena_allocate     ─→ axle_arena_reset (per-fn) / axle_arena_free_all (process exit, unhandled throw)
                   ├── HeapAlloc   → __axle_runtime_huge_alloc (≥ 2 MiB) or malloc ─→ free / dtor
                   └── SharedAlloc → axle_shared_alloc (16 B refcount header)        ─→ refcount_dec → axle_shared_free
```

Escape analysis runs as a two-pass collector + promoter in `transforms/escape/`. The collector peels `Field`, `Index` and `Deref` chains, so `let x = obj.field.subfield` does not by itself prevent promotion of the inner alloc.

## Runtime safety guarantees

- **Refcount increment** saturates or aborts on overflow — never silent wrap.
- **Last refcount drop** emits an `Acquire` fence before the destructor / free, blocking racy reads of soon-to-be-freed memory.
- **`NEXT_HANDLE`** (the global handle counter) is overflow-checked.
- **`axle_shared_alloc`** uses `checked_add(HEADER_SIZE, user_size)`; the header offset cannot wrap. OOM raises `IllegalStateException` and returns null instead of aborting.
- **`axle_arena_allocate`** surfaces OOM the same way — `raise(IllegalStateException, ...)` then null — so codegen-emitted fast paths see a null cursor and propagate cleanly.
- **`axle_shared_free(ptr)`** recovers the original allocation size from the header. The codegen call site no longer carries a `size` argument that could drift from the alloc-time value.
- **`axle_native_throw`** emits a diagnostic when the exception class is unregistered, rather than entering UB.
- **`axle_unhandled_exception`** calls `axle_arena_free_all` before `exit(1)` — no thread-local arena chunks leak at abnormal termination.
- **Refcount header** is 16 B: a strong `AtomicU64` plus the user-payload `size` (used to rebuild the dealloc `Layout`).
- **`axle_string_free(ptr)`** releases buffers produced by `AxleString::from_rust`. The owned vs. borrowed direction is split at the FFI signature, not at runtime — codegen emits the call site for owned returns.
- **`axle_arena_reset`** null-pointer-guards every linked-list traversal.
- **`huge_calloc`** honours `zeroed: true` on its `malloc` fallback path.
- **Ownership walker** descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`.
- **`axle_arena_allocate(0)`** returns `null`; no header is consumed.
- **Test-only state.** `last_raised::set` is gated behind `#[cfg(test)]`; no test-helper symbol ships in production artefacts.

## Known incomplete paths

The allocation side of the model is fully wired. The liberation side has the following remaining gaps:

1. **Codegen emission of `axle_string_free`** — the runtime symbol exists and frees a buffer correctly, but codegen does not yet emit the call at the scope exit of every binding that holds an owned `AxleString` returned from a `#[axle_native]` shim. Strings round-tripped through the FFI surface live until process exit today.
2. **`Shared<T>` aliasing** — `let q = p` on a refcounted binding doesn't yet emit a matching `RefcountInc` at the alias site, so the per-scope `RefcountDec` insertion would drop the count below the actual live refs. Programs that opt into `Shared<T>` without aliasing work end-to-end.
3. **Refcounted element walk before `Free(arr)`** — [`drop_insertion::mk_dec_stmt`][drop_insertion] emits a plain `Free(local)` for any `HirType::Array { Dynamic, .. }` regardless of `elem`. The codegen-side `Free` lowering ([`alloc/free.rs`][free]) calls libc `free(ptr)` directly with no per-element walk, so a `Shared<T>[]` / `User<T>[]` orphans every non-null slot at scope exit — refcount never reaches 0, dtor never runs. Sema gates the unsafe shape with `E0512` (see [`tiers/dynamic-arrays.md`](tiers/dynamic-arrays.md) §"Safety gate") so the leak cannot ship silently.
4. **Refcount hooks on array-element assignment** — `arr[i] = x` lowers through [`assignment/assign.rs::lower_assign`][assign]'s `typed_store(ptr, value, T)` path with no check on whether `T` carries an ownership header. No `RefcountDec` runs on the slot's prior value, no `RefcountInc` on the new value. Independent of (3): even with a walk-before-free, in-place rebinding of a `Shared<T>[]` slot still leaks and under-counts.
5. **Aliasing trap on dynamic arrays — double-free** — `drop_insertion` tracks per-binding ownership, not per-allocation origin. `let a : T[] = b` makes both `a` and `b` get a `Free(...)` at scope exit; the second is a use-after-free of a libc heap slot. The trap is documented inline in [`drop_insertion.rs`][drop_insertion] §"Aliasing trap" and surfaces in [`tiers/dynamic-arrays.md`](tiers/dynamic-arrays.md) §"Aliasing".
6. **Destructors on `StackAlloc` at frame pop** — stack-promoted objects with a `~Class()` do not run their dtor on frame pop. Heap-owned and refcounted objects do, via `drop_insertion`'s `RefcountDec` / dtor-then-free path.

[drop_insertion]: ../../crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs
[free]: ../../crates/axle_codegen/src/hir_codegen/alloc/free.rs
[assign]: ../../crates/axle_codegen/src/hir_codegen/assignment/assign.rs
