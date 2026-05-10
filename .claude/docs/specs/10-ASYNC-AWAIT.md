# 10 — ASYNC / AWAIT & CONCURRENCY

> **Audience**: Claude Code agents working on the concurrency story.
> **Status**: Partially shipped. The thread-based `spawn` / `await` MVP is in tree; the long-horizon state-machine async runtime is design-only.
> **Source of truth**:
> - HIR variants: `crates/axle_hir/src/expr.rs` (`HirExprKind::Spawn`, `Await`, `AsyncBlock`, payload `HirAwait`)
> - Runtime ABI: `crates/axle_runtime/src/thread.rs`
> - Sema diagnostics: `E0509`, `E0510`, `E0701` (see `13-ERROR-MESSAGES.md`)

---

## 1. Two intended models, one shipped

Axle's design splits concurrency along the classic CPU-bound vs. I/O-bound axis:

| Dimension              | `spawn` (threads)        | `async` / `await` (state-machines) |
|------------------------|--------------------------|------------------------------------|
| Workload               | CPU-bound                | I/O-bound                          |
| OS abstraction         | OS thread per task       | Event loop, no dedicated thread    |
| Per-task cost          | ~stack size of a thread  | ~size of a state struct            |
| Practical scale        | hundreds                 | tens of thousands                  |
| Status in axle         | **IMPLEMENTED**          | **SPEC ONLY** (HIR variant `AsyncBlock` rejected by sema → `E0701`) |

The implementation order is deliberate: ship the thread-backed primitive first, prove the codegen surface and the ownership rules around capture, then layer the event-loop machinery on top using the same HIR variants.

---

## 2. What is implemented

### 2.1 HIR surface

Three expression variants, all in `crates/axle_hir/src/expr.rs`:

- `HirExprKind::Spawn(Box<HirExpr>)` — argument is a call expression. Sema rejects anything else.
- `HirExprKind::Await(HirAwait)` — `HirAwait { future, timeout: Option<HirExpr> }`. Today the timeout slot is parsed and walked but the runtime ignores it.
- `HirExprKind::AsyncBlock(Box<HirBlock>)` — parsed, walked, sema rejects with `E0701` ("async block at expression position not yet implemented").

There is no separate `Future<T>` type machinery in HIR: the spawn site's payload type plus a runtime-side handle is enough. Sema enforces single-await per handle (`E0510`).

### 2.2 Runtime ABI

`crates/axle_runtime/src/thread.rs` exports three `extern "C"` symbols the codegen calls:

```text
axle_spawn_i64(fn_ptr, arg_ptr) -> i64 handle
axle_await_i64(handle)          -> i64 value
axle_raw_alloc(size)            -> *mut u8
axle_raw_free(ptr, size)
```

Design notes — these are load-bearing for the codegen contract:

- **Uniform thunk shape.** Every spawned function is wrapped (codegen-side) in a thunk with signature `extern "C" fn(*mut u8) -> i64`. Zero-arg callees see a null `arg_ptr` and ignore it. Multi-arg callees see a pointer to a heap-allocated args struct that the thunk unpacks, calls the target with, then frees via `axle_raw_free`.
- **i64 return ABI.** Smaller types sign- or zero-extend up before the spawn and truncate after the await. `void` returns 0. `bool` and `i32` round-trip through this without allocation.
- **Handle table.** A process-wide `parking_lot::Mutex<HashMap<i64, JoinHandle<i64>>>` keyed by a monotonic atomic counter. Handle `0` is reserved as a "never spawned" sentinel.
- **Double-await is non-fatal.** A handle absent from the registry returns 0 with a stderr line. The MSVC `extern "C"` boundary forbids unwinding, so panicking would force a non-unwinding abort.
- **Panicked tasks** surface as a 0 return plus a stderr line. A future iteration will propagate the panic back into Axle as a `TryCatch`able exception, but only after the exception model lands fully on the codegen side.

