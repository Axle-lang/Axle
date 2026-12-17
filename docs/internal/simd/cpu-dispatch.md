# CPU multi-version dispatch — `axle_runtime::simd_dispatch`

**What.** The runtime that selects, once at startup, the kernel implementation of each wired SIMD operation for the CPU the program runs on.

**Why.** One binary must run well on machines with different vector units. Choosing the kernel at run time avoids shipping a separate binary per CPU level, and avoids a branch on every call.

**How.** `__axle_simd_init` probes the CPU, then writes one function pointer per shape into an atomic slot. Each call loads that pointer and jumps through it.

Cross-platform runtime that gives one Axle binary the exact fused
multiply-add at hardware speed on every x86-64 host, when the binary was
compiled for a target without FMA. The dispatch layer is x86-64-only: NEON /
SVE have no kernels (AArch64 always has FMA, so it never calls one), and every
non-x86_64 host resolves to the baseline kernel.

The horizontal reductions are not dispatched: codegen emits a float `sum` /
`max` / `min` inline as the halving tree the language defines them by, which
is faster than a call and the same bits on every CPU (see
[`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md)).

## Layout

```
crates/4-runtime/axle_runtime/src/simd_dispatch/
├── mod.rs            — __axle_simd_init + module re-exports
├── cpu_features.rs   — cpuid probe + CpuLevel, FmaUnit, HostSimd
├── fma.rs            — per-(elem, lanes) FMA kernels + trampolines
├── fused_f32.rs      — the `f32` kernel of a host with no FMA unit (SSE2)
├── level_cap.rs      — the `AXLE_SIMD_LEVEL` cap on the level the probe records
├── vmath.rs          — `sin` / `cos` over four `f32` lanes
└── operands_tests.rs  — adversarial operands the kernels' tests share
```

Each kernel family is its own submodule: reading the FMA dispatch
doesn't drag in CPU probing.

## CPU level (`cpu_features.rs`)

```rust
pub enum CpuLevel { Baseline, V2, V3, V4 }
```

Implements the Red Hat / glibc `x86-64-v{1..4}` levels:

| Level | Features added on top of the previous tier |
|---|---|
| `Baseline` (= v1) | SSE2 — required by x86-64 itself |
| `V2` | SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT |
| `V3` | AVX, AVX2, FMA, BMI1, BMI2, F16C, LZCNT, MOVBE |
| `V4` | AVX-512 F + BW + CD + DQ + VL |

`detect_host()` is `#[cfg(target_arch = "x86_64")]`. It reads `__cpuid` leaves `0`
(the highest basic leaf), `1`, `7` (sub-leaf 0, only when leaf 7 exists) and
`0x8000_0001` (only when the CPU answers that extended leaf), then `XCR0`, and
hands the registers to the pure `level_of`:

- Leaf 1 ECX bits: SSSE3, SSE4.1, SSE4.2, POPCNT, FMA, AVX, MOVBE, F16C, and
  OSXSAVE.
- Leaf `0x8000_0001` ECX bit: LZCNT.
- Leaf 7 EBX bits: BMI1, AVX2, BMI2, AVX-512 F/DQ/CD/BW/VL.
- `XCR0` (read with `xgetbv` only when OSXSAVE is set): the state components the
  OS saves across a context switch. A feature bit says the CPU has the
  instruction; `XCR0` says the OS will carry the register, and an AVX
  instruction on a host whose OS has that state off faults with `#UD`. V3 needs
  the SSE and YMM bits, V4 also the opmask and ZMM bits.

Every bit and mask is named once, in the `bits` module of `cpu_features.rs`,
which the decision, the probe and the tests all read; one test writes the
architectural positions out in digits so a mistyped constant cannot agree with
itself.

The probe runs once, at startup. The bits each level requires:

| Level | Requires |
|---|---|
| `Baseline` | SSE2, mandated by x86-64 itself, so it is reached without probing |
| `V2` | `SSSE3 + SSE4.1 + SSE4.2 + POPCNT`. SSE3 is not probed: every x86-64 CPU since Prescott has it, so the probe assumes it |
| `V3` | additionally `AVX + FMA + AVX2 + BMI1 + BMI2 + F16C + LZCNT + MOVBE`, with the OS saving YMM state |
| `V4` | additionally the five AVX-512 bits above, with the OS saving ZMM state |

On every non-x86_64 architecture `detect_host()` is a hard-coded
`Baseline` return. NEON-specific kernels would slot into the
`#[cfg]` arms here without touching the call boundary.

### The FMA unit, apart from the level

The FMA kernels need FMA3 and AVX, not AVX2, and some CPUs have the first two
without the third (AMD Piledriver and Steamroller). The ladder puts them at
`V2`, so the kernels are chosen by a second answer of the same probe:

```rust
pub enum FmaUnit { Fused, Absent }
pub struct HostSimd { pub level: CpuLevel, pub fma: FmaUnit }
```

| `cpuid` and `XCR0` | `level` | `fma` |
|---|---|---|
| AVX2 + FMA3 + AVX, `ymm` saved | `V3` or `V4` | `Fused` |
| FMA3 + AVX, no AVX2, `ymm` saved | `V2` | `Fused` |
| FMA3 + AVX, the OS saving no `ymm` state | `V2` | `Absent` |
| no FMA3 | `Baseline` or `V2` | `Absent` |

`detect_host()` reads the registers once and answers both; `fma_unit_of` is
the pure half, tested on register values like `level_of`.

## Init lifecycle (`mod.rs`)

```rust
#[no_mangle]
pub extern "C" fn __axle_simd_init() {
    let host = cpu_features::detect_host().capped(level_cap::cap());
    fma::install(host.fma);
    __axle_simd_cpu_level.store(host.level.ordinal(), Ordering::Release);
}
```

- The byte `__axle_simd_cpu_level` holds `CpuLevel::ordinal` (`0` baseline …
  `3` v4). It is the answer the switches into a function's `x86-64-v3` and
  `x86-64-v4` copies read ([`multiversion.md`](multiversion.md)). It stays `0`
  until the probe runs, so an early read takes the body every host runs.
- Each switch compares the byte with a threshold in `axle_common::limits`, the
  v4 test ahead of the v3 one, and the runtime holds both to its ordinals by a
  test:

  | Switch | Taken when the byte is at least | Host levels that take it |
  |---|---|---|
  | `simd_host_runs_v4()` | `SIMD_CPU_LEVEL_V4` (`3`) | `V4` |
  | `simd_host_runs_v3()` | `SIMD_CPU_LEVEL_V3` (`2`) | `V3`, `V4` |
  | neither | | `Baseline`, `V2`: the build's own body |
- `HostSimd::capped` holds the host to `AXLE_SIMD_LEVEL`
  (`runtime_env::SIMD_LEVEL_ENV`) when that is set, before either half reads
  it. The cap only lowers the level, never raises it past the host's.

  A host held below `V3` also loses its FMA unit, since that level promises none, so
  a capped run takes both the copies and the kernels of the lower level: that
  is what lets a `V3` machine run the portable kernels under test. `2` holds an
  AVX-512 host to the v3 copies, `1` to the build-level bodies.

- Codegen emits one call to `__axle_simd_init` as the **first
  prologue statement of `main`** — but only when
  `HirProgram::uses_simd` is `true`.
- Two writers raise that flag, both through `set_uses_simd`: sema's
  `vector_builtins::make_vec_call` the first time a `VectorBuiltin` HIR
  call is built, and `hir_passes::simd_multiversion` when it opens a
  function with a v3/v4 copy switch (without the init the level byte
  stays 0 and no copy is ever taken). Binaries with neither emit zero
  references to `__axle_simd_init`, paying zero cycles and zero static
  atomic stores at startup.
- `install` writes each dispatch slot with `Ordering::Release`; the
  per-shape trampolines load with `Ordering::Acquire`. The release
  store paired with the acquire load guarantees the kernel pointer is
  fully initialised before any trampoline jumps through it. Idempotent:
  a second call rewrites the same pointers with the same release
  ordering, so re-entry is safe (e.g. dlopen-style scenarios).

The probe runs once, in `__axle_simd_init`, which caches its answer in the
dispatch slots and the level byte.

Selection happens once, at startup. Each call afterwards is one load and one
indirect jump:

```text
 startup: __axle_simd_init()                    every call: generated IR
 ───────────────────────────                    ────────────────────────
 detect_host().capped(cap) -> HostSimd          call __axle_simd_fma_f32x8(a, b, c, out)
   ├─ fma::install(host.fma)                         │
   │     FMA_F32X8 <- Fused ? _fused : baseline      ▼
   └─ __axle_simd_cpu_level <- host.level        trampoline
                                                    ├─ FMA_F32X8.load(Acquire)
                                                    ├─ null?  -> baseline
                                                    └─ indirect call
```

## FMA dispatch (`fma.rs`)

Symbol family — built by `axle_common::abi::symbol::simd_fma_symbol`:

```
__axle_simd_fma_f32x4
__axle_simd_fma_f32x8
__axle_simd_fma_f64x2
__axle_simd_fma_f64x4
```

### ABI

```rust
type FmaFn = unsafe extern "C" fn(*const u8, *const u8, *const u8, *mut u8);
```

Four pointer arguments — `(a, b, c, out)`. Each input points at
exactly `lanes × sizeof(elem)` bytes of contiguous IEEE-754 data.
`out` must not alias the inputs.

Pointer-based (not vector-typed) by design:

- x86-64 SysV passes `__m256` in YMM registers; Windows x64 passes
  it as a hidden pointer. Two different ABIs to maintain per kernel.
- The price is a spill of the three operands and a reload of the answer on
  every call: after `mem2reg` a `let v : f32x8` lives in a register, not in a
  slot the call could borrow. The declaration's memory summary
  (`vector_builtins/fma.rs::trampoline_summary` in codegen, see
  [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md))
  keeps the call from also costing the loop's other values.

### Variants

Two variants per shape via the `define_fma_shape!` macro. Every one rounds
each lane once, so the result never depends on the CPU, and matches the inline
`llvm.fma` of a target that has the instruction.

| Variant | Body | Cost |
|---|---|---|
| `<shape>_fused` | `#[target_feature(enable = "avx,fma")]`: one `_mm{,256}_fmadd_{ps,pd}` (`vfmadd213ps ymm`) | one instruction |
| `<f32 shape>_baseline` | `fused_f32::lanes`: the exact `f64` product, the exact error of the `f64` sum, the sum rounded to odd, then to `f32`, four lanes per SSE2 step | a handful of SSE2 operations per four lanes, the remainder lane by lane, no call, no branch |
| `<f64 shape>_baseline` | `f64::mul_add` per lane | one libm `fma` call per lane |

`install(unit)` writes `_fused` when the unit is `FmaUnit::Fused`, otherwise
the baseline. On non-x86_64 the `_fused` symbol aliases the baseline, so the
dispatch table has one shape on every host. AVX-512 kernels are not built; see
Limits / Uncabled.

**Why rounding to odd.** The `f64` sum rounded to nearest can land exactly on
an `f32` midpoint the true value lies just past; converting it then breaks
the tie to even, on the wrong side. Rounding the sum to odd instead (kept when
exact or odd, otherwise moved one unit toward the true value) keeps the
information the second rounding needs: with two bits more than `f32`, the
conversion rounds the true value once (Boldo and Melquiond, 2008). `f64` has
29 bits more, and the `f32` product is exact in it.

**Why the 256-bit shapes load by halves.** The caller is compiled for the
build's level, whose registers are 128 bits wide, so a 256-bit operand reaches
its slot as two 16-byte stores. A 32-byte load spanning two pending stores
cannot be forwarded from them and waits for both to retire. The fused kernels
read the two halves (`_mm256_loadu2_m128`), each load the size of the store it
follows. The answer is one 32-byte store the caller reads back in two halves,
each inside it, which forwards.

### Trampoline shape

```rust
#[no_mangle]
pub unsafe extern "C" fn __axle_simd_fma_f32x8(
    a: *const u8, b: *const u8, c: *const u8, out: *mut u8,
) {
    let ptr = FMA_F32X8.load(Ordering::Acquire);
    let f: FmaFn = if ptr.is_null() {
        fma_f32x8_baseline
    } else {
        core::mem::transmute::<*mut (), FmaFn>(ptr)
    };
    f(a, b, c, out)
}
```

Null-pointer guard: if the trampoline is called before `install`
ran (e.g. test code calling `__axle_simd_fma_*` without going
through `__axle_simd_init`), the load returns null and the
trampoline falls back to the baseline kernel — never a wild jump.

After warm-up: 1 `Acquire` load + 1 indirect call,
branch-predicted perfectly.

### Floating-point determinism

FMA is deterministic across hosts: every kernel fuses each lane with a single
rounding, so `baseline` and `_fused` produce the same bits, and the same bits as
the inline `llvm.fma` of a target with FMA.

The float reductions are deterministic too, for another reason: they are not
dispatched. Codegen emits the halving tree inline, whose order the language
fixes, so a host's CPU level never changes a `sum`.

## Vector math kernels (`vmath.rs`)

`__axle_simd_sin_f32x4` and `__axle_simd_cos_f32x4` compute four `f32` lanes
with vector arithmetic. They are the routines the loop vectoriser calls for a
whole vector of `sinf` / `cosf` arguments, where it would otherwise undo the
vector and call the scalar routine once per lane.

- **Method.** Cephes' single-precision `sinf` / `cosf`: the argument is folded
  into `[0, pi/4]` by a multiple of `pi/4` held in three parts, then one of two
  three-term polynomials is evaluated, picked by the octant.
- **Precision.** Within a few units in the last place of the scalar routine, not
  bit-identical to it. A loop that calls the kernel computes its vector
  iterations and its scalar remainder to two roundings, so the kernels are
  offered only to a function that asked for `@float(fast)`.
- **Totality.** Past a magnitude of 8192 the fold no longer isolates the octant,
  and a NaN or an infinity has none: such a lane takes the scalar routine's
  answer, the lanes beside it keep the kernel's. The common case pays one
  comparison and one mask test; the recomputation is a cold function kept out of
  line, so a loop the kernel is inlined into holds vector code only.
- **ABI.** The vector crosses by value: `<4 x float> (<4 x float>)`, the
  signature the vectoriser's call has. The only caller is code LLVM generates
  for that signature, so both sides are the one convention LLVM applies to it.
- **Levels.** One SSE2 body, no dispatch slot: there is no wider variant yet
  (see Limits). x86-64 only.

### How a loop reaches a kernel

```text
x.sin()  on an f32                     sema resolves the method to __f32Sin
   │                                   and stamps the call:
   │                                   CallSiteFacts::vector_math = SinF32
   ▼  codegen, function in @float(fast), kernels folded into this module
call fast @sinf  + "vector-function-abi-variant"="_ZGV_LLVM_N4v_sinf(__axle_simd_sin_f32x4)"
   │                                   axle_codegen_llvm_kernel::annotate::name_vector_variants
   ▼  Compiler::fold_vector_kernels
kernel body in the module, external + alwaysinline through the pipeline
   │
   ▼  default<O…>: LoopVectorize widens the call into a call of the kernel
   ▼  tail: always-inline, instcombine, simplifycfg
vector arithmetic in the loop body, one branch to the cold recomputation
   │
   ▼  Compiler::settle_vector_kernels: kernels narrowed to internal, globaldce
no kernel symbol in the object
```

Four decisions carry the design:

1. **Sema names the routine at the method.** `x.sin()` resolves to the stdlib
   function `__f32Sin`, whose body forwards to `sinf`. Only the method dispatch
   knows which routine that is, so it stamps the call there. The stamp is keyed
   on the stdlib function the method table names (`axle_hir_core::tables::vector_math::VectorMath`), not
   on a link symbol: the libm binding has one declaration, in `std/ffi/libm`,
   and the method does not reach it by name.
2. **Codegen calls the routine, not the forwarder.** From a `FpMode::Fast`
   function, and only when `CodegenOptions::vector_kernels` says the compiler
   folds the kernels in (`-O ≥ 2`, host target, a non-empty kernel leaf), the
   call goes to `sinf` itself with the function's fast-math flags and the
   kernel list. The call must sit in the caller before the pipeline runs: the
   forwarder's own call, once inlined, carries neither.
3. **The body is held through the pipeline.** A kernel has no caller until the
   vectoriser makes one, deep inside `default<O…>`. An `available_externally`
   body is discarded before that point and an unreferenced `linkonce_odr` or
   `internal` one is dropped by the first `globaldce`, so the kernels a module
   names are folded in from `RUNTIME_VECTOR_KERNEL_IR` and held as external
   definitions until the pipeline has run.
4. **Inlining comes after the loop passes.** The inliner has already run when
   the kernel call appears, so the level's tail gains `always-inline` and its
   cleanup. What the pipeline leaves is narrowed to `internal` and swept: a
   kernel never reaches the object as a symbol two codegen units could both
   define, and the runtime archive's copy is never pulled.

Guards: `codegen_emission_guards.rs` in `axle_cli`'s tests reads the
optimised IR of a `@float(fast)` loop (vector arithmetic, no kernel call left,
no `sinf` call in the vector body) and of the same loop without the annotation
(the scalar routine is kept); `tests/samples/compile_pass/simd/float_fast_vector_sine.axle` runs
the kernels against the scalar routine within a tolerance.

## Symbol naming — `axle_common::abi::symbol`

```rust
pub const SIMD_INIT: &str = "__axle_simd_init";

pub fn simd_fma_symbol(elem_tag: &str, lanes: u32) -> String {
    format!("__axle_simd_fma_{}x{}", elem_tag, lanes)
}
```

- `elem_tag` always comes from `axle_hir_core::vector::VectorElem::bit_tag()` — no
  inline `"f32"` / `"f64"` string literals at the codegen call sites.
- The factories are the only place that knows the trampoline naming
  scheme. `axle_internal_lint`'s `inline-symbol-literal` rejects any
  `"__axle_simd_*"` literal in compiler crates.

## Codegen call shape

Per the `Fma` section of [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md):

```llvm
; FMA — codegen emits this sequence when `RuntimeKernel::for_fma(shape)` answers.
%a_ptr   = alloca <8 x float>
%b_ptr   = alloca <8 x float>
%c_ptr   = alloca <8 x float>
%out_ptr = alloca <8 x float>
store <8 x float> %a, ptr %a_ptr
store <8 x float> %b, ptr %b_ptr
store <8 x float> %c, ptr %c_ptr
call void @__axle_simd_fma_f32x8(ptr %a_ptr, ptr %b_ptr, ptr %c_ptr, ptr %out_ptr)
%result  = load <8 x float>, ptr %out_ptr
```

## Shapes NOT routed through the runtime

`RuntimeKernel::for_fma(cg, shape)`
(`axle_codegen_lowering::vector_builtins::arithmetic::runtime_kernel`) is the gate: a
typed enum of exactly the four float shapes below, answered only when the
body is compiled without FMA.

| Variant | Shape | Kernel symbol |
|---|---|---|
| `F32x4` | `(F32, 4)` | `__axle_simd_fma_f32x4` |
| `F32x8` | `(F32, 8)` | `__axle_simd_fma_f32x8` |
| `F64x2` | `(F64, 2)` | `__axle_simd_fma_f64x2` |
| `F64x4` | `(F64, 4)` | `__axle_simd_fma_f64x4` |

A shape listed in the enum and missing from the runtime is a link error; the
reverse leaves a kernel nothing calls. A codegen test therefore holds the enum
equal to `axle_common::limits::SIMD_DISPATCH_SHAPES`, the one list the runtime's
`define_fma_shape!` registrations must match.

A body that has FMA lowers the same shapes to the inline `llvm.fma.*`, one
instruction per vector, with no spill and no indirect call. That is a build
whose target has FMA, and every `x86-64-v3` or `x86-64-v4` copy whatever the
build's level, since only a host of that level enters it
([`multiversion.md`](multiversion.md)).

Every other shape, and every other op:

- `f32x16`, `f64x8`, integer FMA (E0718 — won't reach codegen) — emit the
  inline `llvm.fma.*`. LLVM legalises per the compile-time `target-features`
  baseline.
- `sum`, `max`, `min` — inline, on every shape: the halving tree on float lanes,
  `llvm.vector.reduce.*` on integer lanes.
- `Splat`, `LiteralConstruct`, `Load`, `Store`, `Select`,
  `Shuffle`, `Eq`, `Movemask` — pure LLVM vector IR ops with no
  CPU-specific dispatch (the SIMD instruction LLVM picks for
  `shufflevector` / `select` is target-feature-aware at compile
  time without runtime input).

Adding a new dispatched shape = one entry in `SIMD_DISPATCH_SHAPES` +
a `define_fma_shape!` macro invocation in the runtime + (if the host
ISA differs from the implied lane width) one `#[target_feature]`
variant + one `RuntimeKernel` variant, which the equality test demands.

## Why a separate runtime rather than `ifunc`

`__attribute__((ifunc))` is the GCC / glibc primitive doing the
same job, but:

- Not portable to Windows / macOS.
- Requires a glibc-side resolver linked at process startup, which
  conflicts with Axle's "single static `libaxle_runtime.a` linked
  into every binary" model.
- The `AtomicPtr<()>` approach is platform-agnostic, identical IR
  on Linux / Mac / Windows, and ties cleanly to the existing
  `__axle_simd_init` startup hook.

## Sanity tests

The `#[cfg(test)]` blocks of `simd_dispatch/fma.rs`, `fused_f32.rs` and
`cpu_features.rs`, over the operands of `operands_tests.rs`:

- Verifies each baseline kernel against a naive scalar reference
  (independent of `install`).
- Hold `fused_f32::through_f64` and its SSE2 step `fused_f32::lanes` to the
  platform's `f32::mul_add`, bit for bit, over every triple of the adversarial
  operands and their scaled copies (zeros' signs, subnormals, overflow), and to
  the midpoint case that rounding the `f64` sum to nearest gets wrong; a block
  with a tail runs the step and the lane-by-lane remainder.
- Holds each `_fused` kernel to its baseline, bit for bit, where the host has an
  FMA unit.
- Holds `fma_unit_of` and `HostSimd::capped` to the table above on register
  values: an FMA3 CPU without AVX2 is fused at `V2`, a cap below `V3` drops the
  unit, and a cap never raises.
- Verifies each runtime-installed trampoline (after
  `fma::install` for the host's unit) returns exactly the baseline's result.
- Verifies `__axle_simd_init` is idempotent
  (`cpu_features::tests::test_detect_host_probed_twice_answers_the_same_level`).
- Verifies the `CpuLevel` ordering matches the published hierarchy
  (`Baseline < V2 < V3 < V4`).
- Verifies the probe against the standard library's own detection in both
  directions: it claims nothing the host lacks, and a host the library says runs
  AVX2 and FMA is given the fused unit.
- Verifies an `AXLE_SIMD_LEVEL` past the top of the ladder lowers nothing.

End to end, `tests/samples/compile_pass/simd/splat_fma_sum.axle` calls the
`f64x4` FMA, which reaches the trampoline on the default target because
`f64x4` is in `SIMD_DISPATCH_SHAPES`.

> **Unverified:** the CPU level of the CI runner is not stated here, so this page does not say which kernel path CI exercises.

## See also

- [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md) — codegen call shape for FMA and reductions
- [`target-features.md`](target-features.md) — `SimdCapabilities` (compile-time view) vs `CpuLevel` (runtime view)
- `docs/public/vectorisation/simd-cpu-dispatch.md` — user-facing book version of this page (shorter, no internal symbol names)

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| AVX-512 (`V4`) kernels | not built; `install` writes the `_fused` kernel for `V4` too | a third `#[target_feature(enable = "avx512f")]` variant in `fma.rs`, with an extra arm in `install` |
| NEON and SVE kernels for non-x86_64 hosts | not built, and not needed for FMA: AArch64 always has it, so codegen emits the inline `llvm.fma` there | the `#[cfg]` arms of `cpu_features::detect_host`, should a kernel family other than FMA need one |
| Vector math beyond `sin` / `cos` on four `f32` lanes | not built: no `f64` shape, no eight-lane AVX2 variant, no `tan` / `exp` / `ln` / `pow` / `atan`, no kernel off x86-64 | `vmath.rs`, one body per shape, and a slot in `install` once a second level exists |
