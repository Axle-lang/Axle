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

A third FFI symbol — `axle_mutex_destroy(lock_ptr)` — exists so a `synchronized` scope owner can release its registry entry once the mutex is no longer reachable. Codegen-side emission of this call at the lock's owning scope-exit is the path that keeps the per-key `HashMap` bounded; until that emission lands, a long-running program that mints fresh lock pointers without ever destroying them grows the registry indefinitely (a debug-only assertion fires at 64 Ki entries to surface the drift in stress tests).

## Exception safety

If an exception is raised inside the body, `unlock` must still run. Codegen emits a cleanup chain:
1. Body normal path → `unlock` then continuation
2. Body exception path → `unlock` then re-throw

Handled via `cleanup_stack` of `EmitState` (push `unlock` on entry, pop + emit at normal exit **and** at dispatch.exc).

## Granularity

Block-level mutex, not per-fn or per-class. The mutex passed as argument is just a user `Mutex` object — `synchronized` doesn't inject an implicit lock, it wraps calls.

## See also

- [`runtime-calls.md`](runtime-calls.md) — RuntimeCall for `axle_mutex_lock`/`_unlock`
- [`../lowering/exceptions.md`](../lowering/exceptions.md) — cleanup chain on exception
- `crates/axle_runtime/README.md` (step 2) — mutex impl detail
