# Shared — atomic refcount

For objects stored in long-lived collections, passed through `spawn`, or returned by constructors. Atomic strong refcount, 16-byte header.

## Surface syntax

`Shared<T>` is a **type-constructor** (capital S, not a keyword qualifier). Produce values via the constructor sugar `new shared T(...)`:

```axle
let p : Shared<Cell> = new shared Cell(42)
let q = new shared Cell(7)              // type inferred as Shared<Cell>

class Pool {
    entries : List<Shared<Entry>>
}

fn process(cache : Shared<Cache>) { … }
```

Sema lowers `Shared<T>` to `HirType::HeapShared(T)` via `SHARED_TYPE_NAME` in [`naming.rs`](../../../../crates/axle_hir/src/naming.rs); the `new shared T(...)` form emits `HirExprKind::SharedAlloc`. The keyword `shared` is **not** an ownership qualifier (cf. [`../ownership/keywords.md`](../ownership/keywords.md) §"Shared is a type, not a qualifier").

## Layout

```
[ AtomicU64 strong | u64 size ] [ user payload, 16-B aligned ]
                                ^ pointer handed to user code
```

Total header: 16 bytes, aligned on 16. The pointer handed to the user points at the payload, not the header. The header is recovered by subtracting `HEADER_SIZE` from the user pointer.

- `strong` — atomic strong count; incremented on retain, decremented on release. Reaches 0 → destructor + free.
- `size` — user-payload size in bytes, written once by `axle_shared_alloc` and read back by `axle_shared_free` to rebuild the matching `Layout` without trusting a caller-supplied size.

Weak references are not implemented. The 16-byte header holds only the strong count and the payload size — no dead bytes, no weak-count slot. A `Weak<T>` layer would require a second atomic and a layout migration.

## Public ABI

```
axle_shared_alloc(size)         → malloc(size + 16), header.strong = 1, header.size = size
axle_shared_free(ptr)           → reads header.size, dealloc(ptr - 16, layout_for(header.size))
axle_refcount_increment(ptr)    → strong.fetch_add(1, AcqRel); saturate-then-abort on overflow
axle_refcount_decrement(ptr)    → strong.fetch_sub(1, Release); returns 1 when the count hit 0
```

`axle_shared_free` takes the pointer only — the original allocation size is recovered from the header, so codegen can't pass a stale size and trigger a `Layout` mismatch.

Source: `axle_runtime/src/refcount.rs`.

Inc uses `AcqRel`. Dec uses `Release` with an `Acquire` fence on the last drop — same shape as Rust's `Arc<T>`, no extra indirection.

OOM in `axle_shared_alloc` raises `IllegalStateException` through the runtime exception bridge and returns null rather than aborting the process.

## Codegen integration

Refcount HIR variants:

| HIR variant | LLVM emission |
|---|---|
| `HirExprKind::SharedAlloc(...)` | `axle_shared_alloc(sizeof T)` + ctor + RTTI stamp |
| `HirExprKind::RefcountInc(inner)` | `axle_refcount_increment(ptr)` |
| `HirExprKind::RefcountDec(inner)` | `axle_refcount_decrement(ptr)` then branch on `i32 == 1` → `drop_bb { dtor? + axle_shared_free } / end_bb` |
| `HirStmtKind::Free(ptr)` | `libc::free(ptr)` |

All routed via `runtime/call_builder.rs::RuntimeCall` (see [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md)).

### Drop pipeline

`hir_passes::drop_insertion` walks each function body and registers a `RefcountDec(Local(id))` cleanup for every binding typed `HeapShared` at every exit edge of its scope : block fall-through, `Return`, `Throw`, `Break`, `Continue`, and `defer` body flushed at scope exit. Bindings still read by the exit expression are skipped so the read outlives the dec.

`hir_passes::refcount_balance` inserts a matching `RefcountInc(Local(src))` at every alias site : `let q = p`, `q = p` lvalue assignment, and call argument passed to a `HeapShared` parameter. The `ownership::flow` lattice tracks the resulting `LiveShared` state and emits **E0508** when retains ≠ releases on a binding across the function exit.

Codegen's `alloc::refcount::refcount_dec` captures the runtime's `i32` return, compares against `1`, and emits the 4-block pattern shown above. The destructor lookup uses `TypeIndices::destructors` ; the inner class is resolved through `HirType::peel_class_id`, which covers `HeapShared` / `HeapOwned` / `Borrow` / `ArenaRef` and `Nullable<…>` wrappers.

### Refcounted arrays

`Shared<T>[]` is supported. `hir_passes::drop_insertion` emits the cleanup as `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec }`, which codegen lowers to a per-element decrement-and-drop walk before `libc::free(arr)` — see [`dynamic-arrays.md`](dynamic-arrays.md) §"Element cleanup walk". Per-store `RefcountInc(new) / RefcountDec(old)` fires through `assignment/assign.rs::lower_assign` for any `arr[i] = x` where the element carries an ownership header.

## Cross-thread sharing

`Shared<T>` is safe to send across `spawn` because refcount ops are atomic. Arenas are not — a spawned task gets its own thread-local arena. A value produced in thread A's arena and referenced from thread B must be re-allocated as `Shared<T>`; sema detects the flow.

## Cycles

Strong refcounting doesn't break cycles. Two `Shared<T>` values that point at each other never reach refcount 0 and leak their backing storage. The user is responsible for structuring graphs to avoid purely-strong cycles (typically by breaking the back edge into an `own` move or a manual nullable indirection). A weak-ref or cycle-detector layer is a future addition.

## See also

- [`../ownership/keywords.md`](../ownership/keywords.md) — why `Shared<T>` is a type and `mut`/`own` are prefix qualifiers
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — RuntimeCall builder
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructors invoked at refcount=0
