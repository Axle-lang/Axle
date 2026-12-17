---
title: "SIMD CPU dispatch"
description: "One Axle binary, the best kernel per CPU: SIMD kernels are chosen once at process startup by runtime feature detection, so the binary runs on old and new x86-64 hardware alike."
tags: ["simd", "cpu-dispatch", "performance"]
---

# SIMD CPU dispatch

One binary runs on a 2010 Westmere CPU and on a 2023 Zen 4. Axle programs that
use SIMD pick the best implementation of each dispatched kernel when the
process starts, and the calls themselves carry no per-call decision.

Today one kernel family is dispatched: the exact fused multiply-add, on a build
whose target does not have the instruction.

This page explains how. The user-facing API is in
[SIMD and auto-vectorisation](./simd.md). Here we look at the dispatch model
underneath it.

**What this page covers:**

- why one binary must adapt to the CPU under it
- the microarchitecture levels it chooses between
- the slot, trampoline and variant model
- the pointer-based kernel ABI
- when the probe runs
- what a dispatched call looks like in the emitted IR
- which shapes are dispatched and which are not

## The problem

Newer CPUs add wider SIMD instructions over time: SSE to AVX2 to AVX-512 on
x86-64, and NEON on ARM. A binary that uses an AVX2 instruction runs faster on a
chip that has it. On a chip without it, the same binary stops with an
illegal-instruction fault.

**Runtime feature detection** removes the dilemma. The program asks the CPU what
it supports, and at startup it connects each dispatched kernel to the best
variant the host can run. One binary, the best kernel everywhere.

The usual alternative is to ship one binary per level. That multiplies the
deployment artefacts, and tools such as the Steam Runtime and multi-architecture
Linux packages exist largely to manage that multiplication.

## Microarchitecture levels

x86-64 CPUs fall into four levels, following the convention Red Hat and glibc
use:

| Level | Features added on top of the previous one |
|---|---|
| Baseline (v1) | SSE2, which x86-64 itself requires |
| v2 | SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT |
| v3 | AVX, AVX2, FMA, BMI1, BMI2, F16C, LZCNT, MOVBE |
| v4 | AVX-512 F, BW, CD, DQ, VL |

Axle's probe chooses among four answers that map onto these levels. Each answer
needs more feature bits **and** operating-system state than the one before:

```text
  Level      Needs CPU feature bits                  Needs OS state (XCR0)
  ─────────  ──────────────────────────────────────  ─────────────────────────
  Baseline   (not all of the v2 bits)                —
  V2         SSSE3, SSE4.1, SSE4.2, POPCNT           —
  V3         V2 + AVX, FMA, AVX2, BMI1, BMI2,        SSE and YMM state
             F16C, LZCNT, MOVBE
  V4         V3 + AVX-512 F, DQ, CD, BW, VL          … and opmask and ZMM state
```

### Why the OS state is part of the answer

A CPU feature bit (read with `cpuid`) says the *processor* has an instruction.
It does not say the **operating system saves that instruction's register state**
across a context switch. On x86-64 that second answer is in `XCR0`, read with
`xgetbv`. An AVX instruction on a host whose OS has the YMM state disabled faults
with `#UD`, even though `cpuid` reports the bit. This can happen under a
hypervisor that exposes the bits, or on a Windows host with `xsavedisable`.

So the probe reads the leaf that reports `OSXSAVE`. When that bit is set, it
reads `XCR0` and requires the register-state bits alongside the feature bits.

A CPU that answers no `cpuid` leaf 7 is a V2 machine, and a host whose OS saves
no YMM state stays at V2, however many AVX2 bits `cpuid` advertises.

The decision is a pure function of the register values, so it is unit-tested
against injected registers rather than against the machine the test runs on.

### Four places a CPU-feature answer can come from

The probe is one of four sources. They are not interchangeable:

| Who answers | When | What it reads |
|---|---|---|
| the target triple | always, as the default | the target's baseline (`x86-64-v2` on x86-64, `generic` on aarch64) the module is built for, never the build machine |
| `--target-cpu` and `--target-features` | when you pass them | exactly what you asked for, overriding everything below |
| `--target-cpu native` | only when you ask for it | the host's own feature answer, from LLVM |
| **this probe** | every run of a binary that uses SIMD | `cpuid` and `XCR0`, choosing among the kernels the runtime ships |

Only the last one is Axle's own code, and it is the one that had the OS-state
problem. That is why the other three stay where they are.

> **Note**
> The probe's ladder is the one the SIMD dispatch uses. The levels are wider than
> vector code: V2 carries POPCNT, and V3 carries BMI1 and BMI2, which are scalar
> bit operations. A scalar path could use the same answer, but nothing reads
> those bits today. A feature that is orthogonal to the ladder, such as AES-NI,
> would need its own probe bit.

## The model: slots, trampolines and variants

Each dispatched kernel has three parts:

