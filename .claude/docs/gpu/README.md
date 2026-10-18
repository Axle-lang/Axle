# GPU compute — `@gpu`

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.
>
> **STATUS** : **SPEC ONLY**. No code in the tree provides GPU compute:
> no GPU codegen, no PTX / SPIR-V / AMDGPU path, no GPU runtime, and the
> HIR has no GPU variants. A generic annotation parser exists
> (`axle_parser::declarations::annotations`, used by `@link`),
> so `@gpu` parses as an ordinary annotation, and sema refuses it as a name
> outside its closed vocabulary (E0011); no sema rule enforces kernel
> restrictions. This folder records intent
> for a future implementation phase — not a contract.
>
> The `gpu` strings in `crates/` are not GPU compute. They are a port feature
> name in a test of `crates/0-base/axle_common/src/target.rs`, and doc examples
> and walker fixtures that spell `@GPU` in `crates/0-base/axle_ast/`.

## Intent

Axle should expose GPU compute via **one annotation** (`@gpu`) and **one stdlib call** (`gpu_enqueue`). No new keyword. No new type. The `Future<T>` handle of the spawn model ([`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md)) is reused.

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

These are real features users will eventually want. Not in phase 1.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| GPU codegen: lowering a `@gpu` fn, the PTX / SPIR-V / AMDGPU paths | not built | a second `EmitState` and a device module per `@gpu` fn in `axle_codegen` (phase 3) |
| `@gpu` in the annotation vocabulary | not built; the front end parses it as an ordinary annotation and sema refuses it with E0011 | the closed vocabulary in `hir_builder::annotation` (phase 1) |
| Kernel restriction rules | not built; no sema check walks a `@gpu` body | `HirVisit`-based checks in sema (phase 2) |
| `gpu_enqueue` builtin and its stdlib facade | not built | `axle_stdlib` plus a `hir_builder` builtin (phase 5) |
| The device runtime (`axle_gpu_enqueue_v1`, `axle_gpu_await_v1`, alloc, memcpy) | not built; no crate exists | a new runtime crate over the CUDA driver API (phase 4) |
| Fat-binary embedding and the runtime picker | not built | the codegen split and the loader (phases 3 and 4) |
| SPIR-V and AMDGPU backends | not started | later phases after the NVIDIA path |
| Non-goals of phase 1: dynamic parallelism, texture and surface memory, cooperative groups, multi-GPU | out of phase 1 by design | a later phase, once phase 1 ships |
