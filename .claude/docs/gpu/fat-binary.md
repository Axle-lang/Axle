# Fat binary architecture

> **STATUS** : SPEC ONLY.

## Layout

```
┌──────────────────────────────────┐
│  CPU object code (host)          │
├──────────────────────────────────┤
│  Embedded blobs:                 │
│    .ptx   for NVIDIA             │
│    .spv   for Vulkan/OpenCL      │
│    .o     for AMDGPU             │
└──────────────────────────────────┘
```

The host code embeds each kernel as a string blob in a known section. At kernel launch, the runtime picks the blob matching the detected device, JITs / loads it, and dispatches.

Same model as `nvcc --fatbin` and rustc for experimental GPU backends.

## Target backends

- **PTX** — NVIDIA, via `llc` with NVPTX backend (LLVM 21 built-in). **Phase 1**.
- **SPIR-V** — Vulkan / OpenCL, via SPIR-V LLVM target.
- **AMDGPU** — AMD ROCm, via AMDGPU LLVM target.

Phase 1 ships PTX only. Others easier once the cross-compile harness exists, but each adds a separate runtime loader.

## Codegen split

Two LLVM modules per program:
- **Host module** — as today, plus a section per kernel embedding the blob
- **Device module per `@gpu` fn** — compiled with NVPTX / SPIR-V / AMDGPU triple, run through `llc` to produce the blob

The codegen split is the biggest piece of work. The `EmitState` carrier split ([`../codegen/pipeline/state-carriers.md`](../codegen/pipeline/state-carriers.md)) makes this less painful.

## See also

- [`phases.md`](phases.md)
- [`runtime-abi.md`](runtime-abi.md) — how blobs are loaded
