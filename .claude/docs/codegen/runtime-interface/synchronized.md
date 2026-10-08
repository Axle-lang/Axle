# `synchronized` block lowering

`hir_codegen/runtime/synchronized.rs` — lowering of `synchronized (mutex) { stmts }`.

## The block

```axle
let m = new Guard();
synchronized (m) {
    counter = counter + 1;
}
```

## The key is the operand's address

The monitor a block takes is keyed by the **address the lock operand
evaluates to**, which is what makes `synchronized (obj)` a per-object monitor.

Sema enforces that the operand has one: `synchronized` takes a reference —
`HirType::is_escapable_ref()` — and an operand that is not is **E0770**.

That predicate answers the parameter-ABI question and is not on its own the
question here, so two further shapes are refused beside it:

* **a value type** — a `struct` or an `enum`. `is_escapable_ref` answers `true`
  for every `User(_)`, but a value type's value *is* the aggregate, not an
  address: the block would spill it into a temporary and take the monitor on
  that, the same dead end as an integer.
* **a stdlib lock class** — `ReentrantLock`, `ReadWriteLock`, `Semaphore` and
  the rest, which are **handle classes** whose type is still `User(_)` while
  the value they lower to is the `i64` handle. `synchronized (myLock)` would
  key the monitor on a temporary holding that handle — number, not address —
  and not on the lock `myLock.lock()` takes. The message points at the lock's
  own `lock()`: the monitor registry and the lock a handle carries are two
  different mechanisms and nothing joined them.

Those three checks are what retired `as_ptr_or_spill`'s fallback here. It used to
store a non-pointer operand into a fresh entry-block slot and key on *that
slot*: `synchronized (someI32)` took a monitor on a private temporary holding a
copy of the integer, and `synchronized (aReentrantLock)` one holding a copy of
the handle — neither excluded anything, both compiled, and nothing said so.

## The exclusion may be vacuous

`HirSynchronizedStmt::exclusion` carries sema's `monitor_exclusion` verdict, and
codegen reads it:

| Verdict | Emitted |
|---|---|
| `Observable` (default) | `axle_mutex_lock` / `axle_mutex_unlock` around the body, with the `Cleanup::MutexUnlock` frame |
| `Vacuous` | the body alone — no call, no cleanup frame |

`Vacuous` is proved for a monitor whose **operand names an allocation confined
to the frame that made it** (`AllocEscape::Confined`) and whose **binding is
`SlotClass::Direct`**, so it cannot be re-pointed between its declaration and
the block. Nothing outside the frame can name that address — no thread, task or
coroutine — so the two FFI calls around the body bought nothing. The verdict is
per *site*, so a program that spawns threads still elides its frame-local
monitors and keeps the lock on anything shared.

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

`axle_mutex_lock` / `_unlock` come from `axle_runtime::mutex`
(`concurrency/synchronized.rs`), which keeps one `wait::TaskLock` per key.

**The lock is re-entrant, and its owner is the running task** — or, outside
any task, the thread's own frame (`wait::Holder`). The owner re-acquires it
without deadlocking against itself: `TaskLock` records the owner and a depth,
`lock` by the owner bumps the depth, `unlock` decrements it, and the lock is
released only when the depth drops back to zero. Another holder — a sibling
task on the same carrier included — waits: a task parks and hands its carrier
on, a plain frame drives its loop. The Rust-side tests
`reentrant_from_same_thread_does_not_deadlock` and
`test_synchronized_excludes_a_sibling_task_while_the_owner_is_parked` pin this
contract. An unlock by a holder that does not own the key — another task, or a
double unlock — raises `IllegalStateException` and releases nothing.

**`axle_mutex_destroy(lock_ptr)`** is a third FFI symbol: a defensive,
idempotent removal of a registry entry (unknown / evicted keys are silent
no-ops). Codegen carries the lowerer (`HirStmtKind::MutexDestroy` →
`lower_mutex_destroy`), but no sema drop-insertion synthesises it, so it is
never emitted at scope exit.

**The registry is self-evicting.** Each entry carries a `refs` liveness count
(the `lock` calls not yet balanced by an `unlock`) and is evicted when the
final `unlock` drops it to zero. The registry is therefore bounded by the
concurrent lock count, not by the total of distinct addresses — a long-running
program that mints fresh monitors does not leak it (pinned by
`lock_then_unlock_self_evicts_entry` and
`test_mutex_fresh_address_loop_stays_bounded`). It is sharded into 16
independent maps, with a debug-only assertion at 64 Ki live entries per shard as
a runaway-concurrent-fan-out tripwire.

## Exception safety

If an exception is raised inside the body, `unlock` must still run. Codegen emits a cleanup chain:
1. Body normal path → `unlock` then continuation
2. Body exception path → `unlock` then re-throw

Handled via `cleanup_stack` of `EmitState` (push `unlock` on entry, pop + emit at normal exit **and** at dispatch.exc).

## Granularity

Block-level mutex, not per-fn or per-class. The lock expression is a user
`Mutex` object; the block wraps its body between `lock`/`unlock` on that
object's key.

## See also

- [`runtime-calls.md`](runtime-calls.md) — RuntimeCall for `axle_mutex_lock`/`_unlock`
- [`../lowering/exceptions.md`](../lowering/exceptions.md) — cleanup chain on exception
- `crates/4-runtime/axle_runtime/README.md` (step 2) — mutex impl detail
