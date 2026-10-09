# Runtime ABI — `axle_gpu_enqueue_v1` / `axle_gpu_await_v1`

> **STATUS** : SPEC ONLY.

A new crate, tentatively `axle_gpu_runtime`, exposes the device-side runtime.

## Public API

```
axle_gpu_enqueue_v1(kernel_id, args_ptr, args_size) -> i64 handle
axle_gpu_await_v1(handle)                           -> i64 status
axle_gpu_alloc(size, kind)                          -> *mut u8
axle_gpu_free(ptr)
axle_gpu_memcpy_h2d / d2h / d2d
```

## Backed by

- **CUDA driver API** (NVIDIA path) — phase 1
- **Vulkan compute** or **OpenCL** (cross-vendor) — phase 2+
- **HIP** (AMD path) — phase 2+

## Handle table

Mirrors the task-handle design: a per-thread task registry (`task_table::TaskTable`) in a `const`-built thread-local `LazySlot`, keyed by the ids `handle_bind::mint_handle` draws from one process-wide sequence. A lazy gate, if one is ever needed, is the runtime's own `sync::PublishOnce` and never a `OnceLock` (see [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)).

Reuse is intentional: the awaiter contract is identical (`await t` does not distinguish which backing minted the `Future<T>` — the runtime reads the handle's `TaskEntry` kind).

## Versioning

`_v1` suffix on symbols to reserve space for future ABI evolution without breaking:
- `axle_gpu_enqueue_v1` — kernel ID + args buffer
- `axle_gpu_enqueue_v2` (future) — could add explicit grid/block dim

## See also

- [`fat-binary.md`](fat-binary.md) — how kernel blobs are packaged
- [`phases.md`](phases.md) — phase 1 = PTX/CUDA only
- `crates/4-runtime/axle_runtime/src/concurrency/thread/tasks.rs` — the existing handle-table pattern this would mirror