### 2.3 Sema rules already enforced

- **`E0509` — `spawn fn(&local, …)`.** Argument captures the address of a caller-local. The spawned thread can outlive the caller's stack frame, so the borrow would dangle.
- **`E0510` — double-await.** Each handle is a one-shot consumable. A second `.await()` on the same future binding is rejected statically; the runtime fallback (return 0) is for foreign integers, not for legitimate Axle programs.
- **`E0701` — async block at expression position not yet implemented.** `spawn fn(...)` and `future.await()` are accepted. `async { … }` blocks are not.

### 2.4 Syntax accepted today

```axle
fn worker(n: i64): i64 { return n * 2 }

fn main(): void {
    let h: Future<i64> = spawn worker(21);
    let v: i64 = h.await();   // 42
}
```

The `Future<T>` surface type is a stdlib facade over the i64 handle. The receiver of `.await()` is what carries the type back into the Axle world.

---

## 3. What is design only

Everything below this line is intent, not code. The audit ledger (`.claude/audit/`) does not currently track an active async-runtime work stream — open one before starting.

### 3.1 The state-machine model

The plan: an `async fn` lowers to a state struct plus a `poll` function. `await` becomes a yield point. The compiler-generated state struct lives next to the closure / lambda machinery (also unimplemented — see `E0700`). The HIR already has the right shape: `AsyncBlock` is the placeholder variant that lowering will fill in.

Key open questions (must be resolved before implementation):

1. **State capture.** What ownership keyword(s) propagate through the state struct? The honest answer is "the same rules as lambdas" — solving `E0700` solves the bulk of this.
2. **Cancellation.** Drop-on-state-struct vs. explicit cancel handle. Leaning toward drop-based: matches the rest of Axle's RAII story.
3. **Pinning.** A self-referential state struct needs pin semantics. Axle's memory model (`09-MEMORY.md`) does not currently expose pinning, so this is a real design hole.

### 3.2 The event loop

Target: a single-threaded reactor per Axle program (multi-reactor is a phase-2 optimization). Backed by `mio` for the cross-platform `epoll` / `kqueue` / IOCP layer. Stdlib I/O wrappers register fds with the reactor and `await` returns control to it.

The runtime crate already isolates `thread.rs`; an `event_loop.rs` sibling can land without touching the existing thread surface. The codegen ABI for `await` will need a second symbol — likely `axle_await_state_i64` — distinct from `axle_await_i64` so the dispatch can stay non-virtual.

### 3.3 Compatibility rules between the two models

Once both ship, sema must enforce:

- `spawn async_fn()` — error. Async functions don't return a thread-handle `Future`.
- `await thread_future` — error. The `.await()` method on `Future<T>` is a blocking join; the state-machine `await` keyword is a yield point.
- `await` outside an `async fn` — error.
- Calling an `async fn` in a sync context without `await` or assignment — error.

The error code slots `E0240`–`E0245` previously reserved for these checks (visible in older revisions of this doc) are **not yet allocated** in `crates/axle_sema/src/error/code.rs`. Allocate them at implementation time, not before — premature allocation has bitten the catalog twice already (see `code.rs` retired-slots note).

---

## 4. Synchronization primitives

### 4.1 Implemented

- **`Mutex`** — `crates/axle_runtime/src/mutex.rs`. Backed by `parking_lot`. Exposed to Axle code via FFI in stdlib.
- **`shared<T>`** — refcounted shared ownership. See `09-MEMORY.md`. Refcount ops are lowered to `RefcountInc` / `RefcountDec` HIR nodes.

### 4.2 Design only

- `synchronized` block syntax (Java-style scoped lock).
- `RWLock`, condition variables.
- Channels (`Channel<T>`, `Sender<T>` / `Receiver<T>`). The stdlib has the trait shapes drafted but no runtime impl.
- `atomic<T>` modifier and the corresponding atomic ops on primitives. Currently `volatile` is parsed but the codegen treats it as a hint, not an atomicity guarantee.

