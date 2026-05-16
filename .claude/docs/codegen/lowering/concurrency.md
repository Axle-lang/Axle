# Concurrency lowering — spawn-thunk + await

`hir_codegen/concurrency/` — lowering of `spawn fn(args)` + `await fut`.

## `spawn` lowering

```axle
let fut = spawn computeFn(42, "hello");
```

1. **Allocate args struct**:
   ```llvm
   %args = call ptr @axle_raw_alloc(i64 sizeof_ArgsStruct)
   store i32 42, ptr %args, align 4
   store ptr %hello_ptr, ptr (gep %args, 4), align 8
   ```

2. **Generate worker thunk** (`extern "C" fn(*mut u8) -> i64`):
   ```llvm
   define i64 @compute_thunk_NNNN(ptr %arg) {
     %a = load i32, ptr %arg
     %b = load ptr, ptr (gep %arg, 4)
     %result = call i64 @computeFn(i32 %a, ptr %b)
     call void @axle_raw_free(ptr %arg, i64 sizeof_ArgsStruct)
     ret i64 %result
   }
   ```

3. **Spawn the thunk**:
   ```llvm
   %fut = call i64 @axle_spawn_i64(ptr @compute_thunk_NNNN, ptr %args)
   ```

### Fence before spawn
Before `axle_spawn_i64`, codegen emits `fence acq_rel` to guarantee writes are visible to the worker.

## `await` lowering

```axle
let result = await fut;
```
→ `%result = call i64 @axle_await_i64(i64 %fut)`

`axle_await_i64` removes the handle (linear-use), `join()` the worker, returns the value. On invalid handle → raises `IllegalStateException`.

## Uniform thunk shape

All thunks: `extern "C" fn(*mut u8) -> i64`. For `void`, return `0`; for types > 64 bits, boxed via separate allocation (roadmap).

## State-machine async (SPEC ONLY)

> **STATUS**: SPEC ONLY. `async fn` / `async { ... }` return `CodegenError::Unsupported`.

Long-term target: HIR async → state machine pass + reactor event-loop + non-blocking I/O + distinct `axle_await_state_i64` symbol.

See [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §"Priority 4".

## See also

- [`exceptions.md`](exceptions.md)
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
- [`../../sema/checks/range-and-double-await.md`](../../sema/checks/range-and-double-await.md) — E0510