```text
  generated code
       │  call __axle_simd_fma_f32x8(a*, b*, c*, out*)
       ▼
  ┌──────────────────────────────┐
  │ trampoline                   │  one stable symbol per (operation, shape)
  │  p = SLOT.load(Acquire)      │
  │  p(a, b, c, out)             │  one indirect call
  └──────────────┬───────────────┘
                 │
     ┌───────────┴───────────┐
     ▼                       ▼
  baseline kernel        fused kernel (FMA3 + AVX)
  (any x86-64, scalar    (selected at startup when the
   or SSE2 code)          host has an FMA unit)
```

- **Variants.** Each kernel has a portable baseline and a fused variant
  compiled with AVX and FMA enabled. The fused variant needs no AVX2, so a CPU
  that has FMA without it (AMD Piledriver, Steamroller) runs it too, at level
  V2. A v4 host runs it as well: the table holds no AVX-512 kernel.
- **The baseline.** For `f32` lanes it computes the exact product in `f64` and
  rounds the sum once, with no library call: a dozen `f64` operations per lane.
  For `f64` lanes it calls the C library's `fma` per lane.
- **Trampoline.** One stable symbol, `__axle_simd_<op>_<shape>`, is what
  generated code calls.
- **Slot.** One atomic pointer per (operation, shape) pair holds the function the
  trampoline calls. Before startup has filled it, the trampoline falls back to
  the baseline kernel, so a call before the install is still correct.

At process start, the probe picks the level and an install routine stores the
matching variant into every slot, with a `Release` store.

The trampolines read the slot with an `Acquire` load and then make one indirect
call. The branch predictor learns the target after the first call.

Installation is idempotent. Running it again probes the same host, picks the
same level and rewrites the same pointers. Every variant gives the same
result, bit for bit: each lane is fused with one rounding.

## The kernel ABI: pointers, not vectors

Trampolines take **pointer arguments**, not vector-typed register arguments:

```text
__axle_simd_fma_f64x4(a*, b*, c*, out*)        4 pointers
```

The reason is the calling convention. On x86-64 System V, a `__m256` argument
travels in a YMM register. On Windows x64 it travels as a hidden pointer.

Keeping the kernels pointer-based means one ABI on every target. The price is a
spill of the operands and a reload of the result on every call.

The declaration tells the optimiser exactly what the call reads and writes, so
the rest of the loop's values stay in registers across it.

## When the probe runs

`__axle_simd_init` is the install entry point. The compiler emits a call to it
as the **first statement of the generated `main`**, and only when the program
holds vector code: a vector builtin, or a function that got a v3 or v4 copy. The
copies read the level the probe writes, so without the call they would never be
taken.

Binaries with neither never reference the symbol. They do not pay for the CPU
probe or the slot stores.

## What a dispatched call looks like in the IR

When the compiler lowers `a.fma(b, c)` on an `f32x8`, the operands are spilled to
the entry block, the trampoline is called, and the result is loaded back:

```llvm
%a_ptr   = alloca <8 x float>
%b_ptr   = alloca <8 x float>
%c_ptr   = alloca <8 x float>
%out_ptr = alloca <8 x float>
store <8 x float> %a, ptr %a_ptr
store <8 x float> %b, ptr %b_ptr
store <8 x float> %c, ptr %c_ptr
call void @__axle_simd_fma_f32x8(ptr %a_ptr, ptr %b_ptr,
                                 ptr %c_ptr, ptr %out_ptr)
%result = load <8 x float>, ptr %out_ptr
```

This call is the slow path of the build's own level. On a v3 host a function
that holds it does not run this code at all: it runs its v3 copy, where `fma` is
one instruction (next section).

## Whole functions: the v3 and v4 copies

A default x86-64 build gives each vector function that would gain from AVX2 and
FMA a second body, compiled for `x86-64-v3`. A function gains when it holds a
vector of 256 bits or more, which is one register at v3 and two halves below it,
or an exact `fma`.

A function that holds a vector of 512 bits or more (`u32x16`, `i16x32`,
`f32x16`) gains a third body, compiled for `x86-64-v4`: one AVX-512 register
where v3 uses two and the build's own level four. Its first instructions ask the
CPU-level byte the startup probe wrote, and the host takes the highest copy it
can run:

```text
fn post(src, dst, n)
├─ host is v4 ──────────► post$v4(src, dst, n)   AVX-512, u32x16 in one register
├─ host is v3 or better ► post$v3(src, dst, n)   AVX2 + FMA, f32x8 in one register
└─ otherwise           ──► the body as built      runs on any x86-64
```

A function with no 512-bit vector gets no v4 copy, so the binary grows only
where the wider register exists.

- **Same answer.** The copy gives the same bits as the original. The `fma` is
  exact in both, and a reduction keeps its tree. An `a * b + c`, which the
  default float mode lets the compiler fuse, is kept as two roundings in the
  copy, as in the original. Code that wants the fused result writes `.fma()`.
  Under `@float(fast)`, you have already accepted a result that depends on the
  host.
- **Cost.** One byte load and one predicted branch per call. A copy calls the
  copies of the other copied functions of its own level directly, so a call tree
  asks only once.
