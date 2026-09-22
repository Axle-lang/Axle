# Concurrency lowering — spawn thunk, coroutine create, verb dispatch

`hir_codegen/concurrency/` — lowering of the two concurrency worlds:
`spawn fn(args)` → `Task<T>` (OS thread) and `CoroCreate` →
`Future<T>` (async state machine), plus their consumption verbs.

## Thread world — `spawn` lowering

```axle
let t : Task<i32> = spawn computeFn(42, "hello");
```

1. **Allocate args struct**:
   ```llvm
   %args = call ptr @axle_spawn_args_alloc(i64 sizeof_ArgsStruct)
   store i32 42, ptr %args, align 4
   store ptr %hello_ptr, ptr (gep %args, 4), align 8
   ```

2. **Generate worker thunk** (`extern "C" fn(*mut u8) -> i64`):
   ```llvm
   define i64 @__axle_spawn_thunk_N(ptr %arg) {
     %a = load i32, ptr %arg
     %b = load ptr, ptr (gep %arg, 4)
     %result = call i64 @computeFn(i32 %a, ptr %b)
     call void @axle_spawn_args_free(ptr %arg, i64 sizeof_ArgsStruct)
     ret i64 %result
   }
   ```

3. **Spawn the thunk**:
   ```llvm
   %t = call i64 @axle_thread_spawn(ptr @__axle_spawn_thunk_N, ptr %args)
   ```

### Fence before spawn
Before `axle_thread_spawn`, codegen emits a `Release` fence so the
parent's pre-spawn writes are visible to the worker.

```
 parent thread                          │  worker thread (thunk::build_thunk)
─────────────────────────────────────── │ ───────────────────────────────────
 axle_spawn_args_alloc + arg stores     │
 fence release                          │
 axle_thread_spawn(@thunk, %args) ──────┼──▶ __axle_spawn_thunk_N(%arg):
                                         │      unpack args (same shape for
                                         │      all three SpawnKind bodies)
                                         │      dispatch on SpawnKind:
                                         │        Function      → call, widen
                                         │        Constructor   → alloc+ctor, widen
                                         │        AsyncCoroutine → build_coro_frame_
                                         │          and_register HERE, then
                                         │          axle_coro_await to completion
                                         │      axle_spawn_args_free
                                         │      ret i64 <widened result>
 t.join() / await ──────────────────────┼──▶ (see "Consumption — verb dispatch")
```

`AsyncCoroutine`'s frame is built and registered on the **worker** thread
deliberately: the coroutine's task table and reactor must be the worker's own,
not the spawning thread's.

### The three thunk bodies — `SpawnKind`

`thunk::build_thunk` unpacks the args struct the same way for all three,
then diverges on the stamped `SpawnKind` before the common
`axle_spawn_args_free` + `ret` tail:

| `SpawnKind` | Body |
|---|---|
| `Function(target)` | plain `call`, then `widen_call_result` |
| `Constructor { ctor, struct_ty, class_id }` | `emit_ctor_alloc_call` (malloc + memset + ctor), then `widen_call_result` |
| `AsyncCoroutine { resume, frame_type }` | `spawn` of an `async fn`: build and register the coroutine frame **on the worker thread** (`coro_create::build_coro_frame_and_register`, so the worker's own thread-local task table and reactor are the ones created here), then `axle_coro_await` it to completion. No `widen_value_to_i64` — `axle_coro_await` already returns the widened `i64`, so the `.join()` narrow round-trips against the same `T`. |

`widen_call_result` boxes a composite result (`Tuple` / `User` / `Array`)
through `axle_spawn_args_alloc`, guarded by an `axle_has_exception()` poll:
with a throw pending the runtime discards the return value, so boxing would
orphan the allocation — that path returns `i64 0` instead. A scalar or
pointer goes straight through `widen_value_to_i64`.

## Async world — `CoroCreate` lowering (`coro_create.rs`)

Calling an `async fn` runs nothing. Sema's `async_lowering` transform
rewrote the call into `HirExprKind::CoroCreate { resume, frame_type,
args }`; codegen transcribes it:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_%__AsyncFrame$f)
store i64 0, ptr %frame                          ; __state = START (word 0)
store i32 %arg0, ptr (gep %frame, 1)             ; params → fields 1..=N
%fut = call i64 @axle_coro_create(ptr @f, ptr %frame, i64 sizeof,
                                  ptr %frame_drops, i64 %drop_count,
                                  i64 %result_kind, ptr %result_dtor)
