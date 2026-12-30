# GPU compute — `@gpu`

> **SPEC ONLY — NOT IMPLEMENTED.** No code in `crates/` provides this. Read it for intent; never cite it as shipped behaviour.

**What.** The intent of GPU compute in Axle, the vocabulary the five pages of this
folder share, and the host-to-device flow they describe together.
**Why.** To record the design before any code exists.
**How to read it.** **Nothing here is implemented.** Start from the question.

## Start from the question

| Question | Page |
|---|---|
| What would a programmer write? | [`annotation.md`](annotation.md) |
| What may a kernel body not do? | [`kernel-restrictions.md`](kernel-restrictions.md) |
| Which symbols and which handle table at run time? | [`runtime-abi.md`](runtime-abi.md) |
| How is a kernel compiled and embedded? | [`fat-binary.md`](fat-binary.md) |
| In which order would it be built? | [`phases.md`](phases.md) |
| Does any of it exist today? | [Status](#status) |

## Status

No code in the tree provides GPU compute: no GPU codegen, no PTX / SPIR-V /
AMDGPU path, no GPU runtime, no GPU variant in the HIR. This folder records
intent for a future implementation, not a contract.

What does exist, and is only the ground the design would stand on:

| Piece | Where it is | What it means for `@gpu` |
|---|---|---|
| Generic annotation parser | `axle_parser::declarations::annotations` (`crates/1-frontend/axle_parser/src/declarations/annotations.rs`) | `@gpu` parses as an ordinary `@Name(args)` annotation |
| Closed annotation vocabulary | `hir_builder::annotation` (`crates/2-sema/axle_sema_lowering/src/hir_builder/annotation/mod.rs`) | `gpu` is not in it, so sema refuses `@gpu` with E0011 |
| `Future<T>` handle and `await` | one `i64` handle space; `await` lowers to `axle_await` | the model `gpu_enqueue` would reuse |
| Target-machine door | `build_machine` in `crates/3-codegen/axle_codegen_llvm_kernel/src/machine/target.rs` | the in-process way to build a back-end machine; see the NVPTX gap in [`fat-binary.md`](fat-binary.md) |

The `gpu` strings in `crates/` are not GPU compute:

- a port feature name in a test of `crates/0-base/axle_common/src/target/predicate.rs`;
- doc examples and walker fixtures that spell `@GPU` in `crates/0-base/axle_ast/`.

## Intent

Axle exposes GPU compute through **one annotation** (`@gpu`) and **one stdlib
call** (`gpu_enqueue`). No new keyword. No new type. The `Future<T>` handle of
the spawn model ([`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md))
is reused.

Design tension to resolve: GPU kernels have severe restrictions (no alloc, no
virtual dispatch, no exceptions, restricted control flow). The goal is to
express those restrictions as sema rules on `@gpu` fns, **not** as a separate
sub-language.

## Shared vocabulary

The five pages use these names and no others.

| Name | Meaning | Defined in |
|---|---|---|
| `@gpu` | the function-level marker that makes a fn a kernel | [`annotation.md`](annotation.md) |
| kernel id | the identifier a `@gpu` fn carries; the runtime resolves it to a blob | [`annotation.md`](annotation.md) |
| `gpu_enqueue` | the launch call; returns a `Future<T>` | [`annotation.md`](annotation.md) |
| `axle_gpu_enqueue_v1` | the runtime symbol `gpu_enqueue` lowers to | [`runtime-abi.md`](runtime-abi.md) |
| `axle_gpu_await_v1` | the runtime symbol that settles a GPU handle | [`runtime-abi.md`](runtime-abi.md) |
| blob | one kernel compiled for one back end, embedded in the host object | [`fat-binary.md`](fat-binary.md) |
| back end | one of three: PTX, SPIR-V, AMDGPU | [`fat-binary.md`](fat-binary.md) |
| NVIDIA path | phases 1 to 5: PTX blob, CUDA driver runtime | [`phases.md`](phases.md) |

## Host-to-device flow

```
 compile time                         run time
 ────────────                         ────────
 @gpu fn                              gpu_enqueue(k, args...)
   │                                    │
   │ sema: kernel rules                 │ axle_gpu_enqueue_v1(
   ▼                                    │   kernel_id, args_ptr, args_size)
 host module  +  device module          ▼
   │             (NVPTX triple)       device runtime
   │               │                    │  picks the blob for the
   │               ▼                    │  detected device, loads it,
   │             blob (PTX)             │  launches it
   ▼               │                    ▼
 host object ◄─────┘ embedded         i64 handle  (a Future<T>)
 (one section per kernel)               │
                                        │ await f
                                        ▼
                                      axle_await(handle)
                                        ──► i64 status (a GPU entry reaches axle_gpu_await_v1, open)
```

## Back ends at a glance

| Vendor | Blob | LLVM target | Device API | Phase |
|---|---|---|---|---|
| NVIDIA | PTX | NVPTX | CUDA driver API | 3 and 4 (the NVIDIA path) |
| Vulkan / OpenCL devices | SPIR-V | SPIR-V | Vulkan compute or OpenCL | 6 |
| AMD | AMDGPU object | AMDGPU | HIP | 6 |

## Navigation

- [`annotation.md`](annotation.md) — `@gpu` marker + kernel id
- [`kernel-restrictions.md`](kernel-restrictions.md) — sema rules (no alloc / no exc / etc.)
- [`runtime-abi.md`](runtime-abi.md) — `axle_gpu_enqueue_v1` / `axle_gpu_await_v1` + handle table
- [`fat-binary.md`](fat-binary.md) — PTX / SPIR-V / AMDGPU blob + runtime picker
- [`phases.md`](phases.md) — the NVIDIA path (phases 1 to 5) + cross-vendor follow-ups (phase 6)

## Non-goals (NVIDIA path)

- GPU-side dynamic dispatch
- Kernel-launched-from-kernel (CUDA dynamic parallelism)
- Texture memory, surface memory
- Cooperative groups
- Multi-GPU

These are real features users will eventually want. They are outside the
NVIDIA path (phases 1 to 5).

## Open questions

The pages leave these undecided; none is settled here.

1. What a kernel id is (a dense index, a hash of the mangled name, a symbol) and who mints it. See [`annotation.md`](annotation.md).
2. Whether `gpu_enqueue` is a `hir_builder` builtin, a stdlib function, or both (a stdlib facade over a builtin). See [`annotation.md`](annotation.md) and [`phases.md`](phases.md).
3. Whether `axle_await` reaches `axle_gpu_await_v1` through a new task-table entry kind, or generated code calls it directly. See [`runtime-abi.md`](runtime-abi.md).
4. How host memory and device memory meet in a kernel's arguments (`ptr<T>` is a host pointer in the shipped language). See [`runtime-abi.md`](runtime-abi.md).
5. How the NVPTX, SPIR-V and AMDGPU LLVM targets get linked into the compiler. See [`fat-binary.md`](fat-binary.md).

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| GPU codegen: lowering a `@gpu` fn, the PTX / SPIR-V / AMDGPU paths | not built | a second `EmitState` and a device module per `@gpu` fn in `axle_codegen` (phase 3) |
| `@gpu` in the annotation vocabulary | not built; the front end parses it as an ordinary annotation and sema refuses it with E0011 | the closed vocabulary in `hir_builder::annotation` (phase 1) |
| Kernel restriction rules | not built; no sema check walks a `@gpu` body | `HirVisit`-based checks in sema (phase 2) |
| `gpu_enqueue` builtin and its stdlib facade | not built | `axle_stdlib` plus a `hir_builder` builtin (phase 5) |
| The device runtime (`axle_gpu_enqueue_v1`, `axle_gpu_await_v1`, alloc, memcpy) | not built; no crate exists | a new runtime crate over the CUDA driver API (phase 4) |
| Fat-binary embedding and the runtime picker | not built | the codegen split and the loader (phases 3 and 4) |
| SPIR-V and AMDGPU backends | not started | phase 6, after the NVIDIA path |
| Non-goals of the NVIDIA path: dynamic parallelism, texture and surface memory, cooperative groups, multi-GPU | out of scope by design | a later phase, once the NVIDIA path ships |
