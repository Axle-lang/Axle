# GPU compute — `@gpu`

> **STATUS** : **SPEC ONLY**. No code in the tree references `@gpu`, GPU codegen, PTX, SPIR-V, or a GPU runtime. The HIR has no GPU variants. The parser doesn't recognise `@gpu`. This folder records intent for a future implementation phase — not a contract.

## Intent

Axle should expose GPU compute via **one annotation** (`@gpu`) and **one stdlib call** (`gpu_enqueue`). No new keyword. No new type. The `Future<T>` from the thread-spawn model ([`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md)) is reused.

Design tension to resolve: GPU kernels have severe restrictions (no alloc, no virtual dispatch, no exceptions, restricted control flow). The goal is to express those restrictions as sema rules on `@gpu` fns, **not** as a separate sub-language.

## Navigation

- [`annotation.md`](annotation.md) — `@gpu` marker + kernel ID
- [`kernel-restrictions.md`](kernel-restrictions.md) — sema rules (no alloc / no exc / etc.)
- [`runtime-abi.md`](runtime-abi.md) — `axle_gpu_enqueue_v1` / `axle_gpu_await_v1` + handle table
- [`fat-binary.md`](fat-binary.md) — PTX / SPIR-V / AMDGPU blob + runtime picker
- [`phases.md`](phases.md) — Phase 1 PTX only + cross-vendor follow-ups

## Non-goals (phase 1)

- GPU-side dynamic dispatch
- Kernel-launched-from-kernel (CUDA dynamic parallelism)
- Texture memory, surface memory
- Cooperative groups
- Multi-GPU

These are real features users will eventually want. Not in the MVP.
