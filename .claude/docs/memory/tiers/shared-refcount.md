# Shared — atomic refcount

For objects stored in long-lived collections, passed through `spawn`, or returned by constructors. Strong + weak refcount, 16-byte header.

## Layout

```
[ AtomicU64 strong | AtomicU64 weak ] [ user payload, 16-B aligned ]
                                      ^ pointer handed to user code
```

Total header: 16 bytes, aligned on 16. The pointer handed to the user points at the payload, not the header.

## Public ABI

```
axle_shared_alloc(size)         → malloc(size + 16), zero header, strong=1/weak=0
axle_shared_free(ptr)           → strong-=1; on 0: dtor + (weak==0 ? free : leave)
axle_refcount_increment(ptr)    → strong.fetch_add(1, AcqRel)
axle_refcount_decrement(ptr)    → strong.fetch_sub(1, AcqRel); on 0 calls free
```

Source: `axle_runtime/src/refcount.rs`.

Inc/dec use `AcqRel` — same shape as Rust's `Arc<T>`, no extra indirection.

## Codegen integration

Four HIR variants for refcounting:

| HIR variant | LLVM call |
|---|---|
| `HirExprKind::SharedAlloc(...)` | `axle_shared_alloc(sizeof T)` + ctor |
| `HirExprKind::RefcountInc(inner)` | `axle_refcount_increment(ptr)` |
| `HirExprKind::RefcountDec(inner)` | `axle_refcount_decrement(ptr)` |
| `HirStmtKind::Free(ptr)` | `libc::free(ptr)` |

All routed via `runtime/call_builder.rs::RuntimeCall` (see [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md)).

## Cross-thread sharing

`shared<T>` is safe to send across `spawn` because refcount ops are atomic. Arenas are not — a spawned task gets its own thread-local arena. A value produced in thread A's arena and referenced from thread B must be promoted to `shared<T>`; sema detects the flow.

## Cycles

Strong refcounting doesn't break cycles. The `weak` counter lets you model a cyclic parent/child:

- `strong` = "I exist because someone holds me" — decremented to 0 triggers the dtor
- `weak` = "I have a pointer to you but don't keep you alive" — decremented never triggers the dtor

Axle doesn't auto-synthesise `weak` today — it's on the user to structure graphs to avoid purely-strong cycles, or wait for a future cycle detector.

## Auto-RefcountInc (in progress)

Sema sees when a value is inserted into a collection (`list.add(x)`) but doesn't yet synthesise the increment. Today it's implicit via the Rust impl clone. Explicit wiring in HIR is tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md).

## See also

- [`../ownership/keywords.md`](../ownership/keywords.md) — `shared<T>` parametrisation
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — RuntimeCall builder
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructors invoked at refcount=0
