# 14 — GPU COMPUTE (`@gpu`)

> **Status**: **NOT YET IMPLEMENTED — design doc only.**
> No code in tree references `@gpu`, GPU codegen, PTX, SPIR-V, or a GPU runtime. The HIR has no GPU-related variants. The parser does not recognise `@gpu`. This document records intent so a future implementation phase has a starting point; it is not a contract and revisions before implementation should be expected.
> **Audience**: Anyone scoping the GPU work. Read before opening an audit phase.

---

## 1. Intent

Axle should expose GPU compute through one annotation (`@gpu`) and one stdlib call (`gpu_enqueue`). No new keywords. No new types. The `Future<T>` machinery from the thread-spawn model (see `10-ASYNC-AWAIT.md`) is reused to expose async kernel execution.

The design tension to resolve early: GPU kernels have severe restrictions (no allocation, no virtual dispatch, no exceptions, restricted control flow). The goal is to express those restrictions as sema rules on `@gpu` functions, not as a new sub-language.

---

## 2. Surface syntax (proposed)

```axle
@gpu
fn matmul(a: ptr<f32>, b: ptr<f32>, c: ptr<f32>, n: i32): void {
    // kernel body — pure compute, no I/O, no alloc
}

fn main(): void {
    let f: Future<void> = gpu_enqueue(matmul, a, b, c, 1024)
    f.await()
}
```

Two execution modes:

- **Direct call** to a `@gpu` function from CPU code → synchronous launch, blocks until done.
- **`gpu_enqueue(fn, args…)`** → returns `Future<T>`, kernel runs asynchronously on a GPU worker.

The synchronous form is mostly a convenience — a thin wrapper over `gpu_enqueue(...).await()`.

---

## 3. Compatibility with the existing concurrency model

| Construct                | Backed by                | Returns           |
|--------------------------|--------------------------|-------------------|
| `spawn fn(...)`          | OS thread (shipped)      | `Future<T>`       |
| `gpu_enqueue(fn, ...)`   | GPU worker (proposed)    | `Future<T>`       |
| `async fn` + `await`     | State machine (spec)     | `AsyncFuture<T>`  |

Reusing `Future<T>` keeps the awaiter side identical: the same `.await()` call, the same handle table semantics. The GPU worker is conceptually a CPU-side thread that drives the GPU command queue; from the Axle program's perspective, `gpu_enqueue` and `spawn` are interchangeable shape.

---

## 4. Target backends (proposed scope)

Three intermediate forms, picked by the runtime:

- **PTX** — NVIDIA, via `llc` with the NVPTX backend (LLVM 18 has it built in).
- **SPIR-V** — Vulkan / OpenCL, via the SPIR-V LLVM target.
- **AMDGPU** — AMD ROCm, via the AMDGPU LLVM target.

Phase 1 ships PTX only. The other two are easier once the cross-compilation harness exists, but each adds a separate runtime loader.

---

## 5. Fat binary architecture (proposed)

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

This is the same model `nvcc` uses for `--fatbin` and the same model rustc uses for the GPU-experimental backends. There are no Axle-specific tricks here — the work is plumbing.

---

## 6. Compiler changes (proposed)

### 6.1 Lexer / parser

Recognize `@gpu` as a function-level annotation. The annotation system does not exist yet — this is the first user. Adding a generic annotation slot to function declarations is a small, contained AST change that benefits future `@inline` / `@cold` / `@test` annotations as well.

### 6.2 Sema

A `@gpu` function must satisfy:

- No allocation (no `malloc<T>`, no `new`, no `arena_alloc`).
- No virtual dispatch (final classes only, or static functions).
- No exceptions thrown or caught.
- No I/O, no FFI, no recursion (or bounded recursion only).
- Pointer parameters must be `ptr<T>` of a primitive or a POD struct.
- Control flow restricted to `if`, `while`, `for`, `return` — no `try`, no `defer`, no `match` over class hierarchies.

Each restriction needs a diagnostic. Reserve a contiguous range (proposed: `E0600`–`E0610`). **Do not allocate the slots in `code.rs` until implementation starts** — premature allocation has burned the catalog before (see `10-ASYNC-AWAIT.md` §3.3).

