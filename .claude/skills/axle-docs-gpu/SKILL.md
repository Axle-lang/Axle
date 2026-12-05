---
name: axle-docs-gpu
description: "Axle GPU compute design — the `@gpu` annotation and kernel ID, kernel restrictions as sema rules, the `axle_gpu_enqueue_v1` / `axle_gpu_await_v1` runtime ABI, the fat-binary (PTX / SPIR-V / AMDGPU) picker and the implementation phases. STATUS: SPEC ONLY — no GPU code exists in the tree. Use to read intent or check a proposed design against what the pages decided, never to cite a shipped behaviour."
---

# Axle — GPU compute (SPEC ONLY)

> **Nothing in the tree implements this.** No GPU codegen, no PTX / SPIR-V /
> AMDGPU path, no GPU runtime, no HIR variants. `@gpu` parses as an ordinary
> annotation (the generic annotation slot exists and `@link` uses it) but
> nothing consumes it. Treat every page here as **intent**, not contract.

## Read first

- @docs/internal/gpu/README.md — the one-annotation / one-stdlib-call intent, the design tension (kernel restrictions as sema rules rather than a sub-language), and the non-goals.

## Pages

- @docs/internal/gpu/annotation.md — the `@gpu` marker and the kernel ID it carries.
- @docs/internal/gpu/kernel-restrictions.md — the sema rules a `@gpu` fn must satisfy (no alloc, no virtual dispatch, no exceptions, restricted control flow) and their dedicated diagnostics.
- @docs/internal/gpu/runtime-abi.md — `axle_gpu_enqueue_v1` / `axle_gpu_await_v1`, the handle table, and the tentatively-named `axle_gpu_runtime` crate.
- @docs/internal/gpu/fat-binary.md — the device blob and the runtime picker.
- @docs/internal/gpu/phases.md — the independently shippable phases, and when the error codes get allocated.

## Related

- @docs/internal/north-star.md — how a design-only surface is marked against the shipped branch.
- @docs/internal/concurrency/README.md — `Future<T>`, the handle model the GPU design reuses.
