# Implementation phases

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour. No phase started.

Each phase is independently shippable. Phases 1–5 deliver a usable NVIDIA-only system; phase 6 broadens the matrix.

## Phase 1 — `@gpu` annotation recognition

The generic `@<name>` annotation slot on AST declarations already exists (`axle_parser::declarations::annotations`, consumed by `@link`). Phase 1 is teaching the front-end to recognise `@gpu` specifically and carry it onto the relevant `HirFunction`, so later phases have a marker to dispatch on.

## Phase 2 — Sema restrictions

Every restriction listed in [`kernel-restrictions.md`](kernel-restrictions.md), each with a dedicated diagnostic allocated from the catalogue's next free block at that point.

## Phase 3 — PTX codegen path

Second `EmitState`, NVPTX target, kernel blob embedding in the host binary.

## Phase 4 — NVIDIA driver runtime loader

`axle_gpu_enqueue_v1` + `axle_gpu_await_v1` + handle table, backed by CUDA driver API.

## Phase 5 — Stdlib facade

`gpu_enqueue` builtin, `Future<T>` reuse, error propagation.

## Phase 6 — Cross-vendor backends

SPIR-V (Vulkan / OpenCL), then AMDGPU (HIP).

## Validation criteria (when the time comes)

- [ ] `@gpu` annotation parses on fn declarations
- [ ] Sema rejects each [`kernel-restrictions.md`](kernel-restrictions.md) restriction with coded diagnostic
- [ ] A `@gpu` fn compiles to embedded PTX in the host binary
- [ ] `gpu_enqueue` returns a `Future<T>` that `await` resolves to the kernel status
- [ ] CUDA-capable CI test machine runs at least one end-to-end kernel test
- [ ] Memory transfer ABI (`h2d` / `d2h`) round-trips a buffer
- [ ] Phase-1 design note added under `.claude/docs/gpu/` before code lands

## See also

- [`README.md`](README.md) — global intent
- [`annotation.md`](annotation.md) — phase 1 detail
- [`kernel-restrictions.md`](kernel-restrictions.md) — phase 2 detail

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Every phase, from phase 1 (`@gpu` recognition) to phase 6 (cross-vendor backends) | none started | see the phase sections above |
| The phase-1 design note under this folder | not written | a page added here before the first GPU code lands, as the validation criteria require |
