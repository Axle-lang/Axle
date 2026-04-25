# ASYNC / SPAWN — AUDIT

> **Last-updated context**: the audit's original diagnostic (stubs,
> 95-line codegen, 376-line runtime) is obsolete. The current
> thread-based concurrency model ships a real MVP and the gaps vs
> the state-machine goal are listed explicitly below. Open work
> is tracked in `.claude/roadmap/remaining.md#priority-4--async-refactor`.

---

## Status summary

| Surface                                   | State               | Evidence                                                   |
|-------------------------------------------|---------------------|------------------------------------------------------------|
| `spawn fn(args)` with primitive/ptr args  | ✅ live             | `axle_codegen::hir_codegen::concurrency::spawn_expr`       |
| `await handle` → narrow to HIR type       | ✅ live             | `axle_codegen::hir_codegen::concurrency::await_expr`       |
| OS thread pool (one thread per spawn)     | ✅ live             | `axle_runtime::thread`                                     |
| Reentrant mutex for `synchronized`        | ✅ live             | `axle_runtime::mutex`                                      |
| Stdlib handle classes (atomic, channel)   | ✅ live             | `axle_sema::hir_builder::stdlib_class`                     |
| Concurrency samples                       | ✅ 8 green          | `tests/samples/compile_pass/concurrency/`                  |
| `spawn` on constructor / method / lambda  | ❌ `Unsupported`    | `resolve_target` rejects non-`Function` `HirCallTarget`    |
| Composite (struct / tuple) return types   | ❌ `Unsupported`    | `widen_call_result_to_i64` primitive-only                  |
| Panic propagation into Axle exception     | ❌ `eprintln!` stub | `thread::axle_await_i64`, blocked on Priority 1 TryCatch   |
| State-machine `async fn` lowering         | ❌ `Unsupported`    | `pending::async_block`, no state struct / poll fn emitted  |
| Event loop (`mio` / `epoll`)              | ❌ absent           | no `EventLoop`, no non-blocking I/O runtime                |
| Semantic rules E0240-E0245                | ❌ 0%               | grep confirms no matches anywhere in `crates/`             |

**Net reality**: CPU-bound concurrency is production-ready. I/O-bound
non-blocking async is still on paper only — the state-machine +
event-loop model described in `10-ASYNC-AWAIT.md` is long-horizon
work.

---

## How the thread-based MVP works

```
       user code                    codegen                          runtime
   ────────────────           ─────────────────              ─────────────────────
   let f = spawn work(x);  →  evaluate x at spawn site    →  axle_spawn_i64(thunk, args_ptr)
                              pack args into heap struct      spawns an OS thread
                              build an internal LLVM thunk    returns i64 handle
                              thunk unpacks, calls work,
                              frees the struct, widens to i64
   let r = await f;        →  axle_await_i64(f)           →  .join()s the thread
                              narrow return i64 → HIR type    panic → eprintln!, returns 0
```

Everything that `spawn` supports compiles end-to-end. The limitations
are variants of "shape the thunk can't emit": constructor calls,
method dispatch, returning a struct larger than i64.

---

## The state-machine / event-loop goal

Preserved here as the north-star for I/O-bound async:

1. An `async fn` is compiled to a **state struct** (captures
   live-across-await locals) + a **`poll(state*, loop*) -> i8`**
   function.
2. The first `poll` call initiates non-blocking I/O (`recv()` on an
   `O_NONBLOCK` socket, …) and returns `PENDING`.
3. `poll` registers the fd with the event loop (`mio` wrapper over
   epoll/kqueue/IOCP) along with `(state*, poll_fn)`.
4. A single dedicated thread sits in `epoll_wait`. When the kernel
   reports a ready fd, it looks up `(state*, poll_fn)` and calls
   `poll` again. The state switches to the next step, reads the
   result, schedules the next I/O, and either returns `READY` or
   `PENDING` again.

This model is what lets 100 000 concurrent connections fit into
a handful of OS threads. It's also what E0240-E0245 presume —
without it, the semantic contract "await is only valid in async
fn" and "async fn returns `AsyncFuture<T>`" can't be enforced
without breaking the thread-based model where `await` is the
`.get()` on a thread handle.

**Implication for semantic rules**: E0240-E0245 ship alongside the
state-machine work. Enforcing them today would break all working
concurrency samples (they use `await` inside `fn main() : i32`, not
inside an `async fn`).

---

## Open-work inventory

Priority order. Full list lives in
`.claude/roadmap/remaining.md#priority-4--async-refactor`; items
here are a short-form mirror.

1. **`spawn` on constructor target** — `spawn new Foo(args)` is the
   most user-visible gap. Clean pattern: thunk allocates the
   instance, calls `Class::__ctor(self, args)`, returns
   `ptrtoint(self)`. Small, ~100 lines + sample.
2. **`spawn` on method target** — adds `self` as implicit arg 0.
   ~80 lines once constructor is in.
3. **`spawn` on builtin / lambda / import** — each is a small
   specialisation on top of the method work.
4. **Composite return types** — spawn of functions returning
   structs / tuples. Needs boxing into a heap result struct;
   `await` reads and clones.
5. **Panic propagation** — blocked on Priority 1 (LLVM landing pads
   for TryCatch).
6. **State-machine `async fn` lowering** — multi-day; needs
   `collect_await_points`, `compute_live_across_awaits`,
   `build_state_struct`, `build_poll_function`. See the retired
   §7 of the original audit for shape; ~1200 lines estimate.
7. **Event loop runtime** (`mio`, `axle_runtime::event_loop`) —
   multi-day; ~500 lines.
8. **E0240-E0245 semantic rules** — lands with (6)+(7).
9. **Data-race detection** as a `HirVisit` walker — scope a
   design first; needs live-across-task analysis.

---

## Reference — current code paths

- Spawn site lowering: `axle_codegen::hir_codegen::concurrency::{spawn_expr, resolve_target, build_thunk, pack_args}`
- Await narrowing: `axle_codegen::hir_codegen::concurrency::{await_expr, narrow_i64_to_hir_type}`
- Runtime: `axle_runtime::thread::{axle_spawn_i64, axle_await_i64, axle_raw_alloc, axle_raw_free}`
- Mutex: `axle_runtime::mutex::{axle_mutex_lock, axle_mutex_unlock}`
- Stdlib handle classes: `axle_sema::hir_builder::stdlib_class`, `axle_codegen::hir_codegen::allocation::stdlib_handle_new`
- ABI symbols: `axle_common::abi::symbol::{SPAWN_I64, AWAIT_I64, RAW_ALLOC, RAW_FREE, MUTEX_LOCK, MUTEX_UNLOCK}`
- Thunk naming: `axle_common::abi::symbol::spawn_thunk_name`
- Samples: `tests/samples/compile_pass/concurrency/`

## Reference — supporting specs

- `10-ASYNC-AWAIT.md` — language-level spec for the state-machine model.
- `.claude/roadmap/remaining.md` — live open-work list.