- **Which functions.** A free function, `main` included, a static method or a
  method, that does not throw, owns none of its parameters, takes no `mut`
  struct parameter, and returns nothing, a `bool`, a number or a vector. `async` functions, closures,
  constructors, destructors and C exports are never copied.
- **Hot loops.** A function that cannot be copied (it may throw, say), or a
  large one with a single hot loop, gives the loop alone a copy: the loop moves
  into a function of its own, called where it was.
  - A loop qualifies when it holds an `fma` or a 256-bit vector, or when the
    compiler vectorises it on `f32` or `f64` lanes, whatever its form (`for … of`,
    `while`, C-style `for`).
  - It stays in place if it returns or throws out of the loop, assigns more than
    one outer variable, touches a `mut` struct parameter, or reads a 256-bit
    vector that the compiler cannot recompute inside the loop's function.
  - A `let` of a `splat` or a literal lane list over literals, unchanged
    variables and parameters you never assign moves with the loop, which declares
    it again.
  - A vector loaded from memory, returned by a call, taken as a parameter or
    built from a variable you assign stays out: declare it inside the loop, where
    the optimiser moves it back out.
- **Wide vectors in a signature.** A function that takes or returns a 256-bit
  or wider vector by value is copied too, but no switch opens it: only the other
  copies call its copy.
  - The bodies of two levels pass such a vector in different registers (a 512-bit
    vector is one register at v4, two at v3 and four at the build's level), so
    every call that carries one stays inside one level.
  - A function that hands a wide vector to a method, a function value or a
    function that cannot be copied (one that may throw, say) is not copied.
  - Write hot code over arrays (`f32x8.load(src, i)` … `.store(dst, i)`) and free
    functions, and it all takes the fast path.
- **Same answer at every level.** The v4 copy answers what the v3 copy and the
  original answer, bit for bit, under the same rules.
- **When it is off.** A build that already targets v3 needs no copy. That
  covers `--target-cpu x86-64-v3`, `--target-cpu native` on an AVX2 host,
  `--target-features +avx2,+fma`, and AArch64.
- **Testing the other bodies.** `AXLE_SIMD_LEVEL` caps the level the probe
  records: `2` makes an AVX-512 host run the v3 copies, `1` makes a v3 host run
  the original body and the baseline kernels. The variable can lower the level,
  never raise it.

## Which shapes are dispatched

Only the fused multiply-add is dispatched. Everything else is a plain LLVM
vector operation, legalised at compile time for the target features in force.

| Operation | Dispatched shapes | Variants |
|---|---|---|
| FMA (`fma`) | `f32x4`, `f32x8`, `f64x2`, `f64x4` | baseline and fused |

That is four slots, each filled once at startup.

The floating reductions `sum`, `max` and `min` are never dispatched. They
compile in line to a fixed halving tree (the low half of the vector combined
with the high half, again and again), which is both faster than a call and the
same answer on every CPU. See [SIMD → Reductions](./simd.md#operations).

A build whose target already has FMA (`--target-cpu native`, `x86-64-v3` or
newer, any AArch64 target) does not use the FMA slots at all: `fma` compiles to
the fused instruction in line, with no call. The slots serve the default
x86-64 target, which cannot assume the instruction and so asks the CPU at
startup. Both give the same bits.

Not dispatched:

- `splat`, the literal-list constructor, `load`, `store`, `select`, `shuffle`,
  `eq` and `movemask` are plain vector IR. They have no CPU-specific
  intrinsic that a runtime choice would improve.
- FMA on shapes outside the table, such as `f32x16` or `f64x8`, becomes LLVM's
  inline vector intrinsic. It follows the compile-time `target-features`
  baseline.

## Limits / Uncabled

| Feature | State | Detail |
|---|---|---|
| Two variants per shape, not one per level | Design | the table holds a portable baseline and an FMA-plus-AVX variant. A v4 host runs the fused variant. |
| AVX-512 kernels | Not provided | a v4 host runs the fused kernels; wider shapes take the inline intrinsic |
| An AVX-512 copy of a function | Made for a function holding a 512-bit vector | a function with no such vector keeps the v3 copy on a v4 host |
| Dispatch for NEON or other non-x86 hosts | Not needed | AArch64 always has FMA, so `fma` compiles in line there and no kernel is called |
| A program with no vector code starts no dispatch | By design | the install call is emitted only when the program holds a vector builtin or a function with a v3 or v4 copy. A loop that only carries `@vectorize` is compiled for the build's `target-features`. |
| Dispatched shapes are `f32x4`, `f32x8`, `f64x2`, `f64x4` | Design | a wider or narrower shape takes the inline LLVM intrinsic on the compile-time baseline |

## See also

- [SIMD and auto-vectorisation](./simd.md): the user-facing API
- [Inlining and tail calls](../internals/inlining-and-tail-calls.md): the same
  idea of a compile-time decision with no per-call dispatch, applied to call sites
- [Compiler internals overview](../internals/README.md): index of the internals pages
- [Concept index](../language/concept-index.md): every SIMD concept on one page
