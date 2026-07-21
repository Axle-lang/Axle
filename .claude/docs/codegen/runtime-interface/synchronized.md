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

A third FFI symbol — `axle_mutex_destroy(lock_ptr)` — is a defensive, idempotent removal of a registry entry (a destroy on an unknown or already-evicted key is a silent no-op). Codegen carries the lowerer for it (`HirStmtKind::MutexDestroy` → `stmt/cleanup.rs::lower_mutex_destroy`), but no sema drop-insertion pass synthesises that statement, so the call is not emitted at a lock's owning scope-exit. That is not a leak: the registry is **self-evicting**. Each entry carries a `refs` liveness count — the number of `axle_mutex_lock` calls on that key not yet balanced by an `axle_mutex_unlock` — and the final unlock drops the count to zero and evicts the entry. The registry is therefore bounded by the number of locks held **concurrently**, not by the total number of distinct lock addresses ever seen — a long-running program that mints fresh monitors does not grow it (pinned by the runtime tests `lock_then_unlock_self_evicts_entry` and `test_mutex_fresh_address_loop_stays_bounded`). The registry is sharded into 16 independent maps; a debug-only assertion fires at 64 Ki live entries **per shard** as a runaway-concurrent-fan-out tripwire.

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
