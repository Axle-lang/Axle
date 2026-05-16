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