### 6.3 Codegen

Emit two LLVM modules per program:

- The host module, as today, plus a section per kernel embedding the kernel blob.
- A device module per `@gpu` function, compiled with the NVPTX / SPIR-V / AMDGPU target triple, run through `llc` to produce the blob.

The codegen split is the largest piece of work. The current `axle_codegen` is single-target; introducing a second target needs a `TargetKind` enum threaded through the lowering and a separate `EmitState` per target. The recent split of `EmitState` into sub-structs (commit `7982243`) makes this less painful than it would have been.

---

## 7. Runtime (proposed)

A new crate, tentatively `axle_gpu_runtime`, exposing:

```text
axle_gpu_enqueue_v1(kernel_id, args_ptr, args_size) -> i64 handle
axle_gpu_await_v1(handle)                            -> i64 status
axle_gpu_alloc(size, kind)                           -> *mut u8
axle_gpu_free(ptr)
axle_gpu_memcpy_h2d / d2h / d2d
```

Backed by:

- CUDA driver API (NVIDIA path).
- Vulkan compute or OpenCL (cross-vendor path).
- HIP (AMD path).

The handle table mirrors `thread.rs`'s design — same `parking_lot::Mutex<HashMap>` shape, same `OnceLock` lazy init, same monotonic atomic id. The reuse is intentional: the awaiter contract is identical.

---

## 8. Kernel function restrictions (the hard list)

Every restriction below is checked by sema, not codegen. The codegen-side error would be incomprehensible; sema's job is to catch it at the function-body walk.

- **Disallowed**: Allocation of any kind.
- **Disallowed**: String operations (kernels operate on numeric / POD data).
- **Disallowed**: Virtual method calls.
- **Disallowed**: `throws` clauses, `try` blocks, `panic!`.
- **Disallowed**: FFI (`extern "C"`).
- **Disallowed**: `defer`.
- **Disallowed**: Capturing references to host-side globals.
- **Allowed**: `if`, `while`, `for`, `return`, `break`, `continue`.
- **Allowed**: Arithmetic, comparison, bitwise ops on primitives.
- **Allowed**: Reading from / writing to `ptr<T>` parameters.
- **Allowed**: Calling other `@gpu` functions (same-target, no cross-CPU calls).

---

## 9. Out of scope (for the initial phase)

- GPU-side dynamic dispatch.
- Kernel-launched-from-kernel (CUDA dynamic parallelism).
- Texture memory, surface memory, constant memory beyond the basic global / shared split.
- Cooperative groups.
- Multi-GPU.

These are real features users will eventually want. They are not the MVP.

---

## 10. Implementation phases (proposed)

1. **Annotation infrastructure.** Generic `@name` annotation slot on AST function declarations. Used immediately by `@gpu`, reusable for future annotations.
2. **Sema restrictions.** All the "❌" rules in §8, with diagnostics in the proposed `E0600`–`E0610` range.
3. **PTX codegen path.** Second `EmitState`, NVPTX target, kernel blob embedding.
4. **Runtime: NVIDIA driver loader** + `axle_gpu_enqueue_v1` / `axle_gpu_await_v1` + handle table.
5. **Stdlib facade.** `gpu_enqueue` builtin, `Future<T>` reuse, error propagation.
6. **Cross-vendor backends.** SPIR-V, then AMDGPU.

Each phase is independently shippable. Phases 1–5 deliver a usable NVIDIA-only system; phase 6 broadens the matrix.

---

## 11. Validation criteria (when the time comes)

- [ ] `@gpu` annotation parses on function declarations.
- [ ] Sema rejects every restriction in §8 with a coded diagnostic.
- [ ] A `@gpu` function compiles to embedded PTX in the host binary.
- [ ] `gpu_enqueue` returns a `Future<T>` whose `.await()` retrieves the kernel's status.
- [ ] CUDA-capable test machine in CI runs at least one end-to-end kernel test.
- [ ] Memory transfer ABI (`h2d` / `d2h`) round-trips a buffer.
- [ ] Phase-1 ledger entry created in `.claude/audit/` before code lands.

Until those boxes are checked, this document remains design only.
