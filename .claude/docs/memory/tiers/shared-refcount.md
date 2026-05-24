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

Weak references aren't wired today. The slot that used to hold `_weak` is the `size` field now — the layout has no dead bytes.

## Public ABI

```
axle_shared_alloc(size)         → malloc(size + 16), header.strong = 1, header.size = size
axle_shared_free(ptr)           → reads header.size, dealloc(ptr - 16, layout_for(header.size))
axle_refcount_increment(ptr)    → strong.fetch_add(1, AcqRel); saturate-then-abort on overflow
axle_refcount_decrement(ptr)    → strong.fetch_sub(1, Release); returns 1 when the count hit 0
```

`axle_shared_free` takes the pointer only — the original allocation size is recovered from the header, so codegen can't pass a stale size and trigger a `Layout` mismatch (the previous shape with a `size` parameter is gone).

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

Sema's [`transforms::drop_insertion`](../../../../crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs) walks each function body and inserts `HirStmtKind::Expression(HirExprKind::RefcountDec(Local(id)))` at every scope-exit of a binding typed `HeapShared` — at block fall-through and just before `Return` / `Throw`. Bindings still read by the exit expression are skipped, so the read outlives the dec.

Codegen's [`alloc::refcount::refcount_dec`](../../../../crates/axle_codegen/src/hir_codegen/alloc/refcount.rs) captures the runtime's `i32` return, compares against `1`, and emits the 4-block pattern shown above. The dtor lookup uses `TypeIndices::destructors`; `peel_class` walks `HeapShared` / `HeapOwned` / `Borrow` / `ArenaRef` wrappers to find the class `TypeId`.

Limitations:

- Aliasing (`let q = p` on a shared binding) is not yet wired — no `RefcountInc` is inserted at the copy site, so both bindings would dec at their respective scope-exits and the count would drop below the actual reachable references.
- `break` / `continue` do not emit decs for bindings declared above them inside the loop body.
- The auto-promotion of long-lived collection elements to `Shared<T>` is not implemented — users opt in explicitly with a `Shared<T>` annotation or the `new shared T(...)` constructor.
- `Shared<T>[]` is rejected at sema by `E0512` (see [`dynamic-arrays.md`](dynamic-arrays.md) §"Safety gate"). Two paths must land together to lift the gate: the slot-iteration walker that `drop_insertion` would insert before `Free(arr)`, and the per-store `RefcountInc` / `RefcountDec` on `arr[i] = x` lowering in [`assignment/assign.rs`](../../../crates/axle_codegen/src/hir_codegen/assignment/assign.rs).

## Cross-thread sharing

`Shared<T>` is safe to send across `spawn` because refcount ops are atomic. Arenas are not — a spawned task gets its own thread-local arena. A value produced in thread A's arena and referenced from thread B must be re-allocated as `Shared<T>`; sema detects the flow.

## Cycles

Strong refcounting doesn't break cycles. Two `Shared<T>` values that point at each other never reach refcount 0 and leak their backing storage. The user is responsible for structuring graphs to avoid purely-strong cycles (typically by breaking the back edge into an `own` move or a manual nullable indirection). A weak-ref or cycle-detector layer is a future addition.

## See also

- [`../ownership/keywords.md`](../ownership/keywords.md) — why `Shared<T>` is a type and `mut`/`own` are prefix qualifiers
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — RuntimeCall builder
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructors invoked at refcount=0
