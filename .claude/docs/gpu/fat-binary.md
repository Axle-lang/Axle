# Fat binary architecture

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

**What this page covers.** How a kernel is compiled for each GPU back end,
packaged beside the host code, and picked at launch; and the one fact about the
existing compiler that decides how the device path is built. The symbols that
load and launch a blob are in [`runtime-abi.md`](runtime-abi.md).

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

The host code embeds each kernel as a string blob in a known section. At
kernel launch, the runtime picks the blob matching the detected device, JITs /
loads it, and dispatches. Same model as `nvcc --fatbin` and rustc for
experimental GPU backends.

## Target backends

| Back end | Device | LLVM target | Blob | Loaded through | Scope |
|---|---|---|---|---|---|
| PTX | NVIDIA | NVPTX | `.ptx` | CUDA driver API | the NVIDIA path (phases 3 and 4) |
| SPIR-V | Vulkan / OpenCL devices | SPIR-V | `.spv` | Vulkan compute or OpenCL | phase 6 |
| AMDGPU | AMD ROCm | AMDGPU | `.o` | HIP | phase 6 |

The NVIDIA path ships PTX only. The others are easier once the cross-compile
harness exists, but each adds a separate runtime loader.

The blob is built in-process, never by shelling out to `llc`: the repository's
binary path builds a target machine with `build_machine`
(`crates/3-codegen/axle_codegen_kernel/src/target.rs`), and the device path
would use the same door.

## Toolchain gap

The compiler's LLVM build includes no device back end:

- `inkwell` is built with the `target-x86` and `target-aarch64` features only (the `inkwell` dependency in the workspace `Cargo.toml`).
- `ensure_backends_for` in `crates/3-codegen/axle_codegen_kernel/src/target.rs` registers the native target, or x86 and AArch64 for a cross triple.

So `build_machine` cannot resolve an NVPTX, SPIR-V or AMDGPU triple: it
returns `TargetMachineError::UnknownTriple`. Linking those targets, and
registering them in `ensure_backends_for`, is part of the work (open question 1).

## Codegen split

Two kinds of LLVM module per program:

| Module | Contents | Triple |
|---|---|---|
| Host module | built as an ordinary build, plus a section per kernel embedding its blob | the host triple |
| Device module, one per `@gpu` fn | the kernel body | an NVPTX / SPIR-V / AMDGPU triple; emitted through that target's machine to produce the blob |

The codegen split is the biggest piece of work. The `EmitState` carrier split
([`../codegen/pipeline/state-carriers.md`](../codegen/pipeline/state-carriers.md))
makes it less painful.

## Open questions

1. How the NVPTX, SPIR-V and AMDGPU targets are made available to `build_machine` (see Toolchain gap), and whether the stdlib bitcode embedded in the compiler is needed on the device side.
2. The name and format of the section that holds the blobs, and how the runtime finds the table from a kernel id to a blob.
3. Whether one program embeds several back ends' blobs for the same kernel, or only the ones for the target requested at build time.
4. The build option that selects the device back ends.

## See also

- [`phases.md`](phases.md)
- [`runtime-abi.md`](runtime-abi.md) — how blobs are loaded

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Embedding kernel blobs in a section of the host object | not built | the host module in `axle_codegen`, one section per kernel (phase 3) |
| Device modules compiled per `@gpu` fn with the NVPTX, SPIR-V or AMDGPU triple | not built; the LLVM targets are not linked | a second module per kernel in the codegen split (phase 3) |
| The runtime blob picker and loader | not built | the device runtime (phase 4) |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The device path "would use the same door" as `build_machine` | Cached consumers build through `MachineCache::get_or_try_build` with `build_machine_for_key`, which reads every parameter off the key. A device machine cache needs that door, and the page does not name it | missing | `crates/3-codegen/axle_codegen_kernel/src/target.rs` items `MachineCache`, `build_machine_for_key`; `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs` fn `generic_target_machine` |
