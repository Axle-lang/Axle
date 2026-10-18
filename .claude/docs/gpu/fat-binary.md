# Fat binary architecture

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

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

- **PTX** — NVIDIA, through an NVPTX target machine built by the kernel's `build_machine` path. The repository's binary path never shells out to `llc`, so the device path would use the same in-process door. **Phase 1**.
- **SPIR-V** — Vulkan / OpenCL, via SPIR-V LLVM target.
- **AMDGPU** — AMD ROCm, via AMDGPU LLVM target.

Phase 1 ships PTX only. Others easier once the cross-compile harness exists, but each adds a separate runtime loader.

> **Unverified:** that the LLVM 21 build this tree links against includes the NVPTX target. This page does not check the toolchain.

## Codegen split

Two LLVM modules per program:
- **Host module** — as an ordinary build does, plus a section per kernel embedding the blob
- **Device module per `@gpu` fn** — compiled with an NVPTX / SPIR-V / AMDGPU triple, emitted through that target's machine to produce the blob

The codegen split is the biggest piece of work. The `EmitState` carrier split ([`../codegen/pipeline/state-carriers.md`](../codegen/pipeline/state-carriers.md)) makes this less painful.

## See also

- [`phases.md`](phases.md)
- [`runtime-abi.md`](runtime-abi.md) — how blobs are loaded

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Embedding kernel blobs in a section of the host object | not built | the host module in `axle_codegen`, one section per kernel (phase 3) |
| Device modules compiled per `@gpu` fn with the NVPTX, SPIR-V or AMDGPU triple | not built | a second module per kernel in the codegen split (phase 3) |
| The runtime blob picker and loader | not built | the device runtime (phase 4) |
