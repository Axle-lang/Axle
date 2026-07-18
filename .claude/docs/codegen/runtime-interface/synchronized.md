# `synchronized` block lowering

`hir_codegen/runtime/synchronized.rs` — lowering of `synchronized (mutex) { stmts }`.

## The block

```axle
let m = new Mutex();
synchronized (m) {
    counter = counter + 1;
}
```

## The lowering

```llvm
%m_ptr = <expr m>
call void @axle_mutex_lock(ptr %m_ptr)
; --- body ---
%c = load i32, ptr %counter
%c.inc = add i32 %c, 1
store i32 %c.inc, ptr %counter
; --- /body ---
call void @axle_mutex_unlock(ptr %m_ptr)
```

`axle_mutex_lock` / `_unlock` come from `axle_runtime::mutex` (parking_lot wrappers).

The runtime mutex is **re-entrant**: a thread that already owns the lock can re-acquire it without deadlocking against itself. Ownership is tracked through a per-key counter (`PerKey::owner_tid` + `reentries`) — `lock` bumps the counter, `unlock` decrements it, and the underlying `parking_lot::RawMutex` is only released when the counter drops back to zero. The Rust-side test `reentrant_from_same_thread_does_not_deadlock` pins this contract.

A third FFI symbol — `axle_mutex_destroy(lock_ptr)` — releases a registry entry when the mutex becomes unreachable. Codegen carries the lowerer for it (`HirStmtKind::MutexDestroy` → `stmt/cleanup.rs::lower_mutex_destroy`), but no sema drop-insertion pass synthesises that statement, so the call is not emitted at a lock's owning scope-exit. The per-key `HashMap` therefore stays populated: a long-running program that mints fresh lock pointers grows the registry without bound (a debug-only assertion fires at 64 Ki entries to surface the drift in stress tests).

## Exception safety

If an exception is raised inside the body, `unlock` must still run. Codegen emits a cleanup chain:
1. Body normal path → `unlock` then continuation
2. Body exception path → `unlock` then re-throw

Handled via `cleanup_stack` of `EmitState` (push `unlock` on entry, pop + emit at normal exit **and** at dispatch.exc).

## Lock-less `synchronized { body }`

The lock expression is **optional** (`HirSynchronizedStmt.lock:
Option<HirExpr>` — the parser accepts `synchronized { … }` with no
parenthesised lock). When absent, `lower_synchronized` uses a **null
pointer** as the lock key. Because the runtime registry keys entries by
the raw pointer address, **every** lock-less `synchronized` block in the
whole program shares one implicit global mutex (key = address 0) — a
real, if coarse, mutual exclusion, not a no-op. Use the explicit
`synchronized (m) { … }` form for finer-grained locking.

## Granularity

Block-level mutex, not per-fn or per-class. When a lock expression is
given, it is just a user `Mutex` object — the explicit form wraps its
body between `lock`/`unlock` on that object's key; the lock-less form
(above) folds every such block onto the shared address-0 key.

## See also

- [`runtime-calls.md`](runtime-calls.md) — RuntimeCall for `axle_mutex_lock`/`_unlock`
- [`../lowering/exceptions.md`](../lowering/exceptions.md) — cleanup chain on exception
- `crates/4-runtime/axle_runtime/README.md` (step 2) — mutex impl detail
