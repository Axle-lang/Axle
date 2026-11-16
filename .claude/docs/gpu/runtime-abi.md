# Runtime ABI — `axle_gpu_enqueue_v1` / `axle_gpu_await_v1`

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

**What this page covers.** The runtime symbols a launch lowers to, the device
backing each back end uses, how a GPU handle would live in the shipped task
table, and how the symbol set is versioned. How blobs are packaged is in
[`fat-binary.md`](fat-binary.md).

A new crate, tentatively `axle_gpu_runtime`, exposes the device-side runtime.
No such crate exists, and none of the symbols below exists in
`axle_common::abi` or in any runtime archive.

## Public API

| Symbol | Signature | Role |
|---|---|---|
| `axle_gpu_enqueue_v1` | `(kernel_id, args_ptr, args_size) -> i64 handle` | launch the kernel for `kernel_id` with an argument buffer; the handle is a `Future<T>` |
| `axle_gpu_await_v1` | `(handle) -> i64 status` | settle a GPU handle and return the kernel status |
| `axle_gpu_alloc` | `(size, kind) -> *mut u8` | allocate device memory |
| `axle_gpu_free` | `(ptr)` | release device memory |
| `axle_gpu_memcpy_h2d` / `d2h` / `d2d` | host-to-device, device-to-host, device-to-device copy | move a buffer |

The names follow the runtime's existing C-shaped entry points such as
`axle_await`; as with every ABI symbol, the compiler side would name them
through constants in `axle_common::abi`, never as inline literals.

## Launch flow

```
 gpu_enqueue(k, args...)               await f
        │                                │
        ▼                                ▼
 axle_gpu_enqueue_v1             axle_await(handle)
   (kernel_id, args_ptr,           reads the entry kind
    args_size)                     in the handle table
        │                                │  GPU entry
        ▼                                ▼
 picks blob, loads, launches     axle_gpu_await_v1(handle)
        │                          ──► i64 status
        ▼
 i64 handle  ─── filed in the task table as a GPU entry
```

How `axle_await` reaches `axle_gpu_await_v1` is open (see Open questions).

## Backed by

| Back end | Device API | Scope |
|---|---|---|
| PTX (NVIDIA) | CUDA driver API | the NVIDIA path, phase 4 |
| SPIR-V | Vulkan compute or OpenCL | cross-vendor, phase 6 |
| AMDGPU | HIP | cross-vendor, phase 6 |

## Handle table

A GPU handle mirrors the shipped task-handle design:

- A per-thread task registry, `TaskTable` (`crates/4-runtime/axle_runtime/src/concurrency/task/table.rs`), lives in a thread-local `LazySlot` (`crates/4-runtime/axle_runtime/src/concurrency/thread/tasks.rs`).
- Its keys are the ids `mint_handle` draws from one process-wide sequence (`crates/4-runtime/axle_runtime/src/concurrency/task/handle_bind.rs`); the handle also carries its owner in its high bits.
- Each row is a `TaskEntry`; the entry kind decides which consuming verb is legal, and `axle_await` drives whichever backing the entry holds.
- A lazy gate, if one is ever needed, is the runtime's own `sync::PublishOnce` and never a `OnceLock` (see [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)).

Reuse is intentional: the awaiter contract is identical (`await t` does not
distinguish which backing minted the `Future<T>`). A GPU handle would be one
more `TaskEntry` kind. The handle-space page is
[`../concurrency/handle-space.md`](../concurrency/handle-space.md).

## Versioning

The `_v1` suffix reserves space for ABI evolution without breaking existing
callers:

| Symbol | Generation | Carries |
|---|---|---|
| `axle_gpu_enqueue_v1` | 1 | kernel id + args buffer |
| `axle_gpu_enqueue_v2` | possible later | could add explicit grid/block dimensions |

## Open questions

1. Whether `axle_await` calls `axle_gpu_await_v1` for a GPU entry, or generated code calls it directly for a direct (synchronous) launch.
2. The layout of the args buffer behind `args_ptr` / `args_size`.
3. How a kernel's `ptr<T>` arguments relate to device memory: whether the caller passes `axle_gpu_alloc` results explicitly, and what `kind` of `axle_gpu_alloc` enumerates.
4. What the `i64` status of `axle_gpu_await_v1` encodes, and how it becomes the `Future<T>` result.
5. What a failed launch returns; the shipped convention for a failed task launch is a "no handle" value.

## See also

- [`fat-binary.md`](fat-binary.md) — how kernel blobs are packaged
- [`phases.md`](phases.md) — the NVIDIA path is phases 1 to 5, CUDA driver backing
- `crates/4-runtime/axle_runtime/src/concurrency/thread/tasks.rs` — the existing handle-table pattern this would mirror

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The `axle_gpu_runtime` crate and its ABI generations | not built | a new crate in `crates/4-runtime/` |
| CUDA driver binding, then Vulkan / OpenCL and HIP | not built | the new crate's device layer (phases 4 and 6) |
| GPU handle entries in the task table | not built; the design reuses the `TaskEntry` kind | a `TaskEntry` variant consumed by `await` |
| `axle_gpu_alloc`, `axle_gpu_free`, and the `memcpy` family | not built | the device runtime (phase 4) |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Launch flow: `axle_await(handle)` reads the entry kind and a GPU entry goes to `axle_gpu_await_v1` | The wait (park or drive) is the caller's; the entry kind only selects the row and the answer. Contradicts `.claude/docs/gpu/annotation.md` and `.claude/docs/concurrency/handle-space.md` | wrong | `crates/0-base/axle_common/src/abi/symbol.rs` const `AWAIT`; `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` fn `wait_consumed` |
| Handle table: `axle_await` "drives whichever backing the entry holds" | Same split: the caller chooses park or drive, the entry chooses the backing row | wrong | `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` fn `wait_consumed` |