---

## 5. Memory model interactions

The thread-spawn ABI deliberately constrains what can cross the spawn boundary:

- **No `&local`.** Caught by `E0509`. A spawned thread outlives the spawn site's stack frame in the general case.
- **`own<T>` arguments.** Move into the args struct, then into the thunk. The caller loses the binding.
- **`shared<T>` arguments.** Refcount-incremented at the spawn site, decremented when the thunk frees its args struct.
- **`mut<T>` parameters.** Allowed but the mutation is observed only on the spawned thread's copy of the binding — the caller has already moved it.

`async fn` will need a stricter version of this analysis because state-struct captures can outlive multiple suspension points, not just one stack frame. The branch-aware ownership flow tracker that powers `E0501` / `E0505` is the foundation; extending it to async-state-struct fields is tracked under the same lattice work.

---

## 6. FFI and stdlib integration

### 6.1 What the stdlib exposes today

- `Future<T>.await()` — thin wrapper around `axle_await_i64`. The receiver type carries `T` back into Axle.
- `Future<T>.is_ready()` — not yet implemented; the runtime would need a non-blocking handle probe.
- `axle_raw_alloc` / `axle_raw_free` — used by codegen to ferry args structs. Not exposed to user code.

### 6.2 What it does not

- No `block_on` (no event loop).
- No `select!` / `join!` combinators.
- No timer wheel — the `timeout` slot on `HirAwait` is parsed but the runtime ignores it.

---

## 7. Exception interaction

`TryCatch` lowering and async are coupled by one open question: how a panic on a worker thread becomes an Axle exception on the awaiter. Today the worker eats the panic and returns 0. The intended model:

1. Worker catches the panic via `std::panic::catch_unwind`.
2. The caught payload is stashed alongside the join handle in the registry.
3. `axle_await_i64` checks the slot; if populated, it raises an Axle exception with that payload.
4. The awaiter's `try { await … } catch (e) { … }` sees a normal exception.

This requires the exception runtime (`crates/axle_runtime/src/exception.rs`) to expose a "raise from C" entry point that the await trampoline can call. Spec only.

---

## 8. Validation criteria

For the **thread-based MVP (already shipped)**, the working set is:

- [x] `spawn call_expr` parses, sema-walks, codegens.
- [x] `future.await()` parses, sema-walks, codegens.
- [x] `axle_spawn_i64` / `axle_await_i64` exposed and tested in `thread.rs`.
- [x] `E0509` rejects `spawn fn(&local, …)`.
- [x] `E0510` rejects double-await on the same handle.
- [x] `E0701` rejects `async { … }` blocks.

For the **state-machine model (not started)**, before opening an audit phase:

- [ ] Lambda / closure conversion shipped (`E0700` retired).
- [ ] Pin semantics decided and documented in `09-MEMORY.md`.
- [ ] Event loop ABI sketched alongside `thread.rs` (`event_loop.rs` skeleton + `axle_await_state_i64`).
- [ ] Error codes `E0240`–`E0245` allocated at the moment they start firing (not before).

---

## 9. Where to look in tree

| Concern                          | File                                                              |
|----------------------------------|-------------------------------------------------------------------|
| HIR variants                     | `crates/axle_hir/src/expr.rs` (`Spawn`, `Await`, `AsyncBlock`)    |
| Thread runtime                   | `crates/axle_runtime/src/thread.rs`                               |
| Mutex                            | `crates/axle_runtime/src/mutex.rs`                                |
| Refcount (`shared<T>`)           | `crates/axle_runtime/src/refcount.rs`                             |
| Sema diagnostics for concurrency | `crates/axle_sema/src/error/msg/concurrency.rs`                   |
| Parser entry points              | `crates/axle_parser/src/expressions/prefix.rs` (`parse_await_expr`) |
