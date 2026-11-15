# `synchronized` block lowering

**What.** `runtime/synchronized.rs` lowers `synchronized (mutex) { stmts }` into a lock, the body, and an unlock on every exit.

**Why.** The lock must be held for exactly the block, including on exception and early exit. The monitor is keyed on an address, so two blocks on one object exclude each other.

**How.** Sema decides whether the lock can be observed at all (the exclusion verdict). Codegen reads that verdict and emits either the lock calls or the body alone.

```
 sema  hir_analyses/memory/monitor_exclusion.rs
   │  stamps HirSynchronizedStmt::exclusion  (Observable | Vacuous)
   ▼
 codegen  hir_codegen/runtime/synchronized.rs  lower_synchronized
   │
   ├── Vacuous  ──► lower the body alone (no call, no cleanup frame)
   │
   └── Observable ─► axle_mutex_lock(ptr)
                     push Cleanup::MutexUnlock on cleanup_stack
                     body
                     pop frame; axle_mutex_unlock(ptr) on fall-through
                     (return / break / throw emit the same unlock first)
```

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
question here, so two further shapes are refused beside it, under the same
diagnostic (`crates/2-sema/axle_sema/src/hir_builder/stmt/synchronized.rs`):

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

Without these three checks an operand of another shape would be spilled into a
fresh temporary and the monitor keyed on that slot. The lock would then be private to
the block and exclude nothing, and the program would compile without any sign of it.
Sema refuses such an operand, so the lowering only ever keys on a real address.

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

Only a bare local operand is stamped. A field, an index or a receiver keeps
`Observable`, because proving that such an operand names no shared object is a
walk the pass does not make.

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

`axle_mutex_lock` / `_unlock` are `#[no_mangle]` in `concurrency/synchronized/entries.rs`, a child of `concurrency/synchronized.rs`,
which `crates/4-runtime/axle_runtime/src/lib.rs` mounts as `pub(crate) mod mutex`. Each live key holds
one `Arc<wait::TaskLock>` in the registry.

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
`lower_mutex_destroy`), but no sema pass produces that statement, so it is
never emitted at scope exit.

**The registry is self-evicting.** Each entry carries a `refs` liveness count
(the `lock` calls not balanced by an `unlock`) and is evicted when the
final `unlock` drops it to zero. The registry is therefore bounded by the
concurrent lock count, not by the total of distinct addresses — a long-running
program that mints fresh monitors does not leak it (pinned by
`lock_then_unlock_self_evicts_entry` and
`test_mutex_fresh_address_loop_stays_bounded`). An evicted lock that is free and
unshared is kept in a per-shard spare pool, so an uncontended block reuses it
rather than allocating. The registry is sharded into 16 independent maps, with a
debug-only assertion at 64 Ki live entries per shard as a runaway-concurrent-fan-out
tripwire.

## Exception safety

If an exception is raised inside the body, `unlock` must still run. The lock is
one `Cleanup::MutexUnlock` frame on `cg.state.scopes.cleanup_stack`, and each
exit reads that stack:

1. Normal fall-through: the frame is popped after the body and its unlock is
   emitted.
2. `return`, or `break` / `continue` out of the block: the cleanups above the
   target depth are emitted before the branch.
3. `throw`: inside a `try` of the same function, the cleanups registered inside
   that `try` are emitted before control moves to its dispatch block. A throw
   that leaves the function emits every pending cleanup before the unwind return.

The exception edges emit the unlock without popping it, because the block that
pushed the frame still owns it; only the normal exit pops.

## Granularity

Block-level mutex, not per-fn or per-class. The operand is any object reference
that sema accepts (`is_escapable_ref`, and neither a value type nor a stdlib
handle class); the block wraps its body between `lock`/`unlock` on that
object's key.

## See also

- [`runtime-calls.md`](runtime-calls.md) — RuntimeCall for `axle_mutex_lock`/`_unlock`
- [`../lowering/exceptions.md`](../lowering/exceptions.md) — cleanup chain on exception
- `crates/4-runtime/axle_runtime/README.md` — mutex impl detail

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| The E0770 hint names primitives, strings, array slots and handle classes but not value types, though the check refuses them | Diagnostic text gap | The hint of `synchronized_operand_not_a_reference` in `error/msg/async_rules.rs` |
| No sema pass produces `HirStmtKind::MutexDestroy`, so `axle_mutex_destroy` is never emitted at scope exit | Lowerer and runtime present, no producer | The scope-exit insertion in `memory/drop_insertion`, once a user `Mutex` type exists |
| The `synchronized` operand is only proved confined when it is a bare local | Fields, indices and receivers always keep the monitor | A stamp for those operand shapes in `memory/monitor_exclusion.rs`, behind a proof that the object is not reachable from another context |
| No user-facing `Mutex` type exists; the registry is reached only through `synchronized` | Not wired | The language's lock surface, once it lands; the `MutexDestroy` producer above follows it |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `axle_mutex_destroy` is "a defensive, idempotent removal of a registry entry" | Removes an entry only when its liveness count is zero; an entry still held is kept, and its holder's unlock evicts it | wrong | `crates/4-runtime/axle_runtime/src/concurrency/synchronized/entries.rs` (`axle_mutex_destroy`) |
