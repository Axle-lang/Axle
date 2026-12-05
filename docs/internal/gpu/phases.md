# Implementation phases

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour. No phase started.

**What this page covers.** The order in which the GPU design would be built,
what each phase delivers, what it depends on, and the criteria that say the
work is done. Each phase is independently shippable. Phases 1 to 5 deliver a
usable NVIDIA-only system (the NVIDIA path); phase 6 broadens the matrix.

## Overview

| Phase | Deliverable | Depends on | Detail page |
|---|---|---|---|
| 1 | `@gpu` annotation recognition | nothing | [`annotation.md`](annotation.md) |
| 2 | Sema kernel restrictions | 1 | [`kernel-restrictions.md`](kernel-restrictions.md) |
| 3 | PTX codegen path | 1; the NVPTX target linked into the compiler | [`fat-binary.md`](fat-binary.md) |
| 4 | NVIDIA driver runtime loader | 3 (the blobs it loads) | [`runtime-abi.md`](runtime-abi.md) |
| 5 | Stdlib facade | 2, 4 | [`annotation.md`](annotation.md) |
| 6 | Cross-vendor back ends | 3, 4 | [`fat-binary.md`](fat-binary.md), [`runtime-abi.md`](runtime-abi.md) |

## Phases

1. **`@gpu` annotation recognition.** The generic `@<name>` annotation slot on AST declarations already exists (`axle_parser::declarations::annotations`, consumed by `@link`), and sema refuses `@gpu` as an unknown name (E0011). This phase teaches the closed vocabulary in `hir_builder::annotation` to recognise `@gpu` specifically and carry it, with the kernel id, onto the relevant `HirFunction`, so later phases have a marker to dispatch on.
2. **Sema restrictions.** Every restriction listed in [`kernel-restrictions.md`](kernel-restrictions.md), each with a dedicated diagnostic allocated from the catalogue's next free block at that point. No code is reserved before then.
3. **PTX codegen path.** A second `EmitState`, an NVPTX target machine, and kernel blob embedding in the host binary. It needs the NVPTX LLVM target linked into the compiler (see Toolchain gap in [`fat-binary.md`](fat-binary.md)).
4. **NVIDIA driver runtime loader.** `axle_gpu_enqueue_v1`, `axle_gpu_await_v1` and the handle table, backed by the CUDA driver API.
5. **Stdlib facade.** The `gpu_enqueue` call, `Future<T>` reuse, error propagation.
6. **Cross-vendor back ends.** SPIR-V (Vulkan / OpenCL), then AMDGPU (HIP).

## Validation criteria (when the time comes)

- [ ] `@gpu` annotation parses on fn declarations and is recognised by sema
- [ ] Sema rejects each [`kernel-restrictions.md`](kernel-restrictions.md) restriction with a coded diagnostic
- [ ] A `@gpu` fn compiles to embedded PTX in the host binary
- [ ] `gpu_enqueue` returns a `Future<T>` that `await` resolves to the kernel status
- [ ] A CUDA-capable CI test machine runs at least one end-to-end kernel test
- [ ] The memory transfer ABI (`axle_gpu_memcpy_h2d` / `d2h`) round-trips a buffer
- [ ] A design note for the NVIDIA path is added under `docs/internal/gpu/` before code lands

## Open questions

1. Whether the stdlib facade (phase 5) is a builtin, a stdlib function, or both; see [`annotation.md`](annotation.md).
2. Whether phase 5 precedes the synchronous direct call of a `@gpu` fn or ships with it.
3. Where the CI machine with a CUDA device comes from.

## See also

- [`README.md`](README.md) — global intent and shared vocabulary
- [`annotation.md`](annotation.md) — phases 1 and 5 detail
- [`kernel-restrictions.md`](kernel-restrictions.md) — phase 2 detail
- [`fat-binary.md`](fat-binary.md) — phases 3 and 6 detail
- [`runtime-abi.md`](runtime-abi.md) — phases 4 and 6 detail

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Every phase, from phase 1 (`@gpu` recognition) to phase 6 (cross-vendor backends) | none started | see the phase list above |
| The NVIDIA-path design note under this folder | not written | a page added here before the first GPU code lands, as the validation criteria require |