```

`axle_coro_create(resume, frame, frame_size, frame_drops, drop_count,
result_kind, result_dtor)` takes the resume fn, the owned frame, its byte
size, and the frame's **teardown descriptor**: `drop_count` entries of
`{ i64 byte_offset; i64 kind; ptr dtor }`, one per field the coroutine is the
last owner of. The runtime releases each still-live slot on every teardown
path — completion, exception, and cancel — which is the only thing that frees
a payload a frame cancelled mid-suspend still holds. The entry layout is
`axle_common::abi`'s `ASYNC_FRAME_DROP_*`, stated there because both sides read
the same bytes with no type between them. The trailing `(result_kind, result_dtor)` pair,
built by `coro_create.rs::result_drop_descriptor` from the `async fn`'s
logical return type, tells the runtime how to release a
resolved-but-cancelled `Future<T>`'s payload on teardown: `result_kind` is
one of the `axle_common::abi::ASYNC_DROP_*` discriminants — the same set a
descriptor entry's `kind` uses, read through the same
`ResultDrop::from_abi` door (`NONE` —
a plain scalar, or a shape the descriptor does not model; `STRING` — `axle_string_free`;
`SHARED` — `axle_refcount_decrement` then, on the last strong drop, the
class destructor and `axle_shared_free`; `OWNED` — the class destructor
then `libc::free`), and `result_dtor` is the resolved class `__dtor`
function pointer for the `SHARED`/`OWNED` kinds (`ptr_ty.const_null()`
when the class has none, or the kind doesn't use one). The runtime never
re-derives the kind — see `axle_runtime::concurrency::coro::types::ResultDrop`.
The descriptor is emitted as a constant global named via
`labels::ll_frame_drops(resume_fid)`, and codegen also nulls every field it
names at frame creation — `frame_pool` recycles frames, so a stale pointer
there would be released twice. The frame layout (word-0 `__state`, then params,
locals, pend slots) is sema's contract — codegen GEPs the indices it is given.
When an owned field index resolves to no byte offset in the LLVM frame struct —
sema's and codegen's frame layouts have drifted — the lowering bails with a
typed `internal_err(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE)` rather than
emitting a bad table. The resume
function is the rewritten `async fn` itself: its `i64 (ptr)` LLVM
signature falls out of `effective_return_type = I64` + the sole
`HeapOwned` frame param; a suspension `return;` produces `ret i64 0`
via the effective-type zero substitution in the exit chain, and every
valued `return` widens through the spawn thunk's shared
`widen_value_to_i64` (`exit.rs::async_resume_logical_ty`).

## Consumption — verb dispatch (`await_op.rs`)

Both `await f` and `task.join()` lower to a single `HirExprKind::Await`
(`HirAwait { future, runtime }`). Sema stamps `runtime: AwaitRuntime` at
HIR construction — `Thread` for a `Task<T>` handle, `Coro` for a
`Future<T>` handle — and codegen reads **that scalar**, never re-inspecting
the handle's `HirType` (CONV-001 — switching on the type here would
re-derive a fact sema already settled):

| `HirAwait.runtime` | Stamped from | Runtime entry | Source verb |
|---|---|---|---|
| `AwaitRuntime::Thread` | `Task<T>` handle | `axle_thread_await` (join the OS thread) | `t.join()` |
| `AwaitRuntime::Coro` | `Future<T>` handle | `axle_coro_await` (drive the event loop) | `await f` |

Two more lowerings round out the async surface:
`HirExprKind::FutureIsDone` → `axle_future_is_done` (the machine
re-entry guard), and `HirExprKind::AwaitTimeout` (`fut.timeout(ms)`) →
`axle_future_wait_for` + branch (consume via CORO_AWAIT, or cancel via
`axle_future_cancel` + `axle_raise_timeout` on the expiry edge — the
single-channel `TimeoutException`). `Async::sleep(ms)` is a
`std/concurrent` native (`__axle_stdlib_concurrent_Async_sleep`) that
calls `axle_timer_create`, not a codegen builtin.

Both return the widened `i64`; `narrow_i64_to_hir_type` converts back
(trunc / bitcast / inttoptr / composite unbox). `task.isAlive()` is a
separate non-consuming peek (`HirExprKind::TaskIsAlive` →
`axle_task_is_alive(handle) -> i1`).

### Poll before narrowing a composite result

A coroutine that finished **exceptionally** re-stashes its exception in
the thread-local slot and the consume thunk hands back `i64 0`. A
composite `narrow` on that raw `0` would `inttoptr(0)` and load from
null. So both `await_expr` and `await_timeout` (`await_op.rs`) emit the
post-call unwind check (`exceptions::emit_post_call_unwind_check`)
**before** `narrow_i64_to_hir_type` — the `axle_has_exception` poll
diverts the throwing path to the unwind landing pad before any box is
dereferenced. On `fut.timeout(ms)` the expiry edge's raised
`TimeoutException` is routed through the same post-call check on the
merge path; the consume edge was already polled before its narrow, so it
reaches the merge exception-free.

## Uniform widen/narrow ABI

Thunk results, resume returns and both awaits share one convention:
scalars sext/zext, floats bitcast through f64, pointers
ptrtoint/inttoptr, composites boxed via `axle_spawn_args_alloc` and
unboxed+freed on the consumption side. On the thunk's composite-box
path a `None` result — the target returned void yet the HIR result type
is composite — bails with `internal_err(msg::SPAWN_COMPOSITE_RESULT_NONE)`
(sema's async return-type gate E0729 should already have rejected it).

**Which encoding a type gets is decided once**, in `abi64_map.rs`: the single
projection from `HirType` onto the kernel's `Abi64Encoding`, and
`FnBuilder::widen_to_abi64` / `narrow_from_abi64` are two readings of that one
value. The pair must be exact inverses, and written as two independent matches
over `HirType` nothing holds them together — the failure is a value silently
corrupted across a thread boundary, surfacing far from the site that encoded
it. A variant added to `Abi64Encoding` breaks both directions inside the
kernel; one added to `HirType` breaks the projection here. `None` means the
slot cannot carry that type, which E0729 already refuses, so a `None` reaching
a caller is drift and both callers surface it as a typed internal error.

## The join — a synthesised suspending machine

`JoinCreate` (`await all` / `Async::all`) is the third `SynthFn` site beside
the spawn thunk and a closure's code pointer, and it splits three ways:
`join_create.rs` lowers the entry and builds the `{ state, children, count }`
frame, `join_resume.rs` emits the state machine the frame is registered with,
and `join_narrow.rs` converts its result. The machine reads
`axle_join_step`'s status through `CondGuard` regions rather than blocks it
appends itself, and the narrowing is a `CountedLoop` over the raw `i64[count]`
buffer that reuses `await_op::narrow_i64_to_hir_type` — so a joined child and
an awaited one cannot disagree about what a 64-bit slot held. The protocol,
the parking discipline and the raise-first order are
[`../../concurrency/join-all.md`](../../concurrency/join-all.md).

## Known limitation — `spawn new Class()` with a throwing ctor

A `spawn new Class()` whose constructor throws leaks the libc-malloc'd
`self_ptr`. The spawn result is `HeapOwned(User(id))`, which widens
through `widen_value_to_i64` (`build_ptr_to_int`) with **no** exception
poll after the ctor call in `thunk.rs::emit_ctor_alloc_call`, so a
throwing ctor never frees the allocation. A correct fix gates a
`symbol::FREE` on `axle_has_exception()` immediately after the ctor call
(a CFG-diamond change carrying S1 double-free risk). Deferred, and recorded
as F-01 under sprint-11 remediation in
[`roadmap/reference.md`](../../../roadmap/reference.md).

## See also

- [`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md) —
  the state-machine transform that mints `CoroCreate` and the resume
  body shape.
- [`exceptions.md`](exceptions.md) — a coroutine body's throw lands in
  the awaiting thread's pending slot; the awaiter's post-call poll
  dispatches it.
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
- [`../../sema/checks/range-and-double-await.md`](../../sema/checks/range-and-double-await.md) — E0510
